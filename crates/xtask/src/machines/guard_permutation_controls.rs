#![allow(clippy::expect_used, clippy::too_many_arguments)]

use crate::private_machine_codegen::{
    MachineGuardPrefixAdmission, MachineVerificationArtifacts,
    render_machine_guard_prefix_admission, render_machine_verification_artifacts,
    render_typed_machine_guard_prefix_admission, render_typed_machine_verification_artifacts,
};
use meerkat_machine_schema::catalog::dsl::{
    dsl_schedule_lifecycle_machine, dsl_typed_meerkat_machine,
};
use meerkat_machine_schema::identity::{FieldId, InputVariantId, MachineId, TransitionId};
use meerkat_machine_schema::{
    Expr, FieldDisclosure, FieldInit, FieldSchema, Guard, HelperSchema, InputFieldDomain,
    InputFieldDomainKind, MachineSchema, TlcValue, TriggerMatch, TypeRef, Update,
};
use std::collections::{BTreeMap, BTreeSet};

const PAYLOADS: [&str; 3] = ["x", "y", "z"];
fn field(name: &str) -> FieldSchema {
    FieldSchema {
        name: FieldId::parse(name).expect("field"),
        ty: TypeRef::U64,
        disclosure: FieldDisclosure::Visible,
    }
}
fn binding(name: &str) -> Expr {
    Expr::Binding(name.into())
}
fn eq(left: Expr, right: Expr) -> Expr {
    Expr::Eq(Box::new(left), Box::new(right))
}
fn guard(expr: Expr) -> Guard {
    Guard {
        name: "permutation_control".into(),
        expr,
    }
}
fn first_guard() -> Expr {
    Expr::Lt(Box::new(binding("y")), Box::new(Expr::U64(2)))
}
fn missing(name: &str) -> Expr {
    Expr::FieldAccess {
        base: Box::new(Expr::None),
        field: FieldId::parse(name).expect("missing field"),
    }
}
fn partial(name: &str) -> Expr {
    eq(missing(name), Expr::U64(0))
}
fn if_else(condition: Expr, yes: Expr, no: Expr) -> Expr {
    Expr::IfElse {
        condition: Box::new(condition),
        then_expr: Box::new(yes),
        else_expr: Box::new(no),
    }
}

