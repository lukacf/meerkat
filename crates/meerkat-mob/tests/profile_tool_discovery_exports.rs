#![allow(clippy::unwrap_used, clippy::expect_used)]
//! A host that depends on this crate alone writes a typed tool discovery
//! choice into a profile: every type it needs is named through
//! `meerkat_mob`.

/// The sub-table, its mode and the tools table's member, each through the
/// crate's own exports.
#[test]
fn a_host_on_this_crate_alone_writes_a_typed_discovery_choice() {
    let mut discovery = meerkat_mob::ToolDiscoveryConfig::default();
    assert!(discovery.is_unset(), "the default states nothing");
    discovery.mode = Some(meerkat_mob::ToolDiscoveryMode::Deferred);
    discovery.inline = vec!["orders_lookup".to_string()];

    let tools = meerkat_mob::ToolConfig {
        discovery: discovery.clone(),
        ..Default::default()
    };
    assert_eq!(tools.discovery, discovery);
    let carried = tools.discovery.to_build();
    assert!(carried.asks_for_deferral());
    assert!(carried.inline.contains("orders_lookup"));

    discovery.mode = Some(meerkat_mob::ToolDiscoveryMode::Inline);
    assert!(discovery.to_build().keeps_every_tool_inline());
}
