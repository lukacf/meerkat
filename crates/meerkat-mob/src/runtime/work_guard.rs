//! The mob actor's shared work guard: one counter for work that has left its
//! caller and that no task set or table of the actor holds.
//!
//! The actor owns one [`WorkGuardCounter`] and hands clones of it to the code
//! that starts such work on its behalf (the provisioner's detached owners,
//! the signal receiver, the turn executor, the handle's own tasks, the
//! lifetime loops). A guard is TAKEN ON THE SPAWNER'S SIDE, before the
//! hand-over, and MOVED INTO the future, the task or the object that carries
//! the work. So a task that was spawned and not polled yet, and an object
//! that detaches its cleanup from its own drop, count from the moment the
//! work leaves its caller.
//!
//! Two kinds of holder end a guard in two ways:
//!
//! - A task the MOB spawns and owns holds a [`WorkGuard`] and SETTLES it at
//!   its proper end ([`WorkGuard::settle`], or [`WorkGuard::settled_after`]
//!   around the task's whole body). A guard of this kind that is dropped
//!   unsettled (the task panicked, was aborted, or its runtime went away)
//!   lowers the open count and raises `lost`, which never falls: work of the
//!   mob ended without anyone seeing how. The idle scan reads a `lost` that
//!   is not zero as the cause `detached_work_lost`, so ONE lost guard keeps
//!   that cause on every later observation of this actor, for the rest of
//!   its life. That is intended: nothing the observation reads later can
//!   show that what the lost work had started is done. The counter is the
//!   actor's: a mob built anew counts from zero.
//! - A future answered to a CALLER holds a [`CallerHeldWorkGuard`]. The
//!   caller going away is a proper end of it: dropping the guard settles it
//!   as cancelled by the caller and raises nothing.
//!
//! The three values, and the order that makes a pair of readings sound:
//! `total` (guards ever taken) only grows, `lost` only grows, `open` rises
//! and falls. A take raises `open` before `total`; a loss raises `lost`
//! before it lowers `open`. A reader takes `total`, then `open`, then `lost`
//! ([`WorkGuardCounter::reading`]): a guard whose take the reader's `total`
//! includes is in its `open` unless it has ended already, a guard the
//! reader's `total` misses shows as a changed `total` at the next reading,
//! and an `open` that already misses a lost guard is followed by a `lost`
//! that includes it.
//!
//! WHO READS IT. The idle scan reads all three: an open guard is guarded
//! work, a lost one the cause `detached_work_lost`. The idle close and the
//! last-owner close read `open` alone, inside their decision and under the
//! ownership lock, and count it with their runs: a mob with a guard open
//! is not closed idle. They do not read `lost`: it never falls, and a mob
//! that lost work would never close. A holder that must not be closed
//! under takes its guard first and then reads, under that lock, whether
//! admission is closed. Every end of a guard is notified
//! ([`WorkGuardCounter::a_guard_ended`]): the actor waits for it only
//! while a last-owner release that open guards kept from closing is
//! latched, and decides that release again on a new reading.

use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug, Default)]
struct Counts {
    open: AtomicU64,
    total: AtomicU64,
    lost: AtomicU64,
    /// Notified once at every end of a guard, settled or lost, after `open`
    /// has fallen. The actor waits on it only while a last-owner release
    /// that open guards kept from closing is latched; nothing is decided on
    /// it but when that release is decided again.
    ended: crate::tokio::sync::Notify,
    /// The site labels of the open guards. Kept for tests only: nothing is
    /// decided on them.
    #[cfg(any(test, feature = "test-support"))]
    open_labels: std::sync::Mutex<Vec<&'static str>>,
    /// The site label of every guard ever taken, in the order taken. Kept
    /// for tests only: nothing is decided on them.
    #[cfg(any(test, feature = "test-support"))]
    taken_labels: std::sync::Mutex<Vec<&'static str>>,
}

