#![cfg(feature = "skills")]
#![allow(clippy::unwrap_used, clippy::expect_used)]
//! How often building an agent, and one tool call through the agent, ask a
//! host's tool source for its list, with and without a tool discovery choice
//! of the build's host (`AgentBuildConfig::tool_discovery`), through the
//! agent factory's own composition.
//!
//! The layer that applies a choice asks the dispatcher under it once for
//! each list it is asked for, and no method of it opens a listing of its
//! own. A choice leaves a build in the form it had (a build whose sources
//! are all exact stays exact under a pinned name and under mode `inline`),
//! so it adds no factor of list builds to the build or to a call, and at
//! most a fixed handful. The row counts the build, one call of a builtin
//! tool and one call of a tool of the host's own source, and prints the
//! counts it compares.
//!
//! The host's source builds its list anew at every ask and counts the lists
//! it builds. Its tools may wait behind the deferred catalog when it
//! declares its catalog exact.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use meerkat::{AgentBuildConfig, AgentFactory, ToolDiscovery, ToolDiscoveryMode};
use meerkat_client::TestClient;
use meerkat_core::types::{ToolProvenance, ToolSourceKind};
use meerkat_core::{
    AgentToolDispatcher, Config, Provider, ToolCatalogCapabilities, ToolCatalogEntry,
    ToolCategoryOverride, ToolDef,
};

const WIDTH: usize = 25;
const PINNED: &str = "counted_007";

/// A host's tool source: builds its list anew at every ask and counts the
/// lists it builds.
struct CountedSource {
    exact: bool,
    list_builds: AtomicUsize,
}

impl CountedSource {
    fn new(exact: bool) -> Arc<Self> {
        Arc::new(Self {
            exact,
            list_builds: AtomicUsize::new(0),
        })
    }

    fn source() -> ToolProvenance {
        ToolProvenance {
            kind: ToolSourceKind::Callback,
            source_id: "counted-host".into(),
            artifact: None,
        }
    }

    fn take_list_builds(&self) -> usize {
        self.list_builds.swap(0, Ordering::SeqCst)
    }
}

#[async_trait::async_trait]
impl AgentToolDispatcher for CountedSource {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        self.list_builds.fetch_add(1, Ordering::SeqCst);
        (0..WIDTH)
            .map(|index| {
                let mut tool = ToolDef::new(
                    format!("counted_{index:03}"),
                    "a host tool",
                    serde_json::json!({"type": "object", "properties": {}, "required": []}),
                );
                tool.provenance = Some(Self::source());
                Arc::new(tool)
            })
            .collect::<Vec<_>>()
            .into()
    }

    fn tool_catalog_capabilities(&self) -> ToolCatalogCapabilities {
        ToolCatalogCapabilities {
            exact_catalog: self.exact,
            may_require_catalog_control_plane: false,
        }
    }

    fn tool_catalog(&self) -> Arc<[ToolCatalogEntry]> {
        self.tools()
            .iter()
            .map(|tool| ToolCatalogEntry::session_deferred(Arc::clone(tool), true, Self::source()))
            .collect::<Vec<_>>()
            .into()
    }

    async fn dispatch(
        &self,
        call: meerkat_core::ToolCallView<'_>,
    ) -> Result<meerkat_core::ops::ToolDispatchOutcome, meerkat_core::error::ToolError> {
        Ok(
            meerkat_core::types::ToolResult::new(call.id.to_string(), "{}".to_string(), false)
                .into(),
        )
    }
}

/// The list builds of the counted source.
#[derive(Debug, Clone, Copy)]
struct ListBuilds {
    /// For the build of the agent.
    build: usize,
    /// For one call of a builtin tool through the agent.
    builtin_call: usize,
    /// For one call of a tool of the counted source itself, the tool a pin
    /// names, when the agent is offered it (`None` where it waits behind the
    /// catalog and the call is refused).
    own_call: Option<usize>,
}

