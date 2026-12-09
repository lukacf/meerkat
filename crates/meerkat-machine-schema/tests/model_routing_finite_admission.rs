//! Finite admission's recovery boundary in the actual generated authority.
//!
//! A pending finite switch excludes an active finite override. A pending
//! until-changed switch has no turn count, so it may coexist with that override
//! while the shell performs its persistent reconfigure. These rows deliberately
//! do not require a stronger option-shape or pending/active exclusion policy.

#![allow(clippy::expect_used, clippy::panic)]

use meerkat_machine_schema::catalog::dsl::meerkat_machine::{
    AgentRuntimeId, FenceToken, Generation, MeerkatMachineAuthority as Authority,
    MeerkatMachineEffect as Effect, MeerkatMachineInput as Input, MeerkatMachineMutator as Mutator,
    MeerkatMachineSignal as Signal, MeerkatMachineTransition as Transition,
    MeerkatMachineTransitionError as Error, MeerkatPhase as Phase, RoutingSwitchTurnTerminal,
    RunId, SessionId, SessionResidencyOwner, TargetReasoningEffortVerdict,
};

const INVARIANT: &str = "finite_pending_switch_excludes_active_turn";
const PHASES: [Phase; 3] = [Phase::Idle, Phase::Attached, Phase::Running];

fn apply(authority: &mut Authority, input: Input) -> Transition {
    Mutator::apply(authority, input).expect("the generated authority accepts this input")
}

/// Reach all three phases through production inputs; never edit lifecycle facts.
fn authority_in(phase: Phase) -> Authority {
    let mut authority = Authority::new();
    authority
        .apply_signal(Signal::Initialize)
        .expect("initialize");
    apply(
        &mut authority,
        Input::RegisterSession {
            session_id: SessionId("session".into()),
            runtime_epoch_id: None,
            initial_run_start_holds: Default::default(),
        },
    );
    if phase != Phase::Idle {
        apply(
            &mut authority,
            Input::PrepareBindings {
                agent_runtime_id: AgentRuntimeId("runtime".into()),
                fence_token: FenceToken(1),
                generation: Some(Generation(1)),
                runtime_epoch_id: None,
                session_id: SessionId("session".into()),
                residency_owner: SessionResidencyOwner::Session,
            },
        );
    }
    if phase == Phase::Running {
        apply(
            &mut authority,
            Input::Prepare {
                session_id: SessionId("session".into()),
                run_id: RunId("run".into()),
            },
        );
    }
    apply(
        &mut authority,
        Input::SetModelRoutingBaseline {
            baseline_model: "baseline".into(),
            realtime_capable: false,
        },
    );
    assert_eq!(authority.state().lifecycle_phase, phase);
    authority
}

fn finite(request: &str, turns: u64) -> Input {
    Input::RequestFiniteSwitchTurn {
        request_id: request.into(),
        target_model: "finite-target".into(),
        turns,
        target_realtime_capable: false,
        requires_approval: false,
        approval_available: false,
        approval_denied: false,
        approval_reason: None,
        realtime_detach_allowed: false,
        target_carries_transcript: true,
        target_reasoning_effort: Some(TargetReasoningEffortVerdict::NoHeldEffort),
        inspected_current_identity: None,
    }
}

fn until_changed() -> Input {
    Input::RequestUntilChangedSwitchTurn {
        request_id: "persistent".into(),
        target_model: "persistent-target".into(),
        target_realtime_capable: false,
        requires_approval: false,
        approval_available: false,
        approval_denied: false,
        approval_reason: None,
        realtime_detach_allowed: false,
        target_carries_transcript: true,
        target_reasoning_effort: Some(TargetReasoningEffortVerdict::NoHeldEffort),
        inspected_current_identity: None,
    }
}

fn recovered(authority: &Authority) -> Authority {
    Authority::recover_from_state(authority.state().clone()).expect("reachable state recovers")
}

fn active(phase: Phase, turns: u64) -> Authority {
    let mut authority = authority_in(phase);
    apply(&mut authority, finite("finite", turns));
    apply(&mut authority, Input::AdmitModelRoutingAssistantTurn);
    authority
}

