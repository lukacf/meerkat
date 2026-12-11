#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use meerkat_machine_schema::catalog::dsl::{dsl_meerkat_machine, dsl_mob_machine};
use meerkat_machine_schema::identity::{EnumTypeId, FieldId, NamedTypeId};
use meerkat_machine_schema::{
    MachineSchema, MachineTlcModel, MachineTlcProfile, MachineTlcStateLimits, NamedTypeBinding,
    ResolvedNamedTypeBinding, TlcValue, TypePathStructField, TypeRef, TypedMachineCatalog,
    TypedMachineSchema, TypedRecordBinding, TypedRecordField, TypedRecordMetadata,
    TypedSchemaError, meerkat_mob_seam_composition,
};
use std::collections::BTreeMap;

fn id(name: &str) -> NamedTypeId {
    NamedTypeId::parse(name).expect("test identifier")
}
fn named(name: &str) -> TypeRef {
    TypeRef::Named(id(name))
}

fn fixture(mut schema: MachineSchema, ty: TypeRef) -> (MachineSchema, TypedRecordMetadata) {
    schema
        .named_types
        .push(NamedTypeBinding::string("TypedProbe"));
    let records = BTreeMap::from([(
        id("TypedProbe"),
        TypedRecordBinding::new(
            "crate::TypedProbe",
            vec![TypedRecordField::new("value", ty)],
        ),
    )]);
    (schema, records)
}

fn sample_model(value: TlcValue) -> MachineTlcModel {
    let profile = MachineTlcProfile {
        named_values: BTreeMap::from([(id("TypedProbe"), vec![value])]),
    };
    MachineTlcModel {
        ci: profile.clone(),
        deep: profile,
        ci_limits: MachineTlcStateLimits {
            step_limit: 1,
            seq_limit: 1,
            set_limit: 1,
            map_limit: 1,
        },
        require_ci_transition_coverage: false,
    }
}

#[test]
fn a_typed_view_replaces_its_binding_and_keeps_all_other_components() {
    let (schema, records) = fixture(dsl_meerkat_machine(), TypeRef::Bool);
    let legacy = schema.clone();
    let typed = TypedMachineSchema::try_new(schema, records).expect("valid overlay");
    let view = typed.view();
    assert_eq!(view.transitions, &legacy.transitions);
    assert_eq!(view.state, &legacy.state);
    assert_eq!(view.inputs, &legacy.inputs);
    assert_eq!(view.effects, &legacy.effects);
    assert_eq!(view.named_types.len(), legacy.named_types.len());
    assert!(view.named_types.iter().any(|entry| matches!(entry,
        ResolvedNamedTypeBinding::Record { name, binding }
        if name.as_str() == "TypedProbe" && binding.fields[0].ty == TypeRef::Bool)));
    assert!(!view.named_types.iter().any(|entry| matches!(entry,
        ResolvedNamedTypeBinding::Legacy(binding) if binding.name.as_str() == "TypedProbe")));
    assert!(
        TypedMachineSchema::try_new(legacy, TypedRecordMetadata::new()).is_ok(),
        "an explicit typed descriptor may have no record overlays"
    );
}

#[test]
fn metadata_serialization_is_versioned_sorted_and_preserves_recursive_field_order() {
    let recursive = TypeRef::Option(Box::new(TypeRef::Seq(Box::new(TypeRef::Map(
        Box::new(TypeRef::String),
        Box::new(TypeRef::Set(Box::new(TypeRef::Bool))),
    )))));
    let (mut schema, mut records) = fixture(dsl_meerkat_machine(), recursive.clone());
    schema
        .named_types
        .push(NamedTypeBinding::string("AlphaProbe"));
    records.insert(
        id("AlphaProbe"),
        TypedRecordBinding::new(
            "crate::AlphaProbe",
            vec![
                TypedRecordField::new("z_last", TypeRef::U64),
                TypedRecordField::new("a_first", TypeRef::Bool),
            ],
        ),
    );
    let reversed = records
        .iter()
        .rev()
        .map(|(name, binding)| (name.clone(), binding.clone()))
        .collect();
    let left = TypedMachineSchema::try_new(schema.clone(), records.clone()).expect("left");
    let right = TypedMachineSchema::try_new(schema.clone(), reversed).expect("right");
    assert_eq!(
        left.metadata_json().unwrap(),
        right.metadata_json().unwrap()
    );
    assert_eq!(
        left.metadata_digest().unwrap(),
        right.metadata_digest().unwrap()
    );
    #[derive(serde::Deserialize)]
    struct Envelope {
        format_version: u32,
        records: TypedRecordMetadata,
    }
    let decoded: Envelope = serde_json::from_slice(&left.metadata_json().unwrap()).unwrap();
    assert_eq!(decoded.format_version, 1);
    assert_eq!(decoded.records[&id("TypedProbe")].fields[0].ty, recursive);
    assert_eq!(
        decoded.records[&id("AlphaProbe")].fields[0].name.as_str(),
        "z_last"
    );
    records.get_mut(&id("AlphaProbe")).unwrap().fields.reverse();
    let reordered = TypedMachineSchema::try_new(schema, records).unwrap();
    assert_ne!(
        left.metadata_digest().unwrap(),
        reordered.metadata_digest().unwrap()
    );
}