impl Counts {
    /// Keep (`open`) or drop the label of one guard, for tests only.
    fn label(&self, label: &'static str, open: bool) {
        #[cfg(any(test, feature = "test-support"))]
        {
            let mut labels = self
                .open_labels
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if open {
                labels.push(label);
                self.taken_labels
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push(label);
            } else if let Some(at) = labels.iter().position(|held| *held == label) {
                labels.swap_remove(at);
            }
        }
        #[cfg(not(any(test, feature = "test-support")))]
        let _ = (label, open);
    }

    fn opened(&self, label: &'static str) {
        self.label(label, true);
        // `open` before `total`: see the module documentation.
        self.open.fetch_add(1, Ordering::SeqCst);
        self.total.fetch_add(1, Ordering::SeqCst);
    }

    fn ended(&self, label: &'static str) {
        self.label(label, false);
        self.open.fetch_sub(1, Ordering::SeqCst);
        self.ended.notify_one();
    }

    fn lost(&self, label: &'static str) {
        self.label(label, false);
        // `lost` before `open` falls: see the module documentation.
        self.lost.fetch_add(1, Ordering::SeqCst);
        self.open.fetch_sub(1, Ordering::SeqCst);
        self.ended.notify_one();
    }
}

/// One reading of a [`WorkGuardCounter`], taken in the sound order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WorkGuardReading {
    /// Guards ever taken. Only grows.
    pub(crate) total: u64,
    /// Guards taken and not yet ended.
    pub(crate) open: u64,
    /// Mob-owned guards dropped without being settled. Only grows.
    pub(crate) lost: u64,
}

/// The counter of one mob actor's guarded work. A cheap clone: every clone
/// counts into the same three values.
#[derive(Debug, Clone, Default)]
pub(crate) struct WorkGuardCounter {
    counts: Arc<Counts>,
}

impl WorkGuardCounter {
    /// A counter with nothing taken. The actor's builder makes the one the
    /// actor reads; a component built with no actor behind it (a host's
    /// materializer, a fixture) keeps a counter of its own that nobody reads.
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Take a guard for work a task of the mob will carry. Call it on the
    /// spawner's side, before the hand-over, and move the guard into the
    /// task. `label` is the static name of the site.
    pub(crate) fn take(&self, label: &'static str) -> WorkGuard {
        self.counts.opened(label);
        WorkGuard {
            counts: Arc::clone(&self.counts),
            label,
            ended: false,
        }
    }

    /// Take a guard for work answered to a caller as a future the caller
    /// holds. Dropping it is a proper end: cancelled by the caller.
    pub(crate) fn take_caller_held(&self, label: &'static str) -> CallerHeldWorkGuard {
        self.counts.opened(label);
        CallerHeldWorkGuard {
            counts: Arc::clone(&self.counts),
            label,
            ended: false,
        }
    }

    /// The site labels of the guards that are open now. For tests only.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn open_labels(&self) -> Vec<&'static str> {
        let mut labels = self
            .counts
            .open_labels
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        labels.sort_unstable();
        labels
    }

    /// The site label of every guard ever taken, in the order taken. For
    /// tests only.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn taken_labels(&self) -> Vec<&'static str> {
        self.counts
            .taken_labels
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Guards taken and not yet ended.
    pub(crate) fn open(&self) -> u64 {
        self.counts.open.load(Ordering::SeqCst)
    }

    /// Guards ever taken. Only grows.
    pub(crate) fn total(&self) -> u64 {
        self.counts.total.load(Ordering::SeqCst)
    }

    /// Mob-owned guards dropped without being settled. Only grows.
    pub(crate) fn lost(&self) -> u64 {
        self.counts.lost.load(Ordering::SeqCst)
    }

    /// Completes when a guard has ended since the last time this was waited
    /// out. One end that nobody waited for is kept (a stored permit), so an
    /// end between a reading and the wait is not missed; an end from before
    /// the reading can complete it once more than needed. A caller reads
    /// the counter again after it and decides on that reading alone.
    pub(crate) async fn a_guard_ended(&self) {
        self.counts.ended.notified().await;
    }

    /// The three values in the order that makes two readings comparable:
    /// `total`, then `open`, then `lost` (see the module documentation).
    pub(crate) fn reading(&self) -> WorkGuardReading {
        let total = self.total();
        let open = self.open();
        let lost = self.lost();
        WorkGuardReading { total, open, lost }
    }
}

