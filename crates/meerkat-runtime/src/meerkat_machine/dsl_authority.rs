//! Authority adapter for the MeerkatMachine DSL.
//!
//! Bridges between the runtime's distributed state and the DSL's flat
//! state representation. The DSL validates transition legality; the
//! runtime shell executes the actual mutations.

use super::dsl as mm_dsl;
use crate::runtime_state::RuntimeState;
use meerkat_core::lifecycle::RunId;
use meerkat_core::types::SessionId;

/// Typed projection of a generated-machine transition rejection.
///
/// Carries a stable per-variant discriminant (the same `&'static str`
/// convention as `meerkat_core::error::error_code()`) alongside the
/// human-readable rejection detail, so consumer seams can move the typed
/// refusal across boundaries without re-parsing a flattened reason string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DslTransitionRefusal {
    pub(crate) error_code: &'static str,
    pub(crate) message: String,
}

impl DslTransitionRefusal {
    /// Build a non-transition refusal (e.g. unregistered session, raw
    /// internal input, committed-effect dispatch failure) under an explicit
    /// stable discriminant.
    pub(crate) fn other(error_code: &'static str, message: impl Into<String>) -> Self {
        Self {
            error_code,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for DslTransitionRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} [{}]", self.message, self.error_code)
    }
}

/// Map a generated-machine transition rejection to its typed refusal with a
/// stable per-variant `error_code`.
pub(crate) fn refusal(
    err: mm_dsl::MeerkatMachineTransitionError,
    context: &str,
) -> DslTransitionRefusal {
    let error_code = match &err {
        mm_dsl::MeerkatMachineTransitionError::NoMatchingTransition { .. } => {
            "dsl_no_matching_transition"
        }
        mm_dsl::MeerkatMachineTransitionError::GuardRejected { .. } => "dsl_guard_rejected",
        mm_dsl::MeerkatMachineTransitionError::AbsentMapKey { .. } => "dsl_absent_map_key",
        mm_dsl::MeerkatMachineTransitionError::RecoveredStateInvariantRejected { .. } => {
            "dsl_recovered_state_invariant_rejected"
        }
    };
    DslTransitionRefusal {
        error_code,
        message: map_error(err, context),
    }
}

/// Map DSL transition errors into plain strings with context.
pub(crate) fn map_error(err: mm_dsl::MeerkatMachineTransitionError, context: &str) -> String {
    match err {
        mm_dsl::MeerkatMachineTransitionError::NoMatchingTransition { phase, trigger } => {
            format!(
                "DSL authority ({context}): no matching transition from {phase:?} for {trigger}"
            )
        }
        mm_dsl::MeerkatMachineTransitionError::GuardRejected { phase, trigger } => {
            format!(
                "DSL authority ({context}): guard rejected transition from {phase:?} for {trigger}"
            )
        }
        mm_dsl::MeerkatMachineTransitionError::AbsentMapKey {
            phase,
            trigger,
            field,
        } => {
            format!(
                "DSL authority ({context}): guard read absent key of {field} from {phase:?} for {trigger}"
            )
        }
        mm_dsl::MeerkatMachineTransitionError::RecoveredStateInvariantRejected {
            phase,
            invariant,
        } => {
            format!(
                "DSL authority ({context}): recovered state violated invariant {invariant} in phase {phase:?}"
            )
        }
    }
}

pub(crate) fn write_back_phase(dsl_phase: mm_dsl::MeerkatPhase) -> RuntimeState {
    match dsl_phase {
        mm_dsl::MeerkatPhase::Initializing => RuntimeState::Initializing,
        mm_dsl::MeerkatPhase::Idle => RuntimeState::Idle,
        mm_dsl::MeerkatPhase::Attached => RuntimeState::Attached,
        mm_dsl::MeerkatPhase::Running => RuntimeState::Running,
        mm_dsl::MeerkatPhase::Retired => RuntimeState::Retired,
        mm_dsl::MeerkatPhase::Stopped => RuntimeState::Stopped,
        mm_dsl::MeerkatPhase::Destroyed => RuntimeState::Destroyed,
    }
}