#[test]
fn malformed_paths_duplicate_fields_and_unknown_overlay_names_are_refused() {
    let (schema, records) = fixture(dsl_meerkat_machine(), TypeRef::Bool);
    for path in [
        "",
        "crate::",
        "crate:::Probe",
        "a-b::Probe",
        "crate::fn",
        "crate::Probe<u64>",
        "x; panic!()",
    ] {
        let mut bad = records.clone();
        bad.get_mut(&id("TypedProbe")).unwrap().path = path.into();
        assert!(
            TypedMachineSchema::try_new(schema.clone(), bad).is_err(),
            "path {path:?}"
        );
    }
    let mut bad = records.clone();
    bad.get_mut(&id("TypedProbe"))
        .unwrap()
        .fields
        .push(TypedRecordField::new("value", TypeRef::U64));
    assert!(TypedMachineSchema::try_new(schema.clone(), bad).is_err());
    let mut bad = records;
    let binding = bad.remove(&id("TypedProbe")).unwrap();
    bad.insert(id("MissingBinding"), binding);
    assert!(TypedMachineSchema::try_new(schema, bad).is_err());
}

#[test]
fn all_recursive_container_references_are_validated_even_without_values() {
    for ty in [
        TypeRef::Option(Box::new(named("Missing"))),
        TypeRef::Set(Box::new(named("Missing"))),
        TypeRef::Seq(Box::new(named("Missing"))),
        TypeRef::Map(Box::new(named("Missing")), Box::new(TypeRef::Bool)),
        TypeRef::Map(Box::new(TypeRef::Bool), Box::new(named("Missing"))),
        TypeRef::Option(Box::new(TypeRef::Enum(
            EnumTypeId::parse("Missing").unwrap(),
        ))),
    ] {
        let (schema, records) = fixture(dsl_meerkat_machine(), ty);
        assert!(TypedMachineSchema::try_new(schema, records).is_err());
    }
    let (mut schema, records) = fixture(
        dsl_meerkat_machine(),
        TypeRef::Enum(EnumTypeId::parse("Flag").unwrap()),
    );
    schema.named_types.push(NamedTypeBinding::string("Flag"));
    assert!(TypedMachineSchema::try_new(schema.clone(), records.clone()).is_err());
    schema.named_types.pop();
    schema
        .named_types
        .push(NamedTypeBinding::string_enum("Flag", &["On", "Off"]));
    assert!(TypedMachineSchema::try_new(schema, records).is_ok());
}

#[test]
fn sampled_record_values_require_complete_metadata_and_exact_nested_types() {
    let (mut schema, records) = fixture(
        dsl_meerkat_machine(),
        TypeRef::Option(Box::new(TypeRef::Set(Box::new(TypeRef::Bool)))),
    );
    let value = |values| {
        TlcValue::Record(BTreeMap::from([(
            FieldId::parse("value").unwrap(),
            TlcValue::Some(Box::new(TlcValue::Set(values))),
        )]))
    };
    schema.tlc_model = Some(sample_model(value(vec![
        TlcValue::Bool(true),
        TlcValue::Bool(false),
    ])));
    assert!(
        schema.validate().is_err(),
        "legacy String backing cannot validate a record sample"
    );
    assert!(TypedMachineSchema::try_new(schema.clone(), TypedRecordMetadata::new()).is_err());
    assert!(TypedMachineSchema::try_new(schema.clone(), records.clone()).is_ok());
    for wrong in [
        vec![TlcValue::U64(1)],
        vec![TlcValue::Bool(true), TlcValue::Bool(true)],
    ] {
        schema.tlc_model = Some(sample_model(value(wrong)));
        assert!(TypedMachineSchema::try_new(schema.clone(), records.clone()).is_err());
    }
    schema.tlc_model = Some(sample_model(TlcValue::Record(BTreeMap::new())));
    assert!(TypedMachineSchema::try_new(schema, records).is_err());
}

