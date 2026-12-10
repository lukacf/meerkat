#![allow(clippy::expect_used, clippy::too_many_arguments)]

use crate::private_machine_codegen::{
    MachineGuardPrefixAdmission, MachineVerificationArtifacts,
    render_machine_guard_prefix_admission, render_machine_verification_artifacts,
};
use meerkat_machine_schema::catalog::dsl::{dsl_meerkat_machine, dsl_schedule_lifecycle_machine};
use meerkat_machine_schema::identity::{FieldId, InputVariantId, MachineId, TransitionId};
use meerkat_machine_schema::{
    Expr, FieldDisclosure, FieldInit, FieldSchema, Guard, MachineSchema, TriggerMatch, TypeRef,
    Update,
};
use std::collections::BTreeMap;

fn field(name: &str, ty: TypeRef) -> FieldSchema {
    FieldSchema {
        name: FieldId::parse(name).expect("field"),
        ty,
        disclosure: FieldDisclosure::Visible,
    }
}

fn guard(expr: Expr) -> Guard {
    Guard {
        name: "control".into(),
        expr,
    }
}

fn x_is_zero() -> Expr {
    Expr::Eq(Box::new(Expr::Binding("x".into())), Box::new(Expr::U64(0)))
}

/// The successor stores BOTH payload values. Graph comparison therefore detects
/// changed domains, argument order, dropped bindings and altered updates.
pub(super) fn fixture() -> MachineSchema {
    let mut schema = dsl_schedule_lifecycle_machine();
    schema.machine = MachineId::parse("GuardPrefixProbeMachine").expect("machine");
    schema.tlc_model = None;
    schema.ci_step_limit = Some(2);
    schema.invariants.clear();
    schema.helpers.clear();
    schema.derived.clear();
    schema.command_plans.clear();
    schema.input_field_domains.clear();
    schema.tlc_representative_inputs.clear();
    schema.deep_domain_overrides.clear();
    schema.state.terminal_phases.clear();
    schema.state.fields = vec![field("seen_x", TypeRef::U64), field("seen_y", TypeRef::U64)];
    schema.state.init.fields = ["seen_x", "seen_y"]
        .into_iter()
        .map(|name| FieldInit {
            field: FieldId::parse(name).expect("state field"),
            expr: Expr::U64(0),
        })
        .collect();
    schema
        .inputs
        .variants
        .retain(|variant| variant.name.as_str() == "Pause");
    schema.inputs.variants[0].fields = vec![field("x", TypeRef::U64), field("y", TypeRef::U64)];
    schema.signals.variants.clear();
    schema.effects.variants.clear();
    schema
        .transitions
        .retain(|arm| arm.name.as_str() == "PauseActiveOrPaused");
    let arm = &mut schema.transitions[0];
    arm.name = TransitionId::parse("PickZero").expect("arm");
    arm.from = vec![schema.state.init.phase.clone()];
    arm.to = schema.state.init.phase.clone();
    arm.on = TriggerMatch::Input {
        variant: InputVariantId::parse("Pause").expect("input"),
        bindings: vec![
            FieldId::parse("x").expect("x"),
            FieldId::parse("y").expect("y"),
        ],
    };
    arm.guards = vec![guard(x_is_zero())];
    arm.updates = [("seen_x", "x"), ("seen_y", "y")]
        .into_iter()
        .map(|(name, binding)| Update::Assign {
            field: FieldId::parse(name).expect("state field"),
            expr: Expr::Binding(binding.into()),
        })
        .collect();
    arm.emit.clear();
    schema
}

fn admit(
    schema: &MachineSchema,
    files: &MachineVerificationArtifacts,
) -> MachineGuardPrefixAdmission {
    render_machine_guard_prefix_admission(
        schema,
        &files.model,
        &files.exclusivity_model,
        &files.exclusivity_ci_cfg,
    )
    .expect("admission calculation")
    .expect("proved nonempty numeric domains")
}

fn next_text(model: &str) -> &str {
    model
        .split_once("ExclusivityNext ==\n")
        .expect("Next")
        .1
        .split_once("\n\n")
        .expect("Next end")
        .0
}

