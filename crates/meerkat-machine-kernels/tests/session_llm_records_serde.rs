#![allow(clippy::expect_used)]

use meerkat_machine_kernels::generated::meerkat_typed::{
    SessionLlmCapabilitySurface, SessionLlmIdentity, SessionToolVisibilityDelta,
    SessionToolVisibilityState,
};
use meerkat_machine_schema::catalog::dsl::meerkat_machine::{
    AuthBindingRef, Provider, ToolFilter, ToolProvenance, ToolSourceKind, ToolVisibilityWitness,
};

fn round_trip<T>(record: &T) -> serde_json::Value
where
    T: serde::Serialize + serde::de::DeserializeOwned + PartialEq + std::fmt::Debug,
{
    let json = serde_json::to_value(record).expect("serialize populated public record");
    assert!(
        json.is_object(),
        "public generated record has object-shaped JSON"
    );
    assert_eq!(
        &serde_json::from_value::<T>(json.clone()).expect("round trip"),
        record
    );
    assert!(
        serde_json::from_value::<T>(serde_json::json!("old opaque identity")).is_err(),
        "no implicit migration from the old String wrapper"
    );
    json
}

#[test]
fn generated_session_llm_records_round_trip_populated_fields_and_reject_legacy_strings() {
    // These imports are the regenerated PUBLIC aliases, not just catalog
    // types or trait bounds. This target must run after canonical generation.
    let identity = SessionLlmIdentity {
        model: "model-a".into(),
        provider: Provider::OpenAI,
        self_hosted_server_id: Some("server-a".into()),
        provider_params_repr: Some(r#"{"temperature":0.5}"#.into()),
        auth_binding: Some(AuthBindingRef {
            realm_id: "realm-a".into(),
            binding_id: "binding-a".into(),
            profile_id: Some("profile-a".into()),
        }),
    };
    let json = round_trip(&identity);
    assert_eq!(json["provider"], "OpenAI");
    assert_eq!(json["auth_binding"]["binding_id"], "binding-a");
    assert!(
        json["provider_params_repr"].is_string(),
        "opaque JSON text remains text"
    );

    let capability = SessionLlmCapabilitySurface {
        supports_temperature: true,
        supports_thinking: false,
        supports_reasoning: true,
        inline_video: false,
        vision: true,
        image_input: true,
        image_tool_results: true,
        supports_web_search: false,
        image_generation: true,
        realtime: false,
        call_timeout_secs: Some(31),
    };
    let json = round_trip(&capability);
    assert_eq!(json.as_object().expect("record").len(), 11);
    assert_eq!(json["call_timeout_secs"], 31);

    let names = [meerkat_core::types::ToolName::from("view_image")]
        .into_iter()
        .collect();
    let allow = ToolFilter::Allow(names);
    let deny = ToolFilter::Deny(["hidden_tool".into()].into_iter().collect());
    let witnesses = [(
        "view_image".into(),
        ToolVisibilityWitness {
            last_seen_provenance: Some(ToolProvenance {
                kind: ToolSourceKind::Mcp,
                source_id: "server-a".into(),
            }),
        },
    )]
    .into_iter()
    .collect();
    let visibility = SessionToolVisibilityState {
        capability_base_filter: ToolFilter::All,
        inherited_base_filter: allow.clone(),
        policy_base_filter: deny.clone(),
        active_filter: allow.clone(),
        staged_filter: deny.clone(),
        active_requested_deferred_names: ["view_image".into()].into_iter().collect(),
        staged_requested_deferred_names: ["hidden_tool".into()].into_iter().collect(),
        active_revision: 41,
        staged_revision: 42,
        requested_witnesses: witnesses,
        filter_witnesses: [(
            "hidden_tool".into(),
            ToolVisibilityWitness {
                last_seen_provenance: Some(ToolProvenance {
                    kind: ToolSourceKind::Builtin,
                    source_id: "builtin".into(),
                }),
            },
        )]
        .into_iter()
        .collect(),
    };
    let json = round_trip(&visibility);
    assert_eq!(
        json["requested_witnesses"]["view_image"]["last_seen_provenance"]["source_id"],
        "server-a"
    );
    assert_eq!(json["active_revision"], 41);
    let delta = SessionToolVisibilityDelta {
        previous_capability_base_filter: allow,
        current_capability_base_filter: deny,
        committed_visible_set_changed: true,
        revision_bumped: true,
    };
    let json = round_trip(&delta);
    assert_eq!(json["revision_bumped"], true);
}