/// A guard held by a task the mob spawns and owns. Not clonable: one guard,
/// one piece of work. Settle it at the work's proper end; dropped unsettled
/// it counts as lost.
#[derive(Debug)]
#[must_use = "a work guard dropped unsettled counts as lost work"]
pub(crate) struct WorkGuard {
    counts: Arc<Counts>,
    label: &'static str,
    ended: bool,
}

impl WorkGuard {
    /// The work reached its proper end, whatever its result was.
    pub(crate) fn settle(mut self) {
        self.ended = true;
        self.counts.ended(self.label);
    }

    /// Carry the guard through `work` and settle it when `work` has
    /// completed. A `work` that is dropped before it completes (its task
    /// panicked or was aborted) drops the guard unsettled: lost.
    pub(crate) async fn settled_after<F>(self, work: F) -> F::Output
    where
        F: Future,
    {
        let output = work.await;
        self.settle();
        output
    }
}

impl Drop for WorkGuard {
    fn drop(&mut self) {
        if self.ended {
            return;
        }
        self.ended = true;
        self.counts.lost(self.label);
        tracing::debug!(
            label = self.label,
            "a mob-owned work guard was dropped unsettled: its work is lost"
        );
    }
}

/// A guard carried by a future answered to a caller. Not clonable. The
/// caller dropping the future, and with it this guard, is a proper end.
#[derive(Debug)]
pub(crate) struct CallerHeldWorkGuard {
    counts: Arc<Counts>,
    label: &'static str,
    ended: bool,
}

impl CallerHeldWorkGuard {
    /// The work reached its end while the caller still held it.
    pub(crate) fn settle(mut self) {
        self.ended = true;
        self.counts.ended(self.label);
    }

    /// Carry the guard through `work` and settle it when `work` has
    /// completed. A caller that drops the returned future first ends the
    /// guard as cancelled by the caller.
    pub(crate) async fn settled_after<F>(self, work: F) -> F::Output
    where
        F: Future,
    {
        let output = work.await;
        self.settle();
        output
    }
}