fn json_map(values: &BTreeMap<String, String>) -> String {
    values
        .iter()
        .map(|(key, value)| format!("{key:?}:{value:?}"))
        .collect::<Vec<_>>()
        .join(",")
}

/// Export inputs only. The separate serial recorder owns actual TLC execution,
/// SHA binding, graph comparison and every diagnostic/result receipt.
fn export(
    name: &str,
    expected_kind: &str,
    expected_text: &str,
    compare_graphs: bool,
    model: &str,
    incoming: &str,
    config: &str,
    candidate: &str,
    admission: Option<&MachineGuardPrefixAdmission>,
) {
    let Some(root) = std::env::var_os("MEERKAT_GUARD_PREFIX_CONTROLS") else {
        return;
    };
    let root = std::path::PathBuf::from(root);
    std::fs::create_dir_all(&root).expect("control root");
    // Each test owns disjoint case directories; the wrapper assembles the TSV
    // from these metadata rows after the Rust test process has drained.
    let case = root.join(name);
    for (side, companion, decision) in [
        ("reference", incoming, "original_reference"),
        (
            "candidate",
            candidate,
            if admission.is_some() {
                "optimized"
            } else {
                "fallback"
            },
        ),
    ] {
        let dir = case.join(side);
        std::fs::create_dir_all(&dir).expect("side directory");
        for (file, bytes) in [
            ("model.tla", model),
            ("exclusivity.tla", companion),
            ("incoming-exclusivity.tla", incoming),
            ("ci.cfg", config),
        ] {
            std::fs::write(dir.join(file), bytes).expect("control input");
        }
        let recipes = admission
            .map(|a| json_map(&a.domain_recipes))
            .unwrap_or_default();
        let transitions = admission
            .map(|a| {
                a.transitions
                    .iter()
                    .map(|(k, v)| format!("{k:?}:{v:?}"))
                    .collect::<Vec<_>>()
                    .join(",")
            })
            .unwrap_or_default();
        let receipt = format!(
            "{{\"schema\":\"GuardPrefixProbeMachine\",\"side\":{side:?},\"admission\":{decision:?},\"reason\":\"three-input-bound canonical admission or byte-preserving fallback\",\"admitted_transitions\":{{{transitions}}},\"domain_recipes\":{{{recipes}}}}}\n"
        );
        std::fs::write(dir.join("decision.json"), receipt).expect("decision");
    }
    let row = format!(
        "{name}\t{expected_kind}\t{expected_text}\t{}\n",
        if compare_graphs { "yes" } else { "no" }
    );
    std::fs::write(case.join("control.tsv"), row).expect("control inventory row");
}

#[test]
fn admitted_schedule_preserves_original_relation_and_observable_payloads() {
    let schema = fixture();
    let files = render_machine_verification_artifacts(&schema).expect("canonical files");
    // Handwritten old relation: independent of the new cut/dependency helper.
    assert_eq!(
        next_text(&files.exclusivity_model),
        "    \\/ (phase = \"Active\") /\\ \\E x \\in 0..2 : \\E y \\in 0..2 : Checked_PickZero(x, y)"
    );
    let admission = admit(&schema, &files);
    assert_eq!(admission.transitions["PickZero"], ["0..2", "0..2"]);
    assert_eq!(
        next_text(&admission.model),
        "    \\/ (phase = \"Active\") /\\ \\E x \\in 0..2 : (GuardPrefix_PickZero_0(x)) /\\ \\E y \\in 0..2 : Checked_PickZero(x, y)"
    );
    assert_eq!(
        admission
            .model
            .matches("GuardPrefix_PickZero_0(x) ==")
            .count(),
        1
    );
    assert!(
        admission
            .model
            .contains("    /\\ GuardPrefix_PickZero_0(x)")
    );
    let rerender = render_machine_verification_artifacts(&schema).expect("default unchanged");
    assert_eq!(files.model, rerender.model);
    assert_eq!(files.exclusivity_model, rerender.exclusivity_model);
    export(
        "numeric_graph",
        "pass",
        "",
        true,
        &files.model,
        &files.exclusivity_model,
        &files.exclusivity_ci_cfg,
        &admission.model,
        Some(&admission),
    );
}

