use super::*;

const PARTITION: &str = "placed_completion_custody_is_well_partitioned";
const SEQUENCES: &str = "placed_completion_sequences_are_bounded";

// Instantiate a declared universal only when the original arm guards entail
// membership. No new runtime invariant or unconditional checker rule is added.
fn custody_separates(
    schema: &MachineSchema,
    first: &TransitionSchema,
    second: &TransitionSchema,
    invariant_name: &str,
) -> bool {
    let checker = Refuter {
        helpers: &schema.helpers,
    };
    let Some(invariant) = schema.invariants.iter().find(|i| i.name == invariant_name) else {
        return false;
    };
    let Expr::And(clauses) = &invariant.expr else {
        return false;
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
        let member = Expr::Contains {
            collection: over.clone(),
            value: Box::new(obligation.clone()),
        };
        if checker.refutes(&guards, &[Expr::Not(Box::new(member))]) {
            facts
                .extend(checker.facts(&substitute(body, &[(binding.clone(), obligation.clone())])));
        }
    }
    checker.refutes(&facts, &[])
}

#[test]
fn eleven_placed_completion_pairs_follow_declared_partition_and_sequence_invariants() {
    let schema = meerkat_machine_schema::catalog::dsl::dsl_mob_machine();
    let checker = Refuter {
        helpers: &schema.helpers,
    };
    let lines: Vec<_> = BASELINE
        .lines()
        .filter(|line| {
            line.starts_with("MobMachine ")
                && (line.ends_with(&format!("invariant:{PARTITION}"))
                    || line.ends_with(&format!("invariant:{SEQUENCES}")))
        })
        .collect();
    assert_eq!(lines.len(), 11);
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
        let invariant_name = parts[5].strip_prefix("invariant:").expect("invariant");
        assert!(
            !checker.refutes(&checker.arm_facts(first), &checker.arm_facts(second)),
            "conditional: {line}"
        );
        assert!(
            custody_separates(&schema, first, second, invariant_name),
            "{line}"
        );
        let mut unnamed = schema.clone();
        unnamed.invariants.retain(|i| i.name != invariant_name);
        assert!(!custody_separates(&unnamed, first, second, invariant_name));
        for which in 0..2 {
            let mut pair = [first.clone(), second.clone()];
            if invariant_name == SEQUENCES && which == 0 {
                pair[which]
                    .guards
                    .retain(|g| g.name != "newer_dispatch_sequence");
            } else {
                pair[which].guards.retain(|g| {
                    ![
                        "pending_placed_completion_outcomes",
                        "resolved_placed_completion_outcomes",
                        "cancel_requested_placed_completion_outcomes",
                    ]
                    .iter()
                    .any(|field| mentions_field(&g.expr, field))
                });
            }
            assert!(
                !custody_separates(&schema, &pair[0], &pair[1], invariant_name),
                "removed arm {which} premise: {line}"
            );
        }
        for removed in 0..2 {
            let mut weakened = schema.clone();
            let invariant = weakened
                .invariants
                .iter_mut()
                .find(|i| i.name == invariant_name)
                .expect("invariant");
            let Expr::And(clauses) = &mut invariant.expr else {
                panic!("conjunction");
            };
            assert_eq!(clauses.len(), 2);
            clauses[removed] = Expr::Bool(true);
            let required_clause = if invariant_name == SEQUENCES {
                usize::from(parts[4].contains("Resolved"))
            } else {
                usize::from(parts[2] == "input:RequestPlacedCompletionCancellation")
            };
            assert_eq!(
                custody_separates(&weakened, first, second, invariant_name),
                removed != required_clause,
                "removed clause {removed}: {line}"
            );
        }
    }
}

#[test]
fn placed_completion_partition_and_sequence_oracle_has_missing_premise_counterexamples() {
    // 64 membership assignments x 3 high-water values x 3^2 sequences.
    // Two distinct obligations: no aliasing assumption or reachability claim.
    let mut environments = 0;
    let mut missing = [0; 4];
    for bits in 0u8..64 {
        let member = |set: usize, o: usize| bits & (1 << (2 * set + o)) != 0;
        for high in 0..3 {
            for seq0 in 0..3 {
                for seq1 in 0..3 {
                    environments += 1;
                    let seq = [seq0, seq1];
                    let clauses = [
                        (0..2).all(|o| !(member(0, o) && member(1, o))),
                        (0..2).all(|o| !member(2, o) || member(0, o)),
                        (0..2).all(|o| !member(0, o) || seq[o] <= high),
                        (0..2).all(|o| !member(1, o) || seq[o] <= high),
                    ];
                    for (o, sequence) in seq.into_iter().enumerate() {
                        let overlaps = [
                            member(0, o) && member(1, o),
                            member(2, o) && !member(0, o),
                            sequence > high && member(0, o),
                            sequence > high && member(1, o),
                        ];
                        assert!(!(clauses.iter().all(|c| *c) && overlaps.iter().any(|v| *v)));
                        for removed in 0..4 {
                            if clauses.iter().enumerate().all(|(i, c)| i == removed || *c)
                                && overlaps[removed]
                            {
                                missing[removed] += 1;
                            }
                        }
                    }
                }
            }
        }
    }
    assert_eq!(environments, 1728);
    assert!(missing.into_iter().all(|n| n > 0));
}
