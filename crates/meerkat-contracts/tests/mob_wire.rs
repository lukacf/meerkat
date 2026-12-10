use meerkat_contracts::wire::WireMobToolConfig;
use meerkat_contracts::{MobCreateParams, MobSpawnParams};

#[test]
fn wire_mob_tool_config_image_generation_roundtrips_and_defaults() -> serde_json::Result<()> {
    let tools = WireMobToolConfig {
        workgraph: true,
        image_generation: true,
        ..WireMobToolConfig::default()
    };
    let encoded = serde_json::to_string(&tools)?;
    let decoded: WireMobToolConfig = serde_json::from_str(&encoded)?;
    assert!(decoded.workgraph);
    assert!(decoded.image_generation);

    let decoded_legacy: WireMobToolConfig = serde_json::from_str("{}")?;
    assert!(!decoded_legacy.workgraph);
    assert!(!decoded_legacy.image_generation);
    Ok(())
}

#[test]
fn wire_mob_tool_config_deny_roundtrips_and_is_omitted_when_empty() -> serde_json::Result<()> {
    let tools = WireMobToolConfig {
        mob: true,
        deny: vec!["mob_wire".to_string(), "mob_unwire".to_string()],
        ..WireMobToolConfig::default()
    };
    let decoded: WireMobToolConfig = serde_json::from_str(&serde_json::to_string(&tools)?)?;
    assert_eq!(decoded.deny, tools.deny);

    let open = serde_json::to_value(WireMobToolConfig::default())?;
    assert!(
        open.get("deny").is_none(),
        "empty deny must be omitted: {open}"
    );
    let decoded_legacy: WireMobToolConfig = serde_json::from_str("{}")?;
    assert!(decoded_legacy.deny.is_empty());
    Ok(())
}

/// A wire profile's tool config carries its tool grant gate, and
/// omits the empty gate, so an ungated profile keeps the bytes an older
/// client parses; a gated profile sent to an older server is refused there,
/// never read ungated.
#[test]
fn wire_mob_tool_configs_carry_their_grant_gate_and_omit_the_empty_gate() -> serde_json::Result<()>
{
    let gated = serde_json::json!({
        "comms": true,
        "grant_gated": {"families": ["shell"], "tools": ["deploy"]},
    });
    let tools: WireMobToolConfig = serde_json::from_value(gated.clone())?;
    let encoded = serde_json::to_value(&tools)?;
    assert_eq!(encoded["grant_gated"], gated["grant_gated"]);
    let open = serde_json::to_value(WireMobToolConfig::default())?;
    assert!(
        open.get("grant_gated").is_none(),
        "an empty gate is omitted: {open}"
    );

    let input: meerkat_contracts::wire::MobToolConfigInput = serde_json::from_value(gated.clone())?;
    let encoded = serde_json::to_value(&input)?;
    assert_eq!(encoded["grant_gated"], gated["grant_gated"]);
    let open = serde_json::to_value(meerkat_contracts::wire::MobToolConfigInput::default())?;
    assert!(
        open.get("grant_gated").is_none(),
        "an empty gate is omitted: {open}"
    );
    Ok(())
}

/// A profile's `tools.discovery` sub-table is a host's declaration and has
/// no wire form: a definition sent as an object to `mob/create`, and a
/// profile handed to `mob/spawn`, refuse it. The same profile without the
/// sub-table is read by both.
#[test]
fn mob_create_and_mob_spawn_refuse_a_profiles_tool_discovery() -> serde_json::Result<()> {
    let create = |tools: serde_json::Value| {
        serde_json::from_value::<MobCreateParams>(serde_json::json!({
            "definition": {
                "id": "mob-1",
                "profiles": {
                    "worker": { "model": "claude-sonnet-4-6", "tools": tools }
                }
            }
        }))
    };
    create(serde_json::json!({ "comms": true }))?;
    let refused = create(serde_json::json!({
        "comms": true,
        "discovery": { "mode": "deferred" }
    }));
    assert!(
        refused.as_ref().is_err_and(|error| {
            let message = error.to_string();
            // The profile binding is untagged: a key no variant knows is
            // reported as no variant matching.
            message.contains("unknown field `discovery`")
                || message.contains("did not match any variant")
        }),
        "mob/create refuses a profile's tools.discovery: {refused:?}"
    );

    let spawn = |tools: serde_json::Value| {
        serde_json::from_value::<MobSpawnParams>(serde_json::json!({
            "mob_id": "mob-1",
            "profile": "worker",
            "agent_identity": "worker-1",
            "override_profile": { "model": "claude-sonnet-4-6", "tools": tools }
        }))
    };
    spawn(serde_json::json!({ "comms": true }))?;
    let refused = spawn(serde_json::json!({
        "comms": true,
        "discovery": { "inline": ["orders_lookup"] }
    }));
    assert!(
        refused
            .as_ref()
            .is_err_and(|error| error.to_string().contains("unknown field `discovery`")),
        "mob/spawn refuses a profile's tools.discovery: {refused:?}"
    );
    Ok(())
}