#[test]
fn original_guard_order_protects_partial_guard() {
    let mut schema = fixture();
    schema.transitions[0].guards.push(guard(Expr::Or(vec![
        x_is_zero(),
        Expr::FieldAccess {
            base: Box::new(Expr::None),
            field: FieldId::parse("missing").expect("field"),
        },
    ])));
    let files = render_machine_verification_artifacts(&schema).expect("partial guard files");
    let admission = admit(&schema, &files);
    let next = next_text(&admission.model);
    assert!(
        next.find("GuardPrefix_PickZero_0").expect("first")
            < next.find("GuardPrefix_PickZero_1").expect("second")
    );
    export(
        "ordered_partial_guard",
        "pass",
        "",
        true,
        &files.model,
        &files.exclusivity_model,
        &files.exclusivity_ci_cfg,
        &admission.model,
        Some(&admission),
    );
}

#[test]
fn helper_or_unknown_dependency_blocks_later_independent_guard() {
    for expression in [
        Expr::Call {
            helper: "unclassified_control_helper".into(),
            args: vec![Expr::Binding("x".into())],
        },
        Expr::Binding("unclassified_binding".into()),
    ] {
        let mut schema = fixture();
        schema.transitions[0].guards = vec![guard(expression), guard(Expr::Bool(false))];
        let files = render_machine_verification_artifacts(&schema).expect("render barrier");
        assert!(
            render_machine_guard_prefix_admission(
                &schema,
                &files.model,
                &files.exclusivity_model,
                &files.exclusivity_ci_cfg
            )
            .expect("barrier decision")
            .is_none()
        );
    }
}

#[test]
fn all_forced_bindings_and_false_forced_membership_keep_original_schedule() {
    let mut schema = fixture();
    for input in &mut schema.inputs.variants[0].fields {
        input.ty = TypeRef::Bool;
    }
    for state in &mut schema.state.fields {
        state.ty = TypeRef::Bool;
    }
    for initial in &mut schema.state.init.fields {
        initial.expr = Expr::Bool(false);
    }
    schema.transitions[0].guards = ["x", "y"]
        .into_iter()
        .map(|binding| {
            guard(Expr::Eq(
                Box::new(Expr::Binding(binding.into())),
                Box::new(Expr::Bool(true)),
            ))
        })
        .collect();
    let files = render_machine_verification_artifacts(&schema).expect("forced files");
    assert!(
        render_machine_guard_prefix_admission(
            &schema,
            &files.model,
            &files.exclusivity_model,
            &files.exclusivity_ci_cfg
        )
        .expect("forced decision")
        .is_none()
    );
    assert!(!files.exclusivity_model.contains("GuardPrefix_"));
    export(
        "all_forced",
        "pass",
        "",
        true,
        &files.model,
        &files.exclusivity_model,
        &files.exclusivity_ci_cfg,
        &files.exclusivity_model,
        None,
    );

    schema.inputs.variants[0].fields[1].ty = TypeRef::U64;
    schema.state.fields[1].ty = TypeRef::U64;
    schema.state.init.fields[1].expr = Expr::U64(0);
    schema.transitions[0].guards.pop();
    schema
        .input_field_domains
        .push(meerkat_machine_schema::InputFieldDomain {
            input: InputVariantId::parse("Pause").expect("input"),
            field: FieldId::parse("x").expect("field"),
            domain: meerkat_machine_schema::InputFieldDomainKind::CiSamples(vec![
                meerkat_machine_schema::TlcValue::Bool(false),
            ]),
        });
    let files = render_machine_verification_artifacts(&schema).expect("restricted forced files");
    assert!(
        files
            .exclusivity_model
            .contains("TRUE \\in InputSamples_Pause_x")
    );
    assert!(
        render_machine_guard_prefix_admission(
            &schema,
            &files.model,
            &files.exclusivity_model,
            &files.exclusivity_ci_cfg
        )
        .expect("restricted decision")
        .is_none()
    );
    export(
        "false_forced_membership",
        "deadlock",
        "Deadlock reached",
        true,
        &files.model,
        &files.exclusivity_model,
        &files.exclusivity_ci_cfg,
        &files.exclusivity_model,
        None,
    );
}