/// The core view of a machine-recorded turn terminal outcome.
pub(crate) fn core_turn_terminal_outcome(
    outcome: mm_dsl::TurnTerminalOutcome,
) -> meerkat_core::turn_execution_authority::TurnTerminalOutcome {
    use meerkat_core::turn_execution_authority::TurnTerminalOutcome as Core;
    match outcome {
        mm_dsl::TurnTerminalOutcome::None => Core::None,
        mm_dsl::TurnTerminalOutcome::Completed => Core::Completed,
        mm_dsl::TurnTerminalOutcome::Failed => Core::Failed,
        mm_dsl::TurnTerminalOutcome::Cancelled => Core::Cancelled,
        mm_dsl::TurnTerminalOutcome::BudgetExhausted => Core::BudgetExhausted,
        mm_dsl::TurnTerminalOutcome::TimeBudgetExceeded => Core::TimeBudgetExceeded,
        mm_dsl::TurnTerminalOutcome::StructuredOutputValidationFailed => {
            Core::StructuredOutputValidationFailed
        }
    }
}

pub(crate) fn current_run_id_from_dsl(run_id: &mm_dsl::RunId) -> Option<RunId> {
    uuid::Uuid::parse_str(&run_id.0).ok().map(RunId::from_uuid)
}

pub(crate) fn pre_run_phase_to_runtime_state(phase: mm_dsl::PreRunPhase) -> RuntimeState {
    match phase {
        mm_dsl::PreRunPhase::Idle => RuntimeState::Idle,
        mm_dsl::PreRunPhase::Attached => RuntimeState::Attached,
        mm_dsl::PreRunPhase::Retired => RuntimeState::Retired,
    }
}

pub(crate) fn runtime_phase_from_authority(
    authority: &mm_dsl::MeerkatMachineAuthority,
) -> RuntimeState {
    write_back_phase(authority.state().lifecycle_phase)
}

pub(crate) fn current_run_id_from_authority(
    authority: &mm_dsl::MeerkatMachineAuthority,
) -> Option<RunId> {
    authority
        .state()
        .current_run_id
        .as_ref()
        .and_then(current_run_id_from_dsl)
}

/// The run the live authority keeps resumable after a restart, if any.
pub(crate) fn resumable_run_id_from_authority(
    authority: &mm_dsl::MeerkatMachineAuthority,
) -> Option<RunId> {
    authority
        .state()
        .resumable_run_id
        .as_ref()
        .and_then(current_run_id_from_dsl)
}

/// The inputs of the stored run cursor that the live authority's
/// registration discarded at its input recovery (the machine's
/// `recovery_discarded_cursor_inputs`).
pub(crate) fn recovery_discarded_cursor_inputs_from_authority(
    authority: &mm_dsl::MeerkatMachineAuthority,
) -> std::collections::HashSet<meerkat_core::lifecycle::InputId> {
    authority
        .state()
        .recovery_discarded_cursor_inputs
        .iter()
        .filter_map(|key| match uuid::Uuid::parse_str(key) {
            Ok(uuid) => Some(meerkat_core::lifecycle::InputId::from_uuid(uuid)),
            Err(error) => {
                // The machine keys the record by an input id's own text;
                // a key that is no input id names no input of any cursor.
                tracing::warn!(
                    %key,
                    %error,
                    "a recorded discarded cursor input is not an input id; it is not read"
                );
                None
            }
        })
        .collect()
}

pub(crate) fn pre_run_phase_from_authority(
    authority: &mm_dsl::MeerkatMachineAuthority,
) -> Option<RuntimeState> {
    authority
        .state()
        .pre_run_phase
        .map(pre_run_phase_to_runtime_state)
}

pub(crate) fn observed_runtime_lifecycle_state(
    state: RuntimeState,
) -> mm_dsl::RuntimeLifecycleObservedState {
    match state {
        RuntimeState::Initializing => mm_dsl::RuntimeLifecycleObservedState::Initializing,
        RuntimeState::Idle => mm_dsl::RuntimeLifecycleObservedState::Idle,
        RuntimeState::Attached => mm_dsl::RuntimeLifecycleObservedState::Attached,
        RuntimeState::Running => mm_dsl::RuntimeLifecycleObservedState::Running,
        RuntimeState::Retired => mm_dsl::RuntimeLifecycleObservedState::Retired,
        RuntimeState::Stopped => mm_dsl::RuntimeLifecycleObservedState::Stopped,
        RuntimeState::Destroyed => mm_dsl::RuntimeLifecycleObservedState::Destroyed,
    }
}

