//! Behavioral controls for finite-switch approval/scoped-conflict priority.
//!
//! Exercise the native authority used by the runtime. Approval refusals retain
//! their original source-order precedence, now made explicit by the scoped
//! conflict guards. Every denial checks the full post-state and ordered effects.
//! The baseline-free recovery boundary is deliberately constructed; all other
//! scenarios reach their starting state through native transitions.

#![allow(clippy::expect_used)]

use meerkat_machine_schema::catalog::dsl::meerkat_machine::{
    AgentRuntimeId, FenceToken, Generation, MeerkatMachineAuthority as Authority,
    MeerkatMachineEffect as Effect, MeerkatMachineInput as Input, MeerkatMachineMutator as Mutator,
    MeerkatMachineSignal as Signal, MeerkatPhase as Phase, RoutingApprovalParentKind,
    RoutingApprovalPhase, RoutingDenialReason as Denial, RoutingSwitchApprovalReason as Reason,
    RoutingSwitchTurnTerminal, RunId, SessionId, SessionResidencyOwner,
    TargetReasoningEffortVerdict,
};

#[derive(Clone, Copy, Debug)]
enum Scope {
    Pending,
    Turn,
    Operation,
}

const PHASES: [Phase; 3] = [Phase::Idle, Phase::Attached, Phase::Running];
const SCOPES: [Scope; 3] = [Scope::Pending, Scope::Turn, Scope::Operation];

fn request(
    id: &str,
    required: bool,
    available: bool,
    denied: bool,
    reason: Option<Reason>,
) -> Input {
    Input::RequestFiniteSwitchTurn {
        request_id: id.into(),
        target_model: "target".into(),
        turns: 2,
        target_realtime_capable: false,
        requires_approval: required,
        approval_available: available,
        approval_denied: denied,
        approval_reason: reason,
        realtime_detach_allowed: false,
        target_carries_transcript: true,
        target_reasoning_effort: Some(TargetReasoningEffortVerdict::NoHeldEffort),
        inspected_current_identity: None,
    }
}

/// Every scoped state here is reached by native transitions. `active` is
/// deliberately distinct from the request under test: retrying a pending id
/// has a separate admission rule and must not accidentally supply the witness.
fn seeded(phase: Phase, scope: Option<Scope>) -> Authority {
    let mut authority = Authority::new();
    authority
        .apply_signal(Signal::Initialize)
        .expect("initialize");
    authority
        .apply(Input::RegisterSession {
            session_id: SessionId("session".into()),
            runtime_epoch_id: None,
            initial_run_start_holds: Default::default(),
        })
        .expect("register");
    authority
        .apply(Input::SetModelRoutingBaseline {
            baseline_model: "baseline".into(),
            realtime_capable: false,
        })
        .expect("baseline");
    match scope {
        Some(Scope::Pending | Scope::Turn) => {
            authority
                .apply(request("active", false, true, false, None))
                .expect("stage existing switch");
            if matches!(scope, Some(Scope::Turn)) {
                authority
                    .apply(Input::AdmitModelRoutingAssistantTurn)
                    .expect("activate existing finite override");
            }
        }
        Some(Scope::Operation) => {
            authority
                .apply(Input::BeginImageOperation {
                    operation_id: "active".into(),
                    target_model: "image".into(),
                    target_realtime_capable: false,
                    requires_approval: false,
                    approval_available: true,
                    approval_denied: false,
                    approval_reason: None,
                    realtime_detach_allowed: false,
                    requires_scoped_override: true,
                })
                .expect("begin existing image operation");
            authority
                .apply(Input::ActivateImageOperationOverride {
                    operation_id: "active".into(),
                    target_model: "image".into(),
                    target_realtime_capable: false,
                })
                .expect("activate existing operation override");
        }
        None => {}
    }
    if phase != Phase::Idle {
        authority
            .apply(Input::PrepareBindings {
                agent_runtime_id: AgentRuntimeId("runtime".into()),
                fence_token: FenceToken(1),
                generation: Some(Generation(1)),
                runtime_epoch_id: None,
                session_id: SessionId("session".into()),
                residency_owner: SessionResidencyOwner::Session,
            })
            .expect("attach");
    }
    if phase == Phase::Running {
        authority
            .apply(Input::Prepare {
                session_id: SessionId("session".into()),
                run_id: RunId("run".into()),
            })
            .expect("prepare run");
    }
    assert_eq!(authority.state().phase(), phase);
    authority
}

