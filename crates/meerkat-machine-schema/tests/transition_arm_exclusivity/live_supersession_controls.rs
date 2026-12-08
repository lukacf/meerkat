use super::*;

const TERMINAL_INVARIANT: &str = "live_delegation_terminal_is_worker_bound";

fn terminal_invariant_separates(
    schema: &MachineSchema,
    first: &TransitionSchema,
    second: &TransitionSchema,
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
    let mut facts = checker.arm_facts(first);
    facts.extend(checker.arm_facts(second));
    // Instantiate only when the actual guards establish domain membership.
    if !checker.refutes(&facts, &[Expr::Not(Box::new(membership))]) {
        return false;
    }
    facts.extend(checker.facts(&substitute(body, &[(binding.clone(), operation)])));
    checker.refutes(&facts, &[])
}

#[test]
fn supersession_pairs_follow_the_declared_terminal_worker_invariant() {
    let schema = meerkat_machine_schema::catalog::dsl::dsl_meerkat_machine();
    let checker = Refuter {
        helpers: &schema.helpers,
    };
    for phase in ["Idle", "Attached", "Running"] {
        let with_name = format!("SupersedeLiveInteractionWithDelegationCancellation{phase}");
        let without_name = format!("SupersedeLiveInteractionWithoutDelegationCancellation{phase}");
        let with = schema
            .transitions
            .iter()
            .find(|t| t.name.as_str() == with_name)
            .expect("with cancellation");
        let without = schema
            .transitions
            .iter()
            .find(|t| t.name.as_str() == without_name)
            .expect("without cancellation");
        assert!(
            !checker.refutes(&checker.arm_facts(with), &checker.arm_facts(without)),
            "this is conditional on an invariant, not an unconditional structural proof"
        );
        assert!(
            terminal_invariant_separates(&schema, with, without),
            "{phase}"
        );
        let entry = format!(
            "MeerkatMachine {phase} input:SupersedeLiveInteraction {with_name} {without_name} invariant:{TERMINAL_INVARIANT}"
        );
        assert!(
            BASELINE.lines().any(|line| line == entry),
            "missing attributed pair {entry}"
        );

        let mut undeclared = schema.clone();
        undeclared
            .invariants
            .retain(|i| i.name != TERMINAL_INVARIANT);
        assert!(!terminal_invariant_separates(&undeclared, with, without));
        // Either excluded live phase is essential; keep all other clauses.
        for phase_clause in [1, 2] {
            let mut weakened = schema.clone();
            let invariant = weakened
                .invariants
                .iter_mut()
                .find(|i| i.name == TERMINAL_INVARIANT)
                .expect("invariant");
            let Expr::Quantified { body, .. } = &mut invariant.expr else {
                panic!("quantified");
            };
            let Expr::And(clauses) = body.as_mut() else {
                panic!("conjunction");
            };
            assert_eq!(clauses.len(), 3);
            clauses.remove(phase_clause);
            assert!(
                !terminal_invariant_separates(&weakened, with, without),
                "removed clause {phase_clause}"
            );
        }
        let mut no_domain = without.clone();
        no_domain
            .guards
            .retain(|g| g.name != "exact_active_terminal_worker");
        assert!(!terminal_invariant_separates(&schema, with, &no_domain));
        let mut no_phase = with.clone();
        no_phase.guards.retain(|g| g.name != "exact_active_worker");
        assert!(!terminal_invariant_separates(&schema, &no_phase, without));
    }
}

#[test]
fn terminal_supersession_finite_oracle_requires_both_live_phase_exclusions() {
    // Independent finite interpretation: worker presence, terminal presence and
    // all worker phases; unrelated exact-identity guards are assumed satisfied.
    let mut overlaps_without_invariant = 0;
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
                let with = worker_bound && matches!(phase, "start_authorized" | "running");
                let without = worker_bound && terminal_present;
                let invariant = !terminal_present
                    || (worker_bound && !matches!(phase, "start_authorized" | "running"));
                assert!(!(invariant && with && without));
                overlaps_without_invariant += usize::from(with && without);
            }
        }
    }
    assert_eq!(overlaps_without_invariant, 2);
}
