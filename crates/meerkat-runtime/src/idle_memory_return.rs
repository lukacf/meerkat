//! Idle memory return: while every session of the process is idle, hand the
//! memory the C library's allocator holds free back to the system.
//!
//! WHY. A process that runs many sessions frees most of what a burst of
//! turns allocates. glibc keeps what was freed inside its arenas, so the
//! resident memory of the process stays near its last peak although the
//! process holds little of it. One `malloc_trim(0)` gives the free pages of
//! every arena back to the system.
//!
//! WHEN. One task looks at the sessions of every machine of the process
//! each [`IdleMemoryReturn::period`]. The process is idle when two
//! successive looks found the same sessions, none of them changed in
//! between and none with a run in flight. Memory is returned at the first
//! such look of an idle stretch.
//!
//! A process whose sessions rest is not always at rest itself: the work a
//! burst leaves behind can go on for minutes, and it touches returned memory
//! again. So while the idle stretch lasts, a later look returns memory again
//! whenever the resident memory of the process has grown, since the last
//! return, by an eighth of what that return left and by 64 MiB at least.
//! The share is there for a large process at rest: it touches a little of
//! the returned memory again every minute, and a fixed 64 MiB would ask it
//! every minute for ever. Growth is measured from what the last return
//! left, so growth that does not stop still adds up to a return. Two
//! returns are never less than a minute apart.
//!
//! Work that only stands does not keep the process from being idle: an
//! operation that is open for hours, or an input that was admitted and is
//! not taken up, allocates nothing while it stands. Its arrival and its end
//! each move the session's generation, and that is activity.
//!
//! OFF UNLESS A HOST ASKS. The stock host binaries start the task when
//! [`crate::host_stack::HOST_IDLE_MEMORY_RETURN_ENV`] sets a number of
//! seconds ([`crate::host_stack::HostStackBudget::run`]); a host that builds
//! its own Tokio runtime reads the same variable with
//! [`crate::host_stack::idle_memory_return_from_env`] and calls [`spawn`].
//!
//! Observation only. A look reads each session's quiescence generation and
//! whether a run of it is in flight. It waits behind no registration and
//! behind no I/O: it takes a machine's map of sessions by a try, and beyond
//! that only each session's authority lock, a plain lock that is held for a
//! few instructions and never across an await. It authors no machine fact,
//! and nothing decides on its answer but this task.
//!
//! glibc only (`target_os = "linux"` with `target_env = "gnu"`). On any
//! other target the allocator has no such call: the task says so once and
//! ends.

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::Arc;
use std::time::Duration;

/// The setting of the idle memory return: how far apart two looks at the
/// sessions of the process are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IdleMemoryReturn {
    period: Duration,
}

impl IdleMemoryReturn {
    /// A look every `secs` seconds. `None` for 0: the idle memory return is
    /// off.
    #[must_use]
    pub const fn from_secs(secs: u64) -> Option<Self> {
        if secs == 0 {
            None
        } else {
            Some(Self {
                period: Duration::from_secs(secs),
            })
        }
    }

    /// The time between two looks. Memory is returned at the second of two
    /// looks that agree, so between one and two periods after the last
    /// activity.
    #[must_use]
    pub const fn period(&self) -> Duration {
        self.period
    }
}

/// Two returns of memory are at least this far apart, whatever the period.
pub(crate) const MIN_RETURN_SPACING: Duration = Duration::from_mins(1);

/// A return of at least this much is said at INFO; a smaller one at DEBUG.
const NOTABLE_RETURN_BYTES: u64 = 64 * 1024 * 1024;

/// Within one idle stretch memory is returned again once the resident
/// memory of the process has grown back far enough since the last return:
/// the process's own work after a burst touched it again. Far enough is
/// this share of what the last return left resident: an eighth.
const REGROWTH_SHARE: u64 = 8;

/// And it is never less than this, whatever the size of the process: a
/// return of a few MiB is not worth a call.
const REGROWTH_FLOOR_BYTES: u64 = NOTABLE_RETURN_BYTES;