#[test]
fn every_changed_input_preserves_original_companion() {
    let schema = fixture();
    let files = render_machine_verification_artifacts(&schema).expect("files");
    for (model, companion, cfg) in [
        (
            format!("{}\n\\* model mutation\n", files.model),
            files.exclusivity_model.clone(),
            files.exclusivity_ci_cfg.clone(),
        ),
        (
            files.model.clone(),
            files.exclusivity_model.replace(
                "NoAmbiguousTransition ==",
                "MutationNoAmbiguousTransition ==",
            ),
            files.exclusivity_ci_cfg.clone(),
        ),
        (
            files.model.clone(),
            files.exclusivity_model.clone(),
            format!("{}\n\\* config mutation\n", files.exclusivity_ci_cfg),
        ),
    ] {
        assert!(
            render_machine_guard_prefix_admission(&schema, &model, &companion, &cfg)
                .expect("changed input decision")
                .is_none()
        );
    }
}

#[test]
fn deep_hotspot_has_closed_domains_and_canonical_defaults_stay_original() {
    let schema = dsl_meerkat_machine();
    let files = render_machine_verification_artifacts(&schema).expect("Meerkat artifacts");
    let admission = render_machine_guard_prefix_admission(
        &schema,
        &files.model,
        &files.exclusivity_model,
        &files.exclusivity_deep_cfg,
    )
    .expect("Deep decision")
    .expect("Deep admits hotspot");
    assert_eq!(admission.transitions["RecoverInputLifecycleIdle"].len(), 19);
    assert!(admission.domain_recipes.contains_key("model:Some(v)"));
    assert!(
        admission
            .domain_recipes
            .keys()
            .any(|key| key.contains("InputPhaseValues"))
    );
    if let Some(root) = std::env::var_os("MEERKAT_GUARD_PREFIX_CONTROLS") {
        let root = std::path::PathBuf::from(root).join("canonical-meerkat");
        std::fs::create_dir_all(&root).expect("canonical evidence directory");
        for (name, bytes) in [
            ("model.tla", files.model.as_str()),
            ("exclusivity.tla", files.exclusivity_model.as_str()),
            ("exclusivity-deep.cfg", files.exclusivity_deep_cfg.as_str()),
            ("optimized-exclusivity.tla", admission.model.as_str()),
        ] {
            std::fs::write(root.join(name), bytes).expect("canonical byte-identity evidence");
        }
    }
    let line = next_text(&admission.model)
        .lines()
        .find(|line| line.contains("Checked_RecoverInputLifecycleIdle("))
        .expect("hot transition");
    assert!(
        line.find("GuardPrefix_RecoverInputLifecycleIdle_0")
            .expect("early prefix")
            < line.find("\\E run_id").expect("suffix")
    );
    let mut terminal_lines = 0;
    for line in next_text(&admission.model).lines() {
        if line.trim() == "\\/ ExclusivityTerminalStutter" {
            terminal_lines += 1;
            continue;
        }
        assert_eq!(
            line.split_whitespace()
                .filter(|token| token.starts_with("Checked_"))
                .count(),
            1,
            "rotation projection shape: {line}"
        );
    }
    assert_eq!(terminal_lines, 1, "retain the canonical terminal stutter");
    assert!(!files.exclusivity_model.contains("GuardPrefix_"));
}

