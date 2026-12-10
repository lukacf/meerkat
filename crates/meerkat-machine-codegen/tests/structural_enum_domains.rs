#![allow(clippy::expect_used, clippy::panic, clippy::format_collect)]

use std::collections::BTreeMap;
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use meerkat_machine_codegen::render_machine_semantic_model;
use meerkat_machine_schema::identity::{
    EnumTypeId, EnumVariantId, FieldId, InputVariantId, MachineId, NamedTypeId, PhaseId,
    TransitionId,
};
use meerkat_machine_schema::{
    EnumSchema, Expr, FieldInit, FieldSchema, InitSchema, InputFieldDomain, InputFieldDomainKind,
    MachineSchema, MachineTlcModel, MachineTlcProfile, MachineTlcStateLimits, NamedTypeBinding,
    StateSchema, TlcValue, TransitionSchema, TriggerMatch, TypePathEnumPayloadField as F,
    TypePathEnumStructuralVariant as V, TypePathStructField as S, TypeRef, Update, VariantSchema,
};

fn record(fields: &[(&str, TlcValue)]) -> TlcValue {
    TlcValue::Record(
        fields
            .iter()
            .map(|(name, value)| (FieldId::parse(*name).expect("field"), value.clone()))
            .collect(),
    )
}
fn string(value: &str) -> TlcValue {
    TlcValue::String(value.into())
}
fn named(name: &str) -> TypeRef {
    TypeRef::Named(NamedTypeId::parse(name).expect("type"))
}
fn field(name: &str, ty: TypeRef) -> FieldSchema {
    FieldSchema {
        name: FieldId::parse(name).expect("field"),
        ty,
        disclosure: meerkat_machine_schema::FieldDisclosure::Visible,
    }
}
fn operator(model: &str, name: &str) -> String {
    let prefix = format!("{name} == ");
    model
        .lines()
        .find(|line| line.starts_with(&prefix))
        .expect("generated domain operator")
        .into()
}

fn explicit_probe() -> MachineSchema {
    let mut schema = meerkat_machine_schema::catalog::dsl::dsl_auth_machine();
    schema.machine = MachineId::parse("StructuralEnumDomainProbe").expect("machine");
    schema.state = StateSchema {
        phase: EnumSchema {
            name: "ProbePhase".into(),
            variants: vec![VariantSchema {
                name: EnumVariantId::parse("Ready").expect("phase variant"),
                fields: vec![],
            }],
        },
        fields: vec![
            field("current", named("Mixed")),
            field("envelope", TypeRef::Option(Box::new(named("Envelope")))),
            field("holder", TypeRef::Option(Box::new(named("Holder")))),
        ],
        init: InitSchema {
            phase: PhaseId::parse("Ready").expect("phase"),
            fields: vec![
                FieldInit {
                    field: FieldId::parse("current").expect("field"),
                    expr: Expr::NamedVariant {
                        enum_name: EnumTypeId::parse("Mixed").expect("enum"),
                        variant: EnumVariantId::parse("Unit").expect("variant"),
                    },
                },
                FieldInit {
                    field: FieldId::parse("envelope").expect("field"),
                    expr: Expr::None,
                },
                FieldInit {
                    field: FieldId::parse("holder").expect("field"),
                    expr: Expr::None,
                },
            ],
        },
        terminal_phases: vec![],
    };
    schema.inputs = EnumSchema {
        name: "ProbeInput".into(),
        variants: vec![VariantSchema {
            name: EnumVariantId::parse("Probe").expect("input variant"),
            fields: vec![
                field("payload", named("Mixed")),
                field("envelope", named("Envelope")),
                field("holder", named("Holder")),
            ],
        }],
    };
    schema.signals = EnumSchema {
        name: "ProbeSignal".into(),
        variants: vec![],
    };
    schema.effects = EnumSchema {
        name: "ProbeEffect".into(),
        variants: vec![],
    };
    schema.surface_only_inputs.clear();
    schema.runtime_internal_inputs.clear();
    schema.tlc_representative_inputs.clear();
    schema.helpers.clear();
    schema.derived.clear();
    schema.command_plans.clear();
    schema.invariants.clear();
    schema.transitions = vec![TransitionSchema {
        name: TransitionId::parse("Observe").expect("transition"),
        from: vec![PhaseId::parse("Ready").expect("phase")],
        on: TriggerMatch::Input {
            variant: InputVariantId::parse("Probe").expect("input"),
            bindings: vec![FieldId::parse("payload").expect("field")],
        },
        guards: vec![],
        updates: vec![Update::Assign {
            field: FieldId::parse("current").expect("field"),
            expr: Expr::Binding("payload".into()),
        }],
        to: PhaseId::parse("Ready").expect("phase"),
        emit: vec![],
    }];
    schema.effect_dispositions.clear();
    schema.deep_domain_overrides.clear();
    schema.ci_step_limit = None;
    schema.named_types = vec![
        NamedTypeBinding::type_path_enum_with_structural_variants(
            "Mixed",
            "crate::Mixed",
            &["Unit"],
            vec![
                V::with_fields("A", vec![F::optional_string("reason")]),
                V::with_fields("B", vec![F::string("reason")]),
                // Deliberately collide with the proposed marker for another arm.
                V::with_fields("Collision", vec![F::string("__meerkat_enum_variant_41")]),
            ],
        ),
        NamedTypeBinding::type_path_enum_with_structural_variants(
            "Envelope",
            "crate::Envelope",
            &["Unit"],
            vec![
                V::with_fields("One", vec![F::named("payload", "Mixed")]),
                V::named_set("Many", "payloads", "Mixed"),
            ],
        ),
        NamedTypeBinding::type_path_struct(
            "Holder",
            "crate::Holder",
            vec![
                S::named("inner", "Mixed"),
                S::optional_named("maybe", "Mixed"),
            ],
        ),
    ];
    let a = record(&[("tag", string("A")), ("reason", TlcValue::None)]);
    let b = record(&[("tag", string("B")), ("reason", string("alpha"))]);
    let profile = MachineTlcProfile {
        named_values: BTreeMap::from([
            (
                NamedTypeId::parse("Mixed").expect("type"),
                vec![a.clone(), b.clone()],
            ),
            (
                NamedTypeId::parse("Envelope").expect("type"),
                vec![
                    record(&[("tag", string("One")), ("payload", a.clone())]),
                    record(&[
                        ("tag", string("Many")),
                        ("payloads", TlcValue::Set(vec![a.clone(), b.clone()])),
                    ]),
                ],
            ),
            (
                NamedTypeId::parse("Holder").expect("type"),
                vec![record(&[
                    ("inner", b),
                    ("maybe", TlcValue::Some(Box::new(a.clone()))),
                ])],
            ),
        ]),
    };
    schema.tlc_model = Some(MachineTlcModel {
        ci: profile.clone(),
        deep: profile,
        ci_limits: MachineTlcStateLimits {
            step_limit: 1,
            seq_limit: 1,
            set_limit: 1,
            map_limit: 1,
        },
        require_ci_transition_coverage: false,
    });
    schema.input_field_domains = vec![InputFieldDomain {
        input: InputVariantId::parse("Probe").expect("input"),
        field: FieldId::parse("payload").expect("field"),
        domain: InputFieldDomainKind::CiSamples(vec![a]),
    }];
    schema
}

