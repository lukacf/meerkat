#![allow(clippy::expect_used, clippy::panic)]

use meerkat_machine_schema::catalog::dsl::{dsl_meerkat_machine, meerkat_machine as native};
use meerkat_machine_schema::identity::{FieldId, NamedTypeId};
use meerkat_machine_schema::{
    NamedTypeBinding, RustTypeAtom, TlcValue, TypePathStructField, TypePathStructFieldAtom, TypeRef,
};

fn named(name: &str) -> TypeRef {
    TypeRef::Named(NamedTypeId::parse(name).expect("name"))
}
fn field_type(atom: &TypePathStructFieldAtom) -> TypeRef {
    match atom {
        TypePathStructFieldAtom::String => TypeRef::String,
        TypePathStructFieldAtom::Named(name) => TypeRef::Named(name.clone()),
        TypePathStructFieldAtom::OptionalNamed(name) => {
            TypeRef::Option(Box::new(TypeRef::Named(name.clone())))
        }
        TypePathStructFieldAtom::Typed(ty) => ty.clone(),
    }
}

#[test]
fn session_llm_fields_match_complete_rust_shapes() {
    fn generated_consumer_traits<T: serde::Serialize + serde::de::DeserializeOwned>() {}
    generated_consumer_traits::<native::SessionLlmCapabilitySurface>();
    generated_consumer_traits::<native::SessionLlmIdentity>();
    generated_consumer_traits::<native::SessionToolVisibilityState>();
    generated_consumer_traits::<native::SessionToolVisibilityDelta>();
    // Exhaustive patterns make a newly added native field a compile failure;
    // type annotations also reject metadata that silently erases containers.
    let native::SessionLlmCapabilitySurface {
        supports_temperature,
        supports_thinking,
        supports_reasoning,
        inline_video,
        vision,
        image_input,
        image_tool_results,
        supports_web_search,
        image_generation,
        realtime,
        call_timeout_secs,
    } = native::SessionLlmCapabilitySurface::default();
    let _: [bool; 10] = [
        supports_temperature,
        supports_thinking,
        supports_reasoning,
        inline_video,
        vision,
        image_input,
        image_tool_results,
        supports_web_search,
        image_generation,
        realtime,
    ];
    let _: Option<u64> = call_timeout_secs;
    let native::SessionLlmIdentity {
        model,
        provider,
        self_hosted_server_id,
        provider_params_repr,
        auth_binding,
    } = native::SessionLlmIdentity::default();
    let _: String = model;
    let _: native::Provider = provider;
    let _: [Option<String>; 2] = [self_hosted_server_id, provider_params_repr];
    let _: Option<native::AuthBindingRef> = auth_binding;
    let native::SessionToolVisibilityState {
        capability_base_filter,
        inherited_base_filter,
        policy_base_filter,
        active_filter,
        staged_filter,
        active_requested_deferred_names,
        staged_requested_deferred_names,
        active_revision,
        staged_revision,
        requested_witnesses,
        filter_witnesses,
    } = native::SessionToolVisibilityState::default();
    let _: [native::ToolFilter; 5] = [
        capability_base_filter,
        inherited_base_filter,
        policy_base_filter,
        active_filter,
        staged_filter,
    ];
    let _: [std::collections::BTreeSet<meerkat_core::types::ToolName>; 2] = [
        active_requested_deferred_names,
        staged_requested_deferred_names,
    ];
    let _: [u64; 2] = [active_revision, staged_revision];
    let _: [std::collections::BTreeMap<
        meerkat_core::types::ToolName,
        native::ToolVisibilityWitness,
    >; 2] = [requested_witnesses, filter_witnesses];
    let native::SessionToolVisibilityDelta {
        previous_capability_base_filter,
        current_capability_base_filter,
        committed_visible_set_changed,
        revision_bumped,
    } = native::SessionToolVisibilityDelta::default();
    let _: [native::ToolFilter; 2] = [
        previous_capability_base_filter,
        current_capability_base_filter,
    ];
    let _: [bool; 2] = [committed_visible_set_changed, revision_bumped];

    let mut capability = [
        "supports_temperature",
        "supports_thinking",
        "supports_reasoning",
        "inline_video",
        "vision",
        "image_input",
        "image_tool_results",
        "supports_web_search",
        "image_generation",
        "realtime",
    ]
    .map(|name| (name, TypeRef::Bool))
    .to_vec();
    capability.push(("call_timeout_secs", TypeRef::Option(Box::new(TypeRef::U64))));
    let identity = vec![
        ("model", TypeRef::String),
        ("provider", named("Provider")),
        (
            "self_hosted_server_id",
            TypeRef::Option(Box::new(TypeRef::String)),
        ),
        (
            "provider_params_repr",
            TypeRef::Option(Box::new(TypeRef::String)),
        ),
        (
            "auth_binding",
            TypeRef::Option(Box::new(named("AuthBindingRef"))),
        ),
    ];
    let mut visibility = [
        "capability_base_filter",
        "inherited_base_filter",
        "policy_base_filter",
        "active_filter",
        "staged_filter",
    ]
    .map(|name| (name, named("ToolFilter")))
    .to_vec();
    for field in [
        "active_requested_deferred_names",
        "staged_requested_deferred_names",
    ] {
        visibility.push((field, TypeRef::Set(Box::new(named("ToolName")))));
    }
    visibility.extend([
        ("active_revision", TypeRef::U64),
        ("staged_revision", TypeRef::U64),
    ]);
    for field in ["requested_witnesses", "filter_witnesses"] {
        visibility.push((
            field,
            TypeRef::Map(
                Box::new(named("ToolName")),
                Box::new(named("ToolVisibilityWitness")),
            ),
        ));
    }
    let delta = vec![
        ("previous_capability_base_filter", named("ToolFilter")),
        ("current_capability_base_filter", named("ToolFilter")),
        ("committed_visible_set_changed", TypeRef::Bool),
        ("revision_bumped", TypeRef::Bool),
    ];
    let schema = dsl_meerkat_machine();
    schema.validate().expect("complete schema");
    for (name, expected) in [
        ("SessionLlmCapabilitySurface", capability),
        ("SessionLlmIdentity", identity),
        ("SessionToolVisibilityState", visibility),
        ("SessionToolVisibilityDelta", delta),
    ] {
        let binding = schema
            .named_type_binding(&NamedTypeId::parse(name).expect("name"))
            .expect("binding");
        let RustTypeAtom::TypePathStruct { path, fields } = &binding.rust else {
            panic!("record");
        };
        assert_eq!(
            path,
            &format!("crate::catalog::dsl::meerkat_machine::{name}")
        );
        let actual: Vec<_> = fields
            .iter()
            .map(|field| (field.name.as_str(), field_type(&field.atom)))
            .collect();
        assert_eq!(actual, expected);
    }
    assert_eq!(
        schema
            .named_type_binding(&NamedTypeId::parse("AuthBindingRef").expect("name"))
            .expect("binding")
            .rust,
        RustTypeAtom::String,
        "uninspected authentication reference remains opaque"
    );
}

