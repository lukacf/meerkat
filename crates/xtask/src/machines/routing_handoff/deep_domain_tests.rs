//! Bind the existing 31-action witness to the actual generated Deep domain.
#![allow(clippy::expect_used, clippy::panic)]

use super::*;
use meerkat_machine_codegen::{TypedMachineArtifacts, render_typed_machine_artifacts};
use meerkat_machine_schema::{
    MachineSchema, TlcValue, TypedMachineSchema, TypedSchemaError, identity::FieldId,
};
use std::collections::{BTreeMap, BTreeSet};

const TYPE: &str = "ModelRoutingHandoffRecord";
const DOMAIN_ALIAS: &str = "RoutingHandoffRecords == ModelRoutingHandoffRecordValues";

// Keep mutable legacy components for the domain mutation controls, then attach
// the explicit typed profile and validate record metadata at the render boundary.
fn schema() -> MachineSchema {
    let mut components = meerkat_machine_schema::catalog::dsl::dsl_meerkat_machine();
    components.tlc_model = meerkat_machine_schema::catalog::dsl::dsl_typed_meerkat_machine()
        .view()
        .tlc_model
        .clone();
    components
}

fn with_records(schema: MachineSchema) -> Result<TypedMachineSchema, TypedSchemaError> {
    TypedMachineSchema::try_new(
        schema,
        meerkat_machine_schema::catalog::dsl::dsl_typed_meerkat_machine()
            .record_metadata()
            .clone(),
    )
}

fn rendered(schema: &MachineSchema) -> TypedMachineArtifacts {
    let typed = with_records(schema.clone()).expect("validated explicit typed fixture");
    render_typed_machine_artifacts(&typed).expect("actual typed verification bundle")
}

fn domain(schema: &mut MachineSchema) -> &mut Vec<TlcValue> {
    schema
        .tlc_model
        .as_mut()
        .expect("explicit model")
        .deep
        .named_values
        .iter_mut()
        .find(|(name, _)| name.as_str() == TYPE)
        .expect("handoff domain")
        .1
}

fn phase(value: &TlcValue) -> &str {
    let TlcValue::Record(fields) = value else {
        panic!("record");
    };
    let TlcValue::String(value) = &fields[&FieldId::parse("phase").expect("field")] else {
        panic!("phase");
    };
    value
}

fn asserted_handoff(phase: &str, family: &str) -> String {
    let writes = matches!(
        family,
        "ImportCommittedModelRoutingHandoffFirst"
            | "ClaimModelRoutingHandoffImported"
            | "RealizeModelRoutingHandoffClaimed"
            | "DenyModelRoutingHandoffPending"
            | "ArchiveUnresolvedModelRoutingHandoffPending"
    );
    let next = if writes {
        "MapSet(model_routing_handoff, RoutingHandoffRequest, record)"
    } else {
        "model_routing_handoff"
    };
    format!(
        "{} /\\ Assert(phase' = phase /\\ model_step_count' = model_step_count + 1 /\\ model_routing_handoff' = {next}, \"HandoffPostcondition_{family}{phase}\")",
        handoff(phase, family).replace("\"handoff_1\"", "RoutingHandoffRequest")
    )
}

