//! The explicit Deep values obey the same record and binding contracts as Rust.
#![allow(clippy::expect_used, clippy::panic)]

use meerkat_machine_schema::TlcValue;
use meerkat_machine_schema::catalog::dsl::dsl_typed_meerkat_machine;
use meerkat_machine_schema::catalog::dsl::meerkat_machine::{
    MeerkatMachineAuthority, MeerkatMachineInput, MeerkatMachineMutator, MeerkatMachineSignal,
    ModelRoutingHandoffRecord, RoutingDenialReason, SessionId,
};

fn json(value: &TlcValue) -> serde_json::Value {
    match value {
        TlcValue::Bool(value) => (*value).into(),
        TlcValue::U64(value) => (*value).into(),
        TlcValue::String(value) => value.clone().into(),
        TlcValue::None => serde_json::Value::Null,
        TlcValue::Some(value) => json(value),
        TlcValue::Record(fields) => serde_json::Value::Object(
            fields
                .iter()
                .map(|(field, value)| (field.to_string(), json(value)))
                .collect(),
        ),
        TlcValue::Set(values) => values.iter().map(json).collect(),
    }
}

fn domain() -> Vec<ModelRoutingHandoffRecord> {
    let schema = dsl_typed_meerkat_machine();
    schema.validate().expect("typed model metadata");
    let view = schema.view();
    let model = view.tlc_model.as_ref().expect("explicit handoff model");
    assert!(model.ci.named_values.is_empty());
    assert_eq!(model.deep.named_values.len(), 4);
    assert_eq!(model.ci_limits.step_limit, 1);
    assert_eq!(model.ci_limits.seq_limit, 1);
    assert_eq!(model.ci_limits.set_limit, 1);
    assert_eq!(model.ci_limits.map_limit, 1);
    assert!(!model.require_ci_transition_coverage);
    let values = model
        .deep
        .named_values
        .iter()
        .find(|(name, _)| name.as_str() == "ModelRoutingHandoffRecord")
        .expect("handoff values")
        .1;
    assert_eq!(values.len(), 5);
    values
        .iter()
        .map(|value| serde_json::from_value(json(value)).expect("every sampled record decodes"))
        .collect()
}

fn registered() -> MeerkatMachineAuthority {
    let mut authority = MeerkatMachineAuthority::new();
    authority
        .apply_signal(MeerkatMachineSignal::Initialize)
        .expect("initialize");
    MeerkatMachineMutator::apply(
        &mut authority,
        MeerkatMachineInput::RegisterSession {
            session_id: SessionId("sessionid_1".into()),
            runtime_epoch_id: None,
            initial_run_start_holds: Default::default(),
        },
    )
    .expect("register");
    authority
}

#[test]
fn five_deep_records_are_exact_correlated_constructor_values() {
    let records = domain();
    let expected = vec![
        ModelRoutingHandoffRecord::imported("alpha", "alpha").expect("import"),
        ModelRoutingHandoffRecord::claimed("alpha", "alpha").expect("claim"),
        ModelRoutingHandoffRecord::realized("alpha", "alpha", "routingappliedmodel_1")
            .expect("realize"),
        ModelRoutingHandoffRecord::denied("alpha", "alpha", RoutingDenialReason::CapabilityPolicy)
            .expect("deny"),
        ModelRoutingHandoffRecord::archived("alpha", "alpha").expect("archive"),
    ];
    assert_eq!(records, expected);
}

#[test]
fn sampled_claim_advances_and_replays_but_wrong_run_or_target_cannot_bind() {
    let records = domain();
    let imported = records[0].clone();
    let claimed = records[1].clone();
    let realized = records[2].clone();
    let mut authority = registered();
    MeerkatMachineMutator::apply(
        &mut authority,
        MeerkatMachineInput::ImportCommittedModelRoutingHandoff {
            request_id: "alpha".into(),
            record: imported.clone(),
        },
    )
    .expect("sampled import");
    for wrong in [
        ModelRoutingHandoffRecord::claimed("beta", "alpha").expect("valid wrong-run shape"),
        ModelRoutingHandoffRecord::claimed("alpha", "beta").expect("valid wrong-target shape"),
    ] {
        let before = authority.state().clone();
        MeerkatMachineMutator::apply(
            &mut authority,
            MeerkatMachineInput::ClaimModelRoutingHandoff {
                request_id: "alpha".into(),
                observed: imported.clone(),
                record: wrong,
            },
        )
        .expect_err("same request id cannot conceal another run or target");
        assert_eq!(authority.state(), &before);
    }
    for observed in [imported, claimed.clone()] {
        MeerkatMachineMutator::apply(
            &mut authority,
            MeerkatMachineInput::ClaimModelRoutingHandoff {
                request_id: "alpha".into(),
                observed,
                record: claimed.clone(),
            },
        )
        .expect("sampled claim and exact replay");
        assert_eq!(
            authority.state().model_routing_handoff.get("alpha"),
            Some(&claimed)
        );
    }
    MeerkatMachineMutator::apply(
        &mut authority,
        MeerkatMachineInput::RealizeModelRoutingHandoff {
            request_id: "alpha".into(),
            observed: claimed,
            record: realized.clone(),
        },
    )
    .expect("sampled realization");
    assert_eq!(
        authority.state().model_routing_handoff.get("alpha"),
        Some(&realized)
    );
}

