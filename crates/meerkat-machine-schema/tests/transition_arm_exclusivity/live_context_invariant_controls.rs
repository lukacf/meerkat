use super::*;

const INVARIANT: &str = "live_execution_binding_is_complete_and_channel_scoped";

fn field(name: &str) -> Expr {
    Expr::Field(FieldId::parse(name).expect("field"))
}

// Instantiate the existing invariant only after the actual pair's guards
// establish membership in its quantified domain. This is a conditional
// proof, not another unconditional refuter rule or a new runtime invariant.
fn binding_invariant_separates(
    schema: &MachineSchema,
    first: &TransitionSchema,
    second: &TransitionSchema,
) -> bool {
    let checker = Refuter {
        helpers: &schema.helpers,
    };
    let Some(invariant) = schema.invariants.iter().find(|i| i.name == INVARIANT) else {
        return false;
    };
    let Expr::And(clauses) = &invariant.expr else {
        return false;
    };
    let Some((binding, body)) = clauses.iter().find_map(|clause| match clause {
        Expr::Quantified {
            quantifier: meerkat_machine_schema::Quantifier::All,
            binding,
            over,
            body,
        } if **over == Expr::MapKeys(Box::new(field("live_execution_runtime_id_by_channel"))) => {
            Some((binding, body))
        }
        _ => None,
    }) else {
        return false;
    };
    let channel = Expr::Binding("channel_id".into());
    let member = Expr::MapContainsKey {
        map: Box::new(field("live_execution_runtime_id_by_channel")),
        key: Box::new(channel.clone()),
    };
    let mut facts = checker.arm_facts(first);
    facts.extend(checker.arm_facts(second));
    if !checker.refutes(&facts, &[Expr::Not(Box::new(member))]) {
        return false;
    }
    facts.extend(checker.facts(&substitute(body, &[(binding.clone(), channel)])));
    checker.refutes(&facts, &[])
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
    for phase in ["Idle", "Attached", "Running"] {
        let replay = arm("AuthorizeLiveContextAppendDeliveredReplay", phase);
        for family in [
            "AuthorizeLiveContextAppendDeferredByClose",
            "AuthorizeLiveContextAppendDeferredByConversation",
            "AuthorizeLiveContextAppendDeferredByRecovery",
            "AuthorizeLiveContextAppendDeferredByTurn",
        ] {
            let deferred = arm(family, phase);
            assert!(!checker.refutes(&checker.arm_facts(deferred), &checker.arm_facts(replay)));
            assert!(
                binding_invariant_separates(&schema, deferred, replay),
                "{family}{phase}"
            );
            let mut unnamed = schema.clone();
            unnamed.invariants.retain(|i| i.name != INVARIANT);
            assert!(!binding_invariant_separates(&unnamed, deferred, replay));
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
            assert!(!binding_invariant_separates(&weakened, deferred, replay));

            let mut no_binding = [deferred.clone(), replay.clone()];
            for transition in &mut no_binding {
                transition
                    .guards
                    .retain(|guard| guard.name != "exact_binding");
            }
            assert!(!binding_invariant_separates(
                &schema,
                &no_binding[0],
                &no_binding[1]
            ));
            let mut no_edge = deferred.clone();
            no_edge
                .guards
                .retain(|guard| guard.name != "exact_queued_edge");
            assert!(!binding_invariant_separates(&schema, &no_edge, replay));
            let mut no_delivered = replay.clone();
            no_delivered
                .guards
                .retain(|guard| guard.name != "delivered_edge_is_covered");
            assert!(!binding_invariant_separates(
                &schema,
                deferred,
                &no_delivered
            ));
        }
    }
}

#[test]
fn optional_session_equality_needs_the_channel_binding_fact() {
    let mut without_invariant = 0;
    for bound in [false, true] {
        for channel_session in [None, Some("a"), Some("b")] {
            for queued_session in [None, Some("a"), Some("b")] {
                let invariant = !bound || channel_session.is_some();
                let deferred = bound && queued_session == channel_session;
                let replay = bound && queued_session.is_none();
                assert!(!(invariant && deferred && replay));
                without_invariant += usize::from(deferred && replay);
            }
        }
    }
    assert_eq!(without_invariant, 1);
    // Neither this finite presence argument nor the conditional schema proof
    // assumes that u64 addition is mathematical addition at MAX.
}
