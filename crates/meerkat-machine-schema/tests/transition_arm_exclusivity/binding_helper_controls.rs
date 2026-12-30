use super::*;

const ACTIVE: &str = "mob_machine_placed_carrier_binding_active";
const REVOKED: &str = "mob_machine_placed_carrier_binding_confirmed_revoked";
const PAIRS: &[(&str, &str)] = &[
    (
        "RetireRemoteConfirmedRevokedRunning",
        "RetireRemoteReleasingRunning",
    ),
    (
        "RetireRemoteConfirmedRevokedStopped",
        "RetireRemoteReleasingStopped",
    ),
    (
        "AdmitDestroyMemberRetireConfirmedRevokedRunning",
        "AdmitDestroyMemberRetireRemoteRunning",
    ),
    (
        "AdmitDestroyMemberRetireConfirmedRevokedStopped",
        "AdmitDestroyMemberRetireRemoteStopped",
    ),
    ("RetireMemberRemote", "RetireMemberRemoteConfirmedRevoked"),
];

fn call(helper: &str, args: &[&str]) -> Expr {
    Expr::Call {
        helper: helper.to_owned(),
        args: args
            .iter()
            .map(|arg| Expr::Binding((*arg).into()))
            .collect(),
    }
}

#[test]
fn binding_helpers_require_the_same_placement_host_phase_and_identity() {
    let schema = meerkat_machine_schema::catalog::dsl::dsl_mob_machine();
    let checker = Refuter {
        helpers: &schema.helpers,
    };
    let active = call(
        ACTIVE,
        &[
            "placement",
            "current",
            "phases",
            "host_generations",
            "identity",
        ],
    );
    let revoked_args = ["placement", "current", "phases", "revocations", "identity"];
    let refutes =
        |revoked: Expr| checker.refutes(&checker.facts(&active), &checker.facts(&revoked));
    assert!(refutes(call(REVOKED, &revoked_args)));
    for index in [0, 2, 4] {
        let mut different = revoked_args;
        different[index] = "different";
        assert!(
            !refutes(call(REVOKED, &different)),
            "argument {index} cannot be assumed equal"
        );
    }
    // The generation maps need not agree for this proof: the same host's
    // phase alone cannot be both Bound and not Bound.
    let mut different_generation = revoked_args;
    different_generation[1] = "other_generations";
    assert!(refutes(call(REVOKED, &different_generation)));
    assert!(!refutes(Expr::Not(Box::new(call(REVOKED, &revoked_args)))));
    assert!(!refutes(Expr::Or(vec![
        Expr::Bool(true),
        call(REVOKED, &revoked_args)
    ])));
}

fn remove_bound_premise(expr: &mut Expr) -> usize {
    if let Expr::Eq(_, right) = expr
        && let Expr::Some(value) = &**right
        && let Expr::NamedVariant { enum_name, variant } = &**value
        && enum_name.as_str() == "HostBindPhase"
        && variant.as_str() == "Bound"
    {
        *expr = Expr::Bool(true);
        return 1;
    }
    match expr {
        Expr::And(terms) | Expr::Or(terms) => terms.iter_mut().map(remove_bound_premise).sum(),
        Expr::IfElse {
            condition,
            then_expr,
            else_expr,
        } => {
            remove_bound_premise(condition)
                + remove_bound_premise(then_expr)
                + remove_bound_premise(else_expr)
        }
        _ => 0,
    }
}

#[test]
fn retirement_pairs_are_proved_by_the_declared_bound_premise() {
    let schema = meerkat_machine_schema::catalog::dsl::dsl_mob_machine();
    let checker = Refuter {
        helpers: &schema.helpers,
    };
    let mut mutant = schema.clone();
    let helper = mutant
        .helpers
        .iter_mut()
        .find(|helper| helper.name == ACTIVE)
        .expect("symbolic active helper");
    assert_eq!(remove_bound_premise(&mut helper.body), 1);
    let weakened = Refuter {
        helpers: &mutant.helpers,
    };
    for (first, second) in PAIRS {
        let arm = |name: &str| {
            schema
                .transitions
                .iter()
                .find(|arm| arm.name.as_str() == name)
                .expect("original arm")
        };
        let a = arm(first);
        let b = arm(second);
        assert!(
            checker.refutes(&checker.arm_facts(a), &checker.arm_facts(b)),
            "{first}/{second}"
        );
        assert!(
            !weakened.refutes(&weakened.arm_facts(a), &weakened.arm_facts(b)),
            "without Bound premise: {first}/{second}"
        );
    }
}
