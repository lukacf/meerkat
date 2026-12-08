use super::*;
use std::collections::{BTreeMap, BTreeSet};

fn binding(name: &str) -> Expr {
    Expr::Binding(name.into())
}
fn eq(a: Expr, b: Expr) -> Expr {
    Expr::Eq(Box::new(a), Box::new(b))
}
fn neq(a: Expr, b: Expr) -> Expr {
    Expr::Neq(Box::new(a), Box::new(b))
}
fn read(map: Expr, key: Expr, strict: bool) -> Expr {
    if strict {
        Expr::MapValue {
            map: Box::new(map),
            key: Box::new(key),
        }
    } else {
        Expr::MapGet {
            map: Box::new(map),
            key: Box::new(key),
        }
    }
}
fn present(map: Expr, key: Expr) -> Expr {
    Expr::MapContainsKey {
        map: Box::new(map),
        key: Box::new(key),
    }
}
fn contains(value: Expr) -> Expr {
    Expr::Contains {
        collection: Box::new(binding("set")),
        value: Box::new(value),
    }
}
fn refutes(a: &Expr, b: &Expr) -> bool {
    let checker = Refuter { helpers: &[] };
    checker.refutes(&checker.facts(a), &checker.facts(b))
}

#[test]
fn known_map_keys_connect_lenient_and_strict_reads_without_inverting_projections() {
    let loose = read(binding("m"), binding("x"), false);
    let strict = read(binding("m"), binding("x"), true);
    assert!(refutes(
        &eq(loose.clone(), binding("y")),
        &neq(strict.clone(), binding("y"))
    ));
    // Raw fact closure must not invent presence; normal guard extraction adds
    // it only for strict reads whose evaluation the guard really requires.
    assert!(!equality_facts_conflict(&[neq(
        loose.clone(),
        strict.clone()
    )]));
    assert!(equality_facts_conflict(&[
        present(binding("m"), binding("x")),
        neq(loose.clone(), strict.clone())
    ]));
    assert!(!refutes(
        &eq(loose.clone(), Expr::U64(0)),
        &Expr::Not(Box::new(present(binding("m"), binding("x"))))
    ));
    assert!(refutes(
        &eq(loose.clone(), binding("y")),
        &Expr::And(vec![
            contains(strict.clone()),
            Expr::Not(Box::new(contains(binding("y"))))
        ])
    ));
    assert!(refutes(
        &eq(loose.clone(), binding("y")),
        &neq(
            read(binding("n"), strict.clone(), false),
            read(binding("n"), binding("y"), false)
        )
    ));
    assert!(!refutes(
        &eq(loose, binding("y")),
        &neq(read(binding("n"), binding("x"), true), binding("y"))
    ));
    assert!(!refutes(
        &eq(
            read(binding("m"), binding("x"), true),
            read(binding("m"), binding("y"), true)
        ),
        &neq(binding("x"), binding("y"))
    ));
    // Neither the skipped strict read nor a disjunction contributes an
    // unconditional key-presence fact.
    assert!(!refutes(
        &Expr::Or(vec![Expr::Bool(true), eq(strict, Expr::U64(0))]),
        &Expr::Not(Box::new(present(binding("m"), binding("x"))))
    ));
}

