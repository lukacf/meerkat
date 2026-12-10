use super::*;
use std::collections::BTreeMap;

const INVARIANT: &str = "supervisor_rotation_pending_excludes_terminal_receipt";

fn declared_exclusion(schema: &MachineSchema) -> Option<Expr> {
    schema
        .invariants
        .iter()
        .find(|i| i.name == INVARIANT)
        .map(|i| i.expr.clone())
}

#[test]
fn sixty_rotation_pairs_need_the_same_operation_pending_terminal_exclusion() {
    let schema = meerkat_machine_schema::catalog::dsl::dsl_meerkat_machine();
    let checker = Refuter {
        helpers: &schema.helpers,
    };
    let declared = declared_exclusion(&schema).expect("canonical declared invariant");
    let premise = checker.facts(&declared);
    let mut missing = schema.clone();
    missing.invariants.retain(|i| i.name != INVARIANT);
    assert!(declared_exclusion(&missing).is_none());
    let mut wrong_key = declared;
    let Expr::Or(branches) = &mut wrong_key else {
        panic!("declared disjunction")
    };
    let Expr::Not(absence) = branches.last_mut().expect("absence clause") else {
        panic!("negated membership")
    };
    let Expr::MapContainsKey { key, .. } = absence.as_mut() else {
        panic!("membership")
    };
    **key = Expr::Binding("other_operation_id".into());
    let unrelated = checker.facts(&wrong_key);
    let mut families = BTreeMap::<(String, String), BTreeSet<String>>::new();
    let mut count = 0;
    for line in BASELINE.lines().filter(|line| {
        line.starts_with("MeerkatMachine ")
            && (line.contains(" input:ObserveSupervisorRotation ")
                || line.contains(" input:SubmitSupervisorRotation "))
    }) {
        let parts: Vec<_> = line.split_whitespace().collect();
        let find = |name| {
            schema
                .transitions
                .iter()
                .find(|t| t.name.as_str() == name)
                .expect("source arm")
        };
        let a = checker.arm_facts(find(parts[3]));
        let b = checker.arm_facts(find(parts[4]));
        assert!(
            !checker.refutes(&a, &b),
            "not an unconditional proof: {line}"
        );
        let facts: Vec<_> = a.iter().chain(&b).cloned().collect();
        assert!(
            checker.refutes(&facts, &premise),
            "declared invariant: {line}"
        );
        assert!(
            !checker.refutes(&facts, &unrelated),
            "a different operation is insufficient: {line}"
        );
        families
            .entry((
                parts[3]
                    .strip_suffix(parts[1])
                    .expect("phase suffix")
                    .into(),
                parts[4]
                    .strip_suffix(parts[1])
                    .expect("phase suffix")
                    .into(),
            ))
            .or_default()
            .insert(parts[1].into());
        count += 1;
    }
    assert_eq!(count, 60);
    assert_eq!(families.len(), 10);
    let phases: BTreeSet<_> = [
        "Attached",
        "Destroyed",
        "Idle",
        "Retired",
        "Running",
        "Stopped",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    assert!(families.values().all(|covered| covered == &phases));
}

#[test]
fn rotation_partition_oracle_needs_pending_terminal_identity_separation() {
    // Two identities distinguish equality from inequality. Authorization and
    // exact-target facts are independent booleans, an overapproximation of the
    // source predicates. This is a guard-partition argument, not reachability.
    let mut overlaps_without_premise = [0usize; 10];
    let mut checked = 0;
    for current in [None, Some(0), Some(1)] {
        for phase in 0..5 {
            // absent, previous-pending, next-pending, completed, rejected
            for receipt0 in 0..3 {
                // absent, completed, rejected
                for receipt1 in 0..3 {
                    let receipts = [receipt0, receipt1];
                    let pending = phase == 1 || phase == 2;
                    let premise = !pending || current.is_none_or(|id| receipts[id] == 0);
                    for (operation, &receipt) in receipts.iter().enumerate() {
                        for bits in 0..32 {
                            let participant = bits & 1 != 0;
                            let completed_authority = bits & 2 != 0;
                            let rejected_authority = bits & 4 != 0;
                            let current_target = bits & 8 != 0;
                            let terminal_target = bits & 16 != 0;
                            let same = current == Some(operation);
                            let previous = same && phase == 1 && participant;
                            let next = same && phase == 2 && participant;
                            let completed = receipt == 1 && completed_authority;
                            let rejected = receipt == 2 && rejected_authority;
                            let not_found = (!same && receipt == 0)
                                || (same && pending && !participant)
                                || (receipt == 1 && !completed_authority)
                                || (receipt == 2 && !rejected_authority);
                            let submit_pending = same && pending && current_target && participant;
                            let submit_completed = completed && terminal_target;
                            let submit_rejected = rejected && terminal_target;
                            let pairs = [
                                completed && next,
                                completed && not_found,
                                completed && previous,
                                next && not_found,
                                next && rejected,
                                not_found && previous,
                                not_found && rejected,
                                previous && rejected,
                                submit_completed && submit_pending,
                                submit_pending && submit_rejected,
                            ];
                            assert!(!premise || pairs.iter().all(|overlap| !overlap));
                            for (i, overlap) in pairs.into_iter().enumerate() {
                                overlaps_without_premise[i] += usize::from(overlap);
                            }
                            checked += 1;
                        }
                    }
                }
            }
        }
    }
    assert_eq!(checked, 8640);
    assert!(overlaps_without_premise.into_iter().all(|count| count > 0));
}
