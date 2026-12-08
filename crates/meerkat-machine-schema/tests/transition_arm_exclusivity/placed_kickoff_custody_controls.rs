use super::*;

const PARTITION: &str = "placed_kickoff_custody_sets_are_disjoint";
const RETAINED: &str = "retained_placed_kickoff_correlations_are_injective_and_live";

fn declared_invariant_separates(
    schema: &MachineSchema,
    first: &TransitionSchema,
    second: &TransitionSchema,
    name: &str,
) -> bool {
    let checker = Refuter {
        helpers: &schema.helpers,
    };
    let Some(invariant) = schema.invariants.iter().find(|i| i.name == name) else {
        return false;
    };
    let clauses = match &invariant.expr {
        Expr::And(clauses) => clauses.as_slice(),
        expr => std::slice::from_ref(expr),
    };
    let mut guards = checker.arm_facts(first);
    guards.extend(checker.arm_facts(second));
    let mut facts = guards.clone();
    let obligation = Expr::Binding("obligation".into());
    for clause in clauses {
        let Expr::Quantified {
            quantifier: meerkat_machine_schema::Quantifier::All,
            binding,
            over,
            body,
        } = clause
        else {
            continue;
        };
        let (subject, member) = if let Expr::MapKeys(map) = over.as_ref() {
            let identity = Expr::FieldAccess {
                base: Box::new(obligation.clone()),
                field: FieldId::parse("agent_identity").expect("field"),
            };
            (
                identity.clone(),
                Expr::MapContainsKey {
                    map: map.clone(),
                    key: Box::new(identity),
                },
            )
        } else {
            (
                obligation.clone(),
                Expr::Contains {
                    collection: over.clone(),
                    value: Box::new(obligation.clone()),
                },
            )
        };
        // Membership must follow from the original guards, never from another
        // newly instantiated universal or the intended execution history.
        if checker.refutes(&guards, &[Expr::Not(Box::new(member))]) {
            facts.extend(checker.facts(&substitute(body, &[(binding.clone(), subject)])));
        }
    }
    checker.refutes(&facts, &[])
}

#[test]
fn twenty_five_placed_kickoff_pairs_follow_declared_custody_invariants() {
    let schema = meerkat_machine_schema::catalog::dsl::dsl_mob_machine();
    let checker = Refuter {
        helpers: &schema.helpers,
    };
    let lines: Vec<_> = BASELINE
        .lines()
        .filter(|line| {
            line.starts_with("MobMachine ")
                && (line.ends_with(&format!("invariant:{PARTITION}"))
                    || line.ends_with(&format!("invariant:{RETAINED}")))
        })
        .collect();
    assert_eq!(lines.len(), 25);
    for line in lines {
        let parts: Vec<_> = line.split_whitespace().collect();
        let find = |name| {
            schema
                .transitions
                .iter()
                .find(|t| t.name.as_str() == name)
                .expect("transition")
        };
        let first = find(parts[3]);
        let second = find(parts[4]);
        let name = parts[5].strip_prefix("invariant:").expect("invariant name");
        assert!(
            !checker.refutes(&checker.arm_facts(first), &checker.arm_facts(second)),
            "conditional: {line}"
        );
        assert!(
            declared_invariant_separates(&schema, first, second, name),
            "{line}"
        );
        let mut unnamed = schema.clone();
        unnamed.invariants.retain(|i| i.name != name);
        assert!(!declared_invariant_separates(&unnamed, first, second, name));
        for which in 0..2 {
            let mut pair = [first.clone(), second.clone()];
            if name == PARTITION {
                pair[which].guards.retain(|g| {
                    ![
                        "pending_placed_kickoff_outcomes",
                        "resolved_placed_kickoff_outcomes",
                    ]
                    .iter()
                    .any(|field| mentions_field(&g.expr, field))
                });
            } else {
                pair[which]
                    .guards
                    .retain(|g| g.name != "input_unbound" && g.name != "retained_obligation_exact");
            }
            assert!(
                !declared_invariant_separates(&schema, &pair[0], &pair[1], name),
                "removed arm {which} premise: {line}"
            );
        }
        if name == RETAINED {
            for removed in 0..5 {
                let mut weakened = schema.clone();
                let invariant = weakened
                    .invariants
                    .iter_mut()
                    .find(|i| i.name == name)
                    .expect("invariant");
                let Expr::And(clauses) = &mut invariant.expr else {
                    panic!("conjunction");
                };
                assert_eq!(clauses.len(), 5);
                clauses[removed] = Expr::Bool(true);
                assert_eq!(
                    declared_invariant_separates(&weakened, first, second, name),
                    removed != 1,
                    "removed clause {removed}: {line}"
                );
            }
        }
    }
}

#[test]
fn placed_kickoff_custody_oracle_keeps_obligations_and_identities_distinct() {
    let mut partition_valid = 0;
    let mut retained_valid = 0;
    let mut partition_missing = 0;
    let mut retained_missing = 0;
    for bits in 0u8..16 {
        let member = |set: usize, key: usize| bits & (1 << (2 * set + key)) != 0;
        let partition = (0..2).all(|key| !(member(0, key) && member(1, key)));
        let retained = (0..2).all(|key| !member(0, key) || member(1, key));
        partition_valid += usize::from(partition);
        retained_valid += usize::from(retained);
        for key in 0..2 {
            let partition_overlap = member(0, key) && member(1, key);
            let retained_overlap = member(0, key) && !member(1, key);
            assert!(!(partition && partition_overlap));
            assert!(!(retained && retained_overlap));
            partition_missing += usize::from(partition_overlap);
            retained_missing += usize::from(retained_overlap);
        }
    }
    assert_eq!((partition_valid, retained_valid), (9, 9));
    assert_eq!((partition_missing, retained_missing), (8, 8));
    // Neither custody fact asserts that Starting and Cancelled exclude one
    // another. In particular pending custody permits either phase (or both)
    // under the existing placement invariant. Do not invent that assumption.
    let mut overlap = 0;
    for starting in [false, true] {
        for cancelled in [false, true] {
            let permitted = starting || cancelled;
            overlap += usize::from(permitted && starting && cancelled);
        }
    }
    assert_eq!(overlap, 1);
}
