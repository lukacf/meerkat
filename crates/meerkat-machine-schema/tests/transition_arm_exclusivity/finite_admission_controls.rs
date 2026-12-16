use super::*;

const INVARIANT: &str = "finite_pending_switch_excludes_active_turn";
const ABSENT_GUARD: &str = "finite_override_absent";

fn without_guard(arm: &TransitionSchema, name: &str) -> TransitionSchema {
    let mut changed = arm.clone();
    changed.guards.retain(|guard| guard.name != name);
    assert_eq!(
        changed.guards.len() + 1,
        arm.guards.len(),
        "{}/{name}",
        arm.name
    );
    changed
}

fn without_presence(facts: &[Expr], field: &str) -> Vec<Expr> {
    let subject = Expr::Field(FieldId::parse(field).expect("field"));
    let mut weakened = facts.to_vec();
    weakened.retain(|fact| option_shape(fact) != Some((&subject, false)));
    assert_eq!(weakened.len() + 1, facts.len(), "{field}");
    weakened
}

fn separates(schema: &MachineSchema, pending: &[Expr], other: &[Expr]) -> bool {
    let checker = Refuter {
        helpers: &schema.helpers,
    };
    let Some(invariant) = schema.invariants.iter().find(|i| i.name == INVARIANT) else {
        return false;
    };
    let mut facts = pending.to_vec();
    facts.extend_from_slice(other);
    facts.extend(checker.facts(&invariant.expr));
    checker.refutes(&facts, &[])
}

fn replace_field(expr: &mut Expr, from: &Expr, to: &Expr) {
    if expr == from {
        *expr = to.clone();
        return;
    }
    match expr {
        Expr::Or(parts) | Expr::And(parts) => {
            for part in parts {
                replace_field(part, from, to);
            }
        }
        Expr::Eq(left, right) | Expr::Neq(left, right) => {
            replace_field(left, from, to);
            replace_field(right, from, to);
        }
        _ => {}
    }
}

#[test]
fn six_finite_admission_pairs_are_disjoint_without_restricting_valid_admission() {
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
    let mut unnamed = schema.clone();
    unnamed.invariants.retain(|i| i.name != INVARIANT);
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
    replace_field(&mut invariant.expr, &original, &replacement);

    let mut checked = 0;
    for phase in ["Idle", "Attached", "Running"] {
        let admit = find(&format!("AdmitPendingFiniteSwitchTurn{phase}"));
        let actual = checker.arm_facts(admit);
        let before = without_guard(admit, ABSENT_GUARD);
        let pending = checker.arm_facts(&before);
        let guard = admit
            .guards
            .iter()
            .find(|guard| guard.name == ABSENT_GUARD)
            .expect("finite override guard");
        let present = checker.facts(&negate(guard.expr.clone()));

        // The old admission alone must imply the new guard on valid states.
        // Using a sibling here could hide a restriction on the remaining count.
        let check_exclusion = |other: &[Expr]| {
            assert!(!checker.refutes(&pending, other), "{phase}");
            assert!(separates(&schema, &pending, other), "{phase}");
            assert!(!separates(&unnamed, &pending, other), "{phase}");
            assert!(!separates(&wrong_field, &pending, other), "{phase}");
            let no_pending = without_guard(&before, "pending_finite");
            assert!(
                !separates(&schema, &checker.arm_facts(&no_pending), other),
                "{phase}"
            );
            // Drop each conjunct independently so an until-changed request
            // without a turn count cannot be mistaken for a finite switch.
            for field in [
                "model_routing_pending_switch_request_id",
                "model_routing_pending_switch_turns",
            ] {
                let weakened = without_presence(&pending, field);
                assert!(!separates(&schema, &weakened, other), "{phase}/{field}");
            }
        };
        check_exclusion(&present);
        for (family, active_guard) in [
            ("DecrementFiniteSwitchTurn", "active_multi_turn"),
            (
                "RestoreConsumedFiniteSwitchTurn",
                "active_one_turn_remaining",
            ),
        ] {
            let active = find(&format!("{family}{phase}"));
            let active_facts = checker.arm_facts(active);
            assert!(checker.refutes(&actual, &active_facts), "{phase}/{family}");
            check_exclusion(&active_facts);

            // The numeric count alone cannot establish an active override.
            for no_active in [
                checker.arm_facts(&without_guard(active, active_guard)),
                without_presence(&active_facts, "model_routing_turn_override_id"),
            ] {
                assert!(!checker.refutes(&actual, &no_active), "{phase}/{family}");
                assert!(
                    !separates(&schema, &pending, &no_active),
                    "{phase}/{family}"
                );
            }
            checked += 1;
        }
    }
    assert_eq!(checked, 6);
}
