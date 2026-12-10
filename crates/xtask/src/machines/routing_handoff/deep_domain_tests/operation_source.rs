//! Actual canonical Deep sources must reach the required recovered-record action.
use super::*;

const ACTIONS: [&str; 4] = [
    "ClassifyRecoveredOperationRecordCapacitySlotDiscardIdle",
    "ClassifyRecoveredOperationRecordRetainIdle",
    "ClassifyRecoveredOperationRecordDiscardIdle",
    "ClassifyRecoveredOperationRecordToldFromRecordDiscardIdle",
];
const REQUIRED: &str = "ClassifyRecoveredOperationRecordToldFromRecordDiscardIdle";

fn classifier_profile(schema: &MachineSchema) -> (String, String, String) {
    let model = render_machine_semantic_model(schema).expect("actual model");
    let companion = render_machine_exclusivity_model(schema).expect("actual companion");
    let mut cfg = render_machine_exclusivity_cfg(schema, true).expect("actual Deep cfg");
    let start = companion.find("\nExclusivityNext ==").expect("next");
    let end = start + 1 + companion[start + 1..].find("\n\n").expect("next end");
    let mut next = String::from(
        "\nDeepOperationSourcesValid == model_step_count >= 0 /\\ \\A value \\in OperationSourceValues : operation_source_valid(Some(value))\n\nExclusivityNext ==\n    \\/ Checked_Initialize\n",
    );
    for action in ACTIONS {
        next.push_str(&format!(
            "    \\/ \\E operation_id \\in StringValues, status \\in OperationStatusValues, kind \\in OperationKindValues, terminal_outcome_present, terminal_payload_present, completion_sequence_present \\in BooleanValues, source \\in OptionOperationSourceValues : Checked_{action}(operation_id, status, kind, terminal_outcome_present, terminal_payload_present, completion_sequence_present, source) /\\ Assert(phase' = phase /\\ model_step_count' = model_step_count + 1 /\\ op_statuses' = op_statuses /\\ op_kinds' = op_kinds /\\ op_sources' = op_sources, \"SourceClassifierPostcondition_{action}\")\n"
        ));
    }
    let witness = format!("{}{}{}", &companion[..start], next, &companion[end..]);
    let anchor = "INVARIANTS\n";
    assert_eq!(cfg.matches(anchor).count(), 1);
    cfg = cfg.replacen(anchor, "INVARIANTS\n  DeepOperationSourcesValid\n", 1);
    (model, witness, cfg)
}

fn run(name: &str, schema: &MachineSchema) -> TlcCapture {
    let (model, witness, cfg) = classifier_profile(schema);
    execute(name, &model, &witness, &cfg)
}

fn covered(coverage: &TlcCoverageSummary, action: &str) -> bool {
    coverage
        .counts_by_operator
        .get(&format!("Checked_{action}"))
        .is_some_and(|count| count.evaluations > 0)
}

#[test]
fn deep_operation_source_profile_retains_the_actual_domain_and_all_classifiers() {
    let (model, witness, cfg) = classifier_profile(&schema());
    assert!(model.contains("OperationSourceValuesDeep =="));
    assert!(cfg.contains("OperationSourceValues <- OperationSourceValuesDeep"));
    assert!(cfg.contains("  DeepStateConstraint\n"));
    assert_eq!(witness.matches("SourceClassifierPostcondition_").count(), 4);
    assert!(witness.contains("source \\in OptionOperationSourceValues"));
}

#[test]
fn deep_operation_source_tlc_controls() {
    if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
        return;
    }
    let original = schema();
    let result = run("sources-all-four-classifiers", &original)
        .result
        .expect("source invariant and postconditions")
        .expect("coverage");
    for action in ACTIONS {
        assert!(covered(&result, action), "{action}");
    }
    let mut missing = original.clone();
    missing
        .tlc_model
        .as_mut()
        .expect("model")
        .deep
        .named_values
        .retain(|name, _| name.as_str() != "OperationSource");
    let result = run("sources-no-detached-job", &missing)
        .result
        .expect("old two complete values remain valid")
        .expect("coverage");
    assert!(!covered(&result, REQUIRED));
    for action in &ACTIONS[..3] {
        assert!(covered(&result, action), "{action}");
    }
    for field in ["realm_id", "job_id"] {
        let mut malformed = original.clone();
        let (_, values) = malformed
            .tlc_model
            .as_mut()
            .expect("model")
            .deep
            .named_values
            .iter_mut()
            .find(|(name, _)| name.as_str() == "OperationSource")
            .expect("sources");
        let TlcValue::Record(detached) = &mut values[2] else {
            panic!("source");
        };
        detached.insert(FieldId::parse(field).expect("field"), TlcValue::None);
        malformed
            .validate()
            .expect("structural shape valid; helper governs presence");
        let result = run(&format!("sources-missing-{field}"), &malformed);
        assert_completed_failure(&result, "Invariant DeepOperationSourcesValid is violated");
    }
}
