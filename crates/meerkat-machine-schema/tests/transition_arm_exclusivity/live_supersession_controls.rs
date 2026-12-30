use super::*;

const TERMINAL_INVARIANT: &str = "live_delegation_terminal_is_worker_bound";

const EXCLUSION: &str = "cancellation_not_selected";

fn without_guard(arm: &TransitionSchema, name: &str) -> TransitionSchema {
    let mut changed = arm.clone();
    changed.guards.retain(|guard| guard.name != name);
    assert_eq!(
        changed.guards.len() + 1,
        arm.guards.len(),
        "{} {name}",
        arm.name
    );
    changed
}

fn terminal_invariant_refutes(
    schema: &MachineSchema,
    original_terminal: &TransitionSchema,
    conflict: &[Expr],
) -> bool {
    let checker = Refuter {
        helpers: &schema.helpers,
    };
    let Some(invariant) = schema
        .invariants
        .iter()
        .find(|i| i.name == TERMINAL_INVARIANT)
    else {
        return false;
    };
    let Expr::Quantified {
        quantifier: meerkat_machine_schema::Quantifier::All,
        binding,
        over,
        body,
    } = &invariant.expr
    else {
        return false;
    };
    let map =
        Expr::Field(FieldId::parse("live_delegation_worker_terminal_by_operation").expect("field"));
    if **over != Expr::MapKeys(Box::new(map.clone())) {
        return false;
    }
    let operation = Expr::Binding("operation_id".into());
    let membership = Expr::MapContainsKey {
        map: Box::new(map),
        key: Box::new(operation.clone()),
    };
    // Establish the quantified domain from the old terminal arm alone.
    // The opposing arm and the proposed exclusion cannot supply membership.
    let mut facts = checker.arm_facts(original_terminal);
    if !checker.refutes(&facts, &[Expr::Not(Box::new(membership))]) {
        return false;
    }
    facts.extend(checker.facts(&substitute(body, &[(binding.clone(), operation)])));
    checker.refutes(&facts, conflict)
}

#[test]
fn supersession_pairs_follow_the_declared_terminal_worker_invariant() {
    let schema = meerkat_machine_schema::catalog::dsl::dsl_meerkat_machine();
    let checker = Refuter {
        helpers: &schema.helpers,
    };
    let mut undeclared = schema.clone();
    undeclared
        .invariants
        .retain(|i| i.name != TERMINAL_INVARIANT);
    let mut weakened = Vec::new();
    for phase_clause in [1, 2] {
        let mut changed = schema.clone();
        let invariant = changed
            .invariants
            .iter_mut()
            .find(|i| i.name == TERMINAL_INVARIANT)
            .expect("invariant");
        let Expr::Quantified { body, .. } = &mut invariant.expr else {
            panic!("quantified")
        };
        let Expr::And(clauses) = body.as_mut() else {
            panic!("conjunction")
        };
        assert_eq!(clauses.len(), 3);
        clauses.remove(phase_clause);
        weakened.push(changed);
    }

    let mut restored = schema.clone();
    let mut expected = BTreeSet::new();
    for phase in ["Idle", "Attached", "Running", "Retired", "Stopped"] {
        let with_name = format!("SupersedeLiveInteractionWithDelegationCancellation{phase}");
        let without_name = format!("SupersedeLiveInteractionWithoutDelegationCancellation{phase}");
        let index = |name: &str| {
            schema
                .transitions
                .iter()
                .position(|t| t.name.as_str() == name)
        };
        let later = index(&without_name).expect("terminal arm");
        let without = &schema.transitions[later];
        let original = without_guard(without, EXCLUSION);
        let no_domain = without_guard(&original, "exact_active_terminal_worker");
        let exclusion = without
            .guards
            .iter()
            .find(|g| g.name == EXCLUSION)
            .expect("exclusion");
        let removed = checker.facts(&negate(exclusion.expr.clone()));
        let original_facts = checker.arm_facts(&original);

        // A terminal by itself implies the new guard on every valid state,
        // including Retired and Stopped where the cancellation arm is absent.
        assert!(!checker.refutes(&original_facts, &removed), "{phase}");
        assert!(
            terminal_invariant_refutes(&schema, &original, &removed),
            "{phase}"
        );
        assert!(!terminal_invariant_refutes(&schema, &no_domain, &removed));
        for broken in std::iter::once(&undeclared).chain(&weakened) {
            assert!(
                !terminal_invariant_refutes(broken, &original, &removed),
                "{phase}"
            );
        }

        if matches!(phase, "Retired" | "Stopped") {
            assert!(index(&with_name).is_none());
            continue;
        }
        let earlier = index(&with_name).expect("cancellation arm");
        assert!(
            earlier < later,
            "released dispatch selects cancellation first"
        );
        let with = &schema.transitions[earlier];
        let with_facts = checker.arm_facts(with);
        assert!(
            checker.refutes(&with_facts, &checker.arm_facts(without)),
            "{phase}"
        );
        assert!(!checker.refutes(&with_facts, &original_facts), "{phase}");

        // Even without the invariant, every previously accepted terminal
        // input this guard removes already selected the earlier arm. The
        // forward operation lookup matters: the terminal arm only checks the
        // reverse lookup. Prove each actual cancellation premise separately.
        let mut rejected = original_facts;
        rejected.extend(removed);
        for guard in &with.guards {
            let missing = checker.facts(&negate(guard.expr.clone()));
            assert!(
                checker.refutes(&rejected, &missing),
                "{phase} {}",
                guard.name
            );
        }

        // Preserve the original conditional proof and all its controls.
        assert!(terminal_invariant_refutes(&schema, &original, &with_facts));
        assert!(!terminal_invariant_refutes(
            &schema,
            &no_domain,
            &with_facts
        ));
        for broken in std::iter::once(&undeclared).chain(&weakened) {
            assert!(!terminal_invariant_refutes(broken, &original, &with_facts));
        }
        let no_phase = checker.arm_facts(&without_guard(with, "exact_active_worker"));
        assert!(!terminal_invariant_refutes(&schema, &original, &no_phase));
        assert!(!checker.refutes(&no_phase, &checker.arm_facts(without)));

        restored.transitions[later] = original;
        expected.insert(format!(
            "MeerkatMachine {phase} input:SupersedeLiveInteraction {with_name} {without_name}"
        ));
    }
    assert_eq!(new_pairs(&[restored]), expected);
}

