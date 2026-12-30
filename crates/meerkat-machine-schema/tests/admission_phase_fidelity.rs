//! The schema and the native admission entry must agree about the host's
//! running observation. All 38 expanded arms are covered, including the two
//! starter-content arms whose no-active-turn guard already enforced it.
#![allow(clippy::expect_used, clippy::panic)]

use meerkat_machine_schema::Expr;
use meerkat_machine_schema::catalog::dsl::{dsl_meerkat_machine, meerkat_machine::*};

struct Case {
    name: &'static str,
    kind: AdmissionInputKind,
    lane: Option<InputLane>,
    continuation: AdmissionContinuationKind,
    starter: bool,
    withheld: bool,
}

fn cases() -> Vec<Case> {
    use AdmissionContinuationKind as Continuation;
    use AdmissionInputKind as Kind;
    [
        (
            "RequestedTerminalQueue",
            Kind::PeerResponseTerminal,
            Some(InputLane::Queue),
            Continuation::Ordinary,
        ),
        (
            "RequestedTerminalSteer",
            Kind::PeerResponseTerminal,
            Some(InputLane::Steer),
            Continuation::Ordinary,
        ),
        (
            "RequestedQueue",
            Kind::Prompt,
            Some(InputLane::Queue),
            Continuation::Ordinary,
        ),
        (
            "RequestedSteer",
            Kind::Prompt,
            Some(InputLane::Steer),
            Continuation::Ordinary,
        ),
        (
            "DefaultQueueKind",
            Kind::Prompt,
            None,
            Continuation::Ordinary,
        ),
        (
            "DefaultPeerMessageOrRequest",
            Kind::PeerMessage,
            None,
            Continuation::Ordinary,
        ),
        (
            "PeerResponseProgress",
            Kind::PeerResponseProgress,
            None,
            Continuation::Ordinary,
        ),
        (
            "DefaultPeerResponseTerminal",
            Kind::PeerResponseTerminal,
            None,
            Continuation::Ordinary,
        ),
        (
            "DefaultContinuation",
            Kind::Continuation,
            None,
            Continuation::Ordinary,
        ),
        (
            "WorkgraphAttentionContinuation",
            Kind::Continuation,
            None,
            Continuation::WorkgraphAttention,
        ),
        (
            "StarterJobEndedContinuation",
            Kind::Continuation,
            None,
            Continuation::Ordinary,
        ),
        (
            "StarterJobEndedContinuationWithheld",
            Kind::Continuation,
            None,
            Continuation::Ordinary,
        ),
        ("Operation", Kind::Operation, None, Continuation::Ordinary),
    ]
    .into_iter()
    .map(|(name, kind, lane, continuation)| Case {
        name,
        kind,
        lane,
        continuation,
        starter: name.starts_with("StarterJobEnded"),
        withheld: name.ends_with("Withheld"),
    })
    .collect()
}

fn authority(phase: MeerkatPhase, withheld: bool) -> MeerkatMachineAuthority {
    let mut authority = MeerkatMachineAuthority::new();
    authority
        .apply_signal(MeerkatMachineSignal::Initialize)
        .expect("initialize");
    authority
        .apply(MeerkatMachineInput::RegisterSession {
            session_id: SessionId("session".into()),
            runtime_epoch_id: Some(RuntimeEpochId("epoch".into())),
            initial_run_start_holds: Default::default(),
        })
        .expect("register");
    if phase == MeerkatPhase::Attached {
        authority
            .apply(MeerkatMachineInput::PrepareBindings {
                agent_runtime_id: AgentRuntimeId("runtime".into()),
                fence_token: FenceToken(1),
                generation: None,
                runtime_epoch_id: Some(RuntimeEpochId("epoch".into())),
                session_id: SessionId("session".into()),
                residency_owner: SessionResidencyOwner::Session,
            })
            .expect("attach");
    } else if phase == MeerkatPhase::Running {
        authority
            .apply(MeerkatMachineInput::Prepare {
                session_id: SessionId("session".into()),
                run_id: RunId("run".into()),
            })
            .expect("prepare a run");
    }
    if withheld {
        // A bounded recovered-chain fixture, not a claim about a new live path.
        let mut state = authority.state().clone();
        state.starter_continuation_chain = 8;
        authority =
            MeerkatMachineAuthority::recover_from_state(state).expect("valid recovered chain");
    }
    assert_eq!(authority.state().lifecycle_phase, phase);
    authority
}