fn deep_profile(schema: &MachineSchema) -> (String, String, String) {
    let rendered = rendered(schema);
    let model = rendered.verification.model;
    let companion = rendered.verification.exclusivity_model;
    let deep_cfg = rendered.verification.exclusivity_deep_cfg;
    assert_eq!(deep_cfg.matches("  DeepStateConstraint\n").count(), 1);
    // Reuse the established witness builder's exact anchor, then restore its
    // output to the same effective Deep constraint. Every constant/invariant
    // remains from the actual Deep configuration, including NoAmbiguousTransition.
    let anchored = deep_cfg.replacen("  DeepStateConstraint\n", "  CiStateConstraint\n", 1);
    let (mut witness, cfg) = profile(&model, &companion, &anchored).expect("bounded witness");
    assert_eq!(
        cfg.replacen("  RoutingHandoffConstraint\n", "  DeepStateConstraint\n", 1),
        deep_cfg
    );
    assert_eq!(witness.matches(RECORDS).count(), 1);
    let domain_aliases = format!(
        "{DOMAIN_ALIAS}\nRoutingHandoffRequest == CHOOSE value \\in StringValues : TRUE\nRoutingHandoffSession == CHOOSE value \\in SessionIdValues : TRUE\nRoutingHandoffRuntime == CHOOSE value \\in AgentRuntimeIdValues : TRUE\nRoutingHandoffRun == CHOOSE value \\in RunIdValues : TRUE"
    );
    witness = witness.replacen(RECORDS, &domain_aliases, 1);
    for phase in PHASES {
        for family in families(phase) {
            let old = handoff(phase, family);
            assert_eq!(witness.matches(&old).count(), 1);
            witness = witness.replacen(&old, &asserted_handoff(phase, family), 1);
        }
    }
    // Keep every setup/reference payload inside the actual Deep domains too.
    // Rewrite only this witness's selected Next, never a generated guard/body.
    let next_start = witness.find("\nExclusivityNext ==").expect("witness next");
    let next_end = next_start
        + 1
        + witness[next_start + 1..]
            .find("\n\n")
            .expect("next boundary");
    let mut next = witness[next_start..next_end].to_owned();
    for (literal, alias) in [
        ("\"handoff_1\"", "RoutingHandoffRequest"),
        ("\"sessionid_1\"", "RoutingHandoffSession"),
        ("\"runtime_1\"", "RoutingHandoffRuntime"),
        ("\"run_1\"", "RoutingHandoffRun"),
    ] {
        next = next.replace(literal, alias);
    }
    witness.replace_range(next_start..next_end, &next);
    (model, witness, cfg)
}

fn execute(name: &str, model: &str, witness: &str, cfg: &str) -> TlcCapture {
    let dir = verification_metadir(&format!("deep-handoff-{name}"), VerifyProfile::Deep)
        .expect("owned temporary path");
    fs::create_dir_all(&dir).expect("inputs");
    fs::write(dir.join("model.tla"), model).expect("retain model");
    fs::write(dir.join("exclusivity.tla"), witness).expect("retain companion");
    fs::write(dir.join("exclusivity-handoff-deep.cfg"), cfg).expect("retain config");
    let budget = TlcRunBudget {
        heap_mb: Some(10240),
        gc_threads: Some(4),
        ..TlcRunBudget::resolve(Some(4), Some(180)).expect("budget")
    };
    let capture = run_tlc_capture(
        &dir,
        "deep-handoff-domain",
        "exclusivity-handoff-deep.cfg",
        VerifyProfile::Deep,
        budget,
        true,
    );
    fs::write(dir.join("combined.log"), &capture.output).expect("retain output");
    // The existing driver already owns the JVM status and cap. Preserve that
    // typed result without adding a launcher process or parsing numeric text.
    let outcome = match &capture.result {
        Ok(coverage) => serde_json::json!({
            "kind": "success", "exit_code": 0,
            "coverage_present": coverage.is_some(),
        }),
        Err(error) => match error.downcast_ref::<crate::machines::TlcRunError>() {
            Some(crate::machines::TlcRunError::Failed { status, .. }) => serde_json::json!({
                "kind": "failed", "exit_code": status.code(),
                "status": status.to_string(), "error_chain": format!("{error:#}"),
            }),
            Some(crate::machines::TlcRunError::Incomplete { cap_secs, .. }) => serde_json::json!({
                "kind": "incomplete", "exit_code": null, "cap_secs": cap_secs,
                "error_chain": format!("{error:#}"),
            }),
            None => serde_json::json!({
                "kind": "driver_error", "exit_code": null,
                "error_chain": format!("{error:#}"),
            }),
        },
    };
    let outcome = serde_json::json!({"case": name, "inputs": dir, "outcome": outcome});
    fs::write(
        dir.join("outcome.json"),
        serde_json::to_vec_pretty(&outcome).expect("outcome JSON"),
    )
    .expect("retain typed outcome");
    println!("deep domain outcome {name}: {outcome}");
    println!(
        "deep handoff control {name}: inputs={}\n{}",
        dir.display(),
        capture.output
    );
    capture
}

fn assert_completed_failure(capture: &TlcCapture, cause: &str) {
    let Err(error) = &capture.result else {
        panic!("expected a completed TLC failure: {cause}");
    };
    let Some(crate::machines::TlcRunError::Failed { status, .. }) =
        error.downcast_ref::<crate::machines::TlcRunError>()
    else {
        panic!("a cap or driver error is not negative evidence: {error:#}");
    };
    assert!(
        status.code().is_some_and(|code| code != 0),
        "a signal is not negative evidence: {status}"
    );
    assert!(capture.output.contains(cause), "{}", capture.output);
}