pub(crate) fn runtime_state_from_observed_lifecycle_state(
    state: mm_dsl::RuntimeLifecycleObservedState,
) -> RuntimeState {
    match state {
        mm_dsl::RuntimeLifecycleObservedState::Initializing => RuntimeState::Initializing,
        mm_dsl::RuntimeLifecycleObservedState::Idle => RuntimeState::Idle,
        mm_dsl::RuntimeLifecycleObservedState::Attached => RuntimeState::Attached,
        mm_dsl::RuntimeLifecycleObservedState::Running => RuntimeState::Running,
        mm_dsl::RuntimeLifecycleObservedState::Retired => RuntimeState::Retired,
        mm_dsl::RuntimeLifecycleObservedState::Stopped => RuntimeState::Stopped,
        mm_dsl::RuntimeLifecycleObservedState::Destroyed => RuntimeState::Destroyed,
    }
}

#[allow(clippy::expect_used)]
pub(crate) fn new_initialized_authority(context: &'static str) -> mm_dsl::MeerkatMachineAuthority {
    let mut authority = mm_dsl::MeerkatMachineAuthority::new();
    authority
        .apply_signal(mm_dsl::MeerkatMachineSignal::Initialize)
        .expect(context);
    authority
}

/// Register the authority of a runtime session ENTRY.
///
/// The entry's runtime epoch is a registration-time fact, so it is a
/// non-optional parameter here: the machine cannot tell an entry lane from an
/// epochless oracle lane, so the obligation lives at this type boundary.
/// Authorities that own no runtime entry use
/// [`new_registered_authority_without_runtime_entry`] instead.
pub(crate) fn new_registered_authority(
    session_id: &SessionId,
    runtime_epoch_id: &meerkat_core::RuntimeEpochId,
) -> Result<mm_dsl::MeerkatMachineAuthority, mm_dsl::MeerkatMachineTransitionError> {
    new_registered_authority_id(
        mm_dsl::SessionId::from_domain(session_id),
        mm_dsl::RuntimeEpochId::from_domain(runtime_epoch_id),
    )
}

pub(crate) fn new_registered_authority_id(
    session_id: mm_dsl::SessionId,
    runtime_epoch_id: mm_dsl::RuntimeEpochId,
) -> Result<mm_dsl::MeerkatMachineAuthority, mm_dsl::MeerkatMachineTransitionError> {
    new_registered_authority_with_optional_epoch(session_id, Some(runtime_epoch_id))
}

/// Register an authority that owns NO runtime session entry: standalone
/// sessions (no runtime loop), pure projection oracles, and durable-tail
/// authorization probes. These are a real epochless population, not a gap - no
/// entry exists whose runtime generation an epoch could name, and none of them
/// prepares a placement.
pub(crate) fn new_registered_authority_without_runtime_entry(
    session_id: &SessionId,
) -> Result<mm_dsl::MeerkatMachineAuthority, mm_dsl::MeerkatMachineTransitionError> {
    new_registered_authority_with_optional_epoch(mm_dsl::SessionId::from_domain(session_id), None)
}

pub(crate) fn new_registered_authority_with_optional_epoch(
    session_id: mm_dsl::SessionId,
    runtime_epoch_id: Option<mm_dsl::RuntimeEpochId>,
) -> Result<mm_dsl::MeerkatMachineAuthority, mm_dsl::MeerkatMachineTransitionError> {
    let mut authority = new_initialized_authority("runtime authority must initialize");
    mm_dsl::MeerkatMachineMutator::apply(
        &mut authority,
        mm_dsl::MeerkatMachineInput::RegisterSession {
            session_id,
            runtime_epoch_id,
            initial_run_start_holds: std::collections::BTreeSet::new(),
        },
    )?;
    Ok(authority)
}

#[derive(Debug, Clone, Copy)]
enum SupervisorRotationRecoveryKind {
    CurrentOperation,
    TerminalReceipt,
}

