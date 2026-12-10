use super::*;

const INVARIANT: &str = "finite_pending_switch_excludes_active_turn";

fn separates(schema: &MachineSchema, first: &TransitionSchema, second: &TransitionSchema) -> bool {
    let checker = Refuter {
        helpers: &schema.helpers,
    };
    let Some(invariant) = schema.invariants.iter().find(|i| i.name == INVARIANT) else {
        return false;
    };
    let mut facts = checker.arm_facts(first);
    facts.extend(checker.arm_facts(second));
    facts.extend(checker.facts(&invariant.expr));
    checker.refutes(&facts, &[])
}

#[test]
fn six_finite_admission_pairs_require_the_declared_narrow_exclusion() {
    let schema = meerkat_machine_schema::catalog::dsl::dsl_meerkat_machine();
    let checker = Refuter {
        helpers: &schema.helpers,
    };
    let find = |name: &str| {
        schema
            .transitions
            .iter()
            .find(|t| t.name.as_str() == name)
            .expect("arm")
    };
    let mut checked = 0;
    for phase in ["Idle", "Attached", "Running"] {
        let first = find(&format!("AdmitPendingFiniteSwitchTurn{phase}"));
        for family in [
            "DecrementFiniteSwitchTurn",
            "RestoreConsumedFiniteSwitchTurn",
        ] {
            let second = find(&format!("{family}{phase}"));
            // No new unconditional refuter rule: the declared state fact is needed.
            assert!(!checker.refutes(&checker.arm_facts(first), &checker.arm_facts(second)));
            assert!(separates(&schema, first, second));
            let mut unnamed = schema.clone();
            unnamed.invariants.retain(|i| i.name != INVARIANT);
            assert!(!separates(&unnamed, first, second));
            for which in 0..2 {
                let mut pair = [first.clone(), second.clone()];
                let field = if which == 0 {
                    "model_routing_pending_switch_request_id"
                } else {
                    "model_routing_turn_override_id"
                };
                let before = pair[which].guards.len();
                pair[which]
                    .guards
                    .retain(|g| !mentions_field(&g.expr, field));
                assert_eq!(pair[which].guards.len() + 1, before);
                assert!(
                    !separates(&schema, &pair[0], &pair[1]),
                    "missing premise: {phase}/{family}/{field}"
                );
            }
            // A disjunction about a different pending count cannot prove this pair.
            let mut wrong_field = schema.clone();
            let invariant = wrong_field
                .invariants
                .iter_mut()
                .find(|i| i.name == INVARIANT)
                .expect("invariant");
            let original =
                Expr::Field(FieldId::parse("model_routing_pending_switch_turns").expect("field"));
            let replacement =
                Expr::Field(FieldId::parse("model_routing_operation_override_id").expect("field"));
            fn replace(expr: &mut Expr, from: &Expr, to: &Expr) {
                if expr == from {
                    *expr = to.clone();
                    return;
                }
                match expr {
                    Expr::Or(parts) | Expr::And(parts) => {
                        for part in parts {
                            replace(part, from, to);
                        }
                    }
                    Expr::Eq(left, right) | Expr::Neq(left, right) => {
                        replace(left, from, to);
                        replace(right, from, to);
                    }
                    _ => {}
                }
            }
            replace(&mut invariant.expr, &original, &replacement);
            assert!(!separates(&wrong_field, first, second));
            checked += 1;
        }
    }
    assert_eq!(checked, 6);
}