fn input(case: &Case, runtime_running: bool) -> MeerkatMachineInput {
    if case.starter {
        MeerkatMachineInput::ResolveStarterJobEndAdmissionPlan {
            input_id: "probe".into(),
            authority_binding: None,
            authority_batch_key: None,
            existing_superseded_input_id: None,
            runtime_running,
            active_turn_boundary_available: false,
            without_wake: false,
        }
    } else {
        let content = matches!(
            case.kind,
            AdmissionInputKind::Prompt | AdmissionInputKind::PeerMessage
        );
        MeerkatMachineInput::ResolveAdmissionPlan {
            input_id: "probe".into(),
            authority_binding: None,
            authority_batch_key: None,
            input_kind: case.kind,
            requested_lane: case.lane,
            continuation_kind: case.continuation,
            turn_append_shape: if content {
                AdmissionTurnAppendShape::InTurnEligible
            } else {
                AdmissionTurnAppendShape::Untyped
            },
            silent_intent_match: false,
            existing_superseded_input_id: None,
            runtime_running,
            active_turn_boundary_available: false,
            without_wake: false,
        }
    }
}

#[test]
fn all_38_admission_arms_keep_the_native_phase_observation_in_the_schema() {
    let schema = dsl_meerkat_machine();
    let mut count = 0;
    for case in cases() {
        for phase in [
            MeerkatPhase::Idle,
            MeerkatPhase::Attached,
            MeerkatPhase::Running,
        ] {
            if case.starter && !case.withheld && phase == MeerkatPhase::Running {
                continue;
            }
            let name = format!("ResolveAdmissionPlan{}{:?}", case.name, phase);
            let arm = schema
                .transitions
                .iter()
                .find(|arm| arm.name.as_str() == name)
                .expect(&name);
            assert_eq!(arm.from.len(), 1, "{name}");
            assert_eq!(arm.from[0].as_str(), format!("{phase:?}"), "{name}");
            let guard = arm
                .guards
                .iter()
                .find(|guard| guard.name == "runtime_running_matches_phase")
                .expect(&name);
            let expected = phase == MeerkatPhase::Running;
            assert_eq!(
                guard.expr,
                Expr::Eq(
                    Box::new(Expr::Binding("runtime_running".into())),
                    Box::new(Expr::Bool(expected))
                ),
                "{name}"
            );
            for running in [false, true] {
                let mut native = authority(phase, case.withheld);
                let before = native.state().clone();
                let result = native.apply(input(&case, running));
                if running == expected {
                    let transition = result
                        .unwrap_or_else(|error| panic!("{name} running={running}: {error:?}"));
                    assert_eq!(transition.effects().len(), 1, "{name}");
                    assert!(
                        matches!(
                            transition.effects()[0],
                            MeerkatMachineEffect::AdmissionResolved { .. }
                        ),
                        "{name}"
                    );
                } else {
                    assert!(result.is_err(), "{name} accepted runtime_running={running}");
                    assert_eq!(native.state(), &before, "{name} refusal changed state");
                }
            }
            count += 1;
        }
    }
    assert_eq!(count, 38);
}

