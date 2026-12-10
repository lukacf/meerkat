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

// ---------------------------------------------------------------------------
// The task
// ---------------------------------------------------------------------------

/// Counts the calls the task makes where the process would call its
/// allocator.
#[derive(Default)]
struct CountingMemory {
    calls: AtomicUsize,
}

impl ReturnFreeMemory for CountingMemory {
    fn return_free_memory(&self) -> MemoryReturned {
        self.calls.fetch_add(1, Ordering::SeqCst);
        MemoryReturned {
            bytes: Some(0),
            took: Duration::ZERO,
        }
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