#[test]
fn record_cycles_are_refused_through_containers_and_legacy_structural_hops() {
    for ty in [
        named("TypedProbe"),
        TypeRef::Option(Box::new(named("TypedProbe"))),
        TypeRef::Seq(Box::new(named("TypedProbe"))),
        TypeRef::Map(Box::new(TypeRef::String), Box::new(named("TypedProbe"))),
    ] {
        let (schema, records) = fixture(dsl_meerkat_machine(), ty);
        assert!(TypedMachineSchema::try_new(schema, records).is_err());
    }
    let (mut schema, records) = fixture(dsl_meerkat_machine(), named("LegacyHop"));
    schema.named_types.push(NamedTypeBinding::type_path_struct(
        "LegacyHop",
        "crate::LegacyHop",
        vec![TypePathStructField::named("back", "TypedProbe")],
    ));
    assert!(TypedMachineSchema::try_new(schema, records).is_err());
}

#[test]
fn record_path_collisions_are_refused_before_materialization() {
    let (mut schema, mut records) = fixture(dsl_meerkat_machine(), TypeRef::Bool);
    schema
        .named_types
        .push(NamedTypeBinding::string("OtherProbe"));
    records.insert(
        id("OtherProbe"),
        TypedRecordBinding::new(
            "crate::TypedProbe",
            vec![TypedRecordField::new("value", TypeRef::U64)],
        ),
    );
    assert!(matches!(
        TypedMachineSchema::try_new(schema, records),
        Err(TypedSchemaError::ConflictingRecordPath { .. })
    ));
}

fn pair(left_ty: TypeRef, right_ty: TypeRef, right_overlay: bool) -> TypedMachineCatalog {
    let (left, left_records) = fixture(dsl_meerkat_machine(), left_ty);
    let (right, right_records) = fixture(dsl_mob_machine(), right_ty);
    TypedMachineCatalog::try_new(vec![
        TypedMachineSchema::try_new(left, left_records).unwrap(),
        TypedMachineSchema::try_new(
            right,
            if right_overlay {
                right_records
            } else {
                TypedRecordMetadata::new()
            },
        )
        .unwrap(),
    ])
    .unwrap()
}

#[test]
fn composition_compares_resolved_record_domains_and_rejects_erased_collisions() {
    let composition = meerkat_mob_seam_composition();
    assert!(
        pair(TypeRef::Bool, TypeRef::Bool, true)
            .validate_composition(&composition)
            .is_ok()
    );
    assert!(matches!(
        pair(TypeRef::Bool, TypeRef::U64, true).validate_composition(&composition),
        Err(TypedSchemaError::ConflictingRecordDomain { .. })
    ));
    assert!(matches!(
        pair(TypeRef::Bool, TypeRef::Bool, false).validate_composition(&composition),
        Err(TypedSchemaError::ConflictingRecordDomain { .. })
    ));
}

#[test]
fn typed_paths_cannot_conflict_with_legacy_struct_or_opaque_paths() {
    for legacy in [
        NamedTypeBinding::type_path_struct(
            "LegacyProbe",
            "crate::TypedProbe",
            vec![TypePathStructField::string("value")],
        ),
        NamedTypeBinding::type_path("LegacyProbe", "crate::TypedProbe"),
    ] {
        let (mut schema, records) = fixture(dsl_meerkat_machine(), TypeRef::Bool);
        schema.named_types.push(legacy);
        assert!(matches!(
            TypedMachineSchema::try_new(schema, records),
            Err(TypedSchemaError::ConflictingRecordPath { .. })
        ));
    }
    let (mut schema, records) = fixture(dsl_meerkat_machine(), TypeRef::String);
    schema.named_types.push(NamedTypeBinding::type_path_struct(
        "LegacyProbe",
        "crate::TypedProbe",
        vec![TypePathStructField::string("value")],
    ));
    assert!(
        TypedMachineSchema::try_new(schema, records).is_ok(),
        "the same ordered legacy record shape may share a path"
    );
}

