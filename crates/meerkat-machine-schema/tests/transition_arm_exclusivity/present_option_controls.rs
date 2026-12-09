use super::*;

fn var(name: &str) -> Expr {
    Expr::Binding(name.into())
}
fn some(value: Expr) -> Expr {
    Expr::Some(Box::new(value))
}
fn read(owner: &str) -> Expr {
    Expr::MapGet {
        map: Box::new(var(owner)),
        key: Box::new(Expr::String("value".into())),
    }
}
fn eq(a: Expr, b: Expr) -> Expr {
    Expr::Eq(Box::new(a), Box::new(b))
}
fn lt(a: Expr, b: Expr) -> Expr {
    Expr::Lt(Box::new(a), Box::new(b))
}
fn refutes(facts: &[Expr]) -> bool {
    let checker = Refuter { helpers: &[] };
    checker.refutes(&checker.facts(&Expr::And(facts.to_vec())), &[])
}

#[test]
fn present_option_requires_the_same_owner_payload_and_evaluated_branch() {
    let known = eq(var("option"), some(var("x")));
    for comparison in [lt(var("x"), read("option")), lt(read("option"), var("x"))] {
        assert!(refutes(&[known.clone(), comparison.clone()]));
        assert!(!refutes(std::slice::from_ref(&comparison)));
        assert!(!refutes(&[
            eq(var("other"), some(var("x"))),
            comparison.clone()
        ]));
        assert!(!refutes(&[
            eq(var("option"), some(var("y"))),
            comparison.clone()
        ]));
        assert!(!refutes(&[
            Expr::Or(vec![known.clone(), Expr::Bool(true)]),
            comparison.clone(),
        ]));
        assert!(!refutes(&[
            Expr::Quantified {
                quantifier: meerkat_machine_schema::Quantifier::All,
                binding: "unused".into(),
                over: Box::new(var("possibly_empty_domain")),
                body: Box::new(known.clone()),
            },
            comparison.clone(),
        ]));
        assert!(refutes(&[
            eq(var("alias"), var("option")),
            eq(var("alias"), some(var("x"))),
            comparison,
        ]));
    }
    assert!(!refutes(&[
        eq(var("option"), Expr::None),
        eq(read("option"), Expr::U64(0)),
    ]));
    assert!(!refutes(&[
        known.clone(),
        Expr::Lte(Box::new(var("x")), Box::new(read("option"))),
    ]));
    assert!(refutes(&[
        known.clone(),
        Expr::Neq(Box::new(var("x")), Box::new(read("option"))),
    ]));
    let wrong_key = Expr::MapGet {
        map: Box::new(var("option")),
        key: Box::new(Expr::String("other".into())),
    };
    assert!(!refutes(&[known, lt(var("x"), wrong_key)]));
}