#[allow(
    clippy::disallowed_methods,
    reason = "Opt-in, non-shipping real TLC regression"
)]
fn run_tlc(name: &str, model: &str, expected_error: Option<&str>) {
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
        "structural-enum-{name}-{}-{nonce}",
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
                "-Xmx2g -Xss256m -XX:+UseParallelGC -XX:ActiveProcessorCount=2",
            )
            .env("JDK_JAVA_OPTIONS", "-Xss256m")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start TLC");
    let mut out = child.stdout.take().expect("stdout");
    let mut err = child.stderr.take().expect("stderr");
    let stdout = std::thread::spawn(move || {
        let mut b = Vec::new();
        out.read_to_end(&mut b).expect("stdout EOF");
        b
    });
    let stderr = std::thread::spawn(move || {
        let mut b = Vec::new();
        err.read_to_end(&mut b).expect("stderr EOF");
        b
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
    println!("structural enum control {name}: status={status}, capped={capped}\n{log}");
    assert!(!capped, "TLC cap is incomplete, not evidence");
    if let Some(message) = expected_error {
        assert_eq!(status.code(), Some(10), "{log}");
        assert!(log.contains(message), "{log}");
    } else {
        assert!(status.success(), "{log}");
        assert!(
            log.contains("Model checking completed. No error has been found."),
            "{log}"
        );
    }
}

#[test]
fn structural_enum_domains_preserve_values_and_reject_marker_erasure() {
    let model =
        render_machine_semantic_model(&meerkat_machine_schema::catalog::dsl::dsl_meerkat_machine())
            .expect("canonical model");
    let terminal = operator(&model, "OpTerminalPayloadValuesDeep");
    let probe = explicit_probe();
    probe
        .validate()
        .expect("source fixture remains marker-free");
    let mut invalid = probe.clone();
    let values = &mut invalid
        .tlc_model
        .as_mut()
        .expect("fixture profile")
        .ci
        .named_values;
    let mixed = values
        .get_mut(&NamedTypeId::parse("Mixed").expect("type"))
        .expect("mixed values");
    let TlcValue::Record(fields) = &mut mixed[0] else {
        panic!("record fixture");
    };
    fields.insert(
        FieldId::parse("___meerkat_enum_variant_41").expect("marker"),
        TlcValue::Bool(true),
    );
    assert!(
        invalid.validate().is_err(),
        "users cannot supply model-only markers"
    );
    assert!(
        render_machine_semantic_model(&invalid).is_err(),
        "invalid fixture is rejected before the infallible emitter"
    );
    let explicit = render_machine_semantic_model(&probe).expect("typed explicit model");
    let mut defaults = probe;
    defaults.tlc_model = None;
    defaults.input_field_domains.clear();
    let default_model = render_machine_semantic_model(&defaults).expect("default domain model");
    let mixed = operator(&default_model, "MixedValuesDeep");
    let explicit_mixed = operator(&explicit, "MixedValuesCi");
    assert!(
        mixed.contains("___meerkat_enum_variant_41 |-> TRUE"),
        "fresh marker must avoid another arm's payload"
    );
    assert!(
        mixed.contains("__meerkat_enum_variant_41 |-> \"alpha\""),
        "colliding payload is retained"
    );
    assert!(
        explicit.contains("current = [__meerkat_enum_variant_556e6974 |-> TRUE, tag |-> \"Unit\"]"),
        "unit literal must match sample"
    );
    let ci_sample = explicit
        .lines()
        .find(|line| line.starts_with("InputSamples_") && line.contains("Ci =="))
        .expect("typed CiSamples operator");
    let ci_name = ci_sample.split(" ==").next().expect("name");
    let body = format!(
        r#"---- MODULE probe ----
EXTENDS Naturals, FiniteSets, TLC
InternPayloadFirst == [reason |-> "alpha"]
None == [tag |-> "none", value |-> "none"]
Some(v) == [tag |-> "some", value |-> v]
{terminal}
ASSUME Cardinality(OpTerminalPayloadValuesDeep) = 13
OpTerminalPayloadValues == OpTerminalPayloadValuesDeep
OptionOpTerminalPayloadValues == {{None}} \cup {{Some(v) : v \in OpTerminalPayloadValues}}
{mixed}
{explicit_mixed}
{envelope}
{holder}
{ci_sample}
Rows(tag) == {{v \in OpTerminalPayloadValues : v.tag = tag}}
Markers(v) == DOMAIN v \ {{"tag", "reason", "error", "result"}}
Erase(v) == [k \in DOMAIN v \ Markers(v) |-> v[k]]
Checked == /\ Cardinality(OpTerminalPayloadValues) = 13
           /\ Cardinality(OptionOpTerminalPayloadValues) = 14
           /\ Cardinality(Rows("Retired")) = 1
           /\ Cardinality(Rows("Completed")) = 2
           /\ Cardinality(Rows("Failed")) = 2
           /\ Cardinality(Rows("Aborted")) = 3
           /\ Cardinality(Rows("Cancelled")) = 3
           /\ Cardinality(Rows("Terminated")) = 2
           /\ {{v.result : v \in Rows("Completed")}} = {{"operationresult_1", "operationresult_2"}}
           /\ {{v.error : v \in Rows("Failed")}} = {{"alpha", "beta"}}
           /\ {{v.reason : v \in Rows("Terminated")}} = {{"alpha", "beta"}}
           /\ \A tag \in {{"Aborted", "Cancelled"}} : {{v.reason : v \in Rows(tag)}} = {{None, Some("alpha"), Some("beta")}}
           /\ \A v \in OpTerminalPayloadValues : Cardinality(Markers(v)) = 1
           /\ \A a,b \in OpTerminalPayloadValues : (a = b) = (IF a.tag # b.tag THEN FALSE ELSE Erase(a) = Erase(b))
           /\ Cardinality(MixedValuesDeep) = 8
           /\ Cardinality(MixedValuesCi) = 2
           /\ MixedValuesCi \subseteq MixedValuesDeep
           /\ {ci_name} \subseteq MixedValuesDeep
           /\ \A v \in HolderValuesCi : v.inner \in MixedValuesDeep /\ v.maybe.value \in MixedValuesDeep
           /\ \A v \in EnvelopeValuesCi : IF v.tag = "One" THEN v.payload \in MixedValuesDeep ELSE v.payloads \subseteq MixedValuesDeep
VARIABLE step
Init == step = 0
Next == step' = step
Spec == Init /\ [][Next]_step
====
"#,
        envelope = operator(&explicit, "EnvelopeValuesCi"),
        holder = operator(&explicit, "HolderValuesCi")
    );
    run_tlc("preserved", &body, None);
    // Restore precisely the broken representation; all variants and values stay.
    let mut old = body;
    for tag in [
        "Retired",
        "Completed",
        "Failed",
        "Aborted",
        "Cancelled",
        "Terminated",
    ] {
        let hex = tag
            .as_bytes()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        let marker = format!("__meerkat_enum_variant_{hex} |-> TRUE, ");
        assert!(old.contains(&marker));
        old = old.replace(&marker, "");
    }
    run_tlc("erased-marker", &old, Some("Attempted to compare"));
}
