#![allow(clippy::unwrap_used, clippy::expect_used)]
//! A host that depends on this crate alone states a tool discovery choice
//! for a build it makes: every type it needs is named through `meerkat`.

/// The mode, a pinned name and the build config's member, each through the
/// crate's own exports.
#[test]
fn a_host_on_the_facade_alone_states_a_discovery_choice() {
    let mut choice = meerkat::ToolDiscovery::with_mode(Some(meerkat::ToolDiscoveryMode::Inline));
    choice.inline.insert("orders_lookup");
    assert!(choice.keeps_every_tool_inline());
    assert!(choice.inline.contains("orders_lookup"));

    let mut build = meerkat::AgentBuildConfig::new("claude-sonnet-4-5");
    assert!(
        build.tool_discovery.is_unset(),
        "a build states none by default"
    );
    build.tool_discovery = choice.clone();
    assert_eq!(build.tool_discovery, choice);

    let deferred = meerkat::ToolDiscovery::with_mode(Some(meerkat::ToolDiscoveryMode::Deferred));
    assert!(deferred.asks_for_deferral());
    assert_ne!(deferred, meerkat::ToolDiscovery::default());
}
