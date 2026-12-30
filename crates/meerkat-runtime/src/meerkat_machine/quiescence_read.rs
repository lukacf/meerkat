//! The non-waiting quiescence read of one session
//! ([`MeerkatMachine::session_quiescence`]) and its form that waits out a
//! held operations registry
//! ([`MeerkatMachine::session_quiescence_waiting`]).
//!
//! Observation only. The read takes no lock it could wait on behind I/O:
//!
//! - the runtime's map of sessions (an async lock that an executor claim
//!   holds for writing) is taken by a try; a miss answers `Unavailable`;
//! - the session authority's lock, the durability health's lock and the
//!   pending degraded settlements' lock are plain locks held for a statement
//!   block and never across an await or a blocking wait;
//! - the operations registry's lock, which a writer holds while it applies
//!   a transition and again while it commits it (not while the store writes
//!   the transition's snapshot), is taken by a try; a miss answers
//!   `Unavailable`;
//! - the counter and the drain marker are atomics;
//! - the driver's lock, which is held across store awaits, is never taken:
//!   the active inputs are read from the authority's own state.
//!
//! THE WAITING FORM, BOUNDED. A sample that misses the operations
//! registry's lock is taken again, with an async sleep between two samples
//! in which no lock is held, for at most [`OPERATIONS_REGISTRY_READ_WAIT`]:
//! a reader that asks while a writer holds the lock gets the session's word
//! once the lock is free, and the typed busy only when the lock stays held
//! past the bound. While a store writes a transition's snapshot the lock is
//! free, and the read is answered at once with the registry as it is before
//! that transition. The sleep yields the task's thread to the runtime: no
//! thread is blocked. A sample that finds the lock free is the answer:
//! nothing is waited for.

use std::sync::Arc;

use super::{MeerkatMachine, RuntimeSessionRegistrationWitness, dsl};
use crate::driver::EphemeralRuntimeDriver;
use crate::input_state::{InputLifecycleState, InputTerminalOutcome};
use crate::session_quiescence::{
    SessionLiveCloseReplay, SessionQuiescence, SessionQuiescenceRead, SessionQuiescenceUnavailable,
};
use meerkat_core::lifecycle::InputId;
use meerkat_core::types::SessionId;

/// One input phase of the authority's state, copied out of the hold of the
/// authority's lock so its terminality is decided after the lock is free.
struct SampledInputPhase {
    key: String,
    phase: InputLifecycleState,
    terminal_outcome: Option<InputTerminalOutcome>,
}

/// What the read takes inside ONE hold of the session authority's lock.
struct SampledAuthority {
    generation: u64,
    run_in_flight: bool,
    live_channel_open: bool,
    live_close_settlement_deferred: bool,
    live_opens_admitted: u64,
    live_close_replay: SessionLiveCloseReplay,
    input_phases: Vec<SampledInputPhase>,
}

/// Everything the read takes from the entry, before the map is let go.
struct SampledEntry {
    registration: RuntimeSessionRegistrationWitness,
    authority: SampledAuthority,
    operations: crate::ops_lifecycle::OpenAndStandingMemberOperations,
    drain_item_in_hand: bool,
    degraded: bool,
}

/// How long [`MeerkatMachine::session_quiescence_waiting`] waits for the
/// session's operations registry before it answers
/// `OperationsRegistryBusy`.
///
/// It is a bound on a reader's wait behind one hold of the registry's
/// lock. A writer holds the lock while it applies a transition and captures
/// its snapshot, and again while it commits the transition once the store
/// has answered; it does not hold it while the store writes. A read made
/// during one of those holds finds the lock held though nothing is wrong.
/// Without a wait such a read answers "could not be read" for every such
/// instant.
///
/// The value is taken from a measurement of whole transitions, the store's
/// write included (the rows
/// `the_hold_of_a_terminal_persist_is_measured_on_*` of the operations
/// registry, debug build): a transition of a registry that keeps up to
/// twenty operations took at most 7.9 ms on the in-memory store and 39.9 ms
/// on the SQLite store, and about 0.4 ms more for each operation kept (74 ms
/// and 92 ms at two hundred). A hold is the registry's own part of that
/// time, so 50 ms waits it out; a longer hold is answered
/// `OperationsRegistryBusy` at the bound.
pub(crate) const OPERATIONS_REGISTRY_READ_WAIT: std::time::Duration =
    std::time::Duration::from_millis(50);

