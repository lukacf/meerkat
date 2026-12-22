//! Generated handoff domain and all 31 phase-specific action successors.
#![allow(clippy::expect_used, clippy::panic, clippy::format_collect)]

use meerkat_machine_codegen::render_typed_machine_artifacts;
use meerkat_machine_schema::catalog::dsl::{dsl_meerkat_machine, dsl_typed_meerkat_machine};
use meerkat_machine_schema::{MachineSchema, TypedMachineSchema, TypedSchemaError};

// Mutation controls start from explicit legacy components and attach the typed
// finite profile before constructing a new validated descriptor. No typed raw
// schema accessor or implicit machine-name projection is used.
fn components_with_typed_profile() -> MachineSchema {
    let mut components = dsl_meerkat_machine();
    components.tlc_model = dsl_typed_meerkat_machine().view().tlc_model.clone();
    components
}

fn with_records(components: MachineSchema) -> Result<TypedMachineSchema, TypedSchemaError> {
    TypedMachineSchema::try_new(
        components,
        dsl_typed_meerkat_machine().record_metadata().clone(),
    )
}

const DOMAINS: [&str; 5] = [
    "ModelRoutingHandoffRecordValuesDeep",
    "OperationSourceValuesDeep",
    "PeerEndpointValuesDeep",
    "SetOfPeerEndpointValuesDeep",
    "SessionToolVisibilityDeltaValuesDeep",
];
const FAMILIES: [&str; 11] = [
    "ImportCommittedModelRoutingHandoffFirst",
    "ImportCommittedModelRoutingHandoffAlreadyExact",
    "ClaimModelRoutingHandoffImported",
    "ClaimModelRoutingHandoffAlreadyClaimed",
    "ClaimModelRoutingHandoffAlreadyRealized",
    "RealizeModelRoutingHandoffClaimed",
    "RealizeModelRoutingHandoffAlreadyRealized",
    "DenyModelRoutingHandoffPending",
    "DenyModelRoutingHandoffAlreadyDenied",
    "ArchiveUnresolvedModelRoutingHandoffPending",
    "ArchiveUnresolvedModelRoutingHandoffAlreadyArchived",
];

fn operator<'a>(model: &'a str, name: &str) -> &'a str {
    model
        .lines()
        .find(|line| line.starts_with(&format!("{name} == ")))
        .expect("generated operator")
}

fn actions() -> Vec<String> {
    let schema = dsl_typed_meerkat_machine();
    let result = schema
        .view()
        .transitions
        .iter()
        .map(|transition| transition.name.to_string())
        .filter(|name| FAMILIES.iter().any(|family| name.starts_with(family)))
        .collect::<Vec<_>>();
    assert_eq!(result.len(), 31, "pin the complete affected inventory");
    result
}

#[test]
fn explicit_domain_repairs_change_only_the_declared_deep_values() {
    let schema = dsl_typed_meerkat_machine();
    let legacy = dsl_meerkat_machine();
    assert!(
        legacy.tlc_model.is_none(),
        "the released legacy baseline keeps automatic domains"
    );
    let automatic = with_records(legacy).expect("typed records without explicit profile");
    let current = render_typed_machine_artifacts(&schema).expect("typed canonical bundle");
    let previous = render_typed_machine_artifacts(&automatic).expect("typed automatic bundle");
    for (new_cfg, old_cfg) in [
        (&current.ci_cfg, &previous.ci_cfg),
        (&current.deep_cfg, &previous.deep_cfg),
    ] {
        assert_eq!(
            new_cfg, old_cfg,
            "both configs, their invariant lists and constraints stay exact"
        );
    }
    let model = current.verification.model;
    let original = previous.verification.model;
    assert_eq!(operator(&model, DOMAINS[0]).matches("phase |->").count(), 5);
    assert_eq!(operator(&model, DOMAINS[1]).matches("kind |->").count(), 3);
    assert_eq!(
        operator(&model, DOMAINS[2]).matches("peer_id |->").count(),
        3
    );
    for name in &DOMAINS[1..] {
        let old = operator(&original, name)
            .strip_suffix('}')
            .expect("old domain closing brace");
        assert!(
            operator(&model, name).starts_with(old),
            "original values remain byte-equivalent in {name}"
        );
    }
    let mut reverted = model.clone();
    for name in DOMAINS {
        reverted = reverted.replacen(operator(&model, name), operator(&original, name), 1);
    }
    assert_eq!(
        reverted, original,
        "only the five explicit Deep domain definitions change in the shared model"
    );
    assert!(operator(&model, "CiStateConstraint").contains("model_step_count <= 1"));
    assert!(operator(&model, "DeepStateConstraint").contains("model_step_count <= 8"));
    assert!(
        operator(&model, "MapStringModelRoutingHandoffRecordValues")
            .contains("v \\in ModelRoutingHandoffRecordValues")
    );
    assert_eq!(actions().len(), 31);
}

