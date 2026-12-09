//! The raw recovery doors and the persisted-store contract have different domains.
//!
//! These controls enforce the declared pending/history boundary at raw inputs
//! and public full-state recovery. Constructed recovery states are not old-store
//! replays. Valid different-ID history and terminal current receipts stay valid.
#![cfg(all(feature = "transition-exclusivity-checks", debug_assertions))]
#![allow(clippy::expect_used, clippy::panic)]

use std::collections::BTreeSet;

use meerkat_machine_schema::catalog::dsl::meerkat_machine::{
    MeerkatMachineAuthority as Authority, MeerkatMachineInput as Input,
    MeerkatMachineMutator as Mutator, MeerkatMachineSignal as Signal, MeerkatMachineState as State,
    MeerkatMachineTransitionError as Error, MeerkatPhase as Phase, PreRunPhase, RunId, SessionId,
    SupervisorRotationObservationStatusKind as Observation,
    SupervisorRotationPhase as RotationPhase, SupervisorRotationRejectionKind as Rejection,
};

fn registered() -> Authority {
    let mut authority = Authority::new();
    authority
        .apply_signal(Signal::Initialize)
        .expect("initialize");
    authority
        .apply(Input::RegisterSession {
            session_id: SessionId("session".into()),
            runtime_epoch_id: None,
            initial_run_start_holds: BTreeSet::new(),
        })
        .expect("register");
    authority
}

fn recovery(operation: &str, phase: RotationPhase, terminal: bool) -> Input {
    let rejection = (phase == RotationPhase::Rejected).then_some(Rejection::InvalidTarget);
    if terminal {
        Input::RecoverSupervisorRotationTerminalReceipt {
            operation_id: operation.into(),
            phase,
            rejection,
            previous_name: "previous".into(),
            previous_peer_id: "previous-peer".into(),
            previous_address: "previous-address".into(),
            previous_signing_public_key: "previous-key".into(),
            previous_epoch: 0,
            next_name: "next".into(),
            next_peer_id: "next-peer".into(),
            next_address: "next-address".into(),
            next_signing_public_key: "next-key".into(),
            next_epoch: 1,
        }
    } else {
        Input::RecoverSupervisorRotationOperation {
            operation_id: operation.into(),
            phase,
            rejection,
            previous_name: "previous".into(),
            previous_peer_id: "previous-peer".into(),
            previous_address: "previous-address".into(),
            previous_signing_public_key: "previous-key".into(),
            previous_epoch: 0,
            next_name: "next".into(),
            next_peer_id: "next-peer".into(),
            next_address: "next-address".into(),
            next_signing_public_key: "next-key".into(),
            next_epoch: 1,
        }
    }
}

fn recovered(
    pending: RotationPhase,
    terminal: RotationPhase,
    terminal_first: bool,
    same_id: bool,
) -> Authority {
    let mut authority = registered();
    let current = recovery("operation", pending, false);
    let receipt = recovery(
        if same_id {
            "operation"
        } else {
            "older-operation"
        },
        terminal,
        true,
    );
    for input in if terminal_first {
        [receipt, current]
    } else {
        [current, receipt]
    } {
        authority
            .apply(input)
            .expect("raw recovery accepts each independently well-shaped record");
    }
    authority
}

fn observe(operation: &str, previous: bool) -> Input {
    Input::ObserveSupervisorRotation {
        operation_id: operation.into(),
        observer_peer_id: Some(
            if previous {
                "previous-peer"
            } else {
                "next-peer"
            }
            .into(),
        ),
        observer_signing_public_key: Some(
            if previous { "previous-key" } else { "next-key" }.into(),
        ),
        observer_epoch: u64::from(!previous),
    }
}

fn submit(previous: bool) -> Input {
    Input::SubmitSupervisorRotation {
        operation_id: "operation".into(),
        next_name: "next".into(),
        next_peer_id: "next-peer".into(),
        next_address: "next-address".into(),
        next_signing_public_key: "next-key".into(),
        next_epoch: 1,
        preflight_rejection: None,
        sender_peer_id: Some(
            if previous {
                "previous-peer"
            } else {
                "next-peer"
            }
            .into(),
        ),
        sender_signing_public_key: Some(if previous { "previous-key" } else { "next-key" }.into()),
    }
}

const INVARIANT: &str = "supervisor_rotation_pending_excludes_terminal_receipt";

#[test]
fn conflicting_raw_rotation_recovery_is_typed_refusal_before_mutation_in_both_orders() {
    let mut cells = 0;
    for pending in [
        RotationPhase::PreviousRevokePending,
        RotationPhase::NextPublishPending,
    ] {
        for terminal in [RotationPhase::Completed, RotationPhase::Rejected] {
            for terminal_first in [false, true] {
                let mut authority = registered();
                let current = recovery("operation", pending, false);
                let receipt = recovery("operation", terminal, true);
                let [first, second] = if terminal_first {
                    [receipt, current]
                } else {
                    [current, receipt]
                };
                authority
                    .apply(first)
                    .expect("first independently valid record");
                let before = authority.state().clone();
                let error = authority
                    .apply(second)
                    .expect_err("same-ID pending/history conflict is refused");
                assert!(
                    matches!(
                        error,
                        Error::GuardRejected {
                            phase: Phase::Idle,
                            ..
                        }
                    ),
                    "{error:?}"
                );
                assert_eq!(
                    authority.state(),
                    &before,
                    "refusal exposes no transition/effects or mutation"
                );
                Authority::recover_from_state(before).expect("refusal retains a valid full state");
                cells += 1;
            }
        }
    }
    assert_eq!(cells, 8);
}