/// `quiescence` is the counter that belongs to `authority`: the caller
/// passes it, this function never makes one.
fn recover_supervisor_rotation_receipt(
    authority: &mut mm_dsl::MeerkatMachineAuthority,
    quiescence: &crate::session_quiescence::SessionQuiescenceCounter,
    rotation: &crate::store::SupervisorRotationReceipt,
    kind: SupervisorRotationRecoveryKind,
) -> Result<(), mm_dsl::MeerkatMachineTransitionError> {
    let phase = match rotation.phase() {
        crate::store::SupervisorRotationPersistencePhase::PreviousRevokePending => {
            mm_dsl::SupervisorRotationPhase::PreviousRevokePending
        }
        crate::store::SupervisorRotationPersistencePhase::NextPublishPending => {
            mm_dsl::SupervisorRotationPhase::NextPublishPending
        }
        crate::store::SupervisorRotationPersistencePhase::Completed => {
            mm_dsl::SupervisorRotationPhase::Completed
        }
        crate::store::SupervisorRotationPersistencePhase::Rejected => {
            mm_dsl::SupervisorRotationPhase::Rejected
        }
    };
    let rejection = rotation.rejection().map(|rejection| match rejection {
        crate::store::SupervisorRotationRejection::OperationConflict => {
            mm_dsl::SupervisorRotationRejectionKind::OperationConflict
        }
        crate::store::SupervisorRotationRejection::NotBound => {
            mm_dsl::SupervisorRotationRejectionKind::NotBound
        }
        crate::store::SupervisorRotationRejection::SenderMismatch => {
            mm_dsl::SupervisorRotationRejectionKind::SenderMismatch
        }
        crate::store::SupervisorRotationRejection::TargetEpochNotAdvanced => {
            mm_dsl::SupervisorRotationRejectionKind::TargetEpochNotAdvanced
        }
        crate::store::SupervisorRotationRejection::InvalidTarget => {
            mm_dsl::SupervisorRotationRejectionKind::InvalidTarget
        }
        crate::store::SupervisorRotationRejection::UnsupportedProtocolVersion => {
            mm_dsl::SupervisorRotationRejectionKind::UnsupportedProtocolVersion
        }
    });
    let previous = rotation.previous();
    let next = rotation.next();
    let operation_id = rotation.operation_id().to_string();
    let input = match kind {
        SupervisorRotationRecoveryKind::CurrentOperation => {
            mm_dsl::MeerkatMachineInput::RecoverSupervisorRotationOperation {
                operation_id,
                phase,
                rejection,
                previous_name: previous.name().to_owned(),
                previous_peer_id: previous.peer_id().to_owned(),
                previous_address: previous.address().to_owned(),
                previous_signing_public_key: previous.signing_public_key().to_owned(),
                previous_epoch: previous.epoch(),
                next_name: next.name().to_owned(),
                next_peer_id: next.peer_id().to_owned(),
                next_address: next.address().to_owned(),
                next_signing_public_key: next.signing_public_key().to_owned(),
                next_epoch: next.epoch(),
            }
        }
        SupervisorRotationRecoveryKind::TerminalReceipt => {
            mm_dsl::MeerkatMachineInput::RecoverSupervisorRotationTerminalReceipt {
                operation_id,
                phase,
                rejection,
                previous_name: previous.name().to_owned(),
                previous_peer_id: previous.peer_id().to_owned(),
                previous_address: previous.address().to_owned(),
                previous_signing_public_key: previous.signing_public_key().to_owned(),
                previous_epoch: previous.epoch(),
                next_name: next.name().to_owned(),
                next_peer_id: next.peer_id().to_owned(),
                next_address: next.address().to_owned(),
                next_signing_public_key: next.signing_public_key().to_owned(),
                next_epoch: next.epoch(),
            }
        }
    };
    crate::session_quiescence::doors::counted_apply(authority, quiescence, input).map(|_| ())
}

/// `quiescence` is the counter that belongs to `authority`.
pub(crate) fn recover_supervisor_rotation_operation(
    authority: &mut mm_dsl::MeerkatMachineAuthority,
    quiescence: &crate::session_quiescence::SessionQuiescenceCounter,
    rotation: &crate::store::SupervisorRotationReceipt,
) -> Result<(), mm_dsl::MeerkatMachineTransitionError> {
    recover_supervisor_rotation_receipt(
        authority,
        quiescence,
        rotation,
        SupervisorRotationRecoveryKind::CurrentOperation,
    )
}

/// `quiescence` is the counter that belongs to `authority`.
pub(crate) fn recover_supervisor_rotation_terminal_receipt(
    authority: &mut mm_dsl::MeerkatMachineAuthority,
    quiescence: &crate::session_quiescence::SessionQuiescenceCounter,
    rotation: &crate::store::SupervisorRotationReceipt,
) -> Result<(), mm_dsl::MeerkatMachineTransitionError> {
    recover_supervisor_rotation_receipt(
        authority,
        quiescence,
        rotation,
        SupervisorRotationRecoveryKind::TerminalReceipt,
    )
}