#[test]
fn original_claimed_sample_is_an_explicit_negative_decode_control() {
    let bad = r#"{"phase":"Claimed","originating_run":"beta","target_model":"beta","applied_model":"routingappliedmodel_1","denial_reason":"CapabilityPolicy"}"#;
    let error = serde_json::from_str::<ModelRoutingHandoffRecord>(bad)
        .expect_err("the captured automatic sample is not a valid Rust record");
    assert!(error.to_string().contains("impossible outcome shape"));
}

#[test]
fn actual_deep_sources_include_the_required_detached_job_classification() {
    use meerkat_machine_schema::catalog::dsl::meerkat_machine::{
        MeerkatMachineEffect, OperationKind, OperationSource, OperationSourceKind, OperationStatus,
    };
    let schema = dsl_typed_meerkat_machine();
    schema.validate().expect("complete explicit profiles");
    let view = schema.view();
    let values = &view.tlc_model.as_ref().expect("model").deep.named_values;
    let (_, source_values) = values
        .iter()
        .find(|(name, _)| name.as_str() == "OperationSource")
        .expect("sources");
    let sources: Vec<OperationSource> = source_values
        .iter()
        .map(|value| serde_json::from_value(json(value)).expect("complete source record"))
        .collect();
    assert_eq!(sources.len(), 3);
    assert_eq!(
        sources.iter().map(|source| source.kind).collect::<Vec<_>>(),
        vec![
            OperationSourceKind::SessionChild,
            OperationSourceKind::BackendPeer,
            OperationSourceKind::DetachedJob
        ]
    );
    for source in sources {
        let mut authority = registered();
        let before = authority.state().clone();
        let expected = if source.kind == OperationSourceKind::DetachedJob {
            MeerkatMachineEffect::DiscardRecoveredOperationRecord {
                operation_id: "alpha".into(),
            }
        } else {
            MeerkatMachineEffect::RetainTerminalRecord {
                operation_id: "alpha".into(),
            }
        };
        let receipt = MeerkatMachineMutator::apply(
            &mut authority,
            MeerkatMachineInput::ClassifyRecoveredOperationRecord {
                operation_id: "alpha".into(),
                status: OperationStatus::Completed,
                kind: OperationKind::BackgroundToolOp,
                terminal_outcome_present: true,
                terminal_payload_present: true,
                completion_sequence_present: true,
                source: Some(source),
            },
        )
        .expect("actual sampled source classifier");
        assert_eq!(receipt.effects(), std::slice::from_ref(&expected));
        assert_eq!(authority.state(), &before);
    }
}

#[test]
fn explicit_endpoint_sets_preserve_old_samples_and_select_only_declared_endpoints() {
    use meerkat_machine_schema::identity::NamedTypeId;
    let schema = dsl_typed_meerkat_machine();
    schema.validate().expect("derived set profile");
    let view = schema.view();
    let values = &view.tlc_model.as_ref().expect("model").deep.named_values;
    let endpoints = &values[&NamedTypeId::parse("PeerEndpoint").expect("type")];
    let sets = &values[&NamedTypeId::parse("SetOfPeerEndpoint").expect("set")];
    assert_eq!(endpoints.len(), 3);
    assert_eq!(
        sets,
        &vec![
            TlcValue::Set(vec![]),
            TlcValue::Set(vec![endpoints[0].clone()]),
            TlcValue::Set(vec![endpoints[0].clone(), endpoints[1].clone()]),
            TlcValue::Set(vec![endpoints[2].clone()]),
        ]
    );
    for value in sets {
        let TlcValue::Set(members) = value else {
            panic!("set");
        };
        assert!(members.len() <= 2);
        assert!(members.iter().all(|member| endpoints.contains(member)));
    }
    let TlcValue::Record(matching) = &endpoints[2] else {
        panic!("endpoint");
    };
    assert_eq!(
        matching[&meerkat_machine_schema::identity::FieldId::parse("peer_id").expect("field")],
        TlcValue::String("alpha".into())
    );
}