fn missing(wrappers: &BTreeMap<String, String>, coverage: &TlcCoverageSummary) -> BTreeSet<String> {
    PHASES
        .iter()
        .flat_map(|phase| {
            families(phase)
                .iter()
                .map(move |family| format!("{family}{phase}"))
        })
        .filter(|action| {
            coverage
                .counts_by_operator
                .get(&wrappers[action])
                .is_none_or(|counts| counts.evaluations == 0)
        })
        .collect()
}

fn succeeds(name: &str, schema: &MachineSchema) -> TlcCoverageSummary {
    let (model, witness, cfg) = deep_profile(schema);
    let result = execute(name, &model, &witness, &cfg);
    result
        .result
        .expect("all original invariants pass")
        .expect("actual action counters")
}

#[test]
fn deep_handoff_profile_binds_the_canonical_domain_and_preserves_every_action() {
    let schema = schema();
    let (model, witness, cfg) = deep_profile(&schema);
    assert!(witness.contains(DOMAIN_ALIAS));
    assert!(!witness.contains(RECORDS));
    assert!(cfg.contains("ModelRoutingHandoffRecordValues <- ModelRoutingHandoffRecordValuesDeep"));
    assert!(model.contains("DeepStateConstraint == /\\ model_step_count <= 8"));
    assert_eq!(witness.matches("HandoffPostcondition_").count(), 31);
    for phase in PHASES {
        for family in families(phase) {
            assert!(witness.contains(&asserted_handoff(phase, family)));
        }
    }
}