/// How far the resident memory of the process must have grown above
/// `resident_after_return`, what the last return left, for memory to be
/// returned again in the same idle stretch.
fn regrowth_threshold(resident_after_return: u64) -> u64 {
    (resident_after_return / REGROWTH_SHARE).max(REGROWTH_FLOOR_BYTES)
}

/// How long after its start the task says that it is on, whatever its
/// period (sooner, with a period shorter than this). A host installs its log
/// subscriber among the first steps of its main future, after this task was
/// started, and a line said before that is lost.
const ANNOUNCE_AFTER: Duration = Duration::from_secs(5);

/// Whether this target's allocator can return its free memory: glibc.
const SUPPORTED: bool = cfg!(all(target_os = "linux", target_env = "gnu"));

/// One session as a look found it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SessionSample {
    /// Which use of which registration of the session was read: a session
    /// registered again, or taken over in place, reads another value.
    pub(crate) registration: u64,
    /// The session's quiescence generation. Every change of the session
    /// moves it forward (an input that arrives or ends, an operation that
    /// opens or closes, a run that begins or returns), so two samples of one
    /// registration with one generation are samples of an unchanged session.
    pub(crate) generation: u64,
    /// A run of the session is in flight. The one fact that says "at work"
    /// by itself: a run can stand in one model call or one tool call for a
    /// long time without moving the generation.
    pub(crate) run_in_flight: bool,
}

/// One look at the sessions of the process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum IdleLook<K: Eq + Hash> {
    /// A lock the look does not wait for was held: something is at work.
    Unreadable,
    /// Every session of the process, by a key that names it.
    Sessions(HashMap<K, SessionSample>),
}

/// What a look decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IdleDecision {
    /// Nothing is to be done now.
    Wait,
    /// The process is idle and a return is due.
    ReturnMemory,
}

/// The idle decision over successive looks.
///
/// Pure: it holds what the last look found, whether memory was returned
/// since the last activity, when it was last returned and what that return
/// left resident. It reads no clock, no session and no memory figure: the
/// caller hands it each look, the time, and the resident memory when it
/// asks for it.
#[derive(Debug)]
pub(crate) struct IdleTracker<K: Eq + Hash> {
    /// The sessions of the last look that could be read.
    last_look: Option<HashMap<K, SessionSample>>,
    /// Memory was returned and no activity was seen since.
    returned_since_activity: bool,
    /// When memory was last returned, on the caller's clock.
    last_return: Option<Duration>,
    /// The resident memory of the process right after the last return, when
    /// the caller could read it ([`Self::returned`]).
    resident_after_return: Option<u64>,
}

impl<K: Eq + Hash> IdleTracker<K> {
    pub(crate) fn new() -> Self {
        Self {
            last_look: None,
            returned_since_activity: false,
            last_return: None,
            resident_after_return: None,
        }
    }

    /// Take one look, made at `at` on a clock that only moves forward.
    ///
    /// The process is idle at this look when the look before it found the
    /// same sessions, each with the same registration and generation, and no
    /// session has a run in flight. A look that differs from the one before
    /// it, that finds a run in flight, or that could not read the sessions,
    /// is activity: it arms the next return.
    ///
    /// An idle look answers [`IdleDecision::ReturnMemory`] when the return is
    /// armed, and, later in the same idle stretch, when the resident memory
    /// of the process has grown by [`regrowth_threshold`] or more since the
    /// last return. `resident` reads that memory; it is asked only at an idle
    /// look after a return, and a process whose resident memory cannot be
    /// read (`None`, there or at the return) is asked once per idle stretch.
    /// Either way the last return must be at least [`MIN_RETURN_SPACING`]
    /// ago: a return that is due too soon waits for a later idle look.
    pub(crate) fn observe_with(
        &mut self,
        look: IdleLook<K>,
        at: Duration,
        resident: impl FnOnce() -> Option<u64>,
    ) -> IdleDecision {
        let IdleLook::Sessions(sessions) = look else {
            self.last_look = None;
            self.returned_since_activity = false;
            return IdleDecision::Wait;
        };
        let unchanged = self.last_look.as_ref() == Some(&sessions);
        let no_run = sessions.values().all(|session| !session.run_in_flight);
        self.last_look = Some(sessions);
        if !(unchanged && no_run) {
            self.returned_since_activity = false;
            return IdleDecision::Wait;
        }
        let spaced = self
            .last_return
            .is_none_or(|last| at.saturating_sub(last) >= MIN_RETURN_SPACING);
        if !spaced {
            return IdleDecision::Wait;
        }
        if self.returned_since_activity && !self.grown_back(resident()) {
            return IdleDecision::Wait;
        }
        self.returned_since_activity = true;
        self.last_return = Some(at);
        // Until the caller says what this return left, nothing has grown
        // back.
        self.resident_after_return = None;
        IdleDecision::ReturnMemory
    }