#[test]
fn finite_staging_activation_decrement_and_restoration_recover_in_each_phase() {
    for phase in PHASES {
        for turns in [1, 2] {
            let mut authority = authority_in(phase);
            let initial = authority.state();
            assert_eq!(initial.model_routing_pending_switch_request_id, None);
            assert_eq!(initial.model_routing_pending_switch_turns, None);
            assert_eq!(initial.model_routing_turn_override_id, None);
            assert_eq!(initial.model_routing_turn_remaining_turns, None);
            apply(&mut authority, finite("finite", turns));
            assert_eq!(
                authority
                    .state()
                    .model_routing_pending_switch_request_id
                    .as_deref(),
                Some("finite")
            );
            assert_eq!(
                authority.state().model_routing_pending_switch_turns,
                Some(turns)
            );
            assert_eq!(authority.state().model_routing_turn_override_id, None);
            authority = recovered(&authority);
            let activation = apply(&mut authority, Input::AdmitModelRoutingAssistantTurn);
            assert!(activation.effects().iter().any(|effect| matches!(effect,
                Effect::SwitchTurnFiniteOverrideActivated { request_id, turns_remaining, .. }
                if request_id == "finite" && *turns_remaining == turns)));
            assert_eq!(
                authority.state().model_routing_pending_switch_request_id,
                None
            );
            assert_eq!(authority.state().model_routing_pending_switch_turns, None);
            for remaining in (1..=turns).rev() {
                authority = recovered(&authority);
                assert_eq!(
                    authority.state().model_routing_turn_remaining_turns,
                    Some(remaining)
                );
                let transition = apply(&mut authority, Input::AdmitModelRoutingAssistantTurn);
                assert_eq!(authority.state().lifecycle_phase, phase);
                if remaining > 1 {
                    assert_eq!(
                        authority.state().model_routing_turn_override_id.as_deref(),
                        Some("finite")
                    );
                    assert_eq!(
                        authority.state().model_routing_turn_remaining_turns,
                        Some(remaining - 1)
                    );
                    assert_eq!(
                        authority
                            .state()
                            .model_routing_switch_terminal
                            .get("finite"),
                        None
                    );
                    assert!(transition.effects().is_empty());
                } else {
                    assert_eq!(authority.state().model_routing_turn_override_id, None);
                    assert_eq!(authority.state().model_routing_turn_remaining_turns, None);
                    assert_eq!(
                        authority
                            .state()
                            .model_routing_switch_terminal
                            .get("finite"),
                        Some(&RoutingSwitchTurnTerminal::ConsumedAndRestored)
                    );
                    assert!(transition.effects().iter().any(|effect| matches!(effect,
                        Effect::SwitchTurnFiniteOverrideRestored { request_id } if request_id == "finite")));
                }
            }
            recovered(&authority);
        }
    }
}