#[test]
fn terminal_supersession_finite_oracle_requires_both_live_phase_exclusions() {
    // All other identity and supersession guards hold. Distinguish the two
    // lookup directions so dispatch equivalence cannot assume a bijection.
    let mut overlaps_without_invariant = 0;
    let mut reverse_only = 0;
    for worker_bound in [false, true] {
        for terminal_present in [false, true] {
            for phase in [
                "absent",
                "start_authorized",
                "running",
                "cancel_authorized",
                "terminal",
                "retirement_authorized",
                "retired",
                "failed",
            ] {
                let live = matches!(phase, "start_authorized" | "running");
                let invariant = !terminal_present || (worker_bound && !live);
                for forward in [false, true] {
                    for reverse in [false, true] {
                        let cancel = worker_bound && forward && live;
                        let old = worker_bound && reverse && terminal_present;
                        let terminal = old && !(forward && live);
                        assert!(!(cancel && terminal));
                        if invariant {
                            assert_eq!(old, terminal);
                        }
                        // With cancellation declared first, the terminal arm
                        // used to run exactly for these remaining inputs.
                        assert_eq!(old && !cancel, terminal);
                        if old && !terminal {
                            assert!(cancel && !invariant);
                            overlaps_without_invariant += 1;
                        }
                        if old && live && !forward {
                            assert!(terminal);
                            reverse_only += 1;
                        }
                    }
                }
            }
        }
    }
    assert_eq!((overlaps_without_invariant, reverse_only), (2, 2));
}

