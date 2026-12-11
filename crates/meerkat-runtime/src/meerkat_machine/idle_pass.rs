//! The idle pass: one read-only look at the sessions of every machine of
//! this process, for the idle memory return ([`crate::idle_memory_return`]).
//!
//! Observation only. For each session the pass takes two facts inside one
//! hold of the session authority's lock, the lock every bump of the
//! session's quiescence generation is made under: the generation, and
//! whether a run is in flight (the definition the quiescence read of one
//! session uses). It takes the runtime's map of sessions by a try and no
//! other lock: nothing it could wait on behind I/O, no store, no driver, no
//! operations registry. It authors no machine fact, and nothing decides on
//! its answer but whether the process hands the memory its allocator holds
//! free back to the system.
//!
//! THE LIST OF MACHINES. A process can hold more than one machine: a host's
//! own, and one built only to mint a handle. The idle memory return is one
//! task for the whole process, started by the host, which knows no machine.
//! So every machine joins a process-wide list when it takes its first
//! registration of a session, and leaves it when its last handle is
//! dropped. The list holds weak handles: it keeps no machine alive.
//!
//! The list's lock is the one lock every machine of a process shares, so a
//! registration must not queue on it. Whether a machine is listed is kept
//! in the machine itself ([`Membership`]): its first registration sets that
//! and takes the list's lock, once; every later registration reads it and
//! takes no lock; and a machine that was never listed leaves without one.
//!
//! WHY NOT WHEN IT IS BUILT. A machine that was only built is still its
//! builder's alone, and the installation of a work authorization host
//! proves that by taking the machine's shared state exclusively: no other
//! handle, strong or weak. A weak handle on this list would refuse it. That
//! installation requires a machine without a session, so it always comes
//! before the first registration, and a machine without a session has
//! nothing a look could read. From its first registration on, a machine has
//! one weak handle here until it is dropped.
//!
//! WHAT A LOOK HOLDS. A pass takes the machines one at a time: it upgrades
//! one machine's weak handle, reads that machine's sessions and lets it go
//! before it takes up the next. So a machine is held for the length of its
//! own read (microseconds), not for the length of the pass, and never
//! inside the list's lock: a machine whose other handles went away
//! meanwhile is dropped by the pass, and a machine's drop takes that lock
//! to leave the list. A host that drops its last handle of a machine while
//! a pass reads that machine therefore gets the machine's teardown when
//! that read ends, not at its own drop.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex, PoisonError, Weak};

use meerkat_core::types::SessionId;

use super::quiescence_read::run_in_flight;
use super::{MeerkatMachine, MeerkatMachineShared};
use crate::idle_memory_return::{IdleLook, SessionSample};

/// One session of one machine, as a pass names it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct IdlePassSession {
    /// The machine's address: its identity while it lives. Compared, never
    /// dereferenced.
    pub(super) machine: usize,
    pub(super) session_id: SessionId,
}

/// The machines of this process.
static MACHINES: StdMutex<Vec<Weak<MeerkatMachineShared>>> = StdMutex::new(Vec::new());

/// Whether a machine is on the process's list, kept in the machine itself.
///
/// Set once, by the machine's first registration, which is the only one
/// that takes the list's lock. Every later registration reads it here, and
/// so does the machine's drop.
#[derive(Debug, Default)]
pub(super) struct Membership {
    listed: AtomicBool,
    /// How many times this machine took the list's lock to join it.
    #[cfg(test)]
    list_lock_takes: std::sync::atomic::AtomicUsize,
}

impl Membership {
    /// How many times this machine took the list's lock to join it: once
    /// from its first registration on, however many follow.
    #[cfg(test)]
    pub(super) fn list_lock_takes(&self) -> usize {
        self.list_lock_takes.load(Ordering::Relaxed)
    }
}

