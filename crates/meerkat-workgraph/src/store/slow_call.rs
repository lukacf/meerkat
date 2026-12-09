//! Saying in the host's log that a call on the SQLite store was slow.
//!
//! A store call opens its connection, checks the schema and runs its body:
//! one transaction and the close of the connection. Each part can wait
//! without a word: the open for the maintenance fence and for the file, the
//! body for the file's write lock, which the storage engine waits for by
//! itself for up to its busy timeout. A call that took
//! [`SLOW_STORE_CALL`] or longer says so once it has ended, with the time
//! of each part, so that a wait is no longer silent.
//!
//! One store writes at most one such line in [`NOTICE_EVERY`] and says in
//! the next one how many slow calls it did not report in between.

use std::cell::Cell;
use std::path::Path;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// How long a store call takes before the store says so.
pub(crate) const SLOW_STORE_CALL: Duration = Duration::from_secs(1);
/// The least time between two lines of one store.
pub(crate) const NOTICE_EVERY: Duration = Duration::from_secs(10);

/// No line was written yet.
const NEVER: u64 = u64::MAX;

/// Milliseconds since this process first asked: a clock for the notices
/// alone, which only ever compares two of its own readings.
fn now_ms() -> u64 {
    static STARTED: OnceLock<Instant> = OnceLock::new();
    let elapsed = STARTED.get_or_init(Instant::now).elapsed();
    u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX - 1)
}

/// When one store last said that a call was slow, and how many slow calls
/// it has not reported since. Shared by a store and every view of it.
#[derive(Debug)]
pub(crate) struct SlowCallNotices {
    last_ms: AtomicU64,
    unreported: AtomicU64,
}

impl SlowCallNotices {
    pub(crate) fn new() -> Self {
        Self {
            last_ms: AtomicU64::new(NEVER),
            unreported: AtomicU64::new(0),
        }
    }

    /// Whether a slow call that ended now is reported: `Some` with the
    /// number of slow calls not reported since the last line, or `None`
    /// when the last line is too recent, and this call is counted.
    fn report(&self, every: Duration) -> Option<u64> {
        let now = now_ms();
        let last = self.last_ms.load(Ordering::Acquire);
        let too_recent = last != NEVER && Duration::from_millis(now.saturating_sub(last)) < every;
        if too_recent
            || self
                .last_ms
                .compare_exchange(last, now, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
        {
            self.unreported.fetch_add(1, Ordering::AcqRel);
            return None;
        }
        Some(self.unreported.swap(0, Ordering::AcqRel))
    }
}

/// The part of a store call that was running when the call ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EndedIn {
    Open,
    SchemaCheck,
    Body,
}

impl EndedIn {
    fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::SchemaCheck => "schema_check",
            Self::Body => "body",
        }
    }
}

/// The times of one store call's parts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Parts {
    open: Duration,
    schema_check: Duration,
    body: Duration,
    ended_in: EndedIn,
}

/// The parts of a call that took `total`, with its open ended after
/// `opened` and its schema check after `checked`, each counted from the
/// call's start and absent where the call ended before it.
fn parts(total: Duration, opened: Option<Duration>, checked: Option<Duration>) -> Parts {
    match (opened, checked) {
        (None, _) => Parts {
            open: total,
            schema_check: Duration::ZERO,
            body: Duration::ZERO,
            ended_in: EndedIn::Open,
        },
        (Some(opened), None) => Parts {
            open: opened,
            schema_check: total.saturating_sub(opened),
            body: Duration::ZERO,
            ended_in: EndedIn::SchemaCheck,
        },
        (Some(opened), Some(checked)) => Parts {
            open: opened,
            schema_check: checked.saturating_sub(opened),
            body: total.saturating_sub(checked),
            ended_in: EndedIn::Body,
        },
    }
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

/// One store call, timed from its start to the drop of this value. The
/// helper that makes the call declares it first, so that it is dropped
/// last: after the connection is closed, however the call ends.
pub(crate) struct StoreCallTimes<'a> {
    path: &'a Path,
    notices: &'a SlowCallNotices,
    call: &'static str,
    started: Instant,
    opened: Cell<Option<Duration>>,
    checked: Cell<Option<Duration>>,
}

impl<'a> StoreCallTimes<'a> {
    /// A call of the kind `call` ("read" or "write") begins now.
    pub(crate) fn begin(path: &'a Path, notices: &'a SlowCallNotices, call: &'static str) -> Self {
        Self {
            path,
            notices,
            call,
            started: Instant::now(),
            opened: Cell::new(None),
            checked: Cell::new(None),
        }
    }

    /// The connection is open.
    pub(crate) fn opened(&self) {
        self.opened.set(Some(self.started.elapsed()));
    }

    /// The schema is checked: the body begins.
    pub(crate) fn checked(&self) {
        self.checked.set(Some(self.started.elapsed()));
    }
}

impl Drop for StoreCallTimes<'_> {
    fn drop(&mut self) {
        let total = self.started.elapsed();
        if total < SLOW_STORE_CALL {
            return;
        }
        let Some(not_reported) = self.notices.report(NOTICE_EVERY) else {
            return;
        };
        let parts = parts(total, self.opened.get(), self.checked.get());
        tracing::warn!(
            path = %self.path.display(),
            call = self.call,
            total_ms = millis(total),
            open_ms = millis(parts.open),
            schema_check_ms = millis(parts.schema_check),
            body_ms = millis(parts.body),
            ended_in = parts.ended_in.as_str(),
            slow_calls_not_reported_before = not_reported,
            "workgraph store call was slow"
        );
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    /// The time of a call is shared out over its parts, and a call that
    /// ended before a part gives that part and the later ones no time.
    #[test]
    fn the_time_of_a_call_is_shared_out_over_its_parts() {
        let ms = Duration::from_millis;
        assert_eq!(
            parts(ms(1500), Some(ms(200)), Some(ms(300))),
            Parts {
                open: ms(200),
                schema_check: ms(100),
                body: ms(1200),
                ended_in: EndedIn::Body,
            }
        );
        assert_eq!(
            parts(ms(1500), Some(ms(200)), None),
            Parts {
                open: ms(200),
                schema_check: ms(1300),
                body: Duration::ZERO,
                ended_in: EndedIn::SchemaCheck,
            }
        );
        assert_eq!(
            parts(ms(1500), None, None),
            Parts {
                open: ms(1500),
                schema_check: Duration::ZERO,
                body: Duration::ZERO,
                ended_in: EndedIn::Open,
            }
        );
    }

    /// One store reports its first slow call, counts the ones that follow
    /// too soon, and says their number with the next one it reports.
    #[test]
    fn a_store_counts_the_slow_calls_it_does_not_report() {
        let notices = SlowCallNotices::new();
        let an_hour = Duration::from_hours(1);
        assert_eq!(notices.report(an_hour), Some(0), "the first is reported");
        assert_eq!(notices.report(an_hour), None, "the next is too soon");
        assert_eq!(notices.report(an_hour), None);
        assert_eq!(
            notices.report(Duration::ZERO),
            Some(2),
            "the next one reported says how many were not"
        );
        assert_eq!(notices.report(Duration::ZERO), Some(0));
    }
}
