use super::*;

const INVARIANT: &str = "live_execution_binding_is_complete_and_channel_scoped";
const REPLAY_GUARD: &str = "channel_binding_present";

fn field(name: &str) -> Expr {
    Expr::Field(FieldId::parse(name).expect("field"))
}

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

// Instantiate the declared invariant only after the supplied guards establish
// membership in its quantified domain.
fn with_binding_scope(
    schema: &MachineSchema,
    checker: &Refuter<'_>,
    mut facts: Vec<Expr>,
) -> Option<Vec<Expr>> {
    let invariant = schema.invariants.iter().find(|i| i.name == INVARIANT)?;
    let Expr::And(clauses) = &invariant.expr else {
        return None;
    };
    let (binding, body) = clauses.iter().find_map(|clause| match clause {
        Expr::Quantified {
            quantifier: meerkat_machine_schema::Quantifier::All,
            binding,
            over,
            body,
        } if **over == Expr::MapKeys(Box::new(field("live_execution_runtime_id_by_channel"))) => {
            Some((binding, body))
        }
        _ => None,
    })?;
    let channel = Expr::Binding("channel_id".into());
    let member = Expr::MapContainsKey {
        map: Box::new(field("live_execution_runtime_id_by_channel")),
        key: Box::new(channel.clone()),
    };
    if !checker.refutes(&facts, &[Expr::Not(Box::new(member))]) {
        return None;
    }
    facts.extend(checker.facts(&substitute(body, &[(binding.clone(), channel)])));
    Some(facts)
}

fn binding_invariant_separates(
    schema: &MachineSchema,
    first: &TransitionSchema,
    second: &TransitionSchema,
) -> bool {
    let checker = Refuter {
        helpers: &schema.helpers,
    };
    let mut facts = checker.arm_facts(first);
    facts.extend(checker.arm_facts(second));
    with_binding_scope(schema, &checker, facts).is_some_and(|scoped| checker.refutes(&scoped, &[]))
}

#[test]
fn twelve_context_replay_pairs_follow_the_declared_channel_binding_invariant() {
    let schema = meerkat_machine_schema::catalog::dsl::dsl_meerkat_machine();
    let checker = Refuter {
        helpers: &schema.helpers,
    };
    let arm = |family: &str, phase: &str| {
        schema
            .transitions
            .iter()
            .find(|t| t.name.as_str() == format!("{family}{phase}"))
            .expect("arm")
    };
    let mut unnamed = schema.clone();
    unnamed.invariants.retain(|i| i.name != INVARIANT);
    let mut weakened = schema.clone();
    let invariant = weakened
        .invariants
        .iter_mut()
        .find(|i| i.name == INVARIANT)
        .expect("invariant");
    let Expr::And(clauses) = &mut invariant.expr else {
        panic!("conjunction")
    };
    clauses.retain(|clause| !matches!(clause, Expr::Quantified { .. }));

    for phase in ["Idle", "Attached", "Running"] {
        let replay = arm("AuthorizeLiveContextAppendDeliveredReplay", phase);
        let original = without_guard(replay, REPLAY_GUARD);
        let original_facts = checker.arm_facts(&original);
        let replay_facts = checker.arm_facts(replay);

        // The original replay alone must imply the new guard on valid states.
        // A deferral's premises could hide a restriction on delivered rows.
        let guard = replay
            .guards
            .iter()
            .find(|g| g.name == REPLAY_GUARD)
            .expect("replay guard");
        let absent = checker.facts(&negate(guard.expr.clone()));
        assert!(!checker.refutes(&original_facts, &absent), "{phase}");
        let scoped = with_binding_scope(&schema, &checker, original_facts.clone())
            .expect("the original replay establishes a runtime binding");
        assert!(checker.refutes(&scoped, &absent), "{phase}");
        let no_delivered = without_guard(replay, "delivered_edge_is_covered");
        let original_no_delivered = without_guard(&original, "delivered_edge_is_covered");
        for family in [
            "AuthorizeLiveContextAppendDeferredByClose",
            "AuthorizeLiveContextAppendDeferredByConversation",
            "AuthorizeLiveContextAppendDeferredByRecovery",
            "AuthorizeLiveContextAppendDeferredByTurn",
        ] {
            let deferred = arm(family, phase);
            let deferred_facts = checker.arm_facts(deferred);
            assert!(
                checker.refutes(&deferred_facts, &replay_facts),
                "{family}{phase}"
            );
            assert!(
                !checker.refutes(&deferred_facts, &original_facts),
                "{family}{phase}"
            );

            // Removing the explicit guard restores the original conditional proof.
            assert!(
                binding_invariant_separates(&schema, deferred, &original),
                "{family}{phase}"
            );
            assert!(!binding_invariant_separates(&unnamed, deferred, &original));
            assert!(!binding_invariant_separates(&weakened, deferred, &original));
            assert!(!binding_invariant_separates(
                &schema,
                &without_guard(deferred, "exact_binding"),
                &without_guard(&original, "exact_binding"),
            ));
            let no_edge = without_guard(deferred, "exact_queued_edge");
            assert!(!checker.refutes(&checker.arm_facts(&no_edge), &replay_facts));
            assert!(!checker.refutes(&deferred_facts, &checker.arm_facts(&no_delivered)));
            assert!(!binding_invariant_separates(&schema, &no_edge, &original));
            assert!(!binding_invariant_separates(
                &schema,
                deferred,
                &original_no_delivered
            ));
        }
    }
}

