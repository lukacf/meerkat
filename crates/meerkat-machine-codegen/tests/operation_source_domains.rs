#![allow(clippy::expect_used, clippy::panic)]

use std::collections::BTreeSet;
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use meerkat_machine_codegen::render_machine_semantic_model;
use meerkat_machine_schema::RustTypeAtom;
use meerkat_machine_schema::catalog::dsl::dsl_meerkat_machine;

// Keep the field-erasure repair's causal fallback oracle independent of the
// separately declared complete Deep source domain. Canonical-domain successor
// controls cover the explicit three-value profile, including DetachedJob.
fn fallback_schema() -> meerkat_machine_schema::MachineSchema {
    let mut schema = dsl_meerkat_machine();
    if let Some(model) = &mut schema.tlc_model {
        model
            .deep
            .named_values
            .retain(|name, _| name.as_str() != "OperationSource");
    }
    schema
}

fn operator<'a>(model: &'a str, signature: &str) -> &'a str {
    let prefix = format!("{signature} == ");
    model
        .lines()
        .find(|line| line.starts_with(&prefix))
        .expect("generated operator")
}

// This recipe contains only flat records with scalar/None/Some(scalar) fields.
// Keep the assertion independent of the emitter's hardcoded field list.
fn records(operator: &str) -> Vec<&str> {
    operator
        .split_once(" == {[")
        .expect("record set")
        .1
        .strip_suffix("]}")
        .expect("record set end")
        .split("], [")
        .collect()
}

#[test]
fn operation_source_domain_fields_match_schema_and_preserve_samples() {
    let mut schema = fallback_schema();
    let binding = schema
        .named_types
        .iter()
        .find(|binding| binding.name.as_str() == "OperationSource")
        .expect("OperationSource schema");
    let RustTypeAtom::TypePathStruct { fields, .. } = &binding.rust else {
        panic!("OperationSource is a struct");
    };
    let declared: BTreeSet<_> = fields.iter().map(|field| field.name.to_string()).collect();
    let model = render_machine_semantic_model(&schema).expect("canonical model");
    let old_samples = [
        "kind |-> \"SessionChild\", session_id |-> Some(\"sessionid_1\"), peer_id |-> None, address |-> None",
        "kind |-> \"BackendPeer\", session_id |-> None, peer_id |-> Some(\"peerid_1\"), address |-> Some(\"peeraddress_1\")",
        "kind |-> \"SessionChild\", session_id |-> Some(\"sessionid_2\"), peer_id |-> None, address |-> None",
    ];
    let check = |model: &str, profile: &str, count: usize| {
        let rows = records(operator(model, &format!("OperationSourceValues{profile}")));
        assert_eq!(rows.len(), count, "preserve representative count");
        for (row, old) in rows.iter().zip(old_samples) {
            let actual: BTreeSet<_> = row
                .split(", ")
                .map(|field| {
                    field
                        .split_once(" |-> ")
                        .expect("field assignment")
                        .0
                        .to_owned()
                })
                .collect();
            assert_eq!(actual, declared, "every generated field matches the schema");
            assert_eq!(
                row.strip_suffix(", realm_id |-> None, job_id |-> None"),
                Some(old),
                "the repair changes no existing representative value"
            );
        }
    };
    // Both fallback recipes have two samples. The generic >2 recipe
    // also has an existing second SessionChild which must receive both fields.
    check(&model, "Ci", 2);
    check(&model, "Deep", 2);
    schema
        .deep_domain_overrides
        .insert("OperationSourceValues".into(), 3);
    let expanded = render_machine_semantic_model(&schema).expect("three-sample recipe");
    check(&expanded, "Ci", 2);
    check(&expanded, "Deep", 3);
}

#[allow(
    clippy::disallowed_methods,
    reason = "Opt-in, non-shipping real TLC regression with a bounded child lifetime"
)]
fn run_tlc(name: &str, model: &str, missing_field: Option<&str>) {
    let diagnostic =
        missing_field.map(|field| format!("Attempted to select nonexistent field \"{field}\""));
    run_tlc_probe(
        name,
        model,
        diagnostic
            .as_deref()
            .map(|text| (text, &["from the record", "\"BackendPeer\""][..])),
    );
}

