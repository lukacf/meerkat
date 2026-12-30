//! Native source controls for the tool-private, TLA-only dead payload proof.
#![allow(clippy::expect_used)]

use super::guard_prefix_controls::fixture;
use crate::private_machine_codegen::{
    MachineGuardPrefixAdmission, MachineVerificationArtifacts,
    render_machine_guard_prefix_admission, render_machine_verification_artifacts,
    render_typed_machine_guard_prefix_admission, render_typed_machine_verification_artifacts,
};
use meerkat_machine_schema::identity::{FieldId, InputVariantId, TransitionId};
use meerkat_machine_schema::{
    Expr, Guard, HelperSchema, InputFieldDomain, InputFieldDomainKind, MachineSchema, Quantifier,
    TriggerMatch, TypeRef, Update,
};

fn admitted(schema: &MachineSchema) -> Option<MachineGuardPrefixAdmission> {
    let files = render_machine_verification_artifacts(schema).expect("canonical");
    render_machine_guard_prefix_admission(
        schema,
        &files.model,
        &files.exclusivity_model,
        &files.exclusivity_ci_cfg,
    )
    .expect("admission calculation")
}

fn unused_fixture() -> MachineSchema {
    let mut schema = fixture();
    schema.transitions[0].guards.clear();
    schema.transitions[0].updates.clear();
    schema
}

#[test]
fn no_guard_action_can_admit_all_unused_bindings() {
    let schema = unused_fixture();
    let files = render_machine_verification_artifacts(&schema).expect("canonical");
    let proof = admitted(&schema).expect("dead payloads admit without a guard cut");
    assert_eq!(proof.dead_bindings["PickZero"], ["x", "y"]);
    assert_eq!(proof.transitions["PickZero"], ["0..2", "0..2"]);
    let next = proof
        .model
        .split_once("ExclusivityNext ==")
        .expect("Next")
        .1;
    assert_eq!(next.matches("CHOOSE").count(), 2);
    assert!(next.contains("Checked_PickZero(x, y)"));
    // Every definition before Next, including the complete Checked wrapper,
    // remains exact. Only finite redundant enumeration changes.
    assert_eq!(
        proof
            .model
            .split_once("ExclusivityNext ==")
            .expect("Next")
            .0,
        files
            .exclusivity_model
            .split_once("ExclusivityNext ==")
            .expect("Next")
            .0
    );
    let after = render_machine_verification_artifacts(&schema).expect("canonical again");
    assert_eq!(after.model, files.model);
    assert_eq!(after.exclusivity_model, files.exclusivity_model);
    assert_eq!(after.exclusivity_ci_cfg, files.exclusivity_ci_cfg);
    assert_eq!(after.exclusivity_deep_cfg, files.exclusivity_deep_cfg);
    export_pair(
        "dead_all_graph",
        "pass",
        "",
        "yes",
        &files,
        Some(&proof),
        None,
    );
}

#[test]
fn update_and_guard_payloads_remain_observable() {
    let mut schema = unused_fixture();
    schema.transitions[0].updates.push(Update::Assign {
        field: FieldId::parse("seen_x").expect("field"),
        expr: Expr::Binding("x".into()),
    });
    let files = render_machine_verification_artifacts(&schema).expect("mixed files");
    let proof = admitted(&schema).expect("unused y");
    assert_eq!(proof.dead_bindings["PickZero"], ["y"]);
    export_pair(
        "dead_mixed_graph",
        "pass",
        "",
        "yes",
        &files,
        Some(&proof),
        None,
    );
    let before = "Checked_PickZero(x, y)";
    let (definitions, next) = proof.model.split_once("ExclusivityNext ==").expect("Next");
    assert_eq!(next.matches(before).count(), 1);
    let changed = format!(
        "{definitions}ExclusivityNext =={}",
        next.replacen(before, "Checked_PickZero(0, y)", 1)
    );
    export_pair(
        "dead_payload_erasure",
        "pass",
        "",
        "different",
        &files,
        Some(&proof),
        Some(&changed),
    );
    schema.transitions[0].guards.push(Guard {
        name: "uses_y".into(),
        expr: Expr::Eq(Box::new(Expr::Binding("y".into())), Box::new(Expr::U64(0))),
    });
    let result = admitted(&schema);
    assert!(result.is_none_or(|proof| !proof.dead_bindings.contains_key("PickZero")));
}