fn accepts(ty: TypeRef, value: TlcValue) -> bool {
    let mut schema = dsl_meerkat_machine();
    schema.named_types.push(NamedTypeBinding::type_path_struct(
        "FieldProbe",
        "crate::FieldProbe",
        vec![TypePathStructField::typed("value", ty)],
    ));
    schema
        .tlc_model
        .as_mut()
        .expect("profile")
        .deep
        .named_values
        .insert(
            NamedTypeId::parse("FieldProbe").expect("name"),
            vec![TlcValue::Record(
                [(FieldId::parse("value").expect("field"), value)]
                    .into_iter()
                    .collect(),
            )],
        );
    schema.validate().is_ok()
}

#[test]
fn typed_fields_validate_values_and_nested_dependencies() {
    assert!(accepts(TypeRef::Bool, TlcValue::Bool(true)));
    assert!(!accepts(TypeRef::Bool, TlcValue::String("true".into())));
    assert!(accepts(TypeRef::U64, TlcValue::U64(2)));
    assert!(!accepts(TypeRef::U64, TlcValue::Bool(true)));
    assert!(!accepts(TypeRef::U64, TlcValue::U64(u64::MAX)));
    assert!(accepts(
        TypeRef::Set(Box::new(TypeRef::String)),
        TlcValue::Set(vec![])
    ));
    assert!(!accepts(
        TypeRef::Set(Box::new(named("Undeclared"))),
        TlcValue::Set(vec![])
    ));
    assert!(!accepts(
        TypeRef::Option(Box::new(named("Undeclared"))),
        TlcValue::None
    ));
    assert!(!accepts(
        TypeRef::Set(Box::new(TypeRef::String)),
        TlcValue::Set(vec![
            TlcValue::String("a".into()),
            TlcValue::String("a".into())
        ])
    ));
    assert!(!accepts(
        TypeRef::Map(Box::new(TypeRef::String), Box::new(TypeRef::Bool)),
        TlcValue::Record(Default::default())
    ));
    assert!(!accepts(
        TypeRef::Seq(Box::new(TypeRef::String)),
        TlcValue::Set(vec![])
    ));
}

#[test]
fn typed_field_identity_roundtrips_nested_type() {
    let field = TypePathStructField::typed(
        "witnesses",
        TypeRef::Map(
            Box::new(named("ToolName")),
            Box::new(TypeRef::Option(Box::new(named("ToolVisibilityWitness")))),
        ),
    );
    let bytes = serde_json::to_vec(&field).expect("serialize");
    assert_eq!(
        serde_json::from_slice::<TypePathStructField>(&bytes).expect("deserialize"),
        field
    );
}
