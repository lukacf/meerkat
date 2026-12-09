use super::*;

const INVARIANT: &str = "remote_turn_custody_sets_are_pairwise_disjoint";
const SETS: &[&str] = &[
    "pending_remote_turn_outcomes",
    "committed_remote_turn_outcomes",
    "resolved_remote_turn_outcomes",
];

fn partition_separates(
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
        // Only the original guards may establish the quantified domain. In
        // particular committed-or-resolved is not committed membership.
        if checker.refutes(&guards, &[Expr::Not(Box::new(member))]) {
            facts
                .extend(checker.facts(&substitute(body, &[(binding.clone(), obligation.clone())])));
        }
    }
    checker.refutes(&facts, &[])
}

#[test]
fn eleven_remote_turn_pairs_follow_the_declared_custody_partition() {
    let schema = meerkat_machine_schema::catalog::dsl::dsl_mob_machine();
    let checker = Refuter {
        helpers: &schema.helpers,
    };
    let lines: Vec<_> = BASELINE
        .lines()
        .filter(|line| {
            line.starts_with("MobMachine ") && line.ends_with(&format!("invariant:{INVARIANT}"))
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
        assert!(
            !checker.refutes(&checker.arm_facts(first), &checker.arm_facts(second)),
            "conditional: {line}"
        );
        assert!(partition_separates(&schema, first, second), "{line}");
        let mut unnamed = schema.clone();
        unnamed.invariants.retain(|i| i.name != INVARIANT);
        assert!(!partition_separates(&unnamed, first, second));
        for which in 0..2 {
            let mut pair = [first.clone(), second.clone()];
            pair[which]
                .guards
                .retain(|guard| !SETS.iter().any(|field| mentions_field(&guard.expr, field)));
            assert!(
                !partition_separates(&schema, &pair[0], &pair[1]),
                "removed arm {which} membership: {line}"
            );
        }
        // Each exclusion has a different set of consumers. Preserve the
        // others and require exactly the proofs which need it to disappear.
        for removed in 0..3 {
            let mut weakened = schema.clone();
            let invariant = weakened
                .invariants
                .iter_mut()
                .find(|i| i.name == INVARIANT)
                .expect("invariant");
            let Expr::And(clauses) = &mut invariant.expr else {
                panic!("partition conjunction");
            };
            assert_eq!(clauses.len(), 2);
            if removed < 2 {
                let Expr::Quantified { body, .. } = &mut clauses[0] else {
                    panic!("pending universal");
                };
                let Expr::And(exclusions) = body.as_mut() else {
                    panic!("pending exclusions");
                };
                assert_eq!(exclusions.len(), 2);
                exclusions[removed] = Expr::Bool(true);
            } else {
                clauses[1] = Expr::Bool(true);
            }
            let required = match parts[2] {
                "input:CommitRemoteTurnOutcome" => removed < 2,
                "input:ResolveRemoteTurnObligation" => removed == 2,
                "input:RecordRemoteTurnObligation" => match removed {
                    0 => line.contains("PendingReplay") && line.contains("CommittedReplay"),
                    1 => line.contains("PendingReplay") && line.contains("ResolvedReplay"),
                    _ => line.contains("CommittedReplay") && line.contains("ResolvedReplay"),
                },
                _ => panic!("unexpected pair: {line}"),
            };
            assert_eq!(
                partition_separates(&weakened, first, second),
                !required,
                "removed exclusion {removed}: {line}"
            );
        }
    }
}

#[test]
fn remote_turn_partition_finite_oracle_keeps_distinct_obligations_distinct() {
    // Independent interpretation of two obligations in three sets. This is a
    // 64-environment finite oracle, not unbounded or reachable-state coverage.
    let mut valid = 0;
    let mut overlap_without_partition = [0; 5];
    let mut counterexamples_after_removal = [0; 3];
    for bits in 0u8..64 {
        let member = |set: usize, obligation: usize| bits & (1 << (2 * set + obligation)) != 0;
        let exclusions = [
            (0..2).all(|o| !(member(0, o) && member(1, o))),
            (0..2).all(|o| !(member(0, o) && member(2, o))),
            (0..2).all(|o| !(member(1, o) && member(2, o))),
        ];
        let invariant = exclusions.iter().all(|x| *x);
        valid += usize::from(invariant);
        for o in 0..2 {
            let p = member(0, o);
            let c = member(1, o);
            let r = member(2, o);
            let overlaps = [p && c, p && r, c && r, p && (c || r), c && r];
            for (index, overlap) in overlaps.into_iter().enumerate() {
                assert!(!(invariant && overlap));
                overlap_without_partition[index] += usize::from(overlap);
            }
            for removed in 0..3 {
                if exclusions
                    .iter()
                    .enumerate()
                    .all(|(i, v)| i == removed || *v)
                    && overlaps[removed]
                {
                    counterexamples_after_removal[removed] += 1;
                }
            }
        }
    }
    assert_eq!(valid, 16); // absent, pending, committed or resolved, independently.
    assert!(overlap_without_partition.into_iter().all(|n| n > 0));
    assert!(counterexamples_after_removal.into_iter().all(|n| n > 0));
}