/// The first pause between two samples of a read that waits out a held
/// operations registry; each later pause is twice the one before, up to
/// [`REGISTRY_WAIT_LONGEST_PAUSE`].
const REGISTRY_WAIT_FIRST_PAUSE: std::time::Duration = std::time::Duration::from_millis(1);

/// The longest pause between two samples of such a read.
const REGISTRY_WAIT_LONGEST_PAUSE: std::time::Duration = std::time::Duration::from_millis(4);

/// Take `sample` again while it answers that the operations registry's
/// lock was held, for at most `bound`, and answer the first sample that
/// says anything else, or the sample taken last.
///
/// A sample that finds the lock free is answered at once: nothing is
/// waited for. Between two samples the task sleeps on the runtime's timer
/// and holds no lock: its thread runs other tasks meanwhile, and every
/// sample is of one instant, as a single sample is. The last pause is cut
/// to what is left of `bound` and the sample after it is the last, so a
/// lock held for longer answers `OperationsRegistryBusy` at the bound, not
/// later.
async fn wait_out_registry_hold(
    bound: std::time::Duration,
    mut sample: impl FnMut() -> SessionQuiescenceRead,
) -> SessionQuiescenceRead {
    let mut last = sample();
    if !registry_was_held(&last) {
        return last;
    }
    let started = meerkat_core::time_compat::Instant::now();
    let mut pause = REGISTRY_WAIT_FIRST_PAUSE;
    loop {
        let waited = started.elapsed();
        if waited >= bound {
            return last;
        }
        crate::tokio::time::sleep(pause.min(bound.saturating_sub(waited))).await;
        last = sample();
        if !registry_was_held(&last) {
            return last;
        }
        pause = (pause * 2).min(REGISTRY_WAIT_LONGEST_PAUSE);
    }
}

/// Whether `read` says only that the operations registry's lock was held.
fn registry_was_held(read: &SessionQuiescenceRead) -> bool {
    matches!(
        read,
        SessionQuiescenceRead::Unavailable(SessionQuiescenceUnavailable::OperationsRegistryBusy)
    )
}

/// Whether a run of the session is in flight in `state`: a run is current,
/// or the phase is `Running`. The one definition the quiescence read of a
/// session and the idle pass over every session share; the caller holds the
/// session authority's lock.
pub(super) fn run_in_flight(state: &dsl::MeerkatMachineState) -> bool {
    state.current_run_id.is_some() || state.lifecycle_phase == dsl::MeerkatPhase::Running
}