#[test]
fn overlap_only_payload_is_not_dead() {
    let mut schema = unused_fixture();
    let mut sibling = schema.transitions[0].clone();
    sibling.name = TransitionId::parse("Sibling").expect("transition");
    sibling.guards.push(Guard {
        name: "other_arm_reads_x".into(),
        expr: Expr::Eq(Box::new(Expr::Binding("x".into())), Box::new(Expr::U64(1))),
    });
    schema.transitions.push(sibling);
    let files = render_machine_verification_artifacts(&schema).expect("overlap files");
    let proof = admitted(&schema).expect("unused y only");
    export_pair(
        "dead_overlap_invariant",
        "invariant",
        "NoAmbiguousTransition",
        "no",
        &files,
        Some(&proof),
        None,
    );
    assert_eq!(proof.dead_bindings["PickZero"], ["y"]);
    assert!(
        !proof.dead_bindings["PickZero"]
            .iter()
            .any(|name| name == "x")
    );
}

#[test]
fn empty_payload_domain_refuses_dead_binding_admission() {
    let mut schema = unused_fixture();
    schema.input_field_domains.push(InputFieldDomain {
        input: InputVariantId::parse("Pause").expect("input"),
        field: FieldId::parse("x").expect("field"),
        domain: InputFieldDomainKind::CiSamples(vec![]),
    });
    assert!(admitted(&schema).is_none());
}

#[test]
fn changed_model_config_or_checked_companion_cannot_use_dead_proof() {
    let schema = unused_fixture();
    let files = render_machine_verification_artifacts(&schema).expect("canonical");
    for (model, companion, cfg) in [
        (
            format!("{}\n\\* changed", files.model),
            files.exclusivity_model.clone(),
            files.exclusivity_ci_cfg.clone(),
        ),
        (
            files.model.clone(),
            format!("{}\n\\* changed", files.exclusivity_model),
            files.exclusivity_ci_cfg.clone(),
        ),
        (
            files.model.clone(),
            files.exclusivity_model.clone(),
            format!("{}\n\\* changed", files.exclusivity_ci_cfg),
        ),
    ] {
        assert!(
            render_machine_guard_prefix_admission(&schema, &model, &companion, &cfg)
                .expect("admission calculation")
                .is_none()
        );
    }
}

#[test]
fn real_runtime_effect_payloads_are_only_unused_in_the_generated_tla_relation() {
    let schema = meerkat_machine_schema::catalog::dsl::dsl_typed_meerkat_machine();
    let view = schema.view();
    let transition = view
        .transitions
        .iter()
        .find(|arm| arm.name.as_str() == "ClassifyRuntimeAuthorityReconciliation")
        .expect("real target");
    assert_eq!(transition.on.bindings().len(), 9);
    assert!(
        !transition.emit.is_empty(),
        "runtime effects are outside the TLA-only proof"
    );
    let files = render_typed_machine_verification_artifacts(&schema).expect("canonical");
    let proof = render_typed_machine_guard_prefix_admission(
        &schema,
        &files.model,
        &files.exclusivity_model,
        &files.exclusivity_deep_cfg,
    )
    .expect("admission")
    .expect("optimized");
    assert_eq!(
        proof.dead_bindings["ClassifyRuntimeAuthorityReconciliation"].len(),
        9
    );
    assert_eq!(
        proof.transitions["ClassifyRuntimeAuthorityReconciliation"].len(),
        9
    );
    assert_eq!(
        proof.model.matches("\nChecked_").count(),
        files.exclusivity_model.matches("\nChecked_").count()
    );
    assert_eq!(
        proof.model.matches("CONSTANT").count(),
        files.exclusivity_model.matches("CONSTANT").count()
    );
}

/// Separate fixed suite; shared execution and graph machinery owns all JVMs.
/// The reference retains the canonical Checked definitions and complete state.
fn export_pair(
    name: &str,
    kind: &str,
    expected: &str,
    relation: &str,
    files: &MachineVerificationArtifacts,
    admission: Option<&MachineGuardPrefixAdmission>,
    mutant: Option<&str>,
) {
    export_text(
        name,
        kind,
        expected,
        relation,
        &files.model,
        &files.exclusivity_model,
        &files.exclusivity_ci_cfg,
        admission,
        mutant,
    );
}