#[test]
fn submit_rejection_pairs_need_their_identity_and_fence_equalities() {
    let schema = meerkat_machine_schema::catalog::dsl::dsl_mob_machine();
    let checker = Refuter {
        helpers: &schema.helpers,
    };
    let arm = |suffix: &str| {
        schema
            .transitions
            .iter()
            .find(|t| t.name.as_str() == format!("ResolveSubmitWorkRejection{suffix}"))
            .expect("submit rejection arm")
    };
    for later in [
        "RetiringAsMemberNotFound",
        "IdentityMember",
        "IdentityMemberUnreadableName",
        "NotExternallyAddressable",
        "PeerOnlyNotExternallyAddressable",
        "StaleSessionBinding",
    ] {
        for (earlier, needed_guard) in [
            ("CurrentRuntimeNotLive", "identity_binding_matches"),
            ("StaleFenceToken", "fence_token_matches"),
        ] {
            assert!(
                checker.refutes(
                    &checker.arm_facts(arm(earlier)),
                    &checker.arm_facts(arm(later))
                ),
                "{earlier} / {later}"
            );
            let mut weakened = arm(later).clone();
            let before = weakened.guards.len();
            weakened.guards.retain(|guard| guard.name != needed_guard);
            assert_eq!(weakened.guards.len() + 1, before);
            assert!(
                !checker.refutes(
                    &checker.arm_facts(arm(earlier)),
                    &checker.arm_facts(&weakened)
                ),
                "missing {needed_guard}: {earlier} / {later}"
            );
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Value {
    Number(u64),
    Bool(bool),
    Map(BTreeMap<u64, u64>),
    Set(BTreeSet<u64>),
}

// This evaluator is deliberately separate from the refuter, the generic
// kernel and schema lowering. Strict absent-key reads fail; tolerant numeric
// reads default to zero. Boolean operators short-circuit in source order.
fn evaluate(expr: &Expr, env: &BTreeMap<&str, Value>) -> Option<Value> {
    let number = |expr| match evaluate(expr, env)? {
        Value::Number(n) => Some(n),
        _ => None,
    };
    let truth = |expr| match evaluate(expr, env)? {
        Value::Bool(b) => Some(b),
        _ => None,
    };
    match expr {
        Expr::Binding(name) => env.get(name.as_str()).cloned(),
        Expr::U64(n) => Some(Value::Number(*n)),
        Expr::Bool(b) => Some(Value::Bool(*b)),
        Expr::Eq(a, b) => Some(Value::Bool(evaluate(a, env)? == evaluate(b, env)?)),
        Expr::Neq(a, b) => Some(Value::Bool(evaluate(a, env)? != evaluate(b, env)?)),
        Expr::MapContainsKey { map, key } => {
            let Value::Map(map) = evaluate(map, env)? else {
                return None;
            };
            Some(Value::Bool(map.contains_key(&number(key)?)))
        }
        Expr::MapGet { map, key } | Expr::MapValue { map, key } => {
            let Value::Map(map) = evaluate(map, env)? else {
                return None;
            };
            let found = map.get(&number(key)?).copied();
            if matches!(expr, Expr::MapValue { .. }) {
                Some(Value::Number(found?))
            } else {
                Some(Value::Number(found.unwrap_or(0)))
            }
        }
        Expr::Contains { collection, value } => {
            let Value::Set(set) = evaluate(collection, env)? else {
                return None;
            };
            Some(Value::Bool(set.contains(&number(value)?)))
        }
        Expr::Not(inner) => Some(Value::Bool(!truth(inner)?)),
        Expr::And(terms) => {
            for term in terms {
                if !truth(term)? {
                    return Some(Value::Bool(false));
                }
            }
            Some(Value::Bool(true))
        }
        Expr::Or(terms) => {
            for term in terms {
                if truth(term)? {
                    return Some(Value::Bool(true));
                }
            }
            Some(Value::Bool(false))
        }
        other => panic!("unsupported map-control expression: {other:?}"),
    }
}

#[test]
fn map_rules_preserve_every_concrete_shared_witness() {
    let mut atoms = vec![
        Expr::Bool(true),
        Expr::Bool(false),
        eq(binding("x"), binding("y")),
        eq(binding("m"), binding("n")),
    ];
    for map in ["m", "n"] {
        for key in ["x", "y"] {
            atoms.push(present(binding(map), binding(key)));
            for strict in [false, true] {
                let projected = read(binding(map), binding(key), strict);
                atoms.push(eq(projected.clone(), binding("y")));
                atoms.push(eq(projected.clone(), Expr::U64(0)));
                atoms.push(contains(projected.clone()));
                atoms.push(eq(read(binding("n"), projected, strict), Expr::U64(1)));
            }
        }
    }
    let equality = eq(read(binding("m"), binding("x"), false), binding("y"));
    let mut expressions = Vec::new();
    for atom in atoms {
        expressions.push(atom.clone());
        expressions.push(Expr::Not(Box::new(atom.clone())));
        expressions.push(Expr::And(vec![equality.clone(), atom.clone()]));
        expressions.push(Expr::And(vec![
            Expr::Not(Box::new(present(binding("m"), binding("x")))),
            atom.clone(),
        ]));
        expressions.push(Expr::Or(vec![present(binding("m"), binding("x")), atom]));
    }
    let map = |code: u64| {
        Value::Map(
            (0_u64..2)
                .filter_map(|key| match (code / 3_u64.pow(key as u32)) % 3 {
                    0 => None,
                    digit => Some((key, digit - 1)),
                })
                .collect(),
        )
    };
    let mut envs = Vec::new();
    for m in 0..9 {
        for n in 0..9 {
            for set in 0..4 {
                for x in 0..2 {
                    for y in 0..2 {
                        envs.push(BTreeMap::from([
                            ("m", map(m)),
                            ("n", map(n)),
                            ("x", Value::Number(x)),
                            ("y", Value::Number(y)),
                            (
                                "set",
                                Value::Set(
                                    (0..2).filter(|value| set & (1 << value) != 0).collect(),
                                ),
                            ),
                        ]));
                    }
                }
            }
        }
    }
    assert_eq!(envs.len(), 1296);
    let mut witnesses = vec![vec![0_u64; envs.len().div_ceil(64)]; expressions.len()];
    for (i, expr) in expressions.iter().enumerate() {
        for (j, env) in envs.iter().enumerate() {
            if evaluate(expr, env) == Some(Value::Bool(true)) {
                witnesses[i][j / 64] |= 1 << (j % 64);
            }
        }
    }
    let checker = Refuter { helpers: &[] };
    let facts: Vec<_> = expressions.iter().map(|expr| checker.facts(expr)).collect();
    let mut shared = 0;
    for (i, a) in expressions.iter().enumerate() {
        for (j, b) in expressions.iter().enumerate().skip(i) {
            if witnesses[i]
                .iter()
                .zip(&witnesses[j])
                .any(|(a, b)| a & b != 0)
            {
                shared += 1;
                assert!(
                    !checker.refutes(&facts[i], &facts[j]),
                    "refuted jointly satisfiable map expressions {a:?} / {b:?}"
                );
            }
        }
    }
    assert!(shared > 1000);
    eprintln!(
        "map congruence controls: {} expressions, {} environments, {shared} jointly satisfiable pairs",
        expressions.len(),
        envs.len()
    );
}