impl MeerkatMachine {
    /// The quiescence evidence of `session_id`, read at this instant without
    /// waiting on any lock that can be held across I/O. A held operations
    /// registry answers `OperationsRegistryBusy` at once;
    /// [`Self::session_quiescence_waiting`] waits such a hold out, within
    /// a bound.
    ///
    /// `comms` is the comms runtime whose inbox the caller reads beside this
    /// answer. The read answers `Registered` only while the session's drain
    /// slot holds exactly that runtime (the two live references are compared
    /// while both are held): otherwise the drain's in-flight marker would
    /// say nothing about that inbox.
    ///
    /// The phase, the current run, the active inputs, the live channel, the
    /// deferred live-close settlement, the count of live opens admitted, the
    /// replay a close detaches and the generation are sampled inside ONE hold
    /// of the session authority's lock, the lock every bump of the generation is made under. So two
    /// answers with the same registration and the same generation describe
    /// one unchanged session. Compare the generations of two reads; a single
    /// quiet answer proves nothing about the time around it.
    ///
    /// The existing reads (`session_has_active_inputs`,
    /// `session_live_channel_active`, `session_work_state`) may wait; this
    /// one does not, and it changes nothing.
    ///
    /// Provisional: an observation-only read for a host's idle observation.
    /// Not a stable contract; it may change or be removed in any release.
    #[doc(hidden)]
    pub fn session_quiescence(
        &self,
        session_id: &SessionId,
        comms: &Arc<dyn meerkat_core::agent::CommsRuntime>,
    ) -> SessionQuiescenceRead {
        let sampled = {
            let Ok(sessions) = self.sessions.try_read() else {
                return SessionQuiescenceRead::Unavailable(
                    SessionQuiescenceUnavailable::SessionMapBusy,
                );
            };
            let Some(entry) = sessions.get(session_id) else {
                // No entry, and a replay an earlier entry's live close
                // detached has not ended: the session is not simply absent.
                // A custody of a session without an entry enters and leaves
                // under a read hold of this map, so this sample is of one
                // instant.
                if self.live_close_replay_custodies.any(session_id) {
                    return SessionQuiescenceRead::Unavailable(
                        SessionQuiescenceUnavailable::LiveCloseReplayOutstanding,
                    );
                }
                return SessionQuiescenceRead::NotRegistered;
            };
            // Both references are live and held here: the slot's runtime is
            // upgraded for the comparison and the caller holds `comms`.
            if !entry.drain_slot.task_runtime_matches(comms) {
                return SessionQuiescenceRead::Unavailable(
                    SessionQuiescenceUnavailable::DrainRuntimeMismatch,
                );
            }
            let session_key = session_id.to_string();
            // ONE hold of the authority's lock: the generation belongs to
            // the state sampled with it.
            let sampled_authority = {
                let authority = entry
                    .dsl_authority
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let state = authority.state();
                let input_phases = state
                    .input_phases
                    .iter()
                    .map(|(key, phase)| SampledInputPhase {
                        key: key.clone(),
                        phase: EphemeralRuntimeDriver::input_phase_to_lifecycle(*phase),
                        terminal_outcome: EphemeralRuntimeDriver::input_terminal_outcome_in_state(
                            state, key,
                        ),
                    })
                    .collect::<Vec<_>>();
                // Bumped inside a hold of this same lock, at the
                // admission's apply.
                let live_opens_admitted = entry.live_opens_admitted.load();
                SampledAuthority {
                    generation: entry.quiescence.load(),
                    run_in_flight: run_in_flight(state),
                    live_channel_open: state
                        .live_active_channel_by_session
                        .contains_key(&session_key),
                    // The session authority's own set: every channel in it
                    // was closed on this session and still owes its
                    // deferred close-time settlement.
                    live_close_settlement_deferred: !state
                        .live_close_settlement_deferred_channels
                        .is_empty(),
                    live_opens_admitted,
                    // The session authority's own facts of the replay a
                    // close detaches (the channels whose replay has not
                    // ended, the outcome kept with each channel and the
                    // channel admitted last, all written through the
                    // counted session apply), and the custodies of the
                    // session outstanding in this process, which change
                    // inside a hold of this lock with a bump of the counter.
                    live_close_replay: SessionLiveCloseReplay::sample(
                        state,
                        &session_key,
                        self.live_close_replay_custodies.any(session_id),
                    ),
                    input_phases,
                }
            };
            // One try of the registry's lock gives the open count and the
            // standing member operations: they belong to one state.
            let Some(operations) = entry
                .ops_lifecycle
                .try_open_and_standing_member_operations()
            else {
                return SessionQuiescenceRead::Unavailable(
                    SessionQuiescenceUnavailable::OperationsRegistryBusy,
                );
            };
            let health_not_ready = match entry.durability_health.as_ref() {
                // A storeless session has no durability to degrade.
                None => false,
                Some(health) => match health.observed_not_ready() {
                    Some(not_ready) => not_ready,
                    None => {
                        return SessionQuiescenceRead::Unavailable(
                            SessionQuiescenceUnavailable::DurabilityUnreadable,
                        );
                    }
                },
            };
            // The pending settlements are listed by their gate; this entry's
            // gate is alive and held here, and a listed gate is kept alive by
            // the task that listed it.
            let settlement_pending = match self.shared.pending_degraded_gate_settlements.lock() {
                Ok(pending) => pending.contains(&entry.mutation_gate.address()),
                Err(_) => {
                    return SessionQuiescenceRead::Unavailable(
                        SessionQuiescenceUnavailable::DurabilityUnreadable,
                    );
                }
            };
            SampledEntry {
                registration: RuntimeSessionRegistrationWitness::new(
                    Arc::downgrade(&self.shared),
                    session_id.clone(),
                    entry.epoch_id.clone(),
                    entry.mutation_gate.downgrade(),
                ),
                authority: sampled_authority,
                operations,
                drain_item_in_hand: entry.drain_in_flight.is_raised(),
                degraded: health_not_ready || settlement_pending,
            }
        };

        // The map and the authority's lock are free. An input is active when
        // the authority holds a phase for it that the authority's own
        // function finds not terminal, exactly as the driver decides it.
        let mut active_inputs = 0;
        for input in sampled.authority.input_phases {
            let terminal = input
                .key
                .parse::<uuid::Uuid>()
                .ok()
                .map(InputId::from_uuid)
                .and_then(|input_id| {
                    super::input_phase_behavioral_terminality_via_authority(
                        &input_id,
                        input.phase,
                        input.terminal_outcome,
                    )
                    .ok()
                });
            match terminal {
                Some(true) => {}
                Some(false) => active_inputs += 1,
                None => {
                    return SessionQuiescenceRead::Unavailable(
                        SessionQuiescenceUnavailable::InputTerminalityRefused {
                            input_id: input.key,
                        },
                    );
                }
            }
        }

        SessionQuiescenceRead::Registered(SessionQuiescence {
            registration: sampled.registration,
            generation: sampled.authority.generation,
            active_inputs,
            run_in_flight: sampled.authority.run_in_flight,
            live_channel_open: sampled.authority.live_channel_open,
            live_close_settlement_deferred: sampled.authority.live_close_settlement_deferred,
            live_opens_admitted: sampled.authority.live_opens_admitted,
            live_close_replay: sampled.authority.live_close_replay,
            operations_open: sampled.operations.open,
            member_operations_in_transit: sampled.operations.members_in_transit,
            standing_member_operations: sampled.operations.standing_members,
            drain_item_in_hand: sampled.drain_item_in_hand,
            degraded: sampled.degraded,
        })
    }