/// The list builds of the counted source for the build of an agent whose
/// host states `choice`, and for the calls [`ListBuilds`] names.
async fn list_builds(exact: bool, choice: ToolDiscovery) -> ListBuilds {
    let temp = tempfile::tempdir().unwrap();
    let factory = AgentFactory::new(temp.path().join("sessions"));
    let counted = CountedSource::new(exact);
    let mut config = AgentBuildConfig::new("claude-sonnet-4-5");
    config.provider = Some(Provider::Anthropic);
    config.llm_client_override = Some(Arc::new(TestClient::for_provider(Provider::Anthropic)));
    config.override_builtins = ToolCategoryOverride::Enable;
    config.external_tools = Some(counted.clone());
    config.tool_discovery = choice;
    let mut agent = factory
        .build_agent(config, &Config::default())
        .await
        .expect("the build succeeds");
    let build = counted.take_list_builds();
    let outcome = agent
        .dispatch_external_tool_call(meerkat_core::types::ToolCall::new(
            "counted-call".to_string(),
            "datetime".to_string(),
            serde_json::json!({}),
        ))
        .await
        .expect("the call is answered");
    assert!(!outcome.result.is_error, "the call succeeds: {outcome:?}");
    let builtin_call = counted.take_list_builds();
    let offered = agent
        .tool_scope()
        .visible_tool_names()
        .expect("the visible tools")
        .iter()
        .any(|name| name.as_str() == PINNED);
    let own_call = if offered {
        let outcome = agent
            .dispatch_external_tool_call(meerkat_core::types::ToolCall::new(
                "counted-own-call".to_string(),
                PINNED.to_string(),
                serde_json::json!({}),
            ))
            .await
            .expect("the call is answered");
        assert!(
            !outcome.result.is_error,
            "the call of the source's own tool succeeds: {outcome:?}"
        );
        Some(counted.take_list_builds())
    } else {
        None
    };
    ListBuilds {
        build,
        builtin_call,
        own_call,
    }
}

fn no_choice() -> ToolDiscovery {
    ToolDiscovery::default()
}

fn one_pin() -> ToolDiscovery {
    let mut choice = ToolDiscovery::default();
    choice.inline.insert(PINNED);
    choice
}

fn mode_inline() -> ToolDiscovery {
    ToolDiscovery::with_mode(Some(ToolDiscoveryMode::Inline))
}

/// The list builds a choice may add to a build or to a call: a fixed
/// handful at most, never a factor. The layer itself adds none (it asks the
/// dispatcher under it once for each list it is asked for), and the room is
/// for a composition above it that lists once more because a layer is
/// there.
const HANDFUL: usize = 4;

/// `with` a choice costs no more than `without` it and a handful: for the
/// build, for one call of a builtin tool, and for one call of the source's
/// own tool where both builds offer it.
fn assert_no_more_than_a_handful_above(label: &str, with: ListBuilds, without: ListBuilds) {
    assert!(
        with.build <= without.build + HANDFUL
            && with.builtin_call <= without.builtin_call + HANDFUL,
        "{label}: {with:?} against {without:?} without it"
    );
    if let (Some(with_own), Some(without_own)) = (with.own_call, without.own_call) {
        assert!(
            with_own <= without_own + HANDFUL,
            "{label}: a call of the source's own tool, {with:?} against {without:?} without it"
        );
    }
}

#[tokio::test]
async fn a_discovery_choice_adds_no_factor_of_list_builds_to_a_build_or_a_call() {
    let exact_none = list_builds(true, no_choice()).await;
    let exact_pinned = list_builds(true, one_pin()).await;
    let exact_inline = list_builds(true, mode_inline()).await;
    let inexact_none = list_builds(false, no_choice()).await;
    let inexact_pinned = list_builds(false, one_pin()).await;
    let inexact_inline = list_builds(false, mode_inline()).await;
    eprintln!(
        "list builds (the build, a builtin call, a call of the source's own tool). exact source: \
         no choice {exact_none:?}, a pin {exact_pinned:?}, mode inline {exact_inline:?}. a source \
         that is not exact: no choice {inexact_none:?}, a pin {inexact_pinned:?}, mode inline \
         {inexact_inline:?}"
    );
    assert!(
        exact_none.own_call.is_none(),
        "without a choice the exact source's tool waits behind the catalog: {exact_none:?}"
    );
    for (label, offered) in [
        ("a pin over an exact build", exact_pinned),
        ("mode inline over an exact build", exact_inline),
        ("no choice over a build that is not exact", inexact_none),
        ("a pin over a build that is not exact", inexact_pinned),
        ("mode inline over a build that is not exact", inexact_inline),
    ] {
        assert!(
            offered.own_call.is_some(),
            "{label}: the source's tool is offered and its call is counted: {offered:?}"
        );
    }

    // A choice that leaves a build in the form it had.
    assert_no_more_than_a_handful_above(
        "a pinned name over an exact build",
        exact_pinned,
        exact_none,
    );
    assert_no_more_than_a_handful_above(
        "a pinned name over a build that is not exact",
        inexact_pinned,
        inexact_none,
    );
    assert_no_more_than_a_handful_above(
        "mode inline over a build that is not exact",
        inexact_inline,
        inexact_none,
    );
    // Mode `inline` keeps an exact build exact: it costs what the build
    // costs without the choice, and a call of the source's own tool costs
    // what it costs under a pin of that tool.
    assert_no_more_than_a_handful_above(
        "mode inline over an exact build",
        exact_inline,
        exact_none,
    );
    assert_no_more_than_a_handful_above(
        "mode inline over an exact build, against a pin of the called tool",
        exact_inline,
        exact_pinned,
    );
}
