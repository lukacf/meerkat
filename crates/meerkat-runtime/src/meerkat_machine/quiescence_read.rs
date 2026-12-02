//! The non-waiting quiescence read of one session
//! ([`MeerkatMachine::session_quiescence`]).
//!
//! Observation only. The read takes no lock it could wait on behind I/O:
//!
//! - the runtime's map of sessions (an async lock that an executor claim
//!   holds for writing) is taken by a try; a miss answers `Unavailable`;
//! - the session authority's lock, the durability health's lock and the
//!   pending degraded settlements' lock are plain locks held for a statement
//!   block and never across an await or a blocking wait;
//! - the operations registry's lock, which a terminal transition holds
//!   across its persist, is taken by a try; a miss answers `Unavailable`;
//! - the counter and the drain marker are atomics;
//! - the driver's lock, which is held across store awaits, is never taken:
//!   the active inputs are read from the authority's own state.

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

impl MeerkatMachine {
    /// The quiescence evidence of `session_id`, read at this instant without
    /// waiting on any lock that can be held across I/O.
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
                    run_in_flight: state.current_run_id.is_some()
                        || state.lifecycle_phase == dsl::MeerkatPhase::Running,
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
