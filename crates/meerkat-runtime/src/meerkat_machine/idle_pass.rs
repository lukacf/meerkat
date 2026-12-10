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
//! WHY NOT WHEN IT IS BUILT. A machine that was only built is still its
//! builder's alone, and the installation of a work authorization host
//! proves that by taking the machine's shared state exclusively: no other
//! handle, strong or weak. A weak handle on this list would refuse it. That
//! installation requires a machine without a session, so it always comes
//! before the first registration, and a machine without a session has
//! nothing a look could read. From its first registration on, a machine has
//! one weak handle here until it is dropped.
//!
//! WHAT A LOOK HOLDS. A pass upgrades the weak handles for the length of
//! the pass (microseconds) and lets them go outside the list's lock,
//! because a machine whose other handles went away meanwhile is dropped by
//! the pass, and a machine's drop takes that lock to leave the list. A host
//! that drops its last handle of a machine during a pass therefore gets
//! that machine's teardown at the end of the pass, not at its own drop.

use std::collections::HashMap;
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

/// Put a machine that is taking a registration on the process's list, unless
/// it is there already. Called at every registration: a machine is listed
/// once, from its first.
pub(super) fn enlist(machine: &Arc<MeerkatMachineShared>) {
    let mut listed = MACHINES.lock().unwrap_or_else(PoisonError::into_inner);
    let address = Arc::as_ptr(machine);
    if !listed
        .iter()
        .any(|entry| std::ptr::eq(entry.as_ptr(), address))
    {
        listed.push(Arc::downgrade(machine));
    }
}

/// Take a machine that is being dropped off the process's list.
pub(super) fn delist(machine: &MeerkatMachineShared) {
    MACHINES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .retain(|listed| !std::ptr::eq(listed.as_ptr(), machine));
}

/// The machines of this process that are alive now. The list's lock is
/// free again when this returns: the caller drops the handles outside it.
fn live_machines() -> Vec<MeerkatMachine> {
    let listed = MACHINES.lock().unwrap_or_else(PoisonError::into_inner);
    listed
        .iter()
        .filter_map(Weak::upgrade)
        .map(|shared| MeerkatMachine { shared })
        .collect()
}

/// One look at the sessions of every machine of this process.
pub(crate) fn process_idle_look() -> IdleLook<IdlePassSession> {
    idle_look_over(&live_machines())
}

/// One look at the sessions of `machines`. A machine whose sessions cannot
/// be read without waiting makes the whole look unreadable: something is at
/// work there.
pub(super) fn idle_look_over(machines: &[MeerkatMachine]) -> IdleLook<IdlePassSession> {
    let mut sessions = HashMap::new();
    for machine in machines {
        let Some(sampled) = machine.idle_pass_sessions() else {
            return IdleLook::Unreadable;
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
    }
    IdleLook::Sessions(sessions)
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