/// Recover supervisor custody independently after the runtime lifecycle row
/// has converged to the clean cold-start fixed point.
///
/// `quiescence` is the counter that belongs to `authority`. It is a
/// parameter and never made here: every door of this recovery is counted,
/// so a caller that holds an authority a session entry shares has to pass
/// that entry's counter. The cold registration, whose authority is not yet
/// behind any entry, passes a counter of its own.
pub(crate) fn recover_supervisor_authority_snapshot(
    authority: &mut mm_dsl::MeerkatMachineAuthority,
    quiescence: &crate::session_quiescence::SessionQuiescenceCounter,
    snapshot: crate::store::SupervisorAuthoritySnapshot,
) -> Result<(), mm_dsl::MeerkatMachineTransitionError> {
    let (current, terminal_receipts) = match snapshot {
        crate::store::SupervisorAuthoritySnapshot::WithRotationHistory {
            current,
            terminal_receipts,
        } => (*current, terminal_receipts),
        current => (current, std::collections::BTreeMap::new()),
    };
    let input = match current {
        crate::store::SupervisorAuthoritySnapshot::UnboundNoReceipt => None,
        crate::store::SupervisorAuthoritySnapshot::Bound(binding) => {
            Some(mm_dsl::MeerkatMachineInput::RecoverSupervisorBinding {
                name: binding.name().to_owned(),
                peer_id: binding.peer_id().to_owned(),
                address: binding.address().to_owned(),
                signing_public_key: binding.signing_public_key().to_owned(),
                epoch: binding.epoch(),
            })
        }
        crate::store::SupervisorAuthoritySnapshot::RevocationPending(pending) => Some(
            mm_dsl::MeerkatMachineInput::RecoverSupervisorRevocationPending {
                name: pending.name().to_owned(),
                peer_id: pending.peer_id().to_owned(),
                address: pending.address().to_owned(),
                signing_public_key: pending.signing_public_key().to_owned(),
                epoch: pending.epoch(),
            },
        ),
        crate::store::SupervisorAuthoritySnapshot::RotationOperation(rotation) => {
            recover_supervisor_rotation_operation(authority, quiescence, &rotation)?;
            None
        }
        crate::store::SupervisorAuthoritySnapshot::RevokedReceipt(receipt) => Some(
            mm_dsl::MeerkatMachineInput::RecoverRevokedSupervisorReceipt {
                peer_id: receipt.peer_id().to_owned(),
                signing_public_key: receipt.signing_public_key().to_owned(),
                epoch: receipt.epoch(),
            },
        ),
        crate::store::SupervisorAuthoritySnapshot::WithRotationHistory { .. } => unreachable!(),
    };
    if let Some(input) = input {
        crate::session_quiescence::doors::counted_apply(authority, quiescence, input)?;
    }
    for rotation in terminal_receipts.into_values() {
        recover_supervisor_rotation_terminal_receipt(authority, quiescence, &rotation)?;
    }
    Ok(())
}

