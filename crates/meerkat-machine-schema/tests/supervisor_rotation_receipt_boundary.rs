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
    registered_with_id("session")
}

fn registered_with_id(session_id: &str) -> Authority {
    let mut authority = Authority::new();
    authority
        .apply_signal(Signal::Initialize)
        .expect("initialize");
    authority
        .apply(Input::RegisterSession {
            session_id: SessionId(session_id.into()),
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

fn assert_recovery_refused(authority: &mut Authority, input: Input) {
    let before = authority.state().clone();
    let error = authority
        .apply(input)
        .expect_err("conflicting supervisor record");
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
        "refusal must not change authority or history"
    );
}

fn aliased_rotation(id: &str, phase: RotationPhase, rejection: Option<Rejection>) -> Input {
    Input::RecoverSupervisorRotationOperation {
        operation_id: id.into(),
        phase,
        rejection,
        previous_name: id.into(),
        previous_peer_id: id.into(),
        previous_address: id.into(),
        previous_signing_public_key: id.into(),
        previous_epoch: 0,
        next_name: id.into(),
        next_peer_id: id.into(),
        next_address: id.into(),
        next_signing_public_key: id.into(),
        next_epoch: 0,
    }
}

#[test]
fn later_binding_changes_preserve_exact_terminal_receipts_and_typed_replay() {
    use meerkat_machine_schema::catalog::dsl::meerkat_machine::{
        MeerkatMachineEffect as Effect, SupervisorRotationSubmissionResultKind as Submission,
    };

    // Deep's terminal recoveries (677, ranks 32256 and 50688) alias all strings.
    // The raw DSL accepts OperationConflict. The store rejects it as transient.
    let id = "sessionid_1";
    for phase in [RotationPhase::Completed, RotationPhase::Rejected] {
        let rejection = (phase == RotationPhase::Rejected).then_some(Rejection::OperationConflict);
        for (name, address, epoch) in [
            (id, id, 1),      // AuthorizeSupervisor, rank 1
            (id, "alpha", 0), // RefreshSupervisorBindingRoute, rank 19
            ("alpha", id, 0),
            ("alpha", "alpha", 0),
            (id, id, 0),
        ] {
            let mut authority = registered_with_id(id);
            authority
                .apply(aliased_rotation(id, phase, rejection))
                .expect("current operation");
            let before = authority.state().clone();
            let update = if epoch == 1 {
                Input::AuthorizeSupervisor {
                    name: name.into(),
                    peer_id: id.into(),
                    address: address.into(),
                    signing_public_key: id.into(),
                    epoch,
                }
            } else {
                Input::RefreshSupervisorBindingRoute {
                    name: name.into(),
                    peer_id: id.into(),
                    address: address.into(),
                    signing_public_key: id.into(),
                    epoch,
                    sender_peer_id: Some(id.into()),
                }
            };
            let publish = authority.apply(update).expect("ordinary binding update");
            assert_eq!(
                publish.effects(),
                &[Effect::PublishSupervisorTrustEdge {
                    local_endpoint: None,
                    name: name.into(),
                    peer_id: id.into(),
                    address: address.into(),
                    signing_public_key: Some(id.into()),
                    epoch,
                }]
            );
            authority
                .apply(Input::SupervisorTrustEdgePublished {
                    peer_id: id.into(),
                    epoch,
                })
                .expect("ordinary publish commit");

            let unchanged = (name, address, epoch) == (id, id, 0);
            if unchanged {
                assert_eq!(authority.state(), &before);
            } else {
                // The entire state must match recovery from a new Bound record
                // and the original receipt, including every retained map.
                let mut restored = registered_with_id(id);
                restored
                    .apply(Input::RecoverSupervisorBinding {
                        name: name.into(),
                        peer_id: id.into(),
                        address: address.into(),
                        signing_public_key: id.into(),
                        epoch,
                    })
                    .expect("updated binding");
                restored
                    .apply(Input::RecoverSupervisorRotationTerminalReceipt {
                        operation_id: id.into(),
                        phase,
                        rejection,
                        previous_name: id.into(),
                        previous_peer_id: id.into(),
                        previous_address: id.into(),
                        previous_signing_public_key: id.into(),
                        previous_epoch: 0,
                        next_name: id.into(),
                        next_peer_id: id.into(),
                        next_address: id.into(),
                        next_signing_public_key: id.into(),
                        next_epoch: 0,
                    })
                    .expect("original receipt");
                assert_eq!(authority.state(), restored.state());
            }

            let committed = authority.state().clone();
            for (target, sender, result, reason) in [
                (id, id, Submission::ExistingTerminal, rejection),
                (
                    "other",
                    id,
                    Submission::Conflict,
                    Some(Rejection::OperationConflict),
                ),
                (
                    id,
                    "stranger",
                    Submission::Conflict,
                    Some(if unchanged {
                        Rejection::OperationConflict
                    } else {
                        Rejection::SenderMismatch
                    }),
                ),
            ] {
                let replay = authority
                    .apply(Input::SubmitSupervisorRotation {
                        operation_id: id.into(),
                        next_name: target.into(),
                        next_peer_id: id.into(),
                        next_address: id.into(),
                        next_signing_public_key: id.into(),
                        next_epoch: 0,
                        preflight_rejection: None,
                        sender_peer_id: Some(sender.into()),
                        sender_signing_public_key: Some(id.into()),
                    })
                    .expect("typed resolution for a retained ID");
                let exact = result == Submission::ExistingTerminal;
                assert_eq!(
                    replay.effects(),
                    &[Effect::SupervisorRotationSubmissionResolved {
                        operation_id: id.into(),
                        result,
                        rejection: reason,
                        previous_name: exact.then(|| id.into()),
                        previous_peer_id: exact.then(|| id.into()),
                        previous_address: exact.then(|| id.into()),
                        previous_signing_public_key: exact.then(|| id.into()),
                        previous_epoch: exact.then_some(0),
                    }]
                );
                assert_eq!(authority.state(), &committed);
            }
        }
    }
}

#[test]
fn rotation_pending_edges_require_operation_scoped_receipts() {
    // The first Deep ticket for each input aliases every string and both epochs.
    // A matching peer and epoch alone must not consume a rotation obligation.
    let id = "sessionid_1";
    let mut authority = registered_with_id(id);
    authority
        .apply(aliased_rotation(
            id,
            RotationPhase::PreviousRevokePending,
            None,
        ))
        .expect("recover pending rotation");
    for input in [
        Input::SupervisorTrustEdgeRevoked {
            peer_id: id.into(),
            epoch: 0,
        },
        Input::SupervisorRotationPreviousRevoked {
            operation_id: "other".into(),
            peer_id: id.into(),
            epoch: 0,
        },
    ] {
        assert_recovery_refused(&mut authority, input);
    }
    authority
        .apply(Input::SupervisorRotationPreviousRevoked {
            operation_id: id.into(),
            peer_id: id.into(),
            epoch: 0,
        })
        .expect("advance to rotation publish");
    assert_eq!(
        authority.state().supervisor_rotation_phase,
        Some(RotationPhase::NextPublishPending)
    );
    for input in [
        Input::SupervisorTrustEdgePublished {
            peer_id: id.into(),
            epoch: 0,
        },
        Input::SupervisorTrustEdgePublishFailed {
            peer_id: id.into(),
            epoch: 0,
            reason: "late feedback".into(),
        },
        Input::SupervisorRotationNextPublished {
            operation_id: "other".into(),
            peer_id: id.into(),
            epoch: 0,
        },
    ] {
        assert_recovery_refused(&mut authority, input);
    }
    authority
        .apply(Input::SupervisorRotationNextPublished {
            operation_id: id.into(),
            peer_id: id.into(),
            epoch: 0,
        })
        .expect("complete rotation");
    assert_eq!(
        authority
            .state()
            .supervisor_rotation_terminal_phases
            .get(id),
        Some(&RotationPhase::Completed)
    );
}

#[test]
fn pending_revoke_retry_respects_rotation_ownership() {
    use meerkat_machine_schema::catalog::dsl::meerkat_machine::{
        MeerkatMachineEffect as Effect, SupervisorBridgeCommandAdmissionResultKind as Admission,
        SupervisorBridgeCommandRejectionKind as Rejection, SupervisorCleanupCommandKind as Command,
    };

    for rotation in [true, false] {
        let mut authority = registered();
        authority
            .apply(if rotation {
                recovery("operation", RotationPhase::PreviousRevokePending, false)
            } else {
                Input::RecoverSupervisorRevocationPending {
                    name: "previous".into(),
                    peer_id: "previous-peer".into(),
                    address: "previous-address".into(),
                    signing_public_key: "previous-key".into(),
                    epoch: 0,
                }
            })
            .expect("recover pending remove");
        let before = authority.state().clone();
        let peer = "previous-peer";
        for (command_kind, target, epoch, sender, rejection) in [
            (
                Command::Revoke,
                peer,
                0,
                peer,
                rotation.then_some(Rejection::NotBound),
            ),
            (
                Command::Revoke,
                "other",
                0,
                peer,
                Some(Rejection::StaleSupervisor),
            ),
            (
                Command::Revoke,
                peer,
                1,
                peer,
                Some(Rejection::StaleSupervisor),
            ),
            (
                Command::Revoke,
                peer,
                0,
                "other",
                Some(Rejection::SenderMismatch),
            ),
            (Command::Observe, peer, 0, peer, Some(Rejection::NotBound)),
        ] {
            let decision = authority
                .apply(Input::ResolveSupervisorCleanupCommandAdmission {
                    command_kind,
                    supervisor_peer_id: target.into(),
                    supervisor_epoch: epoch,
                    sender_peer_id: Some(sender.into()),
                })
                .expect("typed cleanup decision");
            assert_eq!(
                decision.effects(),
                &[Effect::SupervisorBridgeCommandAdmissionResolved {
                    result: if rejection.is_some() {
                        Admission::Reject
                    } else {
                        Admission::ResumePendingRevoke
                    },
                    rejection,
                }]
            );
            assert_eq!(authority.state(), &before);
        }

        let generic = Input::RevokeSupervisor {
            peer_id: peer.into(),
            epoch: 0,
        };
        let specific = |id: &str| Input::ResumeSupervisorRotation {
            operation_id: id.into(),
        };
        assert_recovery_refused(&mut authority, specific("other"));
        let retry = if rotation {
            assert_recovery_refused(&mut authority, generic);
            specific("operation")
        } else {
            assert_recovery_refused(&mut authority, specific("operation"));
            generic
        };
        let transition = authority.apply(retry).expect("owner retries removal");
        assert_eq!(
            transition.effects(),
            &[Effect::RevokeSupervisorTrustEdge {
                local_endpoint: None,
                peer_id: peer.into(),
                epoch: 0,
            }]
        );
        assert_eq!(authority.state(), &before);
    }
}

#[test]
fn ordinary_pending_revoke_accepts_the_matching_trust_edge_receipt() {
    let mut authority = registered();
    authority
        .apply(Input::RecoverSupervisorRevocationPending {
            name: "previous".into(),
            peer_id: "peer".into(),
            address: "address".into(),
            signing_public_key: "key".into(),
            epoch: 1,
        })
        .expect("recover ordinary pending revoke");
    authority
        .apply(Input::SupervisorTrustEdgeRevoked {
            peer_id: "peer".into(),
            epoch: 1,
        })
        .expect("accept ordinary revoke receipt");
    let state = authority.state();
    assert_eq!(state.supervisor_revoke_pending_peer_id, None);
    assert_eq!(state.supervisor_revoked_peer_id.as_deref(), Some("peer"));
    assert_eq!(
        state.supervisor_revoked_signing_public_key.as_deref(),
        Some("key")
    );
    assert_eq!(state.supervisor_revoked_epoch, Some(1));
}

#[test]
fn supervisor_recovery_restores_one_current_record_and_independent_history() {
    let current = |id| {
        [
            Input::RecoverSupervisorBinding {
                name: "previous".into(),
                peer_id: "previous-peer".into(),
                address: "previous-address".into(),
                signing_public_key: "previous-key".into(),
                epoch: 0,
            },
            Input::RecoverSupervisorRevocationPending {
                name: "previous".into(),
                peer_id: "previous-peer".into(),
                address: "previous-address".into(),
                signing_public_key: "previous-key".into(),
                epoch: 0,
            },
            Input::RecoverRevokedSupervisorReceipt {
                peer_id: "previous-peer".into(),
                signing_public_key: "previous-key".into(),
                epoch: 0,
            },
            recovery(id, RotationPhase::PreviousRevokePending, false),
            recovery(id, RotationPhase::NextPublishPending, false),
            recovery(id, RotationPhase::Completed, false),
            recovery(id, RotationPhase::Rejected, false),
        ]
    };
    for first in current("current") {
        let mut authority = registered();
        authority.apply(first).expect("restore current record");
        for second in current("other") {
            assert_recovery_refused(&mut authority, second);
        }
        authority
            .apply(recovery("history", RotationPhase::Completed, true))
            .expect("history after current");
    }
    for second in current("current") {
        let mut authority = registered();
        authority
            .apply(recovery("history", RotationPhase::Rejected, true))
            .expect("independent history");
        authority.apply(second).expect("current after history");
    }
}

#[test]
fn supervisor_recovery_cannot_rewrite_a_retained_terminal_receipt() {
    for terminal in [RotationPhase::Rejected, RotationPhase::Completed] {
        let mut authority = registered();
        authority
            .apply(recovery("operation", terminal, true))
            .expect("history first");
        let other = if terminal == RotationPhase::Completed {
            RotationPhase::Rejected
        } else {
            RotationPhase::Completed
        };
        assert_recovery_refused(&mut authority, recovery("operation", other, false));
        macro_rules! mismatch {
            ($field:ident, $value:expr) => {{
                let mut input = recovery("operation", terminal, false);
                let Input::RecoverSupervisorRotationOperation { $field, .. } = &mut input else {
                    panic!("expected current rotation")
                };
                *$field = $value;
                assert_recovery_refused(&mut authority, input);
            }};
        }
        if terminal == RotationPhase::Rejected {
            mismatch!(rejection, Some(Rejection::OperationConflict));
        }
        mismatch!(previous_name, "changed".into());
        mismatch!(previous_peer_id, "changed".into());
        mismatch!(previous_address, "changed".into());
        mismatch!(previous_signing_public_key, "changed".into());
        mismatch!(previous_epoch, 1);
        mismatch!(next_name, "changed".into());
        mismatch!(next_peer_id, "changed".into());
        mismatch!(next_address, "changed".into());
        mismatch!(next_signing_public_key, "changed".into());
        mismatch!(next_epoch, 2);
        authority
            .apply(recovery("operation", terminal, false))
            .expect("identical current after history");
    }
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

#[test]
fn terminal_current_and_different_terminal_history_keep_their_own_receipts() {
    use meerkat_machine_schema::catalog::dsl::meerkat_machine::{
        MeerkatMachineEffect as Effect, SupervisorRotationSubmissionResultKind as Submission,
    };

    let mut cells = 0;
    for current_phase in [RotationPhase::Completed, RotationPhase::Rejected] {
        for older_phase in [RotationPhase::Completed, RotationPhase::Rejected] {
            for history_first in [false, true] {
                let receipt_input = |id: &str, phase, history| {
                    let mut input = recovery(id, phase, history);
                    match &mut input {
                        Input::RecoverSupervisorRotationOperation {
                            previous_name,
                            previous_peer_id,
                            previous_address,
                            previous_signing_public_key,
                            previous_epoch,
                            next_name,
                            next_peer_id,
                            next_address,
                            next_signing_public_key,
                            next_epoch,
                            ..
                        }
                        | Input::RecoverSupervisorRotationTerminalReceipt {
                            previous_name,
                            previous_peer_id,
                            previous_address,
                            previous_signing_public_key,
                            previous_epoch,
                            next_name,
                            next_peer_id,
                            next_address,
                            next_signing_public_key,
                            next_epoch,
                            ..
                        } => {
                            *previous_name = format!("{id}-previous");
                            *previous_peer_id = format!("{id}-previous-peer");
                            *previous_address = format!("{id}-previous-address");
                            *previous_signing_public_key = format!("{id}-previous-key");
                            *previous_epoch = if history { 0 } else { 2 };
                            *next_name = format!("{id}-next");
                            *next_peer_id = format!("{id}-next-peer");
                            *next_address = format!("{id}-next-address");
                            *next_signing_public_key = format!("{id}-next-key");
                            *next_epoch = if history { 1 } else { 3 };
                        }
                        _ => unreachable!(),
                    }
                    input
                };
                let current = receipt_input("current", current_phase, false);
                let older = receipt_input("older", older_phase, true);
                let mut authority = registered();
                for input in if history_first {
                    [older, current]
                } else {
                    [current, older]
                } {
                    authority
                        .apply(input)
                        .expect("distinct terminal receipts recover");
                }
                let before = authority.state().clone();
                assert_eq!(
                    before.supervisor_rotation_operation_id.as_deref(),
                    Some("current")
                );
                assert_eq!(before.supervisor_rotation_terminal_phases.len(), 2);
                assert_eq!(before.supervisor_rotation_phase, Some(current_phase));
                assert_eq!(
                    before.supervisor_rotation_rejection,
                    (current_phase == RotationPhase::Rejected).then_some(Rejection::InvalidTarget)
                );
                assert_eq!(
                    before.supervisor_rotation_previous_name.as_deref(),
                    Some("current-previous")
                );
                assert_eq!(
                    before.supervisor_rotation_previous_peer_id.as_deref(),
                    Some("current-previous-peer")
                );
                assert_eq!(
                    before.supervisor_rotation_previous_address.as_deref(),
                    Some("current-previous-address")
                );
                assert_eq!(
                    before
                        .supervisor_rotation_previous_signing_public_key
                        .as_deref(),
                    Some("current-previous-key")
                );
                assert_eq!(before.supervisor_rotation_previous_epoch, Some(2));
                assert_eq!(
                    before.supervisor_rotation_next_name.as_deref(),
                    Some("current-next")
                );
                assert_eq!(
                    before.supervisor_rotation_next_peer_id.as_deref(),
                    Some("current-next-peer")
                );
                assert_eq!(
                    before.supervisor_rotation_next_address.as_deref(),
                    Some("current-next-address")
                );
                assert_eq!(
                    before
                        .supervisor_rotation_next_signing_public_key
                        .as_deref(),
                    Some("current-next-key")
                );
                assert_eq!(before.supervisor_rotation_next_epoch, Some(3));
                let mut authority = Authority::recover_from_state(before.clone())
                    .expect("a terminal current receipt and other history form a valid full state");
                for (id, phase, previous_epoch, next_epoch) in [
                    ("current", current_phase, 2, 3),
                    ("older", older_phase, 0, 1),
                ] {
                    let rejected = phase == RotationPhase::Rejected;
                    let participant = if rejected { "previous" } else { "next" };
                    let rejection = rejected.then_some(Rejection::InvalidTarget);
                    let observed = authority
                        .apply(Input::ObserveSupervisorRotation {
                            operation_id: id.into(),
                            observer_peer_id: Some(format!("{id}-{participant}-peer")),
                            observer_signing_public_key: Some(format!("{id}-{participant}-key")),
                            observer_epoch: if rejected { previous_epoch } else { next_epoch },
                        })
                        .expect("each receipt's own terminal authority may observe it");
                    assert_eq!(
                        observed.effects(),
                        &[Effect::SupervisorRotationObservationResolved {
                            operation_id: id.into(),
                            status: if rejected {
                                Observation::Rejected
                            } else {
                                Observation::Completed
                            },
                            rejection,
                            previous_name: Some(format!("{id}-previous")),
                            previous_peer_id: Some(format!("{id}-previous-peer")),
                            previous_address: Some(format!("{id}-previous-address")),
                            previous_signing_public_key: Some(format!("{id}-previous-key")),
                            previous_epoch: Some(previous_epoch),
                            next_name: Some(format!("{id}-next")),
                            next_peer_id: Some(format!("{id}-next-peer")),
                            next_address: Some(format!("{id}-next-address")),
                            next_signing_public_key: Some(format!("{id}-next-key")),
                            next_epoch: Some(next_epoch),
                        }]
                    );
                    let replay = authority
                        .apply(Input::SubmitSupervisorRotation {
                            operation_id: id.into(),
                            next_name: format!("{id}-next"),
                            next_peer_id: format!("{id}-next-peer"),
                            next_address: format!("{id}-next-address"),
                            next_signing_public_key: format!("{id}-next-key"),
                            next_epoch,
                            preflight_rejection: None,
                            sender_peer_id: Some(format!("{id}-{participant}-peer")),
                            sender_signing_public_key: Some(format!("{id}-{participant}-key")),
                        })
                        .expect("each operation replays its own terminal receipt");
                    assert_eq!(
                        replay.effects(),
                        &[Effect::SupervisorRotationSubmissionResolved {
                            operation_id: id.into(),
                            result: Submission::ExistingTerminal,
                            rejection,
                            previous_name: Some(format!("{id}-previous")),
                            previous_peer_id: Some(format!("{id}-previous-peer")),
                            previous_address: Some(format!("{id}-previous-address")),
                            previous_signing_public_key: Some(format!("{id}-previous-key")),
                            previous_epoch: Some(previous_epoch),
                        }]
                    );
                    assert_eq!(
                        authority.state(),
                        &before,
                        "observation and replay do not mutate either receipt"
                    );
                }
                cells += 1;
            }
        }
    }
    assert_eq!(cells, 8);
}