#[test]
fn derived_set_overrides_reject_unknown_unused_and_malformed_values() {
    use meerkat_machine_schema::{NamedTypeBinding, TlcValue, identity::NamedTypeId};
    let key = |name| NamedTypeId::parse(name).expect("type key");
    let original = components_with_typed_profile();
    let mut unknown = original.clone();
    unknown
        .tlc_model
        .as_mut()
        .expect("model")
        .deep
        .named_values
        .insert(
            key("SetOfUnknownProfileElement"),
            vec![TlcValue::Set(vec![])],
        );
    assert!(
        with_records(unknown)
            .expect_err("unknown element even for empty set")
            .to_string()
            .contains("unknown named type")
    );
    let mut unused = original.clone();
    unused
        .named_types
        .push(NamedTypeBinding::string("UnusedProfileElement"));
    unused
        .tlc_model
        .as_mut()
        .expect("model")
        .deep
        .named_values
        .insert(
            key("SetOfUnusedProfileElement"),
            vec![TlcValue::Set(vec![])],
        );
    let unused =
        with_records(unused).expect("shape is valid independently of emitted domain census");
    assert!(
        render_typed_machine_artifacts(&unused)
            .expect_err("unused derived set must not silently disappear")
            .to_string()
            .contains("no standalone model domain")
    );
    for value in [
        TlcValue::String("not-a-set".into()),
        TlcValue::Set(vec![TlcValue::String("not-an-endpoint".into())]),
    ] {
        let mut malformed = original.clone();
        malformed
            .tlc_model
            .as_mut()
            .expect("model")
            .deep
            .named_values
            .insert(key("SetOfPeerEndpoint"), vec![value]);
        assert!(with_records(malformed).is_err());
    }
    let mut duplicated = original;
    let model = duplicated.tlc_model.as_mut().expect("model");
    let endpoint = model.deep.named_values[&key("PeerEndpoint")][0].clone();
    model.deep.named_values.insert(
        key("SetOfPeerEndpoint"),
        vec![TlcValue::Set(vec![endpoint.clone(), endpoint])],
    );
    assert!(
        with_records(duplicated)
            .expect_err("set duplicate rejected")
            .to_string()
            .contains("duplicate elements")
    );
}

#[test]
fn real_named_bindings_take_precedence_over_derived_set_aliases() {
    use meerkat_machine_schema::{NamedTypeBinding, TlcValue, identity::NamedTypeId};
    let mut schema = components_with_typed_profile();
    schema
        .named_types
        .push(NamedTypeBinding::string("SetOfPeerEndpoint"));
    assert!(
        with_records(schema.clone())
            .expect_err("real String binding must reject the set-shaped value")
            .to_string()
            .contains("does not match named type SetOfPeerEndpoint")
    );
    schema
        .tlc_model
        .as_mut()
        .expect("model")
        .deep
        .named_values
        .insert(
            NamedTypeId::parse("SetOfPeerEndpoint").expect("type"),
            vec![TlcValue::String("real-named-value".into())],
        );
    let schema = with_records(schema).expect("real named binding governs value shape");
    assert!(render_typed_machine_artifacts(&schema).expect_err("the existing derived Set reference cannot stand in for an unused real named binding").to_string().contains("no standalone model domain"));
}