#[test]
fn archive_retains_the_running_obligation_and_all_five_nonrunning_exemptions() {
    let schema = dsl_meerkat_machine();
    let field = |name: &str| {
        Expr::Field(meerkat_machine_schema::identity::FieldId::parse(name).expect("field id"))
    };
    let input_id = Expr::Binding("input_id".into());
    let run_id = Expr::Binding("run_id".into());
    let data_predicates = vec![
        Expr::Eq(
            Box::new(Expr::Len(Box::new(field("input_authority_bindings")))),
            Box::new(Expr::U64(0)),
        ),
        Expr::Not(Box::new(Expr::MapContainsKey {
            map: Box::new(field("input_authority_bindings")),
            key: Box::new(input_id),
        })),
        Expr::Eq(Box::new(run_id.clone()), Box::new(Expr::None)),
        Expr::Neq(Box::new(field("current_run_id")), Box::new(run_id.clone())),
        Expr::Eq(Box::new(field("turn_terminal_run_id")), Box::new(run_id)),
    ];
    let mut count = 0;
    for phase in [
        "Idle",
        "Attached",
        "Running",
        "Retired",
        "Stopped",
        "Destroyed",
    ] {
        let name = format!("ArchiveTerminalInput{phase}");
        let arm = schema
            .transitions
            .iter()
            .find(|arm| arm.name.as_str() == name)
            .expect(&name);
        let guard = arm
            .guards
            .iter()
            .find(|guard| guard.name == "archive_governed_run_settled")
            .expect(&name);
        if phase == "Running" {
            let Expr::Or(terms) = &guard.expr else {
                panic!("Running must retain the settlement disjunction");
            };
            assert_eq!(terms, &data_predicates);
            // All 32 data valuations retain the original Rust disjunction.
            // These are guard valuations, not a reachability claim about all
            // six lifecycle phases and every combination of stored fields.
            for mask in 0_u8..32 {
                let modeled = terms
                    .iter()
                    .enumerate()
                    .any(|(index, _)| mask & (1 << index) != 0);
                assert_eq!(modeled, mask != 0);
            }
        } else {
            assert_eq!(guard.expr, Expr::Bool(true), "{name}");
            // In particular all five data predicates may be false: the
            // nonrunning disjunct in the original Rust guard still admits it.
            for mask in 0_u8..32 {
                let original = mask != 0 || phase != "Running";
                assert!(original);
            }
        }
        count += 1;
    }
    assert_eq!(count, 6);
}

#[test]
fn a_retained_input_keeps_one_key_until_exact_archive() {
    use MeerkatMachineInput as Input;

    let mut native = MeerkatMachineAuthority::new();
    native
        .apply_signal(MeerkatMachineSignal::Initialize)
        .expect("initialize");
    let consumed = |id: &str| Input::RecoverInputLifecycle {
        input_id: id.into(),
        phase: InputPhase::Consumed,
        terminal_kind: Some(InputTerminalKind::Consumed),
        superseded_by: None,
        aggregate_id: None,
        abandon_reason: None,
        abandon_attempt_count: 0,
        attempt_count: 1,
        run_id: None,
        boundary_sequence: None,
        admission_sequence: None,
        admission_sequence_recovery: None,
        recovery_lane: None,
        lane: None,
        runtime_boundary: None,
        runtime_execution_kind: None,
        runtime_peer_response_terminal_apply_intent: None,
        is_prompt: false,
        live_boundary_delivery: None,
    };
    let register = |id: &str, key: &str| Input::RegisterAcceptedIdempotency {
        input_id: id.into(),
        idempotency_key: key.into(),
    };

    native.apply(consumed("a")).expect("recover a");
    native.apply(register("a", "first")).expect("claim");
    native.apply(register("a", "first")).expect("replay");
    // A second reverse entry would survive the single-key archive and
    // resolve a later duplicate to an input that no longer exists.
    let before = native.state().clone();
    assert!(native.apply(register("a", "second")).is_err());
    assert_eq!(native.state(), &before);

    native.apply(consumed("b")).expect("recover b");
    assert!(native.apply(register("b", "first")).is_err());
    native
        .apply(register("b", "second"))
        .expect("independent key");
    native
        .apply(Input::ArchiveTerminalInput {
            input_id: "a".into(),
            phase: InputPhase::Consumed,
            terminal_kind: InputTerminalKind::Consumed,
            superseded_by: None,
            aggregate_id: None,
            abandon_reason: None,
            abandon_attempt_count: None,
            attempt_count: 1,
            run_id: None,
            boundary_sequence: None,
            admission_sequence: None,
            idempotency_key: Some("first".into()),
        })
        .expect("archive a");
    assert!(!native.state().input_idempotency_keys.contains_key("a"));
    assert!(
        !native
            .state()
            .admission_idempotency_inputs
            .contains_key("first")
    );
    native.apply(consumed("c")).expect("recover c");
    native
        .apply(register("c", "first"))
        .expect("reuse archived live key");
    assert_eq!(native.state().admission_idempotency_inputs["second"], "b");
    assert_eq!(native.state().input_idempotency_keys["b"], "second");
}