#[test]
fn widening_shared_prefix_is_not_masked_by_an_intact_copy() {
    let mut schema = fixture();
    let mut second = schema.transitions[0].clone();
    second.name = TransitionId::parse("PickPositive").expect("name");
    second.guards = vec![guard(Expr::Gt(
        Box::new(Expr::Binding("x".into())),
        Box::new(Expr::U64(0)),
    ))];
    schema.transitions.push(second);
    let files = render_machine_verification_artifacts(&schema).expect("exclusive arms");
    let admission = admit(&schema, &files);
    export(
        "two_arms_graph",
        "pass",
        "",
        true,
        &files.model,
        &files.exclusivity_model,
        &files.exclusivity_ci_cfg,
        &admission.model,
        Some(&admission),
    );
    let prefix = admission
        .model
        .lines()
        .find(|line| line.starts_with("GuardPrefix_PickZero_0(x) == "))
        .expect("shared prefix");
    let candidate = admission
        .model
        .replacen(prefix, "GuardPrefix_PickZero_0(x) == TRUE", 1);
    let start = files
        .exclusivity_model
        .find("GuardEnabled_PickZero(x) ==\n")
        .expect("reference guard");
    let end = start
        + files.exclusivity_model[start..]
            .find("\n\n")
            .expect("reference guard end");
    let mut reference = files.exclusivity_model.clone();
    reference.replace_range(
        start..end,
        "GuardEnabled_PickZero(x) ==\n    /\\ phase = \"Active\"\n    /\\ TRUE",
    );
    export(
        "shared_prefix_widening",
        "invariant",
        "NoAmbiguousTransition",
        false,
        &files.model,
        &reference,
        &files.exclusivity_ci_cfg,
        &candidate,
        Some(&admission),
    );
    if let Some(root) = std::env::var_os("MEERKAT_GUARD_PREFIX_CONTROLS") {
        let side = std::path::PathBuf::from(root).join("shared_prefix_widening/candidate");
        std::fs::write(
            side.join("incoming-exclusivity.tla"),
            &files.exclusivity_model,
        )
        .expect("actual admission input");
        std::fs::write(
            side.join("pristine-optimized-exclusivity.tla"),
            &admission.model,
        )
        .expect("pre-mutation output");
        let receipt = std::fs::read_to_string(side.join("decision.json")).expect("decision");
        let receipt = receipt.replacen('{', "{\"post_generation_mutation\":\"single shared PickZero prefix replaced by TRUE after admission\",", 1);
        std::fs::write(side.join("decision.json"), receipt).expect("negative mutation provenance");
    }
    // Schema-level widening must also remain a real ambiguity control.
    schema.transitions[0].guards[0].expr = Expr::Bool(true);
    let files = render_machine_verification_artifacts(&schema).expect("AST widened arms");
    let admission = admit(&schema, &files);
    export(
        "ast_widening",
        "invariant",
        "NoAmbiguousTransition",
        false,
        &files.model,
        &files.exclusivity_model,
        &files.exclusivity_ci_cfg,
        &admission.model,
        Some(&admission),
    );
}

