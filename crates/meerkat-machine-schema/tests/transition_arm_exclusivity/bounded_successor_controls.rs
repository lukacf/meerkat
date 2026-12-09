use super::*;

fn binding(name: &str) -> Expr {
    Expr::Binding(name.into())
}
fn eq(a: Expr, b: Expr) -> Expr {
    Expr::Eq(Box::new(a), Box::new(b))
}
fn add(a: Expr, b: Expr) -> Expr {
    Expr::Add(Box::new(a), Box::new(b))
}
fn bounded(name: &str) -> Expr {
    Expr::Lt(Box::new(binding(name)), Box::new(Expr::U64Max))
}
fn refutes(facts: &[Expr]) -> bool {
    let checker = Refuter { helpers: &[] };
    checker.refutes(&checker.facts(&Expr::And(facts.to_vec())), &[])
}

#[test]
fn bounded_successor_requires_the_same_value_and_a_nonoverflow_bound() {
    let same = eq(binding("x"), add(binding("x"), Expr::U64(1)));
    assert!(refutes(&[same.clone(), bounded("x")]));
    assert!(!refutes(std::slice::from_ref(&same)));
    assert!(!refutes(&[same.clone(), bounded("y")]));
    assert!(!refutes(&[
        same,
        Expr::Or(vec![bounded("x"), Expr::Bool(true)])
    ]));
    assert!(refutes(&[
        eq(binding("x"), binding("y")),
        eq(binding("y"), add(binding("x"), Expr::U64(1))),
        bounded("y"),
    ]));
    assert!(!refutes(&[
        eq(binding("x"), add(binding("y"), Expr::U64(1))),
        bounded("x")
    ]));
    assert!(!refutes(&[
        eq(binding("x"), add(binding("x"), Expr::U64(0))),
        bounded("x")
    ]));
    assert!(!refutes(&[
        eq(binding("x"), add(binding("x"), Expr::U64(1))),
        Expr::Lte(Box::new(binding("x")), Box::new(Expr::U64Max)),
    ]));
}

#[test]
fn playback_pairs_need_their_original_nonoverflow_guard() {
    let schema = meerkat_machine_schema::catalog::dsl::dsl_meerkat_machine();
    let checker = Refuter {
        helpers: &schema.helpers,
    };
    for phase in ["Idle", "Attached", "Running"] {
        let find = |family: &str| {
            schema
                .transitions
                .iter()
                .find(|arm| arm.name.as_str() == format!("{family}{phase}"))
                .expect("playback arm")
        };
        let first = find("AdvanceLiveAssistantPlaybackSegment");
        let second = find("ReplayLiveAssistantPlaybackSegment");
        let a = checker.arm_facts(first);
        let b = checker.arm_facts(second);
        assert!(checker.refutes(&a, &b), "{phase}");
        let without_bound = |facts: &[Expr]| {
            let reduced: Vec<_> = facts
                .iter()
                .filter(|fact| **fact != bounded("previous_segment"))
                .cloned()
                .collect();
            assert_eq!(reduced.len() + 1, facts.len(), "exact upper-bound fact");
            reduced
        };
        assert!(
            !checker.refutes(&without_bound(&a), &without_bound(&b)),
            "{phase} without bound"
        );
        assert!(
            checker.refutes(&without_bound(&a), &b),
            "either arm's bound is enough"
        );
    }
}