#[test]
fn deep_handoff_domain_tlc_controls() {
    if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
        return;
    }
    let original = schema();
    let wrappers = rendered(&original).transition_names;
    let positive = succeeds("all-31", &original);
    ensure_coverage(&wrappers, &positive).expect("all 31 actions generate checked successors");
    assert!(missing(&wrappers, &positive).is_empty());

    let mut automatic = original.clone();
    automatic
        .tlc_model
        .as_mut()
        .expect("model")
        .deep
        .named_values
        .retain(|name, _| name.as_str() != TYPE);
    let old = succeeds("original-two-values", &automatic);
    let missing_old = missing(&wrappers, &old);
    assert_eq!(missing_old.len(), 23, "all eight import rows still fire");
    assert!(ensure_coverage(&wrappers, &old).is_err());

    for (name, field, value) in [
        ("claimed-wrong-run", "originating_run", "beta"),
        ("claimed-wrong-target", "target_model", "beta"),
    ] {
        let mut changed = original.clone();
        let value_to_change = domain(&mut changed)
            .iter_mut()
            .find(|value| phase(value) == "Claimed")
            .expect("claim");
        let TlcValue::Record(fields) = value_to_change else {
            panic!("record");
        };
        fields.insert(
            FieldId::parse(field).expect("field"),
            TlcValue::String(value.into()),
        );
        let result = succeeds(name, &changed);
        assert!(ensure_coverage(&wrappers, &result).is_err());
        assert!(missing(&wrappers, &result).contains("ClaimModelRoutingHandoffImportedRunning"));
    }
    let mut impossible = original.clone();
    let claim = domain(&mut impossible)
        .iter_mut()
        .find(|value| phase(value) == "Claimed")
        .expect("claim");
    let TlcValue::Record(fields) = claim else {
        panic!("record");
    };
    // Keep the correct identity so this control isolates the proposed outcome
    // guard. The exact old beta/beta two-outcome value is a native decode control.
    for (field, value) in [
        ("applied_model", "routingappliedmodel_1"),
        ("denial_reason", "CapabilityPolicy"),
    ] {
        fields.insert(
            FieldId::parse(field).expect("field"),
            TlcValue::Some(Box::new(TlcValue::String(value.into()))),
        );
    }
    with_records(impossible.clone())
        .expect("structural validation does not imply semantic shape validity");
    let invalid = succeeds("claimed-impossible-outcomes", &impossible);
    assert!(ensure_coverage(&wrappers, &invalid).is_err());
    assert!(missing(&wrappers, &invalid).contains("ClaimModelRoutingHandoffImportedRunning"));

    for (removed_phase, required) in [
        ("Realized", "RealizeModelRoutingHandoffClaimedRunning"),
        ("Denied", "DenyModelRoutingHandoffPendingRunning"),
    ] {
        let mut changed = original.clone();
        domain(&mut changed).retain(|value| phase(value) != removed_phase);
        let output = succeeds(&format!("missing-{removed_phase}"), &changed);
        assert!(ensure_coverage(&wrappers, &output).is_err());
        assert!(missing(&wrappers, &output).contains(required));
    }

    // Unlike the live-phase omissions above, removing Archived strands a
    // claimed row after retirement. Require that exact negative result; retain
    // deadlock checking and every generated action/invariant unchanged.
    let mut no_archive = original.clone();
    domain(&mut no_archive).retain(|value| phase(value) != "Archived");
    assert_eq!(domain(&mut no_archive).len(), 4);
    assert!(
        domain(&mut no_archive)
            .iter()
            .all(|value| phase(value) != "Archived")
    );
    let (model, witness, cfg) = deep_profile(&no_archive);
    let failed = execute("missing-Archived", &model, &witness, &cfg);
    assert_completed_failure(&failed, "Error: Deadlock reached.");
    let error = failed.result.as_ref().expect_err("deadlock is a failure");
    assert!(matches!(
        error.downcast_ref::<crate::machines::TlcRunError>(),
        Some(crate::machines::TlcRunError::Failed { status, .. }) if status.code() == Some(11)
    ));
    let trace = failed
        .output
        .split_once("The coverage statistics at ")
        .expect("retained partial coverage")
        .0;
    let last = trace.rsplit_once("\nState ").expect("deadlock trace").1;
    assert!(last.lines().any(|line| line == "/\\ phase = \"Retired\""));
    let step = last
        .lines()
        .find_map(|line| line.strip_prefix("/\\ model_step_count = "))
        .expect("terminal step")
        .parse::<u64>()
        .expect("numeric terminal step");
    assert!(step < 8, "the omission must strand a state below the bound");
    let handoff = last
        .lines()
        .find(|line| line.starts_with("/\\ model_routing_handoff = "))
        .expect("terminal handoff");
    for field in [
        "phase |-> \"Claimed\"",
        "originating_run |-> \"alpha\"",
        "target_model |-> \"alpha\"",
        "applied_model |-> [tag |-> \"none\", value |-> \"none\"]",
        "denial_reason |-> [tag |-> \"none\", value |-> \"none\"]",
    ] {
        assert!(handoff.contains(field), "{handoff}");
    }
    let partial = crate::machines::parse_tlc_coverage_with_model(&failed.output, &witness);
    assert!(
        partial.counts_by_operator[&wrappers["ClaimModelRoutingHandoffImportedIdle"]].evaluations
            > 0
    );
    for action in [
        "ArchiveUnresolvedModelRoutingHandoffPendingRetired",
        "ArchiveUnresolvedModelRoutingHandoffAlreadyArchivedRetired",
    ] {
        assert_eq!(partial.counts_by_operator[&wrappers[action]].evaluations, 0);
    }
    assert!(ensure_coverage(&wrappers, &partial).is_err());

    let (model, witness, cfg) = deep_profile(&original);
    let branch = asserted_handoff("Running", "ClaimModelRoutingHandoffImported");
    assert_eq!(witness.matches(&branch).count(), 1);
    let omitted = execute(
        "omitted-running-claim",
        &model,
        &witness.replacen(&branch, "FALSE", 1),
        &cfg,
    );
    let coverage = omitted
        .result
        .expect("invariants still pass")
        .expect("coverage");
    assert!(ensure_coverage(&wrappers, &coverage).is_err());
    assert!(missing(&wrappers, &coverage).contains("ClaimModelRoutingHandoffImportedRunning"));

    let start = model
        .find("ClaimModelRoutingHandoffImportedIdle(request_id, observed, record) ==")
        .expect("action");
    let end = start + model[start..].find("\n\n").expect("action end");
    let body = &model[start..end];
    let update = "model_routing_handoff' = MapSet(model_routing_handoff, request_id, record)";
    assert_eq!(body.matches(update).count(), 1);
    let mutant = model.replacen(
        body,
        &body.replacen(update, "model_routing_handoff' = model_routing_handoff", 1),
        1,
    );
    let failed = execute("claim-update-omitted", &mutant, &witness, &cfg);
    assert_completed_failure(
        &failed,
        "HandoffPostcondition_ClaimModelRoutingHandoffImportedIdle",
    );
    assert!(
        failed
            .output
            .contains("The first argument of Assert evaluated to FALSE; the second argument was:"),
        "{}",
        failed.output
    );
}

mod operation_source;
mod peer_overlay;
mod session_llm;
mod starter_settlement;
