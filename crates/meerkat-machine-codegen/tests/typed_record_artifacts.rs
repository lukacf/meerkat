#![allow(clippy::expect_used)]

use std::collections::BTreeMap;

use meerkat_machine_codegen::{
    render_generated_kernel_mod, render_generated_kernel_mod_with_typed,
    render_machine_kernel_module, render_typed_composition_artifacts,
    render_typed_machine_artifacts,
};
use meerkat_machine_schema::catalog::dsl::{
    dsl_meerkat_machine, dsl_mob_machine, dsl_schedule_lifecycle_machine, dsl_typed_meerkat_machine,
};
use meerkat_machine_schema::identity::{FieldId, MachineId, NamedTypeId};
use meerkat_machine_schema::{
    Expr, FieldDisclosure, FieldSchema, HelperSchema, MachineSchema, NamedTypeBinding,
    RustTypeAtom, TypeRef, TypedMachineCatalog, TypedMachineSchema, TypedRecordBinding,
    TypedRecordField, TypedRecordMetadata,
};

fn named(name: &str) -> NamedTypeId {
    NamedTypeId::parse(name).expect("test named type")
}

fn add_probe(schema: &mut MachineSchema, records: &mut TypedRecordMetadata, field_type: TypeRef) {
    schema.named_types.push(NamedTypeBinding {
        name: named("ProbeRecord"),
        rust: RustTypeAtom::String,
    });
    records.insert(
        named("ProbeRecord"),
        TypedRecordBinding::new(
            "crate::ProbeRecord",
            vec![TypedRecordField::new("items", field_type)],
        ),
    );
    schema.state.fields.push(FieldSchema {
        name: FieldId::parse("probe").expect("state field"),
        ty: TypeRef::Option(Box::new(TypeRef::Named(named("ProbeRecord")))),
        disclosure: FieldDisclosure::Visible,
    });
    schema
        .state
        .init
        .fields
        .push(meerkat_machine_schema::FieldInit {
            field: FieldId::parse("probe").expect("state field"),
            expr: Expr::None,
        });
    schema.helpers.push(HelperSchema {
        name: "typed_probe_count".into(),
        params: vec![FieldSchema {
            name: FieldId::parse("record").expect("parameter"),
            ty: TypeRef::Named(named("ProbeRecord")),
            disclosure: FieldDisclosure::Visible,
        }],
        returns: TypeRef::U64,
        body: Expr::Len(Box::new(Expr::FieldAccess {
            base: Box::new(Expr::Binding("record".into())),
            field: FieldId::parse("items").expect("field"),
        })),
    });
}

fn probe(field_type: TypeRef) -> TypedMachineSchema {
    let mut schema = dsl_schedule_lifecycle_machine();
    schema.machine = MachineId::parse("TypedRecordProbeMachine").expect("machine");
    let mut records = BTreeMap::new();
    add_probe(&mut schema, &mut records, field_type);
    TypedMachineSchema::try_new(schema, records).expect("typed probe")
}

#[test]
fn typed_kernel_header_and_namespace_are_explicit_and_legacy_wrappers_remain() {
    let legacy = dsl_meerkat_machine();
    let old_kernel = render_machine_kernel_module(&legacy).expect("legacy kernel");
    let typed = render_typed_machine_artifacts(&dsl_typed_meerkat_machine()).expect("typed bundle");
    assert!(old_kernel.contains("pub fn schema() -> meerkat_machine_schema::MachineSchema"));
    assert!(old_kernel.contains("meerkat_machine_schema::catalog::dsl::dsl_meerkat_machine()"));
    assert!(!typed.kernel.contains("pub fn schema()"));
    assert!(!typed.kernel.contains("dsl_meerkat_machine("));
    assert!(!typed.kernel.contains("dsl_typed_meerkat_machine("));
    assert!(typed.kernel.contains(&format!(
        "pub const TYPED_RECORDS_METADATA_SHA256: &str = {:?};",
        typed.metadata_sha256
    )));
    for name in [
        "SessionLlmCapabilitySurface",
        "SessionLlmIdentity",
        "SessionToolVisibilityState",
        "SessionToolVisibilityDelta",
    ] {
        assert_eq!(
            legacy
                .named_type_binding(&named(name))
                .map(|binding| &binding.rust),
            Some(&RustTypeAtom::String)
        );
        assert!(old_kernel.contains(&format!("pub struct {name}(pub String);")));
        assert!(typed.kernel.contains(&format!(
            "pub type {name} = meerkat_machine_schema::catalog::dsl::meerkat_machine::{name};"
        )));
    }
    let schemas = [legacy];
    let old_mod = render_generated_kernel_mod(&schemas);
    let new_mod = render_generated_kernel_mod_with_typed(&schemas);
    assert!(!old_mod.contains("meerkat_typed"));
    assert!(new_mod.contains("#[cfg(feature = \"typed-records\")]\npub mod meerkat_typed;"));
    assert_eq!(
        new_mod.replace(
            "#[cfg(feature = \"typed-records\")]\npub mod meerkat_typed;\n",
            ""
        ),
        old_mod
    );
}

