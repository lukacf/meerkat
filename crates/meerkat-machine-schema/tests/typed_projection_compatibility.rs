//! External-call-site compatibility controls for the explicit typed projection.

#![allow(clippy::expect_used)]

use meerkat_machine_schema::catalog::dsl::{dsl_meerkat_machine, dsl_typed_meerkat_machine};
use meerkat_machine_schema::identity::{FieldId, NamedTypeId};
use meerkat_machine_schema::{
    RustTypeAtom, TypePathStructField, TypePathStructFieldAtom, TypeRef, TypedMachineSchema,
};

// Deliberately exhaustive: adding a variant to the released enum breaks this
// downstream-style match even when no in-repository caller constructs it.
fn released_atom_kind(atom: &TypePathStructFieldAtom) -> u8 {
    match atom {
        TypePathStructFieldAtom::String => 0,
        TypePathStructFieldAtom::Named(_) => 1,
        TypePathStructFieldAtom::OptionalNamed(_) => 2,
    }
}

#[test]
fn released_record_field_literals_and_exhaustive_matches_remain_valid() {
    let field = TypePathStructField {
        name: FieldId::parse("value").expect("valid external field"),
        atom: TypePathStructFieldAtom::String,
    };
    assert_eq!(released_atom_kind(&field.atom), 0);
    assert_eq!(
        released_atom_kind(&TypePathStructField::named("value", "Example").atom),
        1,
    );
    assert_eq!(
        released_atom_kind(&TypePathStructField::optional_named("value", "Example").atom),
        2,
    );
    assert_eq!(
        serde_json::to_value(&field).expect("serialize released field"),
        serde_json::json!({"name": "value", "atom": "string"}),
    );
}

#[test]
fn legacy_and_typed_catalogs_share_transitions_but_keep_explicit_carriers() {
    let legacy = dsl_meerkat_machine();
    let typed = dsl_typed_meerkat_machine();
    let view = typed.view();
    assert_eq!(view.machine, &legacy.machine);
    assert_eq!(view.state, &legacy.state);
    assert_eq!(view.inputs, &legacy.inputs);
    assert_eq!(view.signals, &legacy.signals);
    assert_eq!(view.effects, &legacy.effects);
    assert_eq!(view.transitions, &legacy.transitions);
    assert_eq!(view.helpers, &legacy.helpers);
    assert_eq!(view.derived, &legacy.derived);
    assert!(legacy.tlc_model.is_none());
    assert!(view.tlc_model.is_some());
    for (name, field_count) in [
        ("SessionLlmCapabilitySurface", 11),
        ("SessionLlmIdentity", 5),
        ("SessionToolVisibilityDelta", 4),
        ("SessionToolVisibilityState", 11),
    ] {
        let name = NamedTypeId::parse(name).expect("valid external named type");
        assert_eq!(
            legacy.named_type_binding(&name).map(|b| &b.rust),
            Some(&RustTypeAtom::String)
        );
        assert_eq!(typed.record_metadata()[&name].fields.len(), field_count);
    }
    assert_eq!(typed.record_metadata().len(), 4);
}

#[test]
fn record_metadata_only_change_cannot_reuse_typed_identity() {
    let original = dsl_typed_meerkat_machine();
    let legacy = dsl_meerkat_machine();
    let legacy_before = legacy.clone();
    let mut metadata = original.record_metadata().clone();
    let name =
        NamedTypeId::parse("SessionLlmCapabilitySurface").expect("valid external named type");
    let record = metadata.get_mut(&name).expect("canonical record");
    let field = record
        .fields
        .iter_mut()
        .find(|f| f.name.as_str() == "supports_temperature")
        .expect("canonical field");
    assert_eq!(field.ty, TypeRef::Bool);
    field.ty = TypeRef::U64;
    if let Ok(changed) = TypedMachineSchema::try_new(legacy.clone(), metadata) {
        assert_ne!(
            original
                .metadata_digest()
                .expect("canonical metadata serializes"),
            changed
                .metadata_digest()
                .expect("changed metadata serializes"),
        );
    }
    assert_eq!(legacy, legacy_before);
}