fn assert_denial(authority: &mut Authority, input: Input, reason: Denial) {
    let mut expected = authority.state().clone();
    expected
        .model_routing_switch_terminal
        .insert("probe".into(), RoutingSwitchTurnTerminal::Denied);
    expected
        .model_routing_switch_denials
        .insert("probe".into(), reason);
    let mut effects = vec![Effect::SwitchTurnDenied {
        request_id: "probe".into(),
        reason,
    }];
    if reason == Denial::DeniedDuringApproval {
        expected
            .model_routing_approval_phases
            .insert("probe".into(), RoutingApprovalPhase::Denied);
        expected
            .model_routing_approval_parent_kind
            .insert("probe".into(), RoutingApprovalParentKind::SwitchTurn);
        expected
            .model_routing_switch_approval_reasons
            .insert("probe".into(), Reason::SafetyHold);
        effects.push(Effect::ModelRoutingApprovalTerminalized {
            approval_id: "probe".into(),
            phase: RoutingApprovalPhase::Denied,
        });
    }
    let outcome = authority.apply(input).expect("native denial");
    assert_eq!(outcome.effects(), effects);
    // Pin the entire post-state: the original scope, pending request, run and
    // phase survive, and a scoped conflict must not mint an approval record.
    assert_eq!(authority.state(), &expected);
}

fn unavailable_priority(phase: Phase) {
    for scope in SCOPES {
        for denied in [false, true] {
            for reason in [None, Some(Reason::SafetyHold)] {
                assert_denial(
                    &mut seeded(phase, Some(scope)),
                    request("probe", true, false, denied, reason),
                    Denial::ApprovalRequiredButUnavailable,
                );
            }
        }
    }
}

fn denied_priority(phase: Phase) {
    for scope in SCOPES {
        assert_denial(
            &mut seeded(phase, Some(scope)),
            request("probe", true, true, true, Some(Reason::SafetyHold)),
            Denial::DeniedDuringApproval,
        );
    }
}

#[test]
fn unavailable_precedes_scoped_conflict_idle() {
    unavailable_priority(Phase::Idle);
}

#[test]
fn unavailable_precedes_scoped_conflict_attached() {
    unavailable_priority(Phase::Attached);
}

#[test]
fn unavailable_precedes_scoped_conflict_running() {
    unavailable_priority(Phase::Running);
}

#[test]
fn denied_precedes_scoped_conflict_idle() {
    denied_priority(Phase::Idle);
}

#[test]
fn denied_precedes_scoped_conflict_attached() {
    denied_priority(Phase::Attached);
}

#[test]
fn denied_precedes_scoped_conflict_running() {
    denied_priority(Phase::Running);
}

#[test]
fn denied_without_reason_still_reports_scoped_conflict() {
    for phase in PHASES {
        for scope in SCOPES {
            assert_denial(
                &mut seeded(phase, Some(scope)),
                request("probe", true, true, true, None),
                Denial::ScopedOverrideConflict,
            );
        }
    }
}

#[test]
fn unavailable_without_baseline_still_reports_scoped_conflict() {
    for phase in PHASES {
        for scope in SCOPES {
            // No live transition clears a baseline. This is a deliberately
            // stronger boundary control, not a claim of transition reachability.
            let mut state = seeded(phase, Some(scope)).state().clone();
            state.model_routing_baseline_model = None;
            state.model_routing_baseline_realtime = None;
            let mut authority = Authority::recover_from_state(state)
                .expect("baseline-free scoped state passes the recovery invariants");
            assert_denial(
                &mut authority,
                request("probe", true, false, false, None),
                Denial::ScopedOverrideConflict,
            );
        }
    }
}

#[test]
fn scoped_conflict_survives_when_approval_is_not_a_refusal() {
    for phase in PHASES {
        for scope in SCOPES {
            for (required, available, denied) in [
                (false, false, false),
                (false, false, true),
                (false, true, false),
                (false, true, true),
                (true, true, false),
            ] {
                assert_denial(
                    &mut seeded(phase, Some(scope)),
                    request(
                        "probe",
                        required,
                        available,
                        denied,
                        Some(Reason::SafetyHold),
                    ),
                    Denial::ScopedOverrideConflict,
                );
            }
        }
    }
}

#[test]
fn accepted_finite_switch_without_scope_stages_requested_turns() {
    for phase in PHASES {
        for required in [false, true] {
            let mut authority = seeded(phase, None);
            let outcome = authority
                .apply(request("probe", required, true, false, None))
                .expect("accepted finite switch");
            assert!(outcome.effects().is_empty());
            let state = authority.state();
            assert_eq!(state.phase(), phase);
            assert_eq!(
                state.model_routing_pending_switch_request_id.as_deref(),
                Some("probe")
            );
            assert_eq!(
                state.model_routing_pending_switch_target_model.as_deref(),
                Some("target")
            );
            assert_eq!(state.model_routing_pending_switch_turns, Some(2));
            assert!(!state.model_routing_switch_denials.contains_key("probe"));
            assert_eq!(
                state.model_routing_approval_phases.get("probe"),
                required.then_some(&RoutingApprovalPhase::Approved),
            );
        }
    }
}