// Project just the session predicates. The absent/absent equality explains
// the need for a guard without asserting a reachable complete overlap.
#[test]
fn optional_session_equality_needs_the_channel_binding_fact() {
    let mut removed_overlaps = 0;
    for bound in [false, true] {
        for channel_session in [None, Some("a"), Some("b")] {
            for queued_session in [None, Some("a"), Some("b")] {
                let invariant = !bound || channel_session.is_some();
                let deferred = bound && queued_session == channel_session;
                let original = bound && queued_session.is_none();
                let replay = original && channel_session.is_some();
                assert!(!(deferred && replay));
                if invariant {
                    assert_eq!(replay, original);
                } else {
                    assert!(!replay, "an orphaned execution cannot replay");
                }
                if original && !replay {
                    assert!(deferred && !invariant);
                    removed_overlaps += 1;
                }
            }
        }
    }
    assert_eq!(removed_overlaps, 1);
    // Neither this finite presence argument nor the conditional schema proof
    // assumes that u64 addition is mathematical addition at MAX.
}

// These are synthetic recovery snapshots. They exercise generated Rust
// independently of the bounded TLC paths.
#[test]
fn recovered_replay_requires_a_session_for_its_own_channel() {
    use meerkat_machine_schema::catalog::dsl::meerkat_machine::{
        AgentRuntimeId, FenceToken, Generation, MeerkatMachineAuthority as Authority,
        MeerkatMachineEffect as Effect, MeerkatMachineInput as Input, MeerkatMachineMutator,
        MeerkatMachineSignal as Signal, MeerkatMachineTransitionError as Error, SessionId,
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
    let mut state = machine.state().clone();
    let runtime_id = AgentRuntimeId("runtime".into());
    state
        .live_execution_runtime_id_by_channel
        .insert("channel".into(), runtime_id.clone());
    state
        .live_execution_fence_by_channel
        .insert("channel".into(), FenceToken(1));
    state
        .live_execution_generation_by_channel
        .insert("channel".into(), Generation(1));
    state
        .live_context_cursor_by_channel
        .insert("channel".into(), 1);
    state
        .live_context_delivered_append_ids
        .insert("append".into());
    state
        .live_channel_session_by_channel
        .insert("channel".into(), "session".into());

    let mut recovered = Authority::recover_from_state(state.clone()).expect("bound channel");
    let replay = recovered
        .apply(Input::AuthorizeLiveContextAppend {
            channel_id: "channel".into(),
            runtime_id,
            fence_token: FenceToken(1),
            generation: Generation(1),
            append_id: "append".into(),
            previous_cursor: 0,
            next_cursor: 1,
        })
        .expect("delivered replay");
    assert!(matches!(
        replay.effects(),
        [Effect::LiveContextAppendAlreadyCovered {
            channel_id,
            append_id,
            previous_cursor: 0,
            next_cursor: 1,
        }] if channel_id == "channel" && append_id == "append"
    ));
    assert_eq!(recovered.state(), &state, "replay changes no state");

    // Keep all execution domains equal and a session present elsewhere.
    // The existing invariant rejects this orphan before dispatch.
    state.live_channel_session_by_channel.remove("channel");
    state
        .live_channel_session_by_channel
        .insert("other".into(), "session".into());
    assert!(matches!(
        Authority::recover_from_state(state),
        Err(Error::RecoveredStateInvariantRejected { invariant, .. }) if invariant == INVARIANT
    ));
}