#[test]
fn until_changed_pending_recovers_while_finite_turns_decrement_and_restore() {
    for phase in PHASES {
        for turns in [1, 2] {
            for complete in [false, true] {
                let mut authority = active(phase, turns);
                apply(&mut authority, until_changed());
                // This reachable state refutes the stronger pending-id/active-id exclusion.
                assert_eq!(
                    authority
                        .state()
                        .model_routing_pending_switch_request_id
                        .as_deref(),
                    Some("persistent")
                );
                assert_eq!(authority.state().model_routing_pending_switch_turns, None);
                assert_eq!(
                    authority.state().model_routing_turn_override_id.as_deref(),
                    Some("finite")
                );
                for remaining in (1..=turns).rev() {
                    authority = recovered(&authority);
                    apply(&mut authority, Input::AdmitModelRoutingAssistantTurn);
                    assert_eq!(authority.state().lifecycle_phase, phase);
                    assert_eq!(
                        authority
                            .state()
                            .model_routing_pending_switch_request_id
                            .as_deref(),
                        Some("persistent")
                    );
                    assert_eq!(authority.state().model_routing_pending_switch_turns, None);
                    assert_eq!(
                        authority.state().model_routing_turn_remaining_turns,
                        (remaining > 1).then_some(remaining - 1)
                    );
                }
                assert_eq!(
                    authority
                        .state()
                        .model_routing_switch_terminal
                        .get("finite"),
                    Some(&RoutingSwitchTurnTerminal::ConsumedAndRestored)
                );
                apply(
                    &mut authority,
                    if complete {
                        Input::CompleteUntilChangedSwitchTurnReconfigure {
                            request_id: "persistent".into(),
                        }
                    } else {
                        Input::AbortUntilChangedSwitchTurnReconfigure {
                            request_id: "persistent".into(),
                        }
                    },
                );
                assert_eq!(
                    authority.state().model_routing_pending_switch_request_id,
                    None
                );
                assert_eq!(
                    authority.state().model_routing_baseline_model.as_deref(),
                    Some(if complete {
                        "persistent-target"
                    } else {
                        "baseline"
                    })
                );
                assert_eq!(
                    authority
                        .state()
                        .model_routing_switch_terminal
                        .get("persistent"),
                    complete.then_some(&RoutingSwitchTurnTerminal::PersistentReconfigureApplied)
                );
                recovered(&authority);
            }
        }
    }
}

#[test]
fn overlapping_finite_recovery_is_rejected_by_the_declared_invariant() {
    let mut accepted = Vec::new();
    for phase in PHASES {
        for remaining in [1, 2] {
            let mut staged = authority_in(phase);
            apply(&mut staged, finite("next-finite", 2));
            let mut overlap = active(phase, remaining).state().clone();
            let pending = staged.state();
            overlap.model_routing_pending_switch_request_id =
                pending.model_routing_pending_switch_request_id.clone();
            overlap.model_routing_pending_switch_target_model =
                pending.model_routing_pending_switch_target_model.clone();
            overlap.model_routing_pending_switch_realtime =
                pending.model_routing_pending_switch_realtime;
            overlap.model_routing_pending_switch_turns = pending.model_routing_pending_switch_turns;
            overlap.model_routing_pending_switch_phase = pending.model_routing_pending_switch_phase;
            match Authority::recover_from_state(overlap) {
                Err(Error::RecoveredStateInvariantRejected {
                    phase: rejected_phase,
                    invariant,
                }) => {
                    assert_eq!(rejected_phase, phase);
                    assert_eq!(invariant, INVARIANT, "{phase:?}, remaining={remaining}");
                }
                Err(other) => {
                    panic!("wrong rejection for {phase:?}, remaining={remaining}: {other:?}")
                }
                Ok(_) => accepted.push(format!("{phase:?}, remaining={remaining}")),
            }
        }
    }
    assert!(
        accepted.is_empty(),
        "finite overlaps recovered: {accepted:?}"
    );
}

#[test]
fn recovery_excludes_only_the_three_present_fields_not_a_stronger_shape_policy() {
    for phase in PHASES {
        for mask in 0u8..8 {
            let mut state = authority_in(phase).state().clone();
            state.model_routing_pending_switch_request_id =
                (mask & 1 != 0).then(|| "pending".into());
            state.model_routing_pending_switch_turns = (mask & 2 != 0).then_some(2);
            state.model_routing_turn_override_id = (mask & 4 != 0).then(|| "active".into());
            state.model_routing_turn_remaining_turns = Some(2);
            match Authority::recover_from_state(state) {
                Ok(_) => assert_ne!(mask, 7, "overlap accepted in {phase:?}"),
                Err(Error::RecoveredStateInvariantRejected {
                    phase: rejected_phase,
                    invariant,
                }) => {
                    assert_eq!(rejected_phase, phase);
                    assert_eq!(
                        mask, 7,
                        "stronger recovery policy in {phase:?}: {invariant}"
                    );
                    assert_eq!(invariant, INVARIANT);
                }
                Err(other) => {
                    panic!("unexpected recovery error in {phase:?}, mask={mask}: {other:?}")
                }
            }
        }
    }
}