impl Drop for CallerHeldWorkGuard {
    fn drop(&mut self) {
        if self.ended {
            return;
        }
        self.ended = true;
        self.counts.ended(self.label);
        tracing::trace!(
            label = self.label,
            "a caller-held work guard ended: cancelled by its caller"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(total: u64, open: u64, lost: u64) -> WorkGuardReading {
        WorkGuardReading { total, open, lost }
    }

    #[tokio::test]
    async fn work_guard_taken_and_not_yet_polled_counts() {
        let counter = WorkGuardCounter::new();
        assert_eq!(counter.reading(), reading(0, 0, 0));

        // Taken on the spawner's side and moved into the task.
        let guard = counter.take("row_task");
        let (finish_tx, finish_rx) = tokio::sync::oneshot::channel::<()>();
        let task = tokio::spawn(guard.settled_after(async move {
            let _ = finish_rx.await;
        }));
        // This test's own task has not yielded since the spawn on the
        // current-thread runtime: the task was never polled.
        assert_eq!(
            counter.reading(),
            reading(1, 1, 0),
            "an unpolled task counts"
        );

        tokio::task::yield_now().await;
        assert_eq!(counter.reading(), reading(1, 1, 0), "a running task counts");

        finish_tx.send(()).expect("the task waits for its end");
        task.await.expect("the task ends");
        assert_eq!(
            counter.reading(),
            reading(1, 0, 0),
            "the task's proper end settles the guard and loses nothing"
        );
    }

    #[test]
    fn work_guard_settled_lowers_open_and_leaves_lost() {
        let counter = WorkGuardCounter::new();
        let first = counter.take("row_first");
        let second = counter.take("row_second");
        assert_eq!(counter.open(), 2);
        assert_eq!(counter.total(), 2);
        first.settle();
        assert_eq!(counter.reading(), reading(2, 1, 0));
        second.settle();
        assert_eq!(counter.reading(), reading(2, 0, 0));
    }

    #[test]
    fn work_guard_dropped_unsettled_lowers_open_and_raises_lost() {
        let counter = WorkGuardCounter::new();
        let guard = counter.take("row_dropped");
        assert_eq!(counter.reading(), reading(1, 1, 0));
        drop(guard);
        assert_eq!(counter.reading(), reading(1, 0, 1));
        // `lost` never falls: a later settled guard leaves it.
        counter.take("row_later").settle();
        assert_eq!(counter.reading(), reading(2, 0, 1));
    }

    #[tokio::test]
    async fn work_guard_of_an_aborted_task_is_lost() {
        let counter = WorkGuardCounter::new();
        let guard = counter.take("row_aborted");
        let task = tokio::spawn(guard.settled_after(std::future::pending::<()>()));
        tokio::task::yield_now().await;
        assert_eq!(counter.reading(), reading(1, 1, 0));
        task.abort();
        let joined = task.await;
        assert!(joined.is_err_and(|error| error.is_cancelled()));
        assert_eq!(
            counter.reading(),
            reading(1, 0, 1),
            "an aborted mob-owned task lowers open and raises lost"
        );
    }

    #[tokio::test]
    async fn work_guard_of_a_panicked_task_is_lost() {
        let counter = WorkGuardCounter::new();
        let guard = counter.take("row_panicked");
        let task = tokio::spawn(guard.settled_after(async move {
            panic!("the row's guarded task panics");
        }));
        let joined = task.await;
        assert!(joined.is_err_and(|error| error.is_panic()));
        assert_eq!(counter.reading(), reading(1, 0, 1));
    }

    #[tokio::test]
    async fn caller_held_work_guard_dropped_raises_nothing() {
        let counter = WorkGuardCounter::new();
        let guard = counter.take_caller_held("row_caller");
        let answered = guard.settled_after(std::future::pending::<()>());
        assert_eq!(counter.reading(), reading(1, 1, 0));
        // The caller goes away: a proper end.
        drop(answered);
        assert_eq!(counter.reading(), reading(1, 0, 0));

        // And a caller that waits to the end settles it the same way.
        let guard = counter.take_caller_held("row_caller");
        guard.settled_after(async {}).await;
        assert_eq!(counter.reading(), reading(2, 0, 0));
        counter.take_caller_held("row_caller").settle();
        assert_eq!(counter.reading(), reading(3, 0, 0));
    }

    #[test]
    fn work_guard_total_only_grows_and_clones_share_the_counts() {
        let counter = WorkGuardCounter::new();
        let handed_out = counter.clone();
        let mut last_total = 0;
        let mut held = Vec::new();
        for round in 0..4_u64 {
            held.push(handed_out.take("row_mob"));
            assert!(counter.total() > last_total);
            last_total = counter.total();
            let caller = handed_out.take_caller_held("row_caller");
            assert!(counter.total() > last_total);
            last_total = counter.total();
            drop(caller);
            assert_eq!(counter.total(), last_total, "an end never lowers total");
            if round % 2 == 0
                && let Some(guard) = held.pop()
            {
                guard.settle();
            } else {
                held.pop();
            }
            assert_eq!(counter.total(), last_total, "an end never lowers total");
        }
        assert_eq!(counter.reading(), reading(8, 0, 2));
        // A counter made apart shares nothing.
        assert_eq!(WorkGuardCounter::new().reading(), reading(0, 0, 0));
    }
}