#[allow(clippy::too_many_arguments)]
fn export_text(
    name: &str,
    kind: &str,
    expected: &str,
    relation: &str,
    model: &str,
    incoming: &str,
    cfg: &str,
    admission: Option<&MachineGuardPrefixAdmission>,
    mutant: Option<&str>,
) {
    let Some(root) = std::env::var_os("MEERKAT_DEAD_BINDING_CONTROLS") else {
        return;
    };
    let root = std::path::PathBuf::from(root);
    std::fs::create_dir_all(&root).expect("export root");
    let case = root.join(name);
    std::fs::create_dir(&case).expect("fresh case directory required");
    for side in ["reference", "candidate"] {
        let dir = case.join(side);
        std::fs::create_dir(&dir).expect("fresh side");
        let companion = if side == "reference" {
            incoming
        } else {
            mutant.unwrap_or_else(|| admission.map_or(incoming, |proof| proof.model.as_str()))
        };
        for (file, bytes) in [
            ("model.tla", model),
            ("incoming-exclusivity.tla", incoming),
            ("exclusivity.tla", companion),
            ("ci.cfg", cfg),
        ] {
            std::fs::write(dir.join(file), bytes).expect("input");
        }
        let mut decision = serde_json::json!({
            "schema": "GuardPrefixProbeMachine", "side": side,
            "admission": if side == "reference" { "original_reference" } else if admission.is_some() { "optimized" } else { "fallback" },
            "reason": "canonical admission or exact unchanged fallback; generated TLA relation only",
            "admitted_transitions": admission.map(|proof| &proof.transitions).cloned().unwrap_or_default(),
            "domain_recipes": admission.map(|proof| &proof.domain_recipes).cloned().unwrap_or_default(),
            "binding_orders": admission.map(|proof| &proof.binding_orders).cloned().unwrap_or_default(),
            "dead_bindings": admission.map(|proof| &proof.dead_bindings).cloned().unwrap_or_default(),
            "evaluation_scope": "complete labelled states, initial states and distinct successor relation; Checked definitions separately unchanged; no tuple multiplicity or runtime effect equivalence claim",
        });
        if side == "candidate" && mutant.is_some() {
            let proof = admission.expect("mutant requires pristine admission");
            std::fs::write(dir.join("pristine-optimized-exclusivity.tla"), &proof.model)
                .expect("pristine");
            decision["post_generation_mutation"] =
                "only the live x argument in Next Checked call replaced by 0 after admission"
                    .into();
        }
        std::fs::write(
            dir.join("decision.json"),
            serde_json::to_vec_pretty(&decision).expect("json"),
        )
        .expect("decision");
    }
    std::fs::write(
        case.join("control.tsv"),
        format!("{name}\t{kind}\t{expected}\t{relation}\n"),
    )
    .expect("inventory");
}

#[test]
fn guard_only_payload_is_retained_and_unused_suffix_is_reduced() {
    let mut schema = unused_fixture();
    schema.transitions[0].guards.push(Guard {
        name: "uses_x".into(),
        expr: Expr::Eq(Box::new(Expr::Binding("x".into())), Box::new(Expr::U64(1))),
    });
    let files = render_machine_verification_artifacts(&schema).expect("guard files");
    let proof = admitted(&schema).expect("dead suffix");
    assert_eq!(proof.dead_bindings["PickZero"], ["y"]);
    export_pair(
        "dead_guard_graph",
        "pass",
        "",
        "yes",
        &files,
        Some(&proof),
        None,
    );
}