    /// [`Self::observe_with`] for a process whose resident memory cannot be
    /// read: one return for one idle stretch.
    #[cfg(test)]
    pub(crate) fn observe(&mut self, look: IdleLook<K>, at: Duration) -> IdleDecision {
        self.observe_with(look, at, || None)
    }

    /// The caller made the return this tracker asked for. `resident` is the
    /// resident memory of the process right after it, when it could be read.
    pub(crate) fn returned(&mut self, resident: Option<u64>) {
        self.resident_after_return = resident;
    }

    /// Whether `resident` is [`regrowth_threshold`] or more above what the
    /// last return left.
    fn grown_back(&self, resident: Option<u64>) -> bool {
        resident
            .zip(self.resident_after_return)
            .is_some_and(|(now, then)| now.saturating_sub(then) >= regrowth_threshold(then))
    }
}

/// What one return of free memory gave back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MemoryReturned {
    /// By how much the resident anonymous memory of the process fell across
    /// the call, when the system let it be read. Other threads allocate and
    /// free meanwhile, so it is an indication and not a measure.
    pub(crate) bytes: Option<u64>,
    /// The resident anonymous memory of the process right after the call,
    /// when the system let it be read.
    pub(crate) resident_after: Option<u64>,
    /// How long the call took.
    pub(crate) took: Duration,
}

/// The memory of the process as the task reads and returns it: a seam, so
/// that a row counts the calls where the process would call the allocator,
/// and sets what the process would read of itself.
pub(crate) trait ReturnFreeMemory: Send + Sync + 'static {
    /// Return the allocator's free memory to the system. Called on a
    /// blocking thread: it takes as long as the allocator needs to walk what
    /// it holds.
    fn return_free_memory(&self) -> MemoryReturned;

    /// The resident anonymous memory of the process now, when the system
    /// lets it be read.
    fn resident_bytes(&self) -> Option<u64>;
}

/// The C library's allocator of this process.
pub(crate) struct CLibraryAllocator;

#[cfg(all(target_os = "linux", target_env = "gnu"))]
impl ReturnFreeMemory for CLibraryAllocator {
    #[allow(unsafe_code)]
    fn return_free_memory(&self) -> MemoryReturned {
        let before = resident_anonymous_bytes();
        let began = std::time::Instant::now();
        // SAFETY: `malloc_trim` takes no pointer and has no precondition.
        // glibc serialises it against every other call of the allocator
        // with the lock of each arena it walks.
        unsafe {
            nix::libc::malloc_trim(0);
        }
        let took = began.elapsed();
        let after = resident_anonymous_bytes();
        MemoryReturned {
            bytes: before
                .zip(after)
                .map(|(before, after)| before.saturating_sub(after)),
            resident_after: after,
            took,
        }
    }

    fn resident_bytes(&self) -> Option<u64> {
        resident_anonymous_bytes()
    }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
impl ReturnFreeMemory for CLibraryAllocator {
    /// This target's allocator has no call that returns free memory:
    /// nothing is called and nothing is returned.
    fn return_free_memory(&self) -> MemoryReturned {
        MemoryReturned {
            bytes: None,
            resident_after: None,
            took: Duration::ZERO,
        }
    }

    fn resident_bytes(&self) -> Option<u64> {
        None
    }
}

/// The resident anonymous memory of this process (`RssAnon` of
/// `/proc/self/status`), when the system lets it be read.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn resident_anonymous_bytes() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    resident_anonymous_bytes_of(&status)
}

