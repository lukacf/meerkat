use super::*;

const INVARIANT: &str = "kickoff_starting_excludes_pending_and_cancelled";

fn separates(
    schema: &MachineSchema,
    first: &TransitionSchema,
    second: &TransitionSchema,
    subject: &Expr,
) -> bool {
    let checker = Refuter {
        helpers: &schema.helpers,
    };
    let Some(invariant) = schema.invariants.iter().find(|i| i.name == INVARIANT) else {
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
    let mut guards = checker.arm_facts(first);
    guards.extend(checker.arm_facts(second));
    let membership = Expr::Contains {
        collection: over.clone(),
        value: Box::new(subject.clone()),
    };
    // The actual guards must establish the quantified-domain membership.
    // A universal does not imply that its domain contains this identity.
    if !checker.refutes(&guards, &[Expr::Not(Box::new(membership))]) {
        return false;
    }
    guards.extend(checker.facts(&substitute(body, &[(binding.clone(), subject.clone())])));
    checker.refutes(&guards, &[])
}

#[test]
fn thirteen_kickoff_pairs_require_the_declared_phase_exclusion() {
    let schema = meerkat_machine_schema::catalog::dsl::dsl_mob_machine();
    let lines: Vec<_> = BASELINE
        .lines()
        .filter(|line| {
            line.starts_with("MobMachine ") && line.ends_with(&format!("invariant:{INVARIANT}"))
        })
        .collect();
    assert_eq!(lines.len(), 13);
    for line in lines {
        let parts: Vec<_> = line.split_whitespace().collect();
        let find = |name| {
            schema
                .transitions
                .iter()
                .find(|t| t.name.as_str() == name)
                .expect("arm")
        };
        let first = find(parts[3]);
        let second = find(parts[4]);
        let pending_pair = parts[2] == "input:KickoffMarkStarting";
        let subject = if pending_pair {
            Expr::Binding("member_id".into())
        } else {
            Expr::FieldAccess {
                base: Box::new(Expr::Binding("obligation".into())),
                field: FieldId::parse("agent_identity").expect("identity field"),
            }
        };
        let checker = Refuter {
            helpers: &schema.helpers,
        };
        assert!(
            !checker.refutes(&checker.arm_facts(first), &checker.arm_facts(second)),
            "conditional proof: {line}"
        );
        assert!(separates(&schema, first, second, &subject), "{line}");
        assert!(
            !separates(
                &schema,
                first,
                second,
                &Expr::Binding("other_identity".into())
            ),
            "different identity: {line}"
        );
        let mut unnamed = schema.clone();
        unnamed.invariants.retain(|i| i.name != INVARIANT);
        assert!(!separates(&unnamed, first, second, &subject));
        for which in 0..2 {
            let mut pair = [first.clone(), second.clone()];
            pair[which].guards.retain(|g| {
                ![
                    "member_kickoff_pending",
                    "member_kickoff_starting",
                    "member_kickoff_cancelled",
                ]
                .iter()
                .any(|field| mentions_field(&g.expr, field))
            });
            assert!(
                !separates(&schema, &pair[0], &pair[1], &subject),
                "removed arm {which} premise: {line}"
            );
        }
        for removed in 0..2 {
            let mut weakened = schema.clone();
            let invariant = weakened
                .invariants
                .iter_mut()
                .find(|i| i.name == INVARIANT)
                .expect("invariant");
            let Expr::Quantified { body, .. } = &mut invariant.expr else {
                panic!("universal")
            };
            let Expr::And(clauses) = body.as_mut() else {
                panic!("conjunction")
            };
            assert_eq!(clauses.len(), 2);
            clauses[removed] = Expr::Bool(true);
            let required = usize::from(!pending_pair);
            assert_eq!(
                separates(&weakened, first, second, &subject),
                removed != required,
                "removed clause {removed}: {line}"
            );
        }
    }
}

#[test]
fn kickoff_phase_oracle_keeps_distinct_identities_independent() {
    let mut valid = 0;
    let mut pending_overlap = 0;
    let mut cancelled_overlap = 0;
    let mut cross_identity_overlap = 0;
    for bits in 0u8..64 {
        let member = |set: usize, key: usize| bits & (1 << (2 * set + key)) != 0;
        let invariant = (0..2).all(|key| !member(0, key) || (!member(1, key) && !member(2, key)));
        valid += usize::from(invariant);
        for key in 0..2 {
            let pending = member(0, key) && member(1, key);
            let cancelled = member(0, key) && member(2, key);
            assert!(!(invariant && pending));
            assert!(!(invariant && cancelled));
            pending_overlap += usize::from(pending);
            cancelled_overlap += usize::from(cancelled);
        }
        cross_identity_overlap += usize::from(invariant && member(0, 0) && member(2, 1));
    }
    assert_eq!(valid, 25);
    assert_eq!((pending_overlap, cancelled_overlap), (32, 32));
    assert!(cross_identity_overlap > 0);
}

// This induction audit does not assume the guards or sampled payloads. Every
// transition has at most one insertion into these sets, and clears its exact
// identity from every conflicting set. Deletions (including conditional and
// loop deletions) cannot introduce an overlap. Unsupported writes fail closed.
const PHASE_FIELDS: [&str; 3] = [
    "member_kickoff_starting",
    "member_kickoff_pending",
    "member_kickoff_cancelled",
];

fn phase_writes(
    updates: &[meerkat_machine_schema::Update],
    nested: bool,
) -> Result<Vec<&meerkat_machine_schema::Update>, String> {
    use meerkat_machine_schema::Update;
    let mut writes = Vec::new();
    for update in updates {
        match update {
            Update::Conditional {
                then_updates,
                else_updates,
                ..
            } => {
                // Nested deletions are harmless; nested insertions require a
                // stronger proof than this deliberately narrow audit.
                phase_writes(then_updates, true)?;
                phase_writes(else_updates, true)?;
            }
            Update::ForEach { updates, .. } => {
                phase_writes(updates, true)?;
            }
            Update::Assign { field, .. }
            | Update::Increment { field, .. }
            | Update::Decrement { field, .. }
            | Update::MapInsert { field, .. }
            | Update::MapIncrement { field, .. }
            | Update::MapDecrement { field, .. }
            | Update::MapRemove { field, .. }
            | Update::SetInsert { field, .. }
            | Update::SetRemove { field, .. }
            | Update::SeqAppend { field, .. }
            | Update::SeqPrepend { field, .. }
            | Update::SeqPopFront { field, .. }
            | Update::SeqRemoveValue { field, .. }
            | Update::SeqRemoveAll { field, .. } => {
                if !PHASE_FIELDS.contains(&field.as_str()) {
                    continue;
                }
                match update {
                    Update::SetRemove { .. }
                    | Update::Assign {
                        expr: Expr::EmptySet,
                        ..
                    } => {}
                    Update::SetInsert { .. } if !nested => {}
                    _ => return Err(format!("unsupported phase write: {update:?}")),
                }
                writes.push(update);
            }
        }
    }
    Ok(writes)
}

fn preserves_phase_exclusion(updates: &[meerkat_machine_schema::Update]) -> Result<usize, String> {
    use meerkat_machine_schema::Update;
    fn stable_input_projection(expr: &Expr) -> bool {
        match expr {
            Expr::Binding(_) => true,
            Expr::FieldAccess { base, .. } => stable_input_projection(base),
            _ => false,
        }
    }
    let writes = phase_writes(updates, false)?;
    let insertions: Vec<_> = writes
        .iter()
        .filter_map(|update| {
            if let Update::SetInsert { field, value } = update {
                Some((field, value))
            } else {
                None
            }
        })
        .collect();
    if insertions.len() > 1 {
        return Err("multiple insertions need a stronger induction argument".into());
    }
    for (field, value) in &insertions {
        if !stable_input_projection(value) {
            return Err("insertion identity may depend on changing state".into());
        }
        let conflicts: &[&str] = if field.as_str() == PHASE_FIELDS[0] {
            &PHASE_FIELDS[1..]
        } else {
            &PHASE_FIELDS[..1]
        };
        for conflict in conflicts {
            if !writes.iter().any(|update| match update {
                Update::SetRemove {
                    field,
                    value: removed,
                } => field.as_str() == *conflict && removed == *value,
                Update::Assign {
                    field,
                    expr: Expr::EmptySet,
                } => field.as_str() == *conflict,
                _ => false,
            }) {
                return Err(format!(
                    "inserting {value:?} into {field} does not clear {conflict}"
                ));
            }
        }
    }
    Ok(insertions.len())
}

#[test]
fn kickoff_phase_exclusion_is_preserved_by_every_declared_update() {
    use meerkat_machine_schema::Update;
    let schema = meerkat_machine_schema::catalog::dsl::dsl_mob_machine();
    for field in PHASE_FIELDS {
        let init = schema
            .state
            .init
            .fields
            .iter()
            .find(|init| init.field.as_str() == field)
            .expect("initializer");
        assert_eq!(init.expr, Expr::EmptySet);
    }
    let mut insertions = 0;
    for arm in &schema.transitions {
        let count = preserves_phase_exclusion(&arm.updates)
            .unwrap_or_else(|error| panic!("{}: {error}", arm.name));
        insertions += count;
        if count == 0 {
            continue;
        }
        let inserted = arm
            .updates
            .iter()
            .find_map(|update| {
                if let Update::SetInsert { field, .. } = update {
                    PHASE_FIELDS
                        .contains(&field.as_str())
                        .then_some(field.as_str())
                } else {
                    None
                }
            })
            .expect("insertion");
        let conflicts: &[&str] = if inserted == PHASE_FIELDS[0] {
            &PHASE_FIELDS[1..]
        } else {
            &PHASE_FIELDS[..1]
        };
        for conflict in conflicts {
            let mut mutant = arm.updates.clone();
            mutant.retain(|update| !matches!(update, Update::SetRemove { field, .. } if field.as_str() == *conflict));
            assert!(
                preserves_phase_exclusion(&mutant).is_err(),
                "{}: missing {conflict} removal",
                arm.name
            );
            // Removing another identity cannot discharge the premise either.
            let mut mutant = arm.updates.clone();
            for update in &mut mutant {
                if let Update::SetRemove { field, value } = update
                    && field.as_str() == *conflict
                {
                    *value = Expr::Binding("unrelated_identity".into());
                }
            }
            assert!(
                preserves_phase_exclusion(&mutant).is_err(),
                "{}: unrelated {conflict} removal",
                arm.name
            );
        }
    }
    assert!(insertions >= 13);
    eprintln!(
        "kickoff phase induction: {} transitions inspected, {insertions} insertion arms",
        schema.transitions.len()
    );
}