// Separate finite oracles for unbounded model arithmetic and Rust's release
// wrapping arithmetic. The checker still requires a bound: unchecked overflow
// is not a defined debug execution, and supplies no arithmetic proof here.
fn number(expr: &Expr, values: &[u64; 3], wrapping: bool) -> u128 {
    match expr {
        Expr::Binding(name) => u128::from(
            values[match name.as_str() {
                "x" => 0,
                "y" => 1,
                "z" => 2,
                _ => panic!("unknown number binding {name}"),
            }],
        ),
        Expr::U64(value) => u128::from(*value),
        Expr::U64Max => u128::from(u64::MAX),
        Expr::Add(a, b) => {
            let sum = number(a, values, wrapping) + number(b, values, wrapping);
            if wrapping {
                sum % (u128::from(u64::MAX) + 1)
            } else {
                sum
            }
        }
        _ => panic!("unsupported numeric oracle expression {expr:?}"),
    }
}
fn evaluate(expr: &Expr, values: &[u64; 3], wrapping: bool) -> bool {
    match expr {
        Expr::Bool(value) => *value,
        Expr::Eq(a, b) => number(a, values, wrapping) == number(b, values, wrapping),
        Expr::Neq(a, b) => number(a, values, wrapping) != number(b, values, wrapping),
        Expr::Lt(a, b) => number(a, values, wrapping) < number(b, values, wrapping),
        Expr::Lte(a, b) => number(a, values, wrapping) <= number(b, values, wrapping),
        Expr::Gt(a, b) => number(a, values, wrapping) > number(b, values, wrapping),
        Expr::Gte(a, b) => number(a, values, wrapping) >= number(b, values, wrapping),
        Expr::Not(inner) => !evaluate(inner, values, wrapping),
        Expr::And(terms) => terms.iter().all(|term| evaluate(term, values, wrapping)),
        Expr::Or(terms) => terms.iter().any(|term| evaluate(term, values, wrapping)),
        _ => panic!("unsupported boolean oracle expression {expr:?}"),
    }
}

#[test]
fn bounded_successor_preserves_every_arithmetic_witness() {
    let mut atoms = vec![Expr::Bool(true), Expr::Bool(false)];
    for lhs in ["x", "y", "z"] {
        for rhs in ["x", "y", "z"] {
            atoms.push(eq(binding(lhs), binding(rhs)));
            for increment in [0, 1, 2, u64::MAX] {
                atoms.push(eq(binding(lhs), add(binding(rhs), Expr::U64(increment))));
            }
        }
        atoms.push(bounded(lhs));
        atoms.push(Expr::Lte(Box::new(binding(lhs)), Box::new(Expr::U64Max)));
        for limit in [0, 1, u64::MAX - 1, u64::MAX] {
            atoms.push(Expr::Lte(
                Box::new(binding(lhs)),
                Box::new(Expr::U64(limit)),
            ));
            atoms.push(eq(binding(lhs), Expr::U64(limit)));
        }
    }
    let mut expressions = Vec::new();
    for atom in atoms {
        expressions.push(atom.clone());
        expressions.push(Expr::Not(Box::new(atom.clone())));
        expressions.push(Expr::And(vec![bounded("x"), atom.clone()]));
        expressions.push(Expr::And(vec![
            eq(binding("x"), binding("y")),
            atom.clone(),
        ]));
        expressions.push(Expr::Or(vec![bounded("x"), atom]));
    }
    let domain = [0, 1, 2, u64::MAX - 2, u64::MAX - 1, u64::MAX];
    let envs: Vec<_> = domain
        .into_iter()
        .flat_map(|x| {
            domain.into_iter().flat_map(move |y| {
                domain
                    .into_iter()
                    .flat_map(move |z| [false, true].map(|wrapping| ([x, y, z], wrapping)))
            })
        })
        .collect();
    let mut witnesses = vec![vec![0_u64; envs.len().div_ceil(64)]; expressions.len()];
    for (i, expr) in expressions.iter().enumerate() {
        for (j, env) in envs.iter().enumerate() {
            if evaluate(expr, &env.0, env.1) {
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
                    "refuted jointly satisfiable arithmetic: {a:?} / {b:?}"
                );
            }
        }
    }
    assert!(shared > 1000);
    eprintln!(
        "bounded successor oracle: {} expressions, {} environments, {shared} jointly satisfiable pairs",
        expressions.len(),
        envs.len()
    );
}