#[allow(clippy::disallowed_methods, reason = "Opt-in bounded TLC regression")]
fn run_tlc_probe(name: &str, model: &str, expected_error: Option<(&str, &[&str])>) {
    if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
        return;
    }
    let root = std::env::var_os("MEERKAT_EXCLUSIVITY_TLC_ARTIFACTS")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = root.join(format!(
        "operation-source-{name}-{}-{nonce}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("control directory");
    std::fs::write(dir.join("probe.tla"), model).expect("model");
    std::fs::write(
        dir.join("probe.cfg"),
        "SPECIFICATION Spec\nINVARIANT Checked\n",
    )
    .expect("config");
    let mut child =
        Command::new(std::env::var_os("MEERKAT_TLC_BIN").unwrap_or_else(|| "tlc".into()))
            .current_dir(&dir)
            .args([
                "-workers",
                "1",
                "-metadir",
                "states",
                "-config",
                "probe.cfg",
                "probe.tla",
            ])
            .env(
                "JAVA_TOOL_OPTIONS",
                "-Xmx512m -Xss16m -XX:+UseParallelGC -XX:ActiveProcessorCount=2",
            )
            .env("JDK_JAVA_OPTIONS", "-Xss16m")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start TLC");
    let mut out = child.stdout.take().expect("stdout");
    let mut err = child.stderr.take().expect("stderr");
    let stdout = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        out.read_to_end(&mut bytes).expect("stdout EOF");
        bytes
    });
    let stderr = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        err.read_to_end(&mut bytes).expect("stderr EOF");
        bytes
    });
    let deadline = Instant::now() + Duration::from_mins(1);
    let mut capped = false;
    let status = loop {
        if let Some(status) = child.try_wait().expect("TLC status") {
            break status;
        }
        if Instant::now() >= deadline {
            capped = true;
            child.kill().expect("kill capped TLC");
            break child.wait().expect("reap TLC");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let stdout = stdout.join().expect("stdout reader");
    let stderr = stderr.join().expect("stderr reader");
    std::fs::write(dir.join("stdout.log"), &stdout).expect("save stdout");
    std::fs::write(dir.join("stderr.log"), &stderr).expect("save stderr");
    let log = format!(
        "{}{}",
        String::from_utf8_lossy(&stdout),
        String::from_utf8_lossy(&stderr)
    );
    println!("OperationSource control {name}: status={status}, capped={capped}\n{log}");
    assert!(!capped, "TLC cap is incomplete, not evidence");
    if let Some((diagnostic, witnesses)) = expected_error {
        // Pinned TLC reports assumption-evaluation errors as exit 10. The full
        // Deep failure occurred in Next; this tiny control reproduces its exact
        // RecordValue projection defect in a deliberately bounded context.
        assert_eq!(status.code(), Some(10), "{log}");
        assert!(log.contains("Error: Evaluating assumption"), "{log}");
        assert!(log.contains(diagnostic), "{log}");
        for witness in witnesses {
            assert!(log.contains(witness), "{log}");
        }
    } else {
        assert!(status.success(), "{log}");
        assert!(
            log.contains("Model checking completed. No error has been found."),
            "{log}"
        );
        assert!(log.contains("0 states left on queue"), "{log}");
    }
}

/// With MEERKAT_EXCLUSIVITY_TLC=1 this executes the actual generated fallback domain
/// and helper, then restores the missing-field defect twice. No production
/// domain expansion is inferred from the explicit DetachedJob helper control.
#[test]
fn operation_source_domains_validate_complete_records_and_reject_field_erasure() {
    let schema = fallback_schema();
    let model = render_machine_semantic_model(&schema).expect("canonical model");
    let binding = schema
        .named_types
        .iter()
        .find(|binding| binding.name.as_str() == "OperationSource")
        .expect("OperationSource schema");
    let RustTypeAtom::TypePathStruct { fields, .. } = &binding.rust else {
        panic!("OperationSource is a struct");
    };
    let field_set = fields
        .iter()
        .map(|field| format!("\"{}\"", field.name))
        .collect::<Vec<_>>()
        .join(", ");
    let preamble = format!(
        r#"---- MODULE probe ----
EXTENDS Naturals, FiniteSets, TLC
{none}
{some}
{ci}
{deep}
{helper}
Session == CHOOSE row \in OperationSourceValuesDeep : row.kind = "SessionChild"
Backend == CHOOSE row \in OperationSourceValuesDeep : row.kind = "BackendPeer"
Detached == [kind |-> "DetachedJob", session_id |-> None, peer_id |-> None, address |-> None, realm_id |-> Some("realm"), job_id |-> Some("job")]
VARIABLE step
Init == step = 0
Next == step' = step
Spec == Init /\ [][Next]_step
"#,
        none = operator(&model, "None"),
        some = operator(&model, "Some(v)"),
        ci = operator(&model, "OperationSourceValuesCi"),
        deep = operator(&model, "OperationSourceValuesDeep"),
        helper = operator(&model, "operation_source_valid(source)"),
    );
    let positive = format!(
        r#"{preamble}
Invalid == {{
    [Session EXCEPT !.session_id = None],
    [Session EXCEPT !.peer_id = Some("peer")],
    [Session EXCEPT !.address = Some("address")],
    [Session EXCEPT !.realm_id = Some("realm")],
    [Session EXCEPT !.job_id = Some("job")],
    [Backend EXCEPT !.session_id = Some("session")],
    [Backend EXCEPT !.peer_id = None],
    [Backend EXCEPT !.address = None],
    [Backend EXCEPT !.realm_id = Some("realm")],
    [Backend EXCEPT !.job_id = Some("job")],
    [Detached EXCEPT !.session_id = Some("session")],
    [Detached EXCEPT !.peer_id = Some("peer")],
    [Detached EXCEPT !.address = Some("address")],
    [Detached EXCEPT !.realm_id = None],
    [Detached EXCEPT !.job_id = None],
    [Session EXCEPT !.kind = "Unknown"]
}}
Checked == /\ step = 0
           /\ Cardinality(OperationSourceValuesCi) = 2
           /\ Cardinality(OperationSourceValuesDeep) = 2
           /\ Cardinality(Invalid) = 16
           /\ \A row \in OperationSourceValuesCi \cup OperationSourceValuesDeep : DOMAIN row = {{{field_set}}}
           /\ \A row \in OperationSourceValuesCi \cup OperationSourceValuesDeep : operation_source_valid(Some(row))
           /\ operation_source_valid(None)
           /\ operation_source_valid(Some(Detached))
           /\ \A row \in Invalid : ~operation_source_valid(Some(row))
====
"#
    );
    run_tlc("complete", &positive, None);

    // Backend's kind/session/peer/address predicates all hold, so the helper
    // must reach the absent field. No shape assertion masks the causal error.
    let rows = records(operator(&model, "OperationSourceValuesDeep"));
    let backend = rows
        .iter()
        .find(|row| row.starts_with("kind |-> \"BackendPeer\""))
        .expect("generated BackendPeer record");
    for (name, erased, field) in [
        (
            "original-four-fields",
            &["realm_id", "job_id"][..],
            "realm_id",
        ),
        ("missing-job-only", &["job_id"][..], "job_id"),
    ] {
        // Emit a record literal, not a function constructor: TLC's RecordValue
        // projection must reproduce the real missing-field diagnostic.
        let broken_fields = backend
            .split(", ")
            .filter(|assignment| {
                let key = assignment.split_once(" |-> ").expect("field assignment").0;
                !erased.contains(&key)
            })
            .collect::<Vec<_>>()
            .join(", ");
        let broken = format!(
            r"{preamble}
Broken == [{broken_fields}]
ASSUME operation_source_valid(Some(Broken))
Checked == step = 0
====
"
        );
        run_tlc(name, &broken, Some(field));
    }
}

#[path = "operation_source_domains/session_llm.rs"]
mod session_llm;
