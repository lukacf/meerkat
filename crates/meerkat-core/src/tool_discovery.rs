//! What the host of a build says about tool discovery.
//!
//! A session leaves a tool whose source lets it wait out of its model
//! requests until the model has found it with `tool_catalog_search` and
//! loaded it with `tool_catalog_load`. [`ToolDiscovery`] carries what the
//! host of a build says about that: whether the build's tools may wait at
//! all, and which of them are sent with every request all the same.
//!
//! It is set by host code only. A mob's member build sets it from the
//! member's profile, and a host that builds a session itself sets it on the
//! build request. It has no wire form, no tool sets it, and nothing a model
//! writes reaches it. The default states nothing, and a build then does what
//! it did before the type existed.

use serde::{Deserialize, Serialize};

use crate::types::ToolNameSet;

/// Whether the tools of a build may wait behind the deferred tool catalog.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ToolDiscoveryMode {
    /// Nothing waits. Every tool the build may use is sent with every
    /// request and no catalog control tool is mounted, whatever a tool
    /// source declares.
    Inline,
    /// Let eligible tools wait under the catalog's own rules.
    /// Supported local mob sources and an otherwise-empty factory base use
    /// this explicit mode to report exact catalogs. Leaving the mode unset
    /// preserves each source's previous behavior; already-exact sources can
    /// defer without it.
    Deferred,
}

impl ToolDiscoveryMode {
    /// The word a profile writes for the mode.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Inline => "inline",
            Self::Deferred => "deferred",
        }
    }
}

/// What the host of a build says about tool discovery.
///
/// Set by host code only: it has no wire form, no tool sets it, and nothing
/// a model writes reaches it. [`ToolDiscovery::default`] states nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ToolDiscovery {
    /// The host's choice, or `None` when it made none: the build then does
    /// what a build of its kind did before this type existed.
    pub mode: Option<ToolDiscoveryMode>,
    /// Names of tools sent with every request although their source lets
    /// them wait. A name decides how a tool is offered and nothing about who
    /// may use it: the tool filters, the execution policy and the grant gate
    /// read the name as before. A name that no tool of the build carries
    /// pins nothing.
    pub inline: ToolNameSet,
}

impl ToolDiscovery {
    /// The host's choice of `mode`, with no tool pinned inline.
    pub fn with_mode(mode: Option<ToolDiscoveryMode>) -> Self {
        Self {
            mode,
            inline: ToolNameSet::new(),
        }
    }

    /// Whether the host asked that the build's tools may wait.
    pub fn asks_for_deferral(&self) -> bool {
        self.mode == Some(ToolDiscoveryMode::Deferred)
    }

    /// Whether the host asked that nothing waits.
    pub fn keeps_every_tool_inline(&self) -> bool {
        self.mode == Some(ToolDiscoveryMode::Inline)
    }

    /// Whether the host said nothing: no mode and no pinned name.
    pub fn is_unset(&self) -> bool {
        self.mode.is_none() && self.inline.is_empty()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn the_default_states_nothing() {
        let discovery = ToolDiscovery::default();
        assert!(discovery.is_unset());
        assert!(!discovery.asks_for_deferral());
        assert!(!discovery.keeps_every_tool_inline());
        assert_eq!(discovery, ToolDiscovery::with_mode(None));
    }

    #[test]
    fn a_mode_is_what_the_host_chose_and_a_pin_alone_is_no_mode() {
        let deferred = ToolDiscovery::with_mode(Some(ToolDiscoveryMode::Deferred));
        assert!(deferred.asks_for_deferral() && !deferred.keeps_every_tool_inline());
        let inline = ToolDiscovery::with_mode(Some(ToolDiscoveryMode::Inline));
        assert!(inline.keeps_every_tool_inline() && !inline.asks_for_deferral());

        let mut pinned = ToolDiscovery::default();
        pinned.inline.insert("orders_lookup");
        assert!(!pinned.is_unset(), "a pinned name is something said");
        assert!(!pinned.asks_for_deferral() && !pinned.keeps_every_tool_inline());
    }

    #[test]
    fn the_mode_is_written_as_the_word_a_profile_uses() {
        assert_eq!(
            serde_json::to_string(&ToolDiscoveryMode::Inline).unwrap(),
            "\"inline\""
        );
        assert_eq!(
            serde_json::from_str::<ToolDiscoveryMode>("\"deferred\"").unwrap(),
            ToolDiscoveryMode::Deferred
        );
        assert!(serde_json::from_str::<ToolDiscoveryMode>("\"sometimes\"").is_err());
        for mode in [ToolDiscoveryMode::Inline, ToolDiscoveryMode::Deferred] {
            assert_eq!(
                serde_json::to_value(mode).unwrap(),
                serde_json::json!(mode.as_str()),
                "`as_str` is the word the mode is written as"
            );
        }
    }
}