/// Put a machine that is taking a registration on the process's list, if
/// this is its first. Called at every registration; from the second on it
/// reads the machine's own word and takes no lock.
pub(super) fn enlist(machine: &Arc<MeerkatMachineShared>) {
    let membership = &machine.idle_pass_membership;
    if membership.listed.load(Ordering::Acquire) || membership.listed.swap(true, Ordering::AcqRel) {
        return;
    }
    #[cfg(test)]
    membership.list_lock_takes.fetch_add(1, Ordering::Relaxed);
    MACHINES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(Arc::downgrade(machine));
}

/// Take a machine that is being dropped off the process's list. A machine
/// that never took a registration was never listed, and takes no lock.
pub(super) fn delist(machine: &mut MeerkatMachineShared) {
    if !*machine.idle_pass_membership.listed.get_mut() {
        return;
    }
    let address: *const MeerkatMachineShared = machine;
    MACHINES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .retain(|listed| !std::ptr::eq(listed.as_ptr(), address));
}

/// The weak handles of the machines on the list now. The list's lock is
/// free again when this returns: nothing is upgraded inside it.
fn listed_machines() -> Vec<Weak<MeerkatMachineShared>> {
    MACHINES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// One look at the sessions of every machine of this process.
///
/// Machine by machine: each is upgraded, read and let go before the next
/// is taken up (see the [module](self) on what a look holds).
pub(crate) fn process_idle_look() -> IdleLook<IdlePassSession> {
    let mut sessions = HashMap::new();
    for listed in listed_machines() {
        let Some(shared) = listed.upgrade() else {
            continue;
        };
        let machine = MeerkatMachine { shared };
        if !read_into(&machine, &mut sessions) {
            return IdleLook::Unreadable;
        }
    }
    IdleLook::Sessions(sessions)
}

/// One look at the sessions of `machines`. A machine whose sessions cannot
/// be read without waiting makes the whole look unreadable: something is at
/// work there.
#[cfg(test)]
pub(super) fn idle_look_over(machines: &[MeerkatMachine]) -> IdleLook<IdlePassSession> {
    let mut sessions = HashMap::new();
    for machine in machines {
        if !read_into(machine, &mut sessions) {
            return IdleLook::Unreadable;
        }
    }
    IdleLook::Sessions(sessions)
}

/// Add one machine's sessions to a look. `false` when they cannot be read
/// without waiting.
fn read_into(
    machine: &MeerkatMachine,
    sessions: &mut HashMap<IdlePassSession, SessionSample>,
) -> bool {
    let Some(sampled) = machine.idle_pass_sessions() else {
        return false;
    };
    let address = Arc::as_ptr(&machine.shared).addr();
    for (session_id, sample) in sampled {
        sessions.insert(
            IdlePassSession {
                machine: address,
                session_id,
            },
            sample,
        );
    }
    true
}

impl MeerkatMachine {
    /// Every session of this machine as an idle pass reads it, or `None`
    /// when the runtime's map of sessions is held for writing (a
    /// registration, an executor claim): the pass does not wait for it, and
    /// the caller takes that as "at work".
    ///
    /// Each session is sampled inside ONE hold of its authority's lock, a
    /// plain lock that is never held across an await or a blocking wait: the
    /// generation belongs to the state it is read with. Nothing is changed.
    pub(crate) fn idle_pass_sessions(&self) -> Option<Vec<(SessionId, SessionSample)>> {
        let sessions = self.sessions.try_read().ok()?;
        Some(
            sessions
                .iter()
                .map(|(session_id, entry)| {
                    let authority = entry
                        .dsl_authority
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    let sample = SessionSample {
                        registration: entry.registration_use().0,
                        generation: entry.quiescence.load(),
                        run_in_flight: run_in_flight(authority.state()),
                    };
                    (session_id.clone(), sample)
                })
                .collect(),
        )
    }
}

/// How many times `machine` is in the process's list.
#[cfg(test)]
pub(super) fn listed_times(machine: *const MeerkatMachineShared) -> usize {
    MACHINES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .filter(|listed| std::ptr::eq(listed.as_ptr(), machine))
        .count()
}

/// Whether `machine` is in the process's list.
#[cfg(test)]
pub(super) fn is_listed(machine: *const MeerkatMachineShared) -> bool {
    listed_times(machine) > 0
}