    /// [`Self::session_quiescence`], asked again while the session's
    /// operations registry is found held, for at most
    /// `OPERATIONS_REGISTRY_READ_WAIT`.
    ///
    /// A terminal transition of an operation holds that registry across
    /// its persist, and a read made in that time finds it held though
    /// nothing is wrong. This read waits such a write out: every sample is
    /// the one-instant read, no lock is held between two samples, and the
    /// wait between them is an async sleep, so the task yields its thread
    /// and nothing of the runtime is stalled. A sample that finds the
    /// registry free is the answer and nothing is waited for. A registry
    /// held past the bound answers `OperationsRegistryBusy` at the bound.
    /// Every other answer of a sample is given at once.
    ///
    /// Provisional: an observation-only read for a host's idle observation.
    /// Not a stable contract; it may change or be removed in any release.
    #[doc(hidden)]
    pub async fn session_quiescence_waiting(
        &self,
        session_id: &SessionId,
        comms: &Arc<dyn meerkat_core::agent::CommsRuntime>,
    ) -> SessionQuiescenceRead {
        wait_out_registry_hold(OPERATIONS_REGISTRY_READ_WAIT, || {
            self.session_quiescence(session_id, comms)
        })
        .await
    }

    /// Whether a close replay custody of `session_id` is outstanding in this
    /// process: the replay a live channel's close detached may still write
    /// rows on the session, whether or not the session has a runtime entry
    /// now. One sample of the process's custody set, taken without waiting
    /// and without the runtime's map of sessions; it changes nothing.
    ///
    /// For a caller that reads a session it does not ask through
    /// [`Self::session_quiescence`] (a session with no entry and no comms
    /// runtime to pass): [`Self::session_work_state`] answers from durable
    /// work and does not see a custody. While this is true the session's
    /// live work is not settled.
    ///
    /// For a session without an entry the answer goes from true to false
    /// when the replay an earlier entry's close detached ends. It can also
    /// turn true for a moment: a close that was under way when the entry
    /// went away enters its custody with no entry to record it on, finds no
    /// close to record, replays nothing and ends the custody as it fails.
    /// No replay begins for a session that has no entry. So read it at each
    /// observation, and take a true as "not settled now", not as a replay
    /// that must be running.
    ///
    /// Custodies exist only with the `live` feature: without it this is
    /// always false.
    ///
    /// Provisional: an observation-only read for a host's idle observation.
    /// Not a stable contract; it may change or be removed in any release.
    #[doc(hidden)]
    #[must_use]
    pub fn session_live_close_replay_outstanding(&self, session_id: &SessionId) -> bool {
        self.live_close_replay_custodies.any(session_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, Instant};

    fn held() -> SessionQuiescenceRead {
        SessionQuiescenceRead::Unavailable(SessionQuiescenceUnavailable::OperationsRegistryBusy)
    }

    /// THE READ DOES NOT WAIT WHEN THE REGISTRY IS FREE. A first sample that
    /// says anything but "the registry's lock was held" is the answer: it is
    /// the only sample taken, whatever the bound.
    #[tokio::test]
    async fn a_sample_that_finds_the_registry_free_is_the_only_one_taken() {
        let answers: [fn() -> SessionQuiescenceRead; 2] = [
            || SessionQuiescenceRead::NotRegistered,
            || SessionQuiescenceRead::Unavailable(SessionQuiescenceUnavailable::SessionMapBusy),
        ];
        for answer in answers {
            let mut samples = 0;
            let started = Instant::now();
            let read = wait_out_registry_hold(Duration::from_secs(5), || {
                samples += 1;
                answer()
            })
            .await;
            let waited = started.elapsed();
            eprintln!("ROW a first sample of {read:?}: {samples} sample, {waited:?}");
            assert_eq!(read, answer());
            assert_eq!(samples, 1, "nothing is asked again");
            assert!(waited < Duration::from_secs(1), "nothing is waited for");
        }
    }

    /// A REGISTRY LET GO INSIDE THE BOUND IS WAITED OUT. The samples answer
    /// "held" three times and then the session's word: that word is the
    /// answer, and no sample is taken after it.
    #[tokio::test]
    async fn a_registry_let_go_inside_the_bound_answers_the_first_sample_after_it() {
        let mut samples = 0;
        let read = wait_out_registry_hold(Duration::from_secs(5), || {
            samples += 1;
            if samples <= 3 {
                held()
            } else {
                SessionQuiescenceRead::NotRegistered
            }
        })
        .await;
        eprintln!("ROW a registry let go after three held samples: {samples} samples");
        assert_eq!(read, SessionQuiescenceRead::NotRegistered);
        assert_eq!(samples, 4);
    }

    /// A REGISTRY HELD PAST THE BOUND ANSWERS "HELD" AT THE BOUND, AND THE
    /// WAIT STALLS NOTHING. Every sample says held: the read asks again
    /// until the bound has passed and answers held then, not before and not
    /// much later. The row runs on one thread: a second task of the same
    /// runtime counts its own turns while the read waits, so a wait that
    /// blocked the thread would leave that count at zero.
    #[tokio::test]
    async fn a_registry_held_past_the_bound_answers_held_at_the_bound_and_stalls_nothing() {
        let bound = Duration::from_millis(40);
        let turns = Arc::new(AtomicU64::new(0));
        let other = tokio::spawn({
            let turns = Arc::clone(&turns);
            async move {
                loop {
                    turns.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
            }
        });
        let mut samples = 0_u32;
        let started = Instant::now();
        let read = wait_out_registry_hold(bound, || {
            samples += 1;
            held()
        })
        .await;
        let waited = started.elapsed();
        let turns_meanwhile = turns.load(Ordering::SeqCst);
        other.abort();
        eprintln!(
            "ROW a registry held past a bound of {bound:?}: {samples} samples, {waited:?}, the other task ran {turns_meanwhile} times meanwhile"
        );
        assert_eq!(read, held());
        assert!(samples > 1, "the read asked again inside the bound");
        assert!(
            waited >= bound,
            "the read waited {waited:?}, less than the bound"
        );
        assert!(
            waited < bound * 5,
            "the read waited {waited:?}, far past the bound"
        );
        assert!(
            turns_meanwhile >= 2,
            "another task of the same thread ran {turns_meanwhile} times while the read waited"
        );
    }
}