#[test]
fn distinct_rotation_ids_are_valid_recovery_controls_in_both_orders() {
    let mut cells = 0;
    for pending in [
        RotationPhase::PreviousRevokePending,
        RotationPhase::NextPublishPending,
    ] {
        for terminal in [RotationPhase::Completed, RotationPhase::Rejected] {
            for terminal_first in [false, true] {
                let mut authority = recovered(pending, terminal, terminal_first, false);
                let before = authority.state().clone();
                let current = authority
                    .apply(observe("operation", false))
                    .expect("observe pending operation");
                let expected = match pending {
                    RotationPhase::PreviousRevokePending => Observation::PreviousRevokePending,
                    RotationPhase::NextPublishPending => Observation::NextPublishPending,
                    _ => unreachable!(),
                };
                assert!(
                    matches!(current.effects(), [meerkat_machine_schema::catalog::dsl::meerkat_machine::MeerkatMachineEffect::SupervisorRotationObservationResolved { status, .. }] if *status == expected)
                );
                assert_eq!(authority.state(), &before);
                authority
                    .apply(observe(
                        "older-operation",
                        terminal == RotationPhase::Rejected,
                    ))
                    .expect("distinct retained terminal operation remains observable");
                authority
                    .apply(submit(false))
                    .expect("pending replay remains unambiguous");
                assert_eq!(authority.state(), &before);
                cells += 1;
            }
        }
    }
    assert_eq!(cells, 8);
}

fn conflicting_state(pending: RotationPhase, terminal: RotationPhase) -> State {
    // These separately accepted raw records are deliberately combined only to
    // exercise public full-state refusal, not a production store decoder.
    let mut current = registered();
    current
        .apply(recovery("operation", pending, false))
        .expect("current");
    let mut receipt = registered();
    receipt
        .apply(recovery("operation", terminal, true))
        .expect("receipt");
    let mut state = current.state().clone();
    macro_rules! copy_history {($($field:ident),+ $(,)?) => {$({state.$field = receipt.state().$field.clone();})+};}
    copy_history!(
        supervisor_rotation_terminal_phases,
        supervisor_rotation_terminal_rejections,
        supervisor_rotation_terminal_previous_names,
        supervisor_rotation_terminal_previous_peer_ids,
        supervisor_rotation_terminal_previous_addresses,
        supervisor_rotation_terminal_previous_signing_public_keys,
        supervisor_rotation_terminal_previous_epochs,
        supervisor_rotation_terminal_next_names,
        supervisor_rotation_terminal_next_peer_ids,
        supervisor_rotation_terminal_next_addresses,
        supervisor_rotation_terminal_next_signing_public_keys,
        supervisor_rotation_terminal_next_epochs,
    );
    state
}

#[test]
fn conflicting_full_states_name_the_invariant_in_all_six_dispatch_phases() {
    let mut cells = 0;
    for pending in [
        RotationPhase::PreviousRevokePending,
        RotationPhase::NextPublishPending,
    ] {
        for terminal in [RotationPhase::Completed, RotationPhase::Rejected] {
            for phase in [
                Phase::Attached,
                Phase::Destroyed,
                Phase::Idle,
                Phase::Retired,
                Phase::Running,
                Phase::Stopped,
            ] {
                let mut state = conflicting_state(pending, terminal);
                state.lifecycle_phase = phase;
                if phase == Phase::Running {
                    state.current_run_id = Some(RunId("constructed-run".into()));
                    state.pre_run_phase = Some(PreRunPhase::Idle);
                }
                let error = match Authority::recover_from_state(state) {
                    Ok(_) => {
                        panic!("conflicting {phase:?}/{pending:?}/{terminal:?} state was accepted")
                    }
                    Err(error) => error,
                };
                assert!(
                    matches!(error, Error::RecoveredStateInvariantRejected { phase: actual, invariant } if actual == phase && invariant == INVARIANT),
                    "{error:?}"
                );
                cells += 1;
            }
        }
    }
    assert_eq!(cells, 24);
}

#[test]
fn current_terminal_operation_may_retain_its_own_terminal_receipt() {
    for terminal in [RotationPhase::Completed, RotationPhase::Rejected] {
        for terminal_first in [false, true] {
            let mut authority = registered();
            if terminal_first {
                authority
                    .apply(recovery("operation", terminal, true))
                    .expect("history first");
            }
            authority
                .apply(recovery("operation", terminal, false))
                .expect("terminal current operation");
            assert_eq!(
                authority
                    .state()
                    .supervisor_rotation_terminal_phases
                    .get("operation"),
                Some(&terminal)
            );
            let mut recovered = Authority::recover_from_state(authority.state().clone())
                .expect("terminal duplication is valid");
            recovered
                .apply(observe("operation", terminal == RotationPhase::Rejected))
                .expect("terminal observation stays unambiguous");
        }
    }
}

#[path = "transition_arm_exclusivity/rotation_writer_projection.rs"]
mod rotation_writer_projection;