#[test]
fn composition_validates_nested_named_domains_and_cross_machine_paths() {
    let (mut left, left_records) = fixture(dsl_meerkat_machine(), named("NestedProbe"));
    let (mut right, right_records) = fixture(dsl_mob_machine(), named("NestedProbe"));
    left.named_types
        .push(NamedTypeBinding::string("NestedProbe"));
    right.named_types.push(NamedTypeBinding::string_enum(
        "NestedProbe",
        &["One", "Two"],
    ));
    let catalog = TypedMachineCatalog::try_new(vec![
        TypedMachineSchema::try_new(left, left_records).unwrap(),
        TypedMachineSchema::try_new(right, right_records).unwrap(),
    ])
    .unwrap();
    assert!(
        matches!(
            catalog.validate_composition(&meerkat_mob_seam_composition()),
            Err(TypedSchemaError::Composition(_))
        ),
        "equal record field names cannot hide incompatible referenced domains"
    );

    let (left, left_records) = fixture(dsl_meerkat_machine(), TypeRef::Bool);
    let mut right = dsl_mob_machine();
    right.named_types.push(NamedTypeBinding::type_path_struct(
        "OtherProbe",
        "crate::TypedProbe",
        vec![TypePathStructField::string("value")],
    ));
    let catalog = TypedMachineCatalog::try_new(vec![
        TypedMachineSchema::try_new(left, left_records).unwrap(),
        TypedMachineSchema::try_new(right, TypedRecordMetadata::new()).unwrap(),
    ])
    .unwrap();
    assert!(matches!(
        catalog.validate_composition(&meerkat_mob_seam_composition()),
        Err(TypedSchemaError::ConflictingRecordPath { .. })
    ));
}

#[test]
fn input_ci_samples_use_the_record_context_before_admission() {
    use meerkat_machine_schema::identity::InputVariantId;
    use meerkat_machine_schema::{InputFieldDomain, InputFieldDomainKind};

    let mut schema = dsl_meerkat_machine();
    let records = TypedRecordMetadata::from([(
        id("SessionLlmIdentity"),
        TypedRecordBinding::new(
            "crate::IdentityProbe",
            vec![TypedRecordField::new("ready", TypeRef::Bool)],
        ),
    )]);
    schema.input_field_domains.push(InputFieldDomain {
        input: InputVariantId::parse("ReconfigureSessionLlmIdentity").unwrap(),
        field: FieldId::parse("target_identity").unwrap(),
        domain: InputFieldDomainKind::CiSamples(vec![TlcValue::Record(BTreeMap::from([(
            FieldId::parse("ready").unwrap(),
            TlcValue::Bool(true),
        )]))]),
    });
    assert!(
        schema.validate().is_err(),
        "record samples do not qualify as legacy strings"
    );
    assert!(TypedMachineSchema::try_new(schema.clone(), records.clone()).is_ok());
    schema.input_field_domains.last_mut().unwrap().domain =
        InputFieldDomainKind::CiSamples(vec![TlcValue::Record(BTreeMap::from([(
            FieldId::parse("ready").unwrap(),
            TlcValue::String("true".into()),
        )]))]);
    assert!(TypedMachineSchema::try_new(schema, records).is_err());
}

#[test]
fn typed_integer_samples_obey_tlc_bounds_without_changing_named_max_abstraction() {
    for ty in [TypeRef::U32, TypeRef::U64] {
        let (mut schema, records) = fixture(dsl_meerkat_machine(), ty);
        let sample = |value| {
            TlcValue::Record(BTreeMap::from([(
                FieldId::parse("value").unwrap(),
                TlcValue::U64(value),
            )]))
        };
        schema.tlc_model = Some(sample_model(sample(2_147_483_647)));
        assert!(TypedMachineSchema::try_new(schema.clone(), records.clone()).is_ok());
        for value in [2_147_483_648, u64::from(u32::MAX), u64::MAX] {
            schema.tlc_model = Some(sample_model(sample(value)));
            assert!(TypedMachineSchema::try_new(schema.clone(), records.clone()).is_err());
        }
    }
    let mut schema = dsl_meerkat_machine();
    schema.named_types.push(NamedTypeBinding::u64("TypedProbe"));
    schema.tlc_model = Some(sample_model(TlcValue::U64(u64::MAX)));
    assert!(
        schema.validate().is_ok(),
        "legacy named U64Max model abstraction is retained"
    );
    assert!(TypedMachineSchema::try_new(schema, TypedRecordMetadata::new()).is_ok());
}