// Synthetic Idle snapshots exercise the generated authority. They are not
// traces from Init and provide no bounded TLC action credit.
#[test]
fn idle_supersession_preserves_the_terminal_recovery_boundary_and_effects() {
    use meerkat_machine_schema::catalog::dsl::meerkat_machine::{
        AgentRuntimeId, FenceToken, Generation, LiveDelegationCancellationReason as Reason,
        LiveDelegationReconciliation as Reconciliation, LiveDelegationScheduleState as Schedule,
        LiveDelegationWorkerPhase as Worker, LiveDelegationWorkerTerminalKind as Terminal,
        MeerkatMachineAuthority as Authority, MeerkatMachineEffect as Effect,
        MeerkatMachineInput as Input, MeerkatMachineMutator, MeerkatMachineSignal as Signal,
        MeerkatMachineTransitionError as Error, OperationId, SessionId,
    };

    let mut machine = Authority::new();
    machine
        .apply_signal(Signal::Initialize)
        .expect("initialize");
    machine
        .apply(Input::RegisterSession {
            session_id: SessionId("session".into()),
            runtime_epoch_id: None,
            initial_run_start_holds: Default::default(),
        })
        .expect("register");
    let mut base = machine.state().clone();
    let runtime = AgentRuntimeId("runtime".into());
    let op = OperationId("op".into());
    base.live_channel_session_by_channel = [("channel".into(), "session".into())].into();
    base.live_execution_runtime_id_by_channel = [("channel".into(), runtime.clone())].into();
    base.live_execution_fence_by_channel = [("channel".into(), FenceToken(1))].into();
    base.live_execution_generation_by_channel = [("channel".into(), Generation(1))].into();
    base.live_active_interaction_by_channel = [("channel".into(), "old".into())].into();
    base.live_interaction_channel_by_id = [("old".into(), "channel".into())].into();
    base.live_delegation_operation_by_interaction = [("old".into(), op.clone())].into();
    base.live_delegation_channel_by_operation = [(op.clone(), "channel".into())].into();
    base.live_delegation_interaction_by_operation = [(op.clone(), "old".into())].into();
    base.live_delegation_provider_turn_by_operation = [(op.clone(), "turn".into())].into();
    base.live_delegation_reconciliation_by_operation =
        [(op.clone(), Reconciliation::Confirmed)].into();
    base.live_delegation_worker_identity_by_operation = [(op.clone(), "worker".into())].into();

    for (phase, schedule) in [
        (Worker::StartAuthorized, Schedule::Claimed),
        (Worker::Running, Schedule::Running),
        (Worker::Terminal, Schedule::Completed),
    ] {
        let mut state = base.clone();
        state.live_delegation_schedule_state_by_operation = [(op.clone(), schedule)].into();
        state.live_delegation_worker_phase_by_operation = [(op.clone(), phase)].into();
        if phase != Worker::Terminal {
            state.live_delegation_active_worker_count_by_channel = [("channel".into(), 1)].into();
        }
        let mut with_terminal = state.clone();
        with_terminal.live_delegation_worker_terminal_by_operation =
            [(op.clone(), Terminal::Completed)].into();
        if phase == Worker::Terminal {
            state = with_terminal;
        } else {
            assert!(matches!(
                Authority::recover_from_state(with_terminal),
                Err(Error::RecoveredStateInvariantRejected { invariant, .. }) if invariant == TERMINAL_INVARIANT
            ));
        }
        let mut authority = Authority::recover_from_state(state).expect("valid worker");
        let applied = authority
            .apply(Input::SupersedeLiveInteraction {
                session_id: "session".into(),
                channel_id: "channel".into(),
                runtime_id: runtime.clone(),
                fence_token: FenceToken(1),
                generation: Generation(1),
                interaction_id: "old".into(),
                superseding_interaction_id: "new".into(),
                operation_id: op.clone(),
                worker_identity: "worker".into(),
            })
            .expect("supersede");
        if phase == Worker::Terminal {
            assert!(
                matches!(applied.effects(), [Effect::LiveInteractionSupersededWithoutCancellation {
                operation_id, superseding_interaction_id, ..
            }] if operation_id == &op && superseding_interaction_id == "new")
            );
            assert!(
                authority
                    .state()
                    .live_delegation_cancellation_reason_by_operation
                    .is_empty()
            );
        } else {
            assert!(
                matches!(applied.effects(), [Effect::LiveDelegationCancellationAuthorized {
                operation_id, reason: Reason::Superseded, superseding_interaction_id: Some(next), ..
            }] if operation_id == &op && next == "new")
            );
            assert_eq!(
                authority
                    .state()
                    .live_delegation_worker_phase_by_operation
                    .get(&op),
                Some(&Worker::CancelAuthorized)
            );
        }
    }
}