#[test]
fn metadata_only_change_reaches_field_inference_and_bundle_identity() {
    let set = probe(TypeRef::Set(Box::new(TypeRef::String)));
    let seq = probe(TypeRef::Seq(Box::new(TypeRef::String)));
    assert_eq!(set.view().transitions, seq.view().transitions);
    assert_eq!(set.view().helpers, seq.view().helpers);
    let set_output = render_typed_machine_artifacts(&set).expect("set bundle");
    let seq_output = render_typed_machine_artifacts(&seq).expect("sequence bundle");
    assert_ne!(set_output.metadata_sha256, seq_output.metadata_sha256);
    for output in [&set_output, &seq_output] {
        assert!(!output.kernel.contains("pub fn schema()"));
        assert!(!output.kernel.contains("dsl_typed_"));
        assert!(output.kernel.contains(&format!(
            "TYPED_RECORDS_METADATA_SHA256: &str = {:?};",
            output.metadata_sha256
        )));
    }
    assert_eq!(
        set_output.transition_names,
        meerkat_machine_codegen::render_typed_machine_exclusivity_transition_names(&set)
            .expect("typed coverage names")
    );
    assert_eq!(
        set_output.transition_names.len(),
        set.view().transitions.len()
    );
    assert!(
        set_output
            .verification
            .model
            .contains("typed_probe_count(record) == Cardinality(record.items)")
    );
    assert!(
        seq_output
            .verification
            .model
            .contains("typed_probe_count(record) == Len(record.items)")
    );
    assert_ne!(set_output.verification.model, seq_output.verification.model);
    assert_eq!(
        set_output.metadata_sha256,
        set.metadata_digest().expect("metadata digest")
    );
    assert_eq!(
        set_output.metadata_sha256,
        render_typed_machine_artifacts(&set)
            .expect("repeat bundle")
            .metadata_sha256
    );
}

#[test]
fn recursive_record_samples_keep_collection_and_nested_field_shapes() {
    let mut schema = dsl_schedule_lifecycle_machine();
    schema.machine = MachineId::parse("RecursiveRecordProbeMachine").expect("machine");
    let mut records = BTreeMap::new();
    add_probe(
        &mut schema,
        &mut records,
        TypeRef::Set(Box::new(TypeRef::String)),
    );
    schema.named_types.push(NamedTypeBinding {
        name: named("NestedRecord"),
        rust: RustTypeAtom::String,
    });
    records.insert(
        named("NestedRecord"),
        TypedRecordBinding::new(
            "crate::NestedRecord",
            vec![TypedRecordField::new("enabled", TypeRef::Bool)],
        ),
    );
    records
        .get_mut(&named("ProbeRecord"))
        .expect("probe")
        .fields
        .extend([
            TypedRecordField::new("sequence", TypeRef::Seq(Box::new(TypeRef::U64))),
            TypedRecordField::new(
                "mapping",
                TypeRef::Map(Box::new(TypeRef::String), Box::new(TypeRef::U64)),
            ),
            TypedRecordField::new(
                "optional",
                TypeRef::Option(Box::new(TypeRef::Named(named("NestedRecord")))),
            ),
            TypedRecordField::new("nested", TypeRef::Named(named("NestedRecord"))),
            TypedRecordField::new(
                "groups",
                TypeRef::Map(
                    Box::new(TypeRef::String),
                    Box::new(TypeRef::Set(Box::new(TypeRef::String))),
                ),
            ),
        ]);
    schema.helpers.push(HelperSchema {
        name: "typed_nested_count".into(),
        params: schema.helpers.last().expect("probe helper").params.clone(),
        returns: TypeRef::U64,
        body: Expr::Len(Box::new(Expr::MapValue {
            map: Box::new(Expr::FieldAccess {
                base: Box::new(Expr::Binding("record".into())),
                field: FieldId::parse("groups").expect("field"),
            }),
            key: Box::new(Expr::String("alpha".into())),
        })),
    });
    let typed = TypedMachineSchema::try_new(schema, records).expect("recursive typed probe");
    let output = render_typed_machine_artifacts(&typed).expect("recursive bundle");
    let nested_helper = output
        .verification
        .model
        .lines()
        .find(|line| line.starts_with("typed_nested_count(record) == "))
        .expect("nested helper");
    assert!(nested_helper.contains("Cardinality("));
    assert!(!nested_helper.contains("Len("));
    let row = output
        .verification
        .model
        .lines()
        .find(|line| line.starts_with("ProbeRecordValuesDeep == "))
        .expect("record operator");
    for shape in [
        "items |-> {}",
        "sequence |-> <<>>",
        "mapping |-> [x \\in {} |-> None]",
        "optional |-> None",
        "nested |-> [enabled |-> TRUE]",
    ] {
        assert!(
            row.contains(shape),
            "missing recursive shape {shape}: {row}"
        );
    }
}