/// `RssAnon` of a `/proc/<pid>/status` text, in bytes.
#[cfg(any(test, all(target_os = "linux", target_env = "gnu")))]
fn resident_anonymous_bytes_of(status: &str) -> Option<u64> {
    let line = status.lines().find(|line| line.starts_with("RssAnon:"))?;
    let kib: u64 = line
        .trim_start_matches("RssAnon:")
        .split_whitespace()
        .next()?
        .parse()
        .ok()?;
    kib.checked_mul(1024)
}

/// Start the idle memory return on `runtime`: a task that looks at the
/// sessions of every machine of this process each `setting.period()` and
/// returns the C library's free memory to the system when the process is
/// idle (see the [module](self)).
///
/// For a host that builds its own Tokio runtime; [`crate::host_stack::run_host`]
/// and [`crate::host_stack::HostStackBudget::run`] start it themselves when
/// [`crate::host_stack::HOST_IDLE_MEMORY_RETURN_ENV`] is set. Start it once
/// per process: each task returns memory on its own word. The task ends with
/// the runtime, or when the returned handle is aborted.
///
/// The task says that it is on a few seconds after its start, at INFO, when
/// the host's log subscriber is installed; its first look is one period
/// after its start. On a target whose allocator has no call that returns
/// free memory (anything but glibc) it says that instead, and ends.
pub fn spawn(
    runtime: &tokio::runtime::Handle,
    setting: IdleMemoryReturn,
) -> tokio::task::JoinHandle<()> {
    runtime.spawn(async move {
        if SUPPORTED {
            run(
                setting,
                crate::meerkat_machine::process_idle_look,
                Arc::new(CLibraryAllocator),
            )
            .await;
        } else {
            tokio::time::sleep(setting.period().min(ANNOUNCE_AFTER)).await;
            tracing::warn!(
                "idle memory return is set, but this target's allocator has no call that \
                 returns free memory to the system (glibc only): nothing is returned"
            );
        }
    })
}

/// The task: it says that it is on, then makes one look each period, and a
/// return of free memory on a blocking thread whenever the tracker asks for
/// one. The resident memory of the process is read only at an idle look
/// after a return: one read of the process's own status text.
async fn run<K: Eq + Hash>(
    setting: IdleMemoryReturn,
    mut look: impl FnMut() -> IdleLook<K>,
    memory: Arc<dyn ReturnFreeMemory>,
) {
    let began = tokio::time::Instant::now();
    let mut tracker = IdleTracker::new();
    let announce_after = setting.period().min(ANNOUNCE_AFTER);
    tokio::time::sleep(announce_after).await;
    tracing::info!(
        period_secs = setting.period().as_secs(),
        "idle memory return is on: free memory goes back to the system when the \
         sessions of this process are idle"
    );
    // The first look is one period after the start, the wait above included.
    let mut until_look = setting.period().saturating_sub(announce_after);
    loop {
        tokio::time::sleep(until_look).await;
        until_look = setting.period();
        let decision = tracker.observe_with(look(), began.elapsed(), || memory.resident_bytes());
        if decision != IdleDecision::ReturnMemory {
            continue;
        }
        let allocator = Arc::clone(&memory);
        match tokio::task::spawn_blocking(move || allocator.return_free_memory()).await {
            Ok(returned) => {
                tracker.returned(returned.resident_after);
                report(returned);
            }
            Err(error) => {
                tracing::warn!(%error, "idle memory return: the return of free memory did not complete");
            }
        }
    }
}

/// Say what a return gave back: at INFO from [`NOTABLE_RETURN_BYTES`], at
/// DEBUG below it.
fn report(returned: MemoryReturned) {
    let took_ms = u64::try_from(returned.took.as_millis()).unwrap_or(u64::MAX);
    match returned.bytes {
        Some(bytes) if bytes >= NOTABLE_RETURN_BYTES => tracing::info!(
            returned_mib = bytes / (1024 * 1024),
            took_ms,
            "idle memory return: free memory returned to the system"
        ),
        Some(bytes) => tracing::debug!(
            returned_kib = bytes / 1024,
            took_ms,
            "idle memory return: free memory returned to the system"
        ),
        None => tracing::debug!(
            took_ms,
            "idle memory return: free memory returned to the system; how much could not be read"
        ),
    }
}

#[cfg(test)]
mod tests;