/// Handwritten original nested relation isolates TLC's evaluation behavior.
/// These deliberately noncanonical inputs MUST remain byte-for-byte unchanged.
#[test]
fn unknown_partial_empty_and_lazy_domains_fall_back_without_reordering_errors() {
    let schema = fixture();
    let config = "INIT Init\nNEXT Next\nCHECK_DEADLOCK FALSE\n";
    let cases = [
        ("false_guard_empty_suffix", "{}", "FALSE", "pass", ""),
        ("true_guard_empty_suffix", "{}", "TRUE", "pass", ""),
        ("false_guard_total_suffix", "{0, 1}", "FALSE", "pass", ""),
        ("true_guard_total_suffix", "{0, 1}", "TRUE", "pass", ""),
        (
            "false_guard_partial_suffix",
            "{[ok |-> 0].suffix_missing}",
            "FALSE",
            "error",
            "suffix_missing",
        ),
        (
            "false_guard_lazy_partial_suffix",
            "{v \\in SUBSET {0} : IF v = {} THEN TRUE ELSE [ok |-> 0].lazy_missing}",
            "FALSE",
            "error",
            "lazy_missing",
        ),
    ];
    for (name, domain, prefix, kind, expected) in cases {
        let model = format!(
            "---- MODULE model ----\nEXTENDS Naturals, FiniteSets\nVARIABLE seen\nInit == seen = 0\nNext == \\E first \\in {{0}} : \\E suffix \\in {domain} : ({prefix}) /\\ seen' = suffix\n====\n"
        );
        let companion = "---- MODULE exclusivity ----\nEXTENDS model\n====\n";
        assert!(
            render_machine_guard_prefix_admission(&schema, &model, companion, config)
                .expect("custom-domain fallback")
                .is_none()
        );
        export(
            name,
            kind,
            expected,
            kind == "pass",
            &model,
            companion,
            config,
            companion,
            None,
        );
    }
    for (name, relation, kind, expected) in [
        (
            "empty_first_skips_partial_suffix",
            "\\E first \\in {} : \\E suffix \\in {[ok |-> 0].later_missing} : seen' = suffix",
            "pass",
            "",
        ),
        (
            "partial_domain_error_order",
            "\\E first \\in {[ok |-> 0].first_missing} : \\E suffix \\in {[ok |-> 0].second_missing} : seen' = suffix",
            "error",
            "first_missing",
        ),
        (
            "false_forced_membership_after_partial_domain",
            "\\E suffix \\in {[ok |-> 0].domain_before_forced} : (TRUE \\in {FALSE}) /\\ seen' = suffix",
            "error",
            "domain_before_forced",
        ),
        (
            "wrong_phase_skips_partial_domain",
            "(seen = 1) /\\ \\E suffix \\in {[ok |-> 0].wrong_phase_missing} : seen' = suffix",
            "pass",
            "",
        ),
    ] {
        let model = format!(
            "---- MODULE model ----\nEXTENDS Naturals, FiniteSets\nVARIABLE seen\nInit == seen = 0\nNext == {relation}\n====\n"
        );
        let companion = "---- MODULE exclusivity ----\nEXTENDS model\n====\n";
        assert!(
            render_machine_guard_prefix_admission(&schema, &model, companion, config)
                .expect("ordered fallback")
                .is_none()
        );
        export(
            name,
            kind,
            expected,
            kind == "pass",
            &model,
            companion,
            config,
            companion,
            None,
        );
    }
}

#[test]
fn quantified_guard_shadowing_keeps_outer_domain_dependencies() {
    let mut schema = fixture();
    let quantified = |local: &str, domain_binding: &str| Expr::Quantified {
        quantifier: meerkat_machine_schema::Quantifier::All,
        binding: local.into(),
        over: Box::new(Expr::SeqLiteral(vec![Expr::Binding(domain_binding.into())])),
        body: Box::new(Expr::Eq(
            Box::new(Expr::Binding(local.into())),
            Box::new(Expr::U64(0)),
        )),
    };
    // Source/dependency-walker assertion only: TLA forbids some spelling
    // shadowing even though the AST's free-binding analysis must remain correct.
    schema.transitions[0]
        .guards
        .push(guard(quantified("y", "x")));
    let files = render_machine_verification_artifacts(&schema).expect("shadowed AST guard");
    let admission = admit(&schema, &files);
    assert!(
        next_text(&admission.model).contains("GuardPrefix_PickZero_1(x)"),
        "locally shadowed y must not demand the outer suffix binding"
    );
    assert!(!admission.model.contains("GuardPrefix_PickZero_1(x, y)"));

    // Actual graph controls use a fresh, legal TLA binder. They discriminate
    // whether the quantified domain depends on the first or the last payload.
    schema.transitions[0].guards[1] = guard(quantified("q", "x"));
    let files = render_machine_verification_artifacts(&schema).expect("fresh local guard");
    let admission = admit(&schema, &files);
    assert!(next_text(&admission.model).contains("GuardPrefix_PickZero_1(x)"));
    export(
        "quantified_fresh_local",
        "pass",
        "",
        true,
        &files.model,
        &files.exclusivity_model,
        &files.exclusivity_ci_cfg,
        &admission.model,
        Some(&admission),
    );

    schema.transitions[0].guards[1] = guard(quantified("q", "y"));
    let files = render_machine_verification_artifacts(&schema).expect("outer domain binding");
    let admission = admit(&schema, &files);
    assert!(
        !admission.model.contains("GuardPrefix_PickZero_1"),
        "the quantified domain reads outer y, so the guard must wait for it"
    );
    export(
        "quantified_outer_domain",
        "pass",
        "",
        true,
        &files.model,
        &files.exclusivity_model,
        &files.exclusivity_ci_cfg,
        &admission.model,
        Some(&admission),
    );
}