fn seam_catalog(second_type: TypeRef) -> TypedMachineCatalog {
    let mut meerkat = dsl_meerkat_machine();
    let mut meerkat_records = dsl_typed_meerkat_machine().record_metadata().clone();
    add_probe(
        &mut meerkat,
        &mut meerkat_records,
        TypeRef::Set(Box::new(TypeRef::String)),
    );
    let mut mob = dsl_mob_machine();
    let mut mob_records = BTreeMap::new();
    add_probe(&mut mob, &mut mob_records, second_type);
    // Rust paths are per-machine implementation details; equal rich field shapes
    // must share the same composition domain even when their paths differ.
    mob_records
        .get_mut(&named("ProbeRecord"))
        .expect("probe")
        .path = "other::ProbeRecord".into();
    for records in [&mut meerkat_records, &mut mob_records] {
        records
            .get_mut(&named("ProbeRecord"))
            .expect("probe")
            .fields
            .push(TypedRecordField::new(
                "string_mapping",
                TypeRef::Map(Box::new(TypeRef::String), Box::new(TypeRef::String)),
            ));
    }
    TypedMachineCatalog::try_new(vec![
        TypedMachineSchema::try_new(meerkat, meerkat_records).expect("typed meerkat"),
        TypedMachineSchema::try_new(mob, mob_records).expect("typed mob"),
    ])
    .expect("typed catalog")
}

#[test]
fn composition_keeps_rich_fields_and_refuses_same_name_shape_collisions() {
    let composition = meerkat_machine_schema::catalog::meerkat_mob_seam_composition();
    let catalog = seam_catalog(TypeRef::Set(Box::new(TypeRef::String)));
    let output = render_typed_composition_artifacts(&composition, &catalog)
        .expect("same shape across Rust paths");
    assert_eq!(output.metadata_sha256.len(), 2);
    assert!(output.model.contains("Cardinality(record.items)"));
    for (operator, expected_models) in [
        (
            "SessionLlmIdentityValuesDeep",
            vec!["alpha", "beta", "alpha"],
        ),
        (
            "SessionLlmIdentityValuesWitnessbasic_round_trip",
            vec!["alpha", "beta", "alpha", "beta", "alpha", "beta"],
        ),
        (
            "SessionLlmIdentityValuesWitnessregistration_release_leaves_member_dormant",
            vec!["alpha", "beta", "alpha", "beta", "alpha", "beta", "alpha"],
        ),
    ] {
        let row = output
            .model
            .lines()
            .find(|line| line.starts_with(&format!("{operator} == ")))
            .expect("identity sample operator");
        let models = row
            .split("model |-> ")
            .skip(1)
            .map(|record| record.split(", provider |-> ").next().expect("model field"))
            .collect::<Vec<_>>();
        let expected = expected_models
            .into_iter()
            .map(|value| format!("\"{value}\""))
            .collect::<Vec<_>>();
        assert_eq!(
            models, expected,
            "direct string samples widened in {operator}"
        );
    }
    let witness = output
        .model
        .lines()
        .find(|line| line.starts_with("SessionLlmIdentityValuesWitnessbasic_round_trip == "))
        .expect("identity witness samples");
    for field in ["self_hosted_server_id", "provider_params_repr"] {
        assert!(
            witness.contains(&format!("{field} |-> Some(\"digest_1\")")),
            "nested string samples were narrowed: {witness}"
        );
    }
    let probe_witness = output
        .model
        .lines()
        .find(|line| line.starts_with("ProbeRecordValuesWitnessbasic_round_trip == "))
        .expect("probe witness samples");
    for shape in [
        "items |-> {\"digest_1\"}",
        "string_mapping |-> [x \\in {\"digest_1\"} |-> \"digest_1\"]",
    ] {
        assert!(
            probe_witness.contains(shape),
            "recursive collection strings were narrowed: {probe_witness}"
        );
    }
    let conflicting = seam_catalog(TypeRef::Seq(Box::new(TypeRef::String)));
    assert!(render_typed_composition_artifacts(&composition, &conflicting).is_err());
}

#[test]
fn canonical_typed_shape_cannot_be_replaced_by_a_legacy_string_binding() {
    let legacy = dsl_meerkat_machine();
    let descriptor =
        TypedMachineSchema::try_new(legacy, BTreeMap::new()).expect("valid legacy descriptor");
    assert!(render_typed_machine_artifacts(&descriptor).is_err());
}
