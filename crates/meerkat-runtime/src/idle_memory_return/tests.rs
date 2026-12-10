//! Rows of the idle memory return: the idle decision over successive looks,
//! the task that makes them, and the call it makes.
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

/// A session with no run in flight.
fn standing(registration: u64, generation: u64) -> SessionSample {
    SessionSample {
        registration,
        generation,
        run_in_flight: false,
    }
}

/// A session with a run in flight.
fn running(registration: u64, generation: u64) -> SessionSample {
    SessionSample {
        registration,
        generation,
        run_in_flight: true,
    }
}

fn look<const N: usize>(sessions: [(&'static str, SessionSample); N]) -> IdleLook<&'static str> {
    IdleLook::Sessions(sessions.into_iter().collect())
}

fn secs(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

// ---------------------------------------------------------------------------
// The setting
// ---------------------------------------------------------------------------

#[test]
fn zero_seconds_is_off_and_any_other_number_is_the_period() {
    assert_eq!(IdleMemoryReturn::from_secs(0), None);
    assert_eq!(
        IdleMemoryReturn::from_secs(60).map(|setting| setting.period()),
        Some(secs(60))
    );
}

// ---------------------------------------------------------------------------
// The idle decision
//
// The rows that call `observe` hand the tracker no reading of the resident
// memory: they hold the decision by the sessions alone, which returns memory
// once per idle stretch. The rows that call `observe_with` hold what a
// reading adds.
// ---------------------------------------------------------------------------

/// SAME SESSIONS, SAME GENERATIONS = IDLE. One look proves nothing about the
/// time before it; the second look that agrees with it is idle, and memory
/// is returned once for the whole idle stretch.
#[test]
fn two_looks_that_agree_return_memory_once() {
    let mut tracker = IdleTracker::new();
    let sessions = || look([("alpha", standing(1, 7)), ("beta", standing(2, 3))]);

    assert_eq!(tracker.observe(sessions(), secs(60)), IdleDecision::Wait);
    assert_eq!(
        tracker.observe(sessions(), secs(120)),
        IdleDecision::ReturnMemory
    );
    for later in [180, 240, 3_600, 86_400] {
        assert_eq!(
            tracker.observe(sessions(), secs(later)),
            IdleDecision::Wait,
            "one return for one idle stretch, however long it lasts (at {later} s)"
        );
    }
}

/// A process whose sessions are all gone is idle too: what they used is
/// free, and that is when it should go back.
#[test]
fn a_process_without_sessions_is_idle() {
    let mut tracker = IdleTracker::new();
    assert_eq!(tracker.observe(look([]), secs(60)), IdleDecision::Wait);
    assert_eq!(
        tracker.observe(look([]), secs(120)),
        IdleDecision::ReturnMemory
    );
}

/// A NEW SESSION = NOT IDLE, and the look after it that agrees is idle.
#[test]
fn a_new_session_is_activity() {
    let mut tracker = IdleTracker::new();
    let one = || look([("alpha", standing(1, 7))]);
    let two = || look([("alpha", standing(1, 7)), ("beta", standing(2, 0))]);

    assert_eq!(tracker.observe(one(), secs(60)), IdleDecision::Wait);
    assert_eq!(tracker.observe(two(), secs(120)), IdleDecision::Wait);
    assert_eq!(
        tracker.observe(two(), secs(180)),
        IdleDecision::ReturnMemory
    );
}

/// A session that went away between two looks is a change as well.
#[test]
fn a_session_that_left_is_activity() {
    let mut tracker = IdleTracker::new();
    let two = || look([("alpha", standing(1, 7)), ("beta", standing(2, 3))]);
    let one = || look([("alpha", standing(1, 7))]);

    assert_eq!(tracker.observe(two(), secs(60)), IdleDecision::Wait);
    assert_eq!(tracker.observe(one(), secs(120)), IdleDecision::Wait);
    assert_eq!(
        tracker.observe(one(), secs(180)),
        IdleDecision::ReturnMemory
    );
}

/// A CHANGED GENERATION = NOT IDLE: the session did something between the
/// two looks, though no run is in flight at either. This is how an input
/// that arrived, an operation that opened and work that ended are seen.
#[test]
fn a_changed_generation_is_activity() {
    let mut tracker = IdleTracker::new();
    assert_eq!(
        tracker.observe(look([("alpha", standing(1, 7))]), secs(60)),
        IdleDecision::Wait
    );
    assert_eq!(
        tracker.observe(look([("alpha", standing(1, 9))]), secs(120)),
        IdleDecision::Wait
    );
    assert_eq!(
        tracker.observe(look([("alpha", standing(1, 9))]), secs(180)),
        IdleDecision::ReturnMemory
    );
}

/// A session registered again under the same name is another session, even
/// when its generation happens to read the same.
#[test]
fn another_registration_of_a_session_is_activity() {
    let mut tracker = IdleTracker::new();
    assert_eq!(
        tracker.observe(look([("alpha", standing(1, 7))]), secs(60)),
        IdleDecision::Wait
    );
    assert_eq!(
        tracker.observe(look([("alpha", standing(4, 7))]), secs(120)),
        IdleDecision::Wait
    );
    assert_eq!(
        tracker.observe(look([("alpha", standing(4, 7))]), secs(180)),
        IdleDecision::ReturnMemory
    );
}

/// A RUN IN FLIGHT = NOT IDLE, however long it has stood with nothing
/// moving. Once it has ended, two looks that agree are idle.
#[test]
fn a_run_in_flight_is_not_idle_however_long_it_has_stood() {
    let mut tracker = IdleTracker::new();
    let in_flight = || look([("alpha", standing(1, 7)), ("beta", running(2, 3))]);
    for at in [60, 120, 180, 3_600] {
        assert_eq!(
            tracker.observe(in_flight(), secs(at)),
            IdleDecision::Wait,
            "a run is in flight (at {at} s)"
        );
    }
    let ended = || look([("alpha", standing(1, 7)), ("beta", standing(2, 5))]);
    assert_eq!(tracker.observe(ended(), secs(3_660)), IdleDecision::Wait);
    assert_eq!(
        tracker.observe(ended(), secs(3_720)),
        IdleDecision::ReturnMemory
    );
}

/// A look that could not read the sessions found a lock held: something is
/// at work. It is not idle, and it is not compared with: idle needs two
/// looks that both read the sessions, one after the other.
#[test]
fn a_look_that_cannot_read_the_sessions_is_activity() {
    let mut tracker = IdleTracker::new();
    let sessions = || look([("alpha", standing(1, 7))]);

    assert_eq!(tracker.observe(sessions(), secs(60)), IdleDecision::Wait);
    assert_eq!(
        tracker.observe(IdleLook::Unreadable, secs(120)),
        IdleDecision::Wait
    );
    assert_eq!(
        tracker.observe(sessions(), secs(180)),
        IdleDecision::Wait,
        "the look before this one read nothing"
    );
    assert_eq!(
        tracker.observe(sessions(), secs(240)),
        IdleDecision::ReturnMemory
    );
}

/// ARMED AGAIN ONLY BY ACTIVITY. After a return nothing is returned while
/// the process stays idle; activity arms the next return, and the idle
/// stretch after it gets one.
#[test]
fn a_return_is_armed_again_only_by_activity() {
    let mut tracker = IdleTracker::new();
    let before = || look([("alpha", standing(1, 7))]);
    assert_eq!(tracker.observe(before(), secs(60)), IdleDecision::Wait);
    assert_eq!(
        tracker.observe(before(), secs(120)),
        IdleDecision::ReturnMemory
    );
    assert_eq!(tracker.observe(before(), secs(7_200)), IdleDecision::Wait);

    // A burst: a run in flight, then no run and another generation.
    assert_eq!(
        tracker.observe(look([("alpha", running(1, 9))]), secs(7_260)),
        IdleDecision::Wait
    );
    let after = || look([("alpha", standing(1, 12))]);
    assert_eq!(tracker.observe(after(), secs(7_320)), IdleDecision::Wait);
    assert_eq!(
        tracker.observe(after(), secs(7_380)),
        IdleDecision::ReturnMemory
    );
    assert_eq!(tracker.observe(after(), secs(7_440)), IdleDecision::Wait);
}

/// NOT MORE THAN ONCE A MINUTE. With looks ten seconds apart a second idle
/// stretch begins twenty seconds after a return: its return waits until the
/// last one is a minute old, and is then made at the next idle look.
#[test]
fn two_returns_are_at_least_a_minute_apart() {
    assert_eq!(MIN_RETURN_SPACING, secs(60));
    let mut tracker = IdleTracker::new();
    let first = || look([("alpha", standing(1, 7))]);
    assert_eq!(tracker.observe(first(), secs(10)), IdleDecision::Wait);
    assert_eq!(
        tracker.observe(first(), secs(20)),
        IdleDecision::ReturnMemory
    );

    let second = || look([("alpha", standing(1, 9))]);
    assert_eq!(tracker.observe(second(), secs(30)), IdleDecision::Wait);
    for at in [40, 50, 60, 70] {
        assert_eq!(
            tracker.observe(second(), secs(at)),
            IdleDecision::Wait,
            "idle and armed, but the last return is {} s old",
            at - 20
        );
    }
    assert_eq!(
        tracker.observe(second(), secs(80)),
        IdleDecision::ReturnMemory,
        "the last return is a minute old"
    );
    assert_eq!(tracker.observe(second(), secs(90)), IdleDecision::Wait);
}

const MIB: u64 = 1024 * 1024;

/// What a read of the process's resident memory answers at a look.
fn resident(mib: u64) -> impl FnOnce() -> Option<u64> {
    move || Some(mib * MIB)
}

/// RETURNED AGAIN WHEN IT GREW BACK FAR ENOUGH. The sessions rest, but the
/// work a burst left behind touches returned memory again. A later look of
/// the same idle stretch returns memory once the resident memory has grown,
/// since the last return, by an eighth of what that return left. What a
/// large process touches again while it rests stays under that: a gateway
/// that a return left at 1,912 MiB touched 95 MiB again within a minute at
/// rest, and 394 MiB or more while it worked.
#[test]
fn memory_that_grew_back_by_an_eighth_is_returned_again_in_the_same_idle_stretch() {
    assert_eq!(REGROWTH_SHARE, 8);
    let mut tracker = IdleTracker::new();
    let sessions = || look([("alpha", standing(1, 7))]);

    assert_eq!(
        tracker.observe_with(sessions(), secs(60), resident(3_055)),
        IdleDecision::Wait
    );
    assert_eq!(
        tracker.observe_with(sessions(), secs(120), resident(3_055)),
        IdleDecision::ReturnMemory
    );
    tracker.returned(Some(1_912 * MIB));

    assert_eq!(
        tracker.observe_with(sessions(), secs(180), resident(1_912 + 95)),
        IdleDecision::Wait,
        "95 MiB grew back: the process at rest"
    );
    assert_eq!(
        tracker.observe_with(sessions(), secs(86_400), resident(1_912 + 95)),
        IdleDecision::Wait,
        "a process at rest is not asked again, however long it rests"
    );
    assert_eq!(
        tracker.observe_with(sessions(), secs(86_460), resident(1_912 + 238)),
        IdleDecision::Wait,
        "238 MiB grew back, one under an eighth of 1,912 MiB"
    );
    assert_eq!(
        tracker.observe_with(sessions(), secs(86_520), resident(1_912 + 239)),
        IdleDecision::ReturnMemory,
        "an eighth grew back"
    );
    tracker.returned(Some(1_920 * MIB));
    assert_eq!(
        tracker.observe_with(sessions(), secs(86_580), resident(1_920 + 394)),
        IdleDecision::ReturnMemory,
        "394 MiB grew back: the process at work"
    );
    tracker.returned(Some(1_920 * MIB));
    assert_eq!(
        tracker.observe_with(sessions(), secs(86_640), resident(1_912 + 239)),
        IdleDecision::Wait,
        "231 MiB above the 1,920 MiB that the last return left"
    );
}

/// WHAT GREW BACK IS MEASURED FROM WHAT THE LAST RETURN LEFT, not from the
/// look before: growth that stays under the threshold from one look to the
/// next adds up over the looks of the idle stretch.
#[test]
fn memory_that_grows_back_slowly_adds_up_over_the_looks_of_the_stretch() {
    let mut tracker = IdleTracker::new();
    let sessions = || look([("alpha", standing(1, 7))]);
    assert_eq!(
        tracker.observe_with(sessions(), secs(60), resident(3_000)),
        IdleDecision::Wait
    );
    assert_eq!(
        tracker.observe_with(sessions(), secs(120), resident(3_000)),
        IdleDecision::ReturnMemory
    );
    tracker.returned(Some(2_000 * MIB));

    for (at, level) in [(180, 2_090), (240, 2_170), (300, 2_249)] {
        assert_eq!(
            tracker.observe_with(sessions(), secs(at), resident(level)),
            IdleDecision::Wait,
            "{} MiB above what the return left",
            level - 2_000
        );
    }
    assert_eq!(
        tracker.observe_with(sessions(), secs(360), resident(2_250)),
        IdleDecision::ReturnMemory,
        "250 MiB above what the return left: an eighth of 2,000 MiB"
    );
}

/// A SMALL PROCESS KEEPS A FLOOR OF 64 MIB. Below 512 MiB an eighth of what
/// a return left is less than that, and a return of a few MiB is not worth
/// a call. Above 512 MiB the eighth decides.
#[test]
fn memory_that_grew_back_is_returned_again_from_64_mib_in_a_small_process() {
    assert_eq!(REGROWTH_FLOOR_BYTES, 64 * MIB);
    let sessions = || look([("alpha", standing(1, 7))]);
    // What the return left, what grew back, whether memory is returned again.
    for (left, grown, again) in [
        (208, 63, false),
        (208, 64, true),
        (512, 63, false),
        (512, 64, true),
        (520, 64, false),
        (520, 65, true),
    ] {
        let mut tracker = IdleTracker::new();
        assert_eq!(
            tracker.observe_with(sessions(), secs(60), resident(left + 100)),
            IdleDecision::Wait
        );
        assert_eq!(
            tracker.observe_with(sessions(), secs(120), resident(left + 100)),
            IdleDecision::ReturnMemory
        );
        tracker.returned(Some(left * MIB));
        let expected = if again {
            IdleDecision::ReturnMemory
        } else {
            IdleDecision::Wait
        };
        assert_eq!(
            tracker.observe_with(sessions(), secs(180), resident(left + grown)),
            expected,
            "{grown} MiB grew back above {left} MiB"
        );
    }
}

/// MEMORY THAT GREW BACK WAITS OUT THE MINUTE TOO. With looks ten seconds
/// apart the memory has grown back at the first look after a return: it is
/// returned again when the last return is a minute old.
#[test]
fn memory_that_grew_back_is_not_returned_within_a_minute_of_the_last_return() {
    let mut tracker = IdleTracker::new();
    let sessions = || look([("alpha", standing(1, 7))]);
    assert_eq!(
        tracker.observe_with(sessions(), secs(10), resident(3_000)),
        IdleDecision::Wait
    );
    assert_eq!(
        tracker.observe_with(sessions(), secs(20), resident(3_000)),
        IdleDecision::ReturnMemory
    );
    tracker.returned(Some(2_000 * MIB));

    for at in [30, 40, 50, 60, 70] {
        assert_eq!(
            tracker.observe_with(sessions(), secs(at), resident(3_000)),
            IdleDecision::Wait,
            "grown back, but the last return is {} s old",
            at - 20
        );
    }
    assert_eq!(
        tracker.observe_with(sessions(), secs(80), resident(3_000)),
        IdleDecision::ReturnMemory,
        "the last return is a minute old"
    );
}

/// A PROCESS WHOSE RESIDENT MEMORY CANNOT BE READ IS ASKED ONCE PER IDLE
/// STRETCH: where the return could not say what it left, and where a later
/// look cannot read the level.
#[test]
fn memory_that_cannot_be_read_is_returned_once_per_idle_stretch() {
    let sessions = || look([("alpha", standing(1, 7))]);

    let mut unread_at_the_return = IdleTracker::new();
    assert_eq!(
        unread_at_the_return.observe_with(sessions(), secs(60), resident(3_000)),
        IdleDecision::Wait
    );
    assert_eq!(
        unread_at_the_return.observe_with(sessions(), secs(120), resident(3_000)),
        IdleDecision::ReturnMemory
    );
    unread_at_the_return.returned(None);
    assert_eq!(
        unread_at_the_return.observe_with(sessions(), secs(180), resident(9_000)),
        IdleDecision::Wait
    );

    let mut unread_at_the_look = IdleTracker::new();
    assert_eq!(
        unread_at_the_look.observe_with(sessions(), secs(60), || None),
        IdleDecision::Wait
    );
    assert_eq!(
        unread_at_the_look.observe_with(sessions(), secs(120), || None),
        IdleDecision::ReturnMemory
    );
    unread_at_the_look.returned(Some(2_000 * MIB));
    assert_eq!(
        unread_at_the_look.observe_with(sessions(), secs(180), || None),
        IdleDecision::Wait
    );
}

/// THE RESIDENT MEMORY IS READ ONLY WHERE IT DECIDES: at an idle look after
/// a return that is at least a minute old. Not at a look that is activity,
/// not at the look that makes a stretch's first return, and not inside the
/// minute.
#[test]
fn the_resident_memory_is_read_only_at_an_idle_look_after_a_return() {
    let mut tracker = IdleTracker::new();
    let sessions = |generation| look([("alpha", standing(1, generation))]);
    let not_read = || -> Option<u64> { panic!("the resident memory is not read at this look") };

    assert_eq!(
        tracker.observe_with(sessions(7), secs(10), not_read),
        IdleDecision::Wait,
        "a first look is activity"
    );
    assert_eq!(
        tracker.observe_with(sessions(7), secs(20), not_read),
        IdleDecision::ReturnMemory,
        "the first return of the stretch"
    );
    tracker.returned(Some(2_000 * MIB));
    assert_eq!(
        tracker.observe_with(sessions(7), secs(30), not_read),
        IdleDecision::Wait,
        "inside the minute"
    );
    assert_eq!(
        tracker.observe_with(sessions(9), secs(90), not_read),
        IdleDecision::Wait,
        "activity"
    );
    assert_eq!(
        tracker.observe_with(sessions(9), secs(100), not_read),
        IdleDecision::ReturnMemory,
        "the first return of the next stretch"
    );
    tracker.returned(Some(2_000 * MIB));

    let reads = std::cell::Cell::new(0_u32);
    assert_eq!(
        tracker.observe_with(sessions(9), secs(170), || {
            reads.set(reads.get() + 1);
            Some(2_000 * MIB)
        }),
        IdleDecision::Wait
    );
    assert_eq!(reads.get(), 1, "read once, where it decides");
}

// ---------------------------------------------------------------------------
// The task
// ---------------------------------------------------------------------------

/// Counts the calls the task makes where the process would call its
/// allocator, and stands for what the process reads of its own resident
/// memory: a row sets the level, and by how much a return lowers it.
#[derive(Default)]
struct CountingMemory {
    calls: AtomicUsize,
    /// The resident memory a read answers now, in bytes.
    resident: AtomicU64,
    /// By how many bytes a return lowers it.
    returns: AtomicU64,
}

impl ReturnFreeMemory for CountingMemory {
    fn return_free_memory(&self) -> MemoryReturned {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let before = self.resident.load(Ordering::SeqCst);
        let after = before.saturating_sub(self.returns.load(Ordering::SeqCst));
        self.resident.store(after, Ordering::SeqCst);
        MemoryReturned {
            bytes: Some(before - after),
            resident_after: Some(after),
            took: Duration::ZERO,
        }
    }

    fn resident_bytes(&self) -> Option<u64> {
        Some(self.resident.load(Ordering::SeqCst))
    }
}

/// CALLED ONCE WHEN IDLE. The task looks once each period; the allocator is
/// called once when two looks agree, not again while the process stays
/// idle, and once more for the idle stretch after some activity.
#[tokio::test(start_paused = true)]
async fn the_task_returns_memory_once_per_idle_stretch() {
    let memory = Arc::new(CountingMemory::default());
    let generation = Arc::new(AtomicU64::new(1));
    let looks = Arc::new(AtomicUsize::new(0));
    let task = tokio::spawn(run(
        IdleMemoryReturn { period: secs(60) },
        {
            let generation = Arc::clone(&generation);
            let looks = Arc::clone(&looks);
            move || {
                looks.fetch_add(1, Ordering::SeqCst);
                look([("alpha", standing(1, generation.load(Ordering::SeqCst)))])
            }
        },
        Arc::clone(&memory) as Arc<dyn ReturnFreeMemory>,
    ));

    tokio::time::sleep(secs(59)).await;
    assert_eq!(looks.load(Ordering::SeqCst), 0, "no look before one period");
    tokio::time::sleep(secs(2)).await;
    assert_eq!(looks.load(Ordering::SeqCst), 1);
    assert_eq!(
        memory.calls.load(Ordering::SeqCst),
        0,
        "one look is not idle"
    );

    tokio::time::sleep(secs(60)).await;
    assert_eq!(looks.load(Ordering::SeqCst), 2);
    assert_eq!(
        memory.calls.load(Ordering::SeqCst),
        1,
        "the second look agrees with the first: the allocator is called"
    );

    tokio::time::sleep(secs(3_600)).await;
    assert_eq!(looks.load(Ordering::SeqCst), 62);
    assert_eq!(
        memory.calls.load(Ordering::SeqCst),
        1,
        "an hour of idleness is one idle stretch"
    );

    generation.store(2, Ordering::SeqCst);
    tokio::time::sleep(secs(120)).await;
    assert_eq!(
        memory.calls.load(Ordering::SeqCst),
        2,
        "activity armed the return of the next idle stretch"
    );
    task.abort();
}

/// CALLED AGAIN WHEN THE MEMORY GREW BACK. The sessions rest, the process's
/// own work touches returned memory again: the task returns it at the next
/// look, and is not called for the little that a process at rest touches.
#[tokio::test(start_paused = true)]
async fn the_task_returns_memory_again_when_it_grew_back_while_the_sessions_rest() {
    let memory = Arc::new(CountingMemory::default());
    memory.resident.store(3_000 * MIB, Ordering::SeqCst);
    memory.returns.store(1_000 * MIB, Ordering::SeqCst);
    let task = tokio::spawn(run(
        IdleMemoryReturn { period: secs(60) },
        || look([("alpha", standing(1, 1))]),
        Arc::clone(&memory) as Arc<dyn ReturnFreeMemory>,
    ));

    tokio::time::sleep(secs(121)).await;
    assert_eq!(
        memory.calls.load(Ordering::SeqCst),
        1,
        "the second look agrees with the first"
    );
    assert_eq!(memory.resident.load(Ordering::SeqCst), 2_000 * MIB);

    // The process's own work after the burst touches 500 MiB again.
    memory.resident.store(2_500 * MIB, Ordering::SeqCst);
    tokio::time::sleep(secs(60)).await;
    assert_eq!(
        memory.calls.load(Ordering::SeqCst),
        2,
        "what grew back is returned at the next look"
    );
    assert_eq!(memory.resident.load(Ordering::SeqCst), 1_500 * MIB);

    // At rest the process touches 95 MiB again. That is under an eighth of
    // the 1,500 MiB the return left: not worth a call, however long it stands.
    memory.resident.store(1_595 * MIB, Ordering::SeqCst);
    tokio::time::sleep(secs(3_600)).await;
    assert_eq!(
        memory.calls.load(Ordering::SeqCst),
        2,
        "a process at rest is not asked again"
    );
    task.abort();
}

// ---------------------------------------------------------------------------
// What the task says
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct SharedBuf(Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for SharedBuf {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .expect("log buffer lock")
            .extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Every line of every level that this thread logs while the guard lives.
fn capture_logs() -> (
    Arc<std::sync::Mutex<Vec<u8>>>,
    (tracing::subscriber::DefaultGuard, tracing::Dispatch),
) {
    let buf = Arc::new(std::sync::Mutex::new(Vec::new()));
    let subscriber = |writer_buf: SharedBuf| {
        tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_ansi(false)
            .with_writer(move || writer_buf.clone())
            .finish()
    };
    // The anchor and the capture share a subscriber type, with separate
    // buffers: a thread without a subscriber that registers the call site
    // first cannot silence the capture.
    let anchor = tracing::Dispatch::new(subscriber(SharedBuf(Arc::new(std::sync::Mutex::new(
        Vec::new(),
    )))));
    let guard = tracing::subscriber::set_default(subscriber(SharedBuf(Arc::clone(&buf))));
    (buf, (guard, anchor))
}

fn captured(buf: &Arc<std::sync::Mutex<Vec<u8>>>) -> String {
    String::from_utf8(buf.lock().expect("log buffer lock").clone()).expect("captured logs are utf8")
}

/// SAID SOON AFTER THE START, WHATEVER THE PERIOD. A host that sets a period
/// of an hour reads that the idle memory return is on a few seconds after
/// its start, at INFO and once, and not at the first look an hour later.
#[tokio::test(start_paused = true)]
async fn the_task_says_that_it_is_on_soon_after_its_start_whatever_the_period() {
    let (logged, _capture) = capture_logs();
    let looks = Arc::new(AtomicUsize::new(0));
    let task = tokio::spawn(run(
        IdleMemoryReturn {
            period: secs(3_600),
        },
        {
            let looks = Arc::clone(&looks);
            move || {
                looks.fetch_add(1, Ordering::SeqCst);
                look([("alpha", standing(1, 1))])
            }
        },
        Arc::new(CountingMemory::default()) as Arc<dyn ReturnFreeMemory>,
    ));

    tokio::time::sleep(ANNOUNCE_AFTER.saturating_sub(secs(1))).await;
    assert_eq!(
        captured(&logged),
        "",
        "nothing is said before a host can have installed its log subscriber"
    );
    tokio::time::sleep(secs(2)).await;
    let said = captured(&logged);
    assert_eq!(said.lines().count(), 1, "one line: {said}");
    assert!(said.contains(" INFO "), "{said}");
    assert!(
        said.contains("idle memory return is on") && said.contains("period_secs=3600"),
        "the line says that it is on, and the period: {said}"
    );
    assert_eq!(
        looks.load(Ordering::SeqCst),
        0,
        "the first look is one period after the start"
    );

    tokio::time::sleep(secs(3_600)).await;
    assert_eq!(looks.load(Ordering::SeqCst), 1);
    assert_eq!(captured(&logged).lines().count(), 1, "it is said once");
    task.abort();
}

/// A RETURN OF 64 MIB OR MORE IS SAID AT INFO, A SMALLER ONE AT DEBUG, so a
/// host whose returns are small logs the line that says the feature is on
/// and not one line for every return.
#[test]
fn a_notable_return_is_said_at_info_and_a_smaller_one_at_debug() {
    let (logged, _capture) = capture_logs();

    report(MemoryReturned {
        bytes: Some(NOTABLE_RETURN_BYTES),
        resident_after: None,
        took: Duration::from_millis(213),
    });
    report(MemoryReturned {
        bytes: Some(NOTABLE_RETURN_BYTES - 1),
        resident_after: None,
        took: Duration::from_millis(15),
    });
    report(MemoryReturned {
        bytes: None,
        resident_after: None,
        took: Duration::from_millis(1),
    });

    let said = captured(&logged);
    let lines: Vec<&str> = said.lines().collect();
    assert_eq!(lines.len(), 3, "one line for each return: {said}");
    assert!(
        lines[0].contains(" INFO ")
            && lines[0].contains("returned_mib=64")
            && lines[0].contains("took_ms=213"),
        "{said}"
    );
    assert!(
        lines[1].contains(" DEBUG ")
            && lines[1].contains("returned_kib=65535")
            && lines[1].contains("took_ms=15"),
        "{said}"
    );
    assert!(
        lines[2].contains(" DEBUG ") && lines[2].contains("how much could not be read"),
        "{said}"
    );
}

// ---------------------------------------------------------------------------
// The call
// ---------------------------------------------------------------------------

/// GLIBC ONLY. The allocator has a call that returns free memory on Linux
/// with glibc and nowhere else. This row runs on every target the tests run
/// on: there the call is made and comes back; on any other target it is a
/// no-op that compiles and reports that nothing was read.
#[test]
fn the_allocator_is_called_on_glibc_and_nowhere_else() {
    assert_eq!(
        SUPPORTED,
        cfg!(all(target_os = "linux", target_env = "gnu"))
    );
    let returned = CLibraryAllocator.return_free_memory();
    if !SUPPORTED {
        assert_eq!(
            returned,
            MemoryReturned {
                bytes: None,
                resident_after: None,
                took: Duration::ZERO,
            }
        );
    }
}

#[test]
fn the_resident_anonymous_memory_is_read_from_the_status_text() {
    let status =
        "Name:\thost\nVmRSS:\t  3734852 kB\nRssAnon:\t 3611596 kB\nRssFile:\t  123256 kB\n";
    assert_eq!(resident_anonymous_bytes_of(status), Some(3_611_596 * 1024));
    assert_eq!(resident_anonymous_bytes_of("Name:\thost\n"), None);
    assert_eq!(resident_anonymous_bytes_of("RssAnon:\t many kB\n"), None);
}