#[test]
fn present_option_supervisor_pairs_need_the_original_epoch_match() {
    let schema = meerkat_machine_schema::catalog::dsl::dsl_meerkat_machine();
    let checker = Refuter {
        helpers: &schema.helpers,
    };
    let find = |name: &str| {
        schema
            .transitions
            .iter()
            .find(|arm| arm.name.as_str() == name)
            .expect("transition")
    };
    let mut checked = 0;
    for phase in [
        "Idle",
        "Attached",
        "Running",
        "Retired",
        "Stopped",
        "Destroyed",
    ] {
        let mut pairs = vec![(
            "ResolveSupervisorAuthorizeAdmissionIdempotentAck",
            "ResolveSupervisorAuthorizeAdmissionStaleSupervisor",
            "supervisor_epoch_matches_current",
        )];
        if ["Idle", "Attached", "Running"].contains(&phase) {
            pairs.extend([
                (
                    "ResolveSupervisorAuthorizeAdmissionIdempotentAck",
                    "ResolveSupervisorAuthorizeAdmissionProceed",
                    "supervisor_epoch_matches_current",
                ),
                (
                    "SubmitSupervisorRotationAdoptCurrent",
                    "SubmitSupervisorRotationNew",
                    "target_is_exact_current",
                ),
                (
                    "SubmitSupervisorRotationAdoptCurrent",
                    "SubmitSupervisorRotationPersistRejected",
                    "target_is_exact_current",
                ),
            ]);
        }
        for (first, second, needed) in pairs {
            let first = find(&format!("{first}{phase}"));
            let second = find(&format!("{second}{phase}"));
            assert!(
                checker.refutes(&checker.arm_facts(first), &checker.arm_facts(second)),
                "{} / {}",
                first.name,
                second.name
            );
            let mut weakened = first.clone();
            let before = weakened.guards.len();
            weakened.guards.retain(|guard| guard.name != needed);
            assert_eq!(weakened.guards.len() + 1, before);
            assert!(
                !checker.refutes(&checker.arm_facts(&weakened), &checker.arm_facts(second)),
                "{} without {needed}",
                first.name
            );
            checked += 1;
        }
    }
    assert_eq!(checked, 15);
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Value {
    Number(u64),
    Optional(Option<u64>),
    Bool(bool),
}

// Independent finite interpretation: the refuter and kernel are not used.
// Absent tolerant numeric reads return zero, which must never be confused
// with evidence that an Option is present. Include both zero and u64::MAX.
fn evaluate(expr: &Expr, option: Option<u64>, other: Option<u64>, x: u64, y: u64) -> Value {
    let eval = |expr| evaluate(expr, option, other, x, y);
    let number = |expr| match eval(expr) {
        Value::Number(n) => n,
        value => panic!("not numeric: {value:?}"),
    };
    let truth = |expr| match eval(expr) {
        Value::Bool(b) => b,
        value => panic!("not Boolean: {value:?}"),
    };
    match expr {
        Expr::Binding(name) => match name.as_str() {
            "option" => Value::Optional(option),
            "other" => Value::Optional(other),
            "x" => Value::Number(x),
            "y" => Value::Number(y),
            _ => panic!("unknown binding"),
        },
        Expr::U64(n) => Value::Number(*n),
        Expr::Bool(b) => Value::Bool(*b),
        Expr::None => Value::Optional(None),
        Expr::Some(value) => Value::Optional(Some(number(value))),
        Expr::MapGet { map, key } => {
            assert_eq!(**key, Expr::String("value".into()));
            let Value::Optional(value) = eval(map) else {
                panic!("not optional")
            };
            Value::Number(value.unwrap_or(0))
        }
        Expr::Eq(a, b) => Value::Bool(eval(a) == eval(b)),
        Expr::Neq(a, b) => Value::Bool(eval(a) != eval(b)),
        Expr::Lt(a, b) => Value::Bool(number(a) < number(b)),
        Expr::Lte(a, b) => Value::Bool(number(a) <= number(b)),
        Expr::Not(inner) => Value::Bool(!truth(inner)),
        Expr::And(terms) => Value::Bool(terms.iter().all(truth)),
        Expr::Or(terms) => Value::Bool(terms.iter().any(truth)),
        _ => panic!("unsupported oracle expression: {expr:?}"),
    }
}

#[test]
fn present_option_proofs_are_sound_on_independent_finite_interpretations() {
    let mut atoms = vec![
        eq(var("option"), some(var("x"))),
        eq(var("option"), some(var("y"))),
        eq(var("other"), some(var("x"))),
        eq(var("option"), var("other")),
        eq(var("option"), Expr::None),
        eq(var("x"), var("y")),
        eq(read("option"), var("x")),
        lt(read("option"), var("x")),
        lt(var("x"), read("option")),
        lt(read("other"), var("x")),
        lt(var("x"), var("y")),
        Expr::Lte(Box::new(var("x")), Box::new(read("option"))),
    ];
    let known = atoms[0].clone();
    atoms.push(Expr::Or(vec![known.clone(), Expr::Bool(true)]));
    atoms.push(Expr::And(vec![known, eq(var("x"), var("y"))]));
    let originals = atoms.clone();
    atoms.extend(originals.into_iter().map(|atom| Expr::Not(Box::new(atom))));
    let values = [0, 1, u64::MAX];
    let options = [None, Some(0), Some(1), Some(u64::MAX)];
    let mut proved = 0;
    let mut satisfiable = 0;
    for (i, first) in atoms.iter().enumerate() {
        for second in &atoms[i..] {
            let proof = refutes(&[first.clone(), second.clone()]);
            let has_witness = options.iter().any(|option| {
                options.iter().any(|other| {
                    values.iter().any(|x| {
                        values.iter().any(|y| {
                            evaluate(first, *option, *other, *x, *y) == Value::Bool(true)
                                && evaluate(second, *option, *other, *x, *y) == Value::Bool(true)
                        })
                    })
                })
            });
            assert!(
                !(proof && has_witness),
                "false proof: {first:?} / {second:?}"
            );
            proved += usize::from(proof);
            satisfiable += usize::from(has_witness);
        }
    }
    assert!(proved > 20, "oracle must check real proofs");
    assert!(satisfiable > 100, "oracle must check possible overlaps");
}