#[test]
fn helper_and_quantified_bodies_refuse_dead_binding_certificates() {
    let mut schema = unused_fixture();
    schema.helpers.push(HelperSchema {
        name: "ReadsX".into(),
        params: vec![schema.inputs.variants[0].fields[0].clone()],
        returns: TypeRef::Bool,
        body: Expr::Eq(Box::new(Expr::Binding("x".into())), Box::new(Expr::U64(0))),
    });
    schema.transitions[0].guards.push(Guard {
        name: "helper".into(),
        expr: Expr::Call {
            helper: "ReadsX".into(),
            args: vec![Expr::Binding("x".into())],
        },
    });
    let files = render_machine_verification_artifacts(&schema).expect("helper files");
    let proof = admitted(&schema);
    assert!(
        proof
            .as_ref()
            .is_none_or(|proof| proof.dead_bindings.is_empty())
    );
    export_pair(
        "dead_helper_refusal",
        "pass",
        "",
        "yes",
        &files,
        proof.as_ref(),
        None,
    );

    schema.helpers.clear();
    schema.transitions[0].guards[0].expr = Expr::Quantified {
        quantifier: Quantifier::All,
        binding: "q".into(),
        over: Box::new(Expr::SeqLiteral(vec![Expr::Binding("x".into())])),
        body: Box::new(Expr::Eq(
            Box::new(Expr::Binding("q".into())),
            Box::new(Expr::U64(0)),
        )),
    };
    let files =
        render_machine_verification_artifacts(&schema).expect("fresh legal quantified files");
    let proof = admitted(&schema);
    assert!(
        proof
            .as_ref()
            .is_none_or(|proof| proof.dead_bindings.is_empty())
    );
    export_pair(
        "dead_quantifier_refusal",
        "pass",
        "",
        "yes",
        &files,
        proof.as_ref(),
        None,
    );
}

#[test]
fn missing_sibling_payload_refuses_the_unproved_extra_domain() {
    let mut schema = unused_fixture();
    let mut z = schema.inputs.variants[0].fields[0].clone();
    z.name = FieldId::parse("z").expect("z");
    schema.inputs.variants[0].fields.push(z);
    let mut sibling = schema.transitions[0].clone();
    sibling.name = TransitionId::parse("SiblingMissing").expect("sibling");
    sibling.on = TriggerMatch::Input {
        variant: InputVariantId::parse("Pause").expect("input"),
        bindings: vec![FieldId::parse("z").expect("z")],
    };
    sibling.guards.push(Guard {
        name: "uses_missing_z".into(),
        expr: Expr::Eq(Box::new(Expr::Binding("z".into())), Box::new(Expr::U64(1))),
    });
    schema.transitions.push(sibling);
    // Admission coverage only. No unbound/custom alias is passed off as a
    // canonical semantic counterexample. Exact native proof-map assertions
    // check sibling dependencies; the overlap pair preserves actual ambiguity.
    // The payload-erasure pair separately discriminates a changed state relation.
    let proof = admitted(&schema);
    assert!(proof.is_none_or(|proof| proof.dead_bindings.is_empty()));
}

#[test]
fn independent_action_error_is_preserved_when_duplicate_payloads_are_removed() {
    let mut schema = unused_fixture();
    schema.transitions[0].updates.push(Update::Assign {
        field: FieldId::parse("seen_x").expect("field"),
        expr: Expr::FieldAccess {
            base: Box::new(Expr::None),
            field: FieldId::parse("dead_body_missing").expect("missing"),
        },
    });
    let files = render_machine_verification_artifacts(&schema).expect("error files");
    let proof = admitted(&schema).expect("independent error still permits dead inputs");
    assert_eq!(proof.dead_bindings["PickZero"], ["x", "y"]);
    export_pair(
        "dead_independent_action_error",
        "error",
        "dead_body_missing",
        "no",
        &files,
        Some(&proof),
        None,
    );
}

#[test]
fn empty_and_partial_custom_domains_remain_unchanged() {
    let schema = unused_fixture();
    let cfg = "INIT Init\nNEXT Next\nCHECK_DEADLOCK FALSE\n";
    let incoming = "---- MODULE exclusivity ----\nEXTENDS model\n====\n";
    for (name, domain, body, kind, expected, relation) in [
        ("dead_empty_domain", "{}", "seen' = 1", "pass", "", "yes"),
        (
            "dead_partial_domain_error",
            "{[ok |-> 0].dead_domain_missing}",
            "FALSE /\\ seen' = 1",
            "error",
            "dead_domain_missing",
            "no",
        ),
    ] {
        let model = format!(
            "---- MODULE model ----\nEXTENDS Naturals\nVARIABLE seen\nInit == seen = 0\nNext == \\E unused \\in {domain} : {body}\n====\n"
        );
        assert!(
            render_machine_guard_prefix_admission(&schema, &model, incoming, cfg)
                .expect("fallback")
                .is_none()
        );
        // These are explicitly the incoming-byte gate, not evidence that the
        // closed canonical domain resolver supports custom partial recipes.
        export_text(
            name, kind, expected, relation, &model, incoming, cfg, None, None,
        );
    }
}