/// Upfront tiny domains differ by binding. Store every payload and the arm ID,
/// so equal graphs cannot hide a swapped argument, lost value or action choice.
fn fixture() -> MachineSchema {
    let mut schema = dsl_schedule_lifecycle_machine();
    schema.machine = MachineId::parse("GuardPrefixProbeMachine").expect("machine");
    schema.tlc_model = None;
    schema.ci_step_limit = Some(1);
    schema.invariants.clear();
    schema.helpers.clear();
    schema.derived.clear();
    schema.command_plans.clear();
    schema.input_field_domains.clear();
    schema.tlc_representative_inputs.clear();
    schema.deep_domain_overrides.clear();
    schema.state.terminal_phases.clear();
    schema.state.fields = ["seen_x", "seen_y", "seen_z", "seen_arm"]
        .into_iter()
        .map(field)
        .collect();
    schema.state.init.fields = schema
        .state
        .fields
        .iter()
        .map(|field| FieldInit {
            field: field.name.clone(),
            expr: Expr::U64(0),
        })
        .collect();
    schema
        .inputs
        .variants
        .retain(|variant| variant.name.as_str() == "Pause");
    schema.inputs.variants[0].fields = PAYLOADS.into_iter().map(field).collect();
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
        bindings: PAYLOADS
            .into_iter()
            .map(|name| FieldId::parse(name).expect("binding"))
            .collect(),
    };
    arm.guards = vec![guard(first_guard()), guard(eq(binding("x"), Expr::U64(0)))];
    arm.updates = PAYLOADS
        .into_iter()
        .map(|name| Update::Assign {
            field: FieldId::parse(format!("seen_{name}")).expect("state"),
            expr: binding(name),
        })
        .collect();
    arm.updates.push(Update::Assign {
        field: FieldId::parse("seen_arm").expect("marker"),
        expr: Expr::U64(0),
    });
    arm.emit.clear();
    for (name, values) in [("x", vec![0, 1]), ("y", vec![0, 1, 2]), ("z", vec![0, 2])] {
        schema.input_field_domains.push(InputFieldDomain {
            input: InputVariantId::parse("Pause").expect("input"),
            field: FieldId::parse(name).expect("field"),
            domain: InputFieldDomainKind::CiSamples(
                values.into_iter().map(TlcValue::U64).collect(),
            ),
        });
    }
    schema
}
fn render_files(schema: &MachineSchema) -> MachineVerificationArtifacts {
    render_machine_verification_artifacts(schema).expect("fixture artifacts")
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
    .expect("closed nonempty payload domains")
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
fn checked_calls(model: &str, name: &str) -> Vec<String> {
    let marker = format!("Checked_{name}(");
    next_text(model)
        .lines()
        .filter_map(|line| line.find(&marker).map(|pos| line[pos..].to_owned()))
        .collect()
}
fn assert_order(
    files: &MachineVerificationArtifacts,
    admitted: &MachineGuardPrefixAdmission,
    order: &[&str],
) {
    assert_eq!(admitted.binding_orders["PickZero"], order);
    assert_eq!(
        admitted.binding_orders["PickZero"]
            .iter()
            .map(String::as_str)
            .collect::<BTreeSet<_>>(),
        PAYLOADS.into_iter().collect()
    );
    assert_eq!(
        admitted.transitions["PickZero"],
        [
            "InputSamples_Pause_x",
            "InputSamples_Pause_y",
            "InputSamples_Pause_z"
        ]
    );
    assert_eq!(
        checked_calls(&files.exclusivity_model, "PickZero"),
        ["Checked_PickZero(x, y, z)"]
    );
    assert_eq!(
        checked_calls(&admitted.model, "PickZero"),
        ["Checked_PickZero(x, y, z)"]
    );
}
fn json_map(values: &BTreeMap<String, String>) -> String {
    values
        .iter()
        .map(|(key, value)| format!("{key:?}:{value:?}"))
        .collect::<Vec<_>>()
        .join(",")
}
fn string_lists(values: &BTreeMap<String, Vec<String>>) -> String {
    values
        .iter()
        .map(|(key, value)| format!("{key:?}:{value:?}"))
        .collect::<Vec<_>>()
        .join(",")
}
fn export(
    name: &str,
    kind: &str,
    text: &str,
    graphs: bool,
    files: &MachineVerificationArtifacts,
    reference: &str,
    candidate: &str,
    admitted: &MachineGuardPrefixAdmission,
) {
    let Some(root) = std::env::var_os("MEERKAT_GUARD_PERMUTATION_CONTROLS") else {
        return;
    };
    let case = std::path::PathBuf::from(root).join(name);
    for (side, output, decision) in [
        ("reference", reference, "original_reference"),
        ("candidate", candidate, "optimized"),
    ] {
        let dir = case.join(side);
        std::fs::create_dir_all(&dir).expect("side directory");
        for (name, bytes) in [
            ("model.tla", files.model.as_str()),
            ("ci.cfg", files.exclusivity_ci_cfg.as_str()),
            ("incoming-exclusivity.tla", reference),
            ("exclusivity.tla", output),
        ] {
            std::fs::write(dir.join(name), bytes).expect("exact input");
        }
        let domains = json_map(&admitted.domain_recipes);
        let transitions = string_lists(&admitted.transitions);
        let orders = string_lists(&admitted.binding_orders);
        let receipt = format!(
            "{{\"schema\":\"GuardPrefixProbeMachine\",\"side\":{side:?},\"admission\":{decision:?},\"reason\":\"closed-domain quantifier permutation with original per-tuple guard order\",\"admitted_transitions\":{{{transitions}}},\"domain_recipes\":{{{domains}}},\"binding_orders\":{{{orders}}}}}\n"
        );
        std::fs::write(dir.join("decision.json"), receipt).expect("decision");
    }
    std::fs::write(
        case.join("control.tsv"),
        format!(
            "{name}\t{kind}\t{text}\t{}\n",
            if graphs { "yes" } else { "no" }
        ),
    )
    .expect("fixed inventory row");
}
fn export_pair(
    name: &str,
    kind: &str,
    text: &str,
    graphs: bool,
    files: &MachineVerificationArtifacts,
    admitted: &MachineGuardPrefixAdmission,
) {
    export(
        name,
        kind,
        text,
        graphs,
        files,
        &files.exclusivity_model,
        &admitted.model,
        admitted,
    );
}

#[test]
fn first_use_order_is_a_bijection_with_original_checked_argument_positions() {
    let schema = fixture();
    let files = render_files(&schema);
    // Independent original nested-quantifier relation, not the permutation helper.
    assert_eq!(
        next_text(&files.exclusivity_model),
        "    \\/ (phase = \"Active\") /\\ \\E x \\in InputSamples_Pause_x : \\E y \\in InputSamples_Pause_y : \\E z \\in InputSamples_Pause_z : Checked_PickZero(x, y, z)"
    );
    let admitted = admit(&schema, &files);
    assert_order(&files, &admitted, &["y", "x", "z"]);
    let unchanged = render_files(&schema);
    assert_eq!(unchanged.model, files.model);
    assert_eq!(unchanged.exclusivity_model, files.exclusivity_model);
    export_pair("permutation_graph", "pass", "", true, &files, &admitted);
}

#[test]
fn simultaneous_dependencies_keep_original_declaration_order() {
    let mut schema = fixture();
    schema.transitions[0].guards[0].expr =
        Expr::And(vec![first_guard(), eq(binding("z"), Expr::U64(0))]);
    let files = render_files(&schema);
    let admitted = admit(&schema, &files);
    assert_order(&files, &admitted, &["y", "z", "x"]);
    export_pair(
        "permutation_stable_tie",
        "pass",
        "",
        true,
        &files,
        &admitted,
    );
}

#[test]
fn unclassified_helper_keeps_remaining_bindings_in_original_order() {
    let mut schema = fixture();
    schema.helpers.push(HelperSchema {
        name: "opaque_total_helper".into(),
        params: vec![field("value")],
        returns: TypeRef::Bool,
        body: eq(binding("value"), Expr::U64(0)),
    });
    schema.transitions[0].guards = vec![
        guard(first_guard()),
        guard(Expr::Call {
            helper: "opaque_total_helper".into(),
            args: vec![binding("x")],
        }),
        guard(eq(binding("z"), Expr::U64(0))),
    ];
    let files = render_files(&schema);
    let admitted = admit(&schema, &files);
    assert_order(&files, &admitted, &["y", "x", "z"]);
    export_pair(
        "permutation_helper_barrier",
        "pass",
        "",
        true,
        &files,
        &admitted,
    );
}

#[test]
fn single_guard_defect_cannot_be_masked_by_later_false_guard() {
    let mut schema = fixture();
    schema.transitions[0].guards = vec![
        guard(first_guard()),
        guard(if_else(
            eq(binding("x"), Expr::U64(1)),
            partial("guard_missing"),
            Expr::Bool(true),
        )),
        guard(eq(binding("x"), Expr::U64(0))),
    ];
    let files = render_files(&schema);
    let admitted = admit(&schema, &files);
    assert_order(&files, &admitted, &["y", "x", "z"]);
    export_pair(
        "permutation_single_guard_error",
        "error",
        "guard_missing",
        false,
        &files,
        &admitted,
    );
}

#[test]
fn action_update_defect_after_successful_guards_remains_an_error() {
    let mut schema = fixture();
    schema.transitions[0].updates[2] = Update::Assign {
        field: FieldId::parse("seen_z").expect("state"),
        expr: missing("action_missing"),
    };
    let files = render_files(&schema);
    let admitted = admit(&schema, &files);
    assert_order(&files, &admitted, &["y", "x", "z"]);
    export_pair(
        "permutation_action_error",
        "error",
        "action_missing",
        false,
        &files,
        &admitted,
    );
}

#[test]
fn several_invalid_tuples_remain_fail_closed_without_claiming_same_first_tuple() {
    let mut schema = fixture();
    let tuple_a = Expr::And(vec![
        eq(binding("x"), Expr::U64(0)),
        eq(binding("y"), Expr::U64(1)),
    ]);
    let tuple_b = Expr::And(vec![
        eq(binding("x"), Expr::U64(1)),
        eq(binding("y"), Expr::U64(0)),
    ]);
    schema.transitions[0].guards = vec![
        guard(first_guard()),
        guard(if_else(
            tuple_a,
            partial("tuple_a_missing"),
            if_else(tuple_b, partial("tuple_b_missing"), Expr::Bool(true)),
        )),
        guard(eq(binding("x"), Expr::U64(0))),
    ];
    let files = render_files(&schema);
    let admitted = admit(&schema, &files);
    assert_order(&files, &admitted, &["y", "x", "z"]);
    // The full first causal error must name A or B. Exit success, deadlock,
    // parse/resource failure, or another cause is not accepted. The first
    // failing payload tuple is deliberately not an equivalence obligation.
    export_pair(
        "permutation_multi_tuple_error",
        "multi-error",
        "tuple_a_missing,tuple_b_missing",
        false,
        &files,
        &admitted,
    );
}

#[test]
fn shared_predicate_and_ast_mutants_still_expose_ambiguity() {
    let mut schema = fixture();
    let mut second = schema.transitions[0].clone();
    second.name = TransitionId::parse("PickPositive").expect("name");
    second.guards[1].expr = Expr::Gt(Box::new(binding("x")), Box::new(Expr::U64(0)));
    second
        .updates
        .last_mut()
        .expect("marker")
        .clone_from(&Update::Assign {
            field: FieldId::parse("seen_arm").expect("marker"),
            expr: Expr::U64(1),
        });
    schema.transitions.push(second);
    let files = render_files(&schema);
    let admitted = admit(&schema, &files);
    assert_order(&files, &admitted, &["y", "x", "z"]);
    assert_eq!(
        checked_calls(&files.exclusivity_model, "PickPositive"),
        checked_calls(&admitted.model, "PickPositive")
    );
    export_pair("permutation_two_arms", "pass", "", true, &files, &admitted);
    let prefix = admitted
        .model
        .lines()
        .find(|line| line.starts_with("GuardPrefix_PickZero_1(x) == "))
        .expect("shared prefix");
    let (_, body) = prefix.split_once(" == ").expect("definition");
    let candidate = admitted
        .model
        .replacen(prefix, "GuardPrefix_PickZero_1(x) == TRUE", 1);
    let header = files
        .exclusivity_model
        .lines()
        .find(|line| line.starts_with("GuardEnabled_PickZero(") && line.ends_with(" =="))
        .expect("reference guard");
    let start = files.exclusivity_model.find(header).expect("start");
    let end = start + files.exclusivity_model[start..].find("\n\n").expect("end");
    let guard_body = &files.exclusivity_model[start..end];
    assert_eq!(guard_body.matches(body).count(), 1);
    let mut reference = files.exclusivity_model.clone();
    reference.replace_range(start..end, &guard_body.replacen(body, "TRUE", 1));
    export(
        "permutation_shared_widening",
        "invariant",
        "NoAmbiguousTransition",
        false,
        &files,
        &reference,
        &candidate,
        &admitted,
    );
    if let Some(root) = std::env::var_os("MEERKAT_GUARD_PERMUTATION_CONTROLS") {
        let side = std::path::PathBuf::from(root).join("permutation_shared_widening/candidate");
        std::fs::write(
            side.join("incoming-exclusivity.tla"),
            &files.exclusivity_model,
        )
        .expect("actual incoming");
        std::fs::write(
            side.join("pristine-optimized-exclusivity.tla"),
            &admitted.model,
        )
        .expect("pristine output");
        let receipt = std::fs::read_to_string(side.join("decision.json")).expect("receipt");
        std::fs::write(
            side.join("decision.json"),
            receipt.replacen(
                '{',
                "{\"post_generation_mutation\":\"one shared predicate weakened after admission\",",
                1,
            ),
        )
        .expect("mutation provenance");
    }
    schema.transitions[0].guards[1].expr = Expr::Bool(true);
    let widened = render_files(&schema);
    let widened_admission = admit(&schema, &widened);
    export_pair(
        "permutation_ast_widening",
        "invariant",
        "NoAmbiguousTransition",
        false,
        &widened,
        &widened_admission,
    );
}

/// Native API preparation evidence, not the sidecar of an executed JVM. Each
/// profile is evaluated independently; a refusal retains the original bundle.
fn export_canonical_profile(
    files: &MachineVerificationArtifacts,
    profile: &str,
    cfg: &str,
    admission: Option<&MachineGuardPrefixAdmission>,
) {
    let Some(root) = std::env::var_os("MEERKAT_GUARD_PERMUTATION_CONTROLS") else {
        return;
    };
    let directory = std::path::PathBuf::from(root)
        .join("canonical-meerkat")
        .join(profile);
    std::fs::create_dir_all(&directory).expect("canonical profile directory");
    let output = admission.map_or(files.exclusivity_model.as_str(), |value| {
        value.model.as_str()
    });
    for (name, bytes) in [
        ("model.tla", files.model.as_str()),
        ("profile.cfg", cfg),
        ("incoming-exclusivity.tla", files.exclusivity_model.as_str()),
        ("exclusivity.tla", output),
    ] {
        std::fs::write(directory.join(name), bytes).expect("canonical profile input");
    }
    let (decision, reason, transitions, recipes, orders, dead) = match admission {
        Some(value) => (
            "optimized",
            "private admission API returned Some for this exact profile",
            string_lists(&value.transitions),
            json_map(&value.domain_recipes),
            string_lists(&value.binding_orders),
            string_lists(&value.dead_bindings),
        ),
        None => (
            "fallback",
            "private admission API returned None for this exact profile",
            String::new(),
            String::new(),
            String::new(),
            String::new(),
        ),
    };
    let receipt = format!(
        "{{\"schema\":1,\"evidence_kind\":\"native API preparation, not a runtime JVM sidecar\",\"profile\":{profile:?},\"admission\":{decision:?},\"reason\":{reason:?},\"admitted_transitions\":{{{transitions}}},\"domain_recipes\":{{{recipes}}},\"binding_orders\":{{{orders}}},\"dead_bindings\":{{{dead}}}}}\n"
    );
    std::fs::write(directory.join("native-admission.json"), receipt)
        .expect("canonical native admission receipt");
}

#[test]
fn canonical_hotspot_keeps_every_domain_and_original_argument_position() {
    let schema = dsl_typed_meerkat_machine();
    let files =
        render_typed_machine_verification_artifacts(&schema).expect("typed canonical files");
    let admitted = render_typed_machine_guard_prefix_admission(
        &schema,
        &files.model,
        &files.exclusivity_model,
        &files.exclusivity_deep_cfg,
    )
    .expect("Deep admission")
    .expect("canonical domains");
    let view = schema.view();
    let arm = view
        .transitions
        .iter()
        .find(|arm| arm.name.as_str() == "RecoverInputLifecycleIdle")
        .expect("hotspot");
    let original = arm
        .on
        .bindings()
        .iter()
        .map(|name| name.as_str().to_owned())
        .collect::<Vec<_>>();
    let order = &admitted.binding_orders["RecoverInputLifecycleIdle"];
    assert_eq!(order.len(), 19);
    assert_eq!(admitted.transitions["RecoverInputLifecycleIdle"].len(), 19);
    assert_eq!(
        order.iter().collect::<BTreeSet<_>>(),
        original.iter().collect()
    );
    assert_ne!(order, &original, "actual nonidentity permutation required");
    assert_eq!(
        checked_calls(&files.exclusivity_model, "RecoverInputLifecycleIdle"),
        checked_calls(&admitted.model, "RecoverInputLifecycleIdle")
    );
    assert!(!files.exclusivity_model.contains("GuardPrefix_"));
    export_canonical_profile(&files, "deep", &files.exclusivity_deep_cfg, Some(&admitted));
    let ci_admission = render_typed_machine_guard_prefix_admission(
        &schema,
        &files.model,
        &files.exclusivity_model,
        &files.exclusivity_ci_cfg,
    )
    .expect("Ci admission calculation");
    export_canonical_profile(
        &files,
        "ci",
        &files.exclusivity_ci_cfg,
        ci_admission.as_ref(),
    );
    // Native source/admission evidence only; no full Deep result or measured speedup.
}