/// Map a persisted pre-run phase (as a [`RuntimeState`]) into the typed
/// [`mm_dsl::PreRunPhase`] carried in the DSL state. Only `Idle`, `Attached`,
/// and `Retired` are valid pre-run markers — any other [`RuntimeState`]
/// indicates the session is not in a run-in-progress shape and the DSL
/// treats the pre-run slot as absent.
pub(crate) fn pre_run_phase_from_runtime_state(state: RuntimeState) -> Option<mm_dsl::PreRunPhase> {
    match state {
        RuntimeState::Idle => Some(mm_dsl::PreRunPhase::Idle),
        RuntimeState::Attached => Some(mm_dsl::PreRunPhase::Attached),
        RuntimeState::Retired => Some(mm_dsl::PreRunPhase::Retired),
        RuntimeState::Initializing
        | RuntimeState::Running
        | RuntimeState::Stopped
        | RuntimeState::Destroyed => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_registered_authority_builds_a_fresh_idle_shell() {
        let session_id = SessionId::from_uuid(uuid::Uuid::nil());
        let runtime_epoch_id = meerkat_core::RuntimeEpochId::new();
        let authority = new_registered_authority(&session_id, &runtime_epoch_id)
            .expect("initialize plus register must create fresh cold authority");

        assert_eq!(
            authority.state().lifecycle_phase,
            mm_dsl::MeerkatPhase::Idle
        );
        assert_eq!(
            authority.state().session_id,
            Some(mm_dsl::SessionId::from_domain(&session_id))
        );
        assert!(authority.state().current_run_id.is_none());
        assert!(authority.state().pre_run_phase.is_none());
    }

    #[test]
    fn map_error_includes_context() {
        let err = mm_dsl::MeerkatMachineTransitionError::NoMatchingTransition {
            phase: mm_dsl::MeerkatPhase::Idle,
            trigger: mm_dsl::MeerkatMachineTransitionTrigger::Input(
                mm_dsl::MeerkatMachineInputVariant::Destroy,
            ),
        };
        let msg = map_error(err, "test_context");
        assert!(msg.contains("test_context"));
        assert!(msg.contains("Idle"));
    }

    // P0 Dogma Invariant 1, FOLD 1: the visible-runtime-phase arbitration is now
    // owned by the MeerkatMachine `ResolveVisibleRuntimePhase` classifier. This
    // test pins EXACT behavioral parity with the prior handwritten shell policy
    // (`should_publish_control_over_dsl` + `visible_runtime_phase`) for every
    // combination of the five pure observations, including the
    // Running+pre_run(Retired) special cases.
    #[test]
    #[allow(clippy::expect_used)]
    fn resolve_visible_runtime_phase_matches_legacy_policy_for_all_combos() {
        // Reference implementation of the deleted shell policy (tests only).
        fn reference_should_publish_control(
            control_phase: RuntimeState,
            dsl_phase: RuntimeState,
            dsl_pre_run_phase: Option<RuntimeState>,
        ) -> bool {
            if control_phase == RuntimeState::Retired
                && dsl_phase == RuntimeState::Running
                && dsl_pre_run_phase == Some(RuntimeState::Retired)
            {
                return false;
            }
            control_phase != dsl_phase
                && (matches!(
                    dsl_phase,
                    RuntimeState::Retired | RuntimeState::Stopped | RuntimeState::Destroyed
                ) || matches!(
                    control_phase,
                    RuntimeState::Running
                        | RuntimeState::Retired
                        | RuntimeState::Stopped
                        | RuntimeState::Destroyed
                ))
        }
        fn reference_visible(phase: RuntimeState, pre_run: Option<RuntimeState>) -> RuntimeState {
            if phase == RuntimeState::Running && pre_run == Some(RuntimeState::Retired) {
                RuntimeState::Retired
            } else {
                phase
            }
        }

        const STATES: [RuntimeState; 7] = [
            RuntimeState::Initializing,
            RuntimeState::Idle,
            RuntimeState::Attached,
            RuntimeState::Running,
            RuntimeState::Retired,
            RuntimeState::Stopped,
            RuntimeState::Destroyed,
        ];
        const PRE_RUNS: [Option<RuntimeState>; 4] = [
            None,
            Some(RuntimeState::Idle),
            Some(RuntimeState::Attached),
            Some(RuntimeState::Retired),
        ];

        for &dsl_phase in &STATES {
            for &control_phase in &STATES {
                for &dsl_pre_run in &PRE_RUNS {
                    for &control_pre_run in &PRE_RUNS {
                        for &has_persistence in &[false, true] {
                            let plan = crate::meerkat_machine::resolve_visible_runtime_phase(
                                dsl_phase,
                                dsl_pre_run,
                                control_phase,
                                control_pre_run,
                                has_persistence,
                            )
                            .expect("total classifier always emits a verdict");

                            let expect_publish = has_persistence
                                && reference_should_publish_control(
                                    control_phase,
                                    dsl_phase,
                                    dsl_pre_run,
                                );
                            assert_eq!(
                                plan.publish_control, expect_publish,
                                "publish_control mismatch dsl={dsl_phase:?} control={control_phase:?} \
                                 dsl_pre={dsl_pre_run:?} ctrl_pre={control_pre_run:?} persist={has_persistence}"
                            );

                            let expect_raw = if expect_publish {
                                control_phase
                            } else {
                                dsl_phase
                            };
                            assert_eq!(
                                plan.selected_raw_phase, expect_raw,
                                "selected_raw_phase mismatch dsl={dsl_phase:?} control={control_phase:?} \
                                 dsl_pre={dsl_pre_run:?} ctrl_pre={control_pre_run:?} persist={has_persistence}"
                            );

                            let expect_visible = if expect_publish {
                                reference_visible(control_phase, control_pre_run)
                            } else {
                                reference_visible(dsl_phase, dsl_pre_run)
                            };
                            assert_eq!(
                                plan.visible_phase, expect_visible,
                                "visible_phase mismatch dsl={dsl_phase:?} control={control_phase:?} \
                                 dsl_pre={dsl_pre_run:?} ctrl_pre={control_pre_run:?} persist={has_persistence}"
                            );
                        }
                    }
                }
            }
        }
    }
}
