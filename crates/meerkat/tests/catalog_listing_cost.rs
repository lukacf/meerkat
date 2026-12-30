#![cfg(all(feature = "skills", feature = "workgraph"))]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::large_futures
)]
//! How often building an agent, and one tool call through the agent, ask a
//! host's tool source for its list, through the agent factory's own
//! composition (the builtin tool set, the surfaces the factory adds, the
//! handover tool, the outer gate), with the host's source as the build's
//! external tools: beside another source in a dynamic composite, or alone.
//!
//! The host's source builds its list anew at every ask. It declares its
//! catalog exact or not; when not, every composed level above it is not
//! exact either.
//!
//! Additive bound: the list builds that one more surface adds do not grow
//! with the surfaces already there. For the build and for one call, with
//! `b(k)` the list builds with `k` added surfaces,
//! `b(k) - b(k - 1) <= b(1) - b(0)` for every `k >= 2`.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use meerkat::{AgentBuildConfig, AgentFactory};
use meerkat_client::TestClient;
use meerkat_core::{
    AgentToolDispatcher, Config, Provider, RealmId, ToolCatalogCapabilities, ToolCatalogEntry,
    ToolCategoryOverride, ToolDef,
};

fn object_schema() -> serde_json::Value {
    serde_json::json!({"type": "object", "properties": {}, "required": []})
}

/// A host's tool source: builds its list anew at every ask, unless it keeps
/// one, and counts the lists it builds.
struct HostSource {
    prefix: &'static str,
    width: usize,
    exact: bool,
    kept: Option<Arc<[Arc<ToolDef>]>>,
    list_builds: AtomicUsize,
}

impl HostSource {
    fn new(prefix: &'static str, width: usize, exact: bool, keeps_its_list: bool) -> Arc<Self> {
        let kept = keeps_its_list.then(|| {
            (0..width)
                .map(|index| {
                    Arc::new(ToolDef::new(
                        format!("{prefix}_{index:03}"),
                        "a host tool",
                        object_schema(),
                    ))
                })
                .collect::<Vec<_>>()
                .into()
        });
        Arc::new(Self {
            prefix,
            width,
            exact,
            kept,
            list_builds: AtomicUsize::new(0),
        })
    }

    fn take_list_builds(&self) -> usize {
        self.list_builds.swap(0, Ordering::SeqCst)
    }
}

#[async_trait::async_trait]
impl AgentToolDispatcher for HostSource {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        if let Some(kept) = &self.kept {
            return Arc::clone(kept);
        }
        self.list_builds.fetch_add(1, Ordering::SeqCst);
        (0..self.width)
            .map(|index| {
                Arc::new(ToolDef::new(
                    format!("{}_{index:03}", self.prefix),
                    "a host tool",
                    object_schema(),
                ))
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
            .map(|tool| ToolCatalogEntry::session_inline(Arc::clone(tool), true))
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

/// Two exact tools a host mounts beside the surface.
fn host_tools() -> Arc<dyn AgentToolDispatcher> {
    Arc::new(HostSource {
        prefix: "host",
        width: 2,
        exact: true,
        kept: None,
        list_builds: AtomicUsize::new(0),
    })
}

fn workgraph_tools() -> Arc<dyn AgentToolDispatcher> {
    Arc::new(
        meerkat::WorkGraphToolSurface::new(meerkat::WorkGraphService::new(Arc::new(
            meerkat::MemoryWorkGraphStore::new(),
        )))
        .with_order_tools(),
    )
}

/// The list builds of the counted source for the build of an agent and for
/// one call of `name`, with `surfaces` added surfaces (0: the builtins; 1:
/// and WorkGraph; 2: and two host tools).
async fn list_builds(
    beside_another: bool,
    exact: bool,
    surfaces: usize,
    name: &str,
) -> (usize, usize) {
    let temp = tempfile::tempdir().unwrap();
    let factory = AgentFactory::new(temp.path().join("sessions"));
    let counted = HostSource::new("counted", 25, exact, false);
    let external: Arc<dyn AgentToolDispatcher> = if beside_another {
        Arc::new(meerkat_core::DynamicToolComposite::new(vec![
            HostSource::new("present", 30, false, true) as Arc<dyn AgentToolDispatcher>,
            counted.clone(),
        ]))
    } else {
        counted.clone()
    };
    let config = AgentBuildConfig {
        provider: Some(Provider::Anthropic),
        llm_client_override: Some(Arc::new(TestClient::for_provider(Provider::Anthropic))),
        override_builtins: ToolCategoryOverride::Enable,
        override_workgraph: if surfaces >= 1 {
            ToolCategoryOverride::Enable
        } else {
            ToolCategoryOverride::Disable
        },
        realm_id: Some(RealmId::parse("dev").expect("a realm")),
        workgraph_namespace_grant: (surfaces >= 1)
            .then(|| meerkat::WorkGraphNamespaceGrant::new("dev", "default").unwrap()),
        workgraph_tools: (surfaces >= 1).then(workgraph_tools),
        external_tools: Some(external),
        host_tools: (surfaces >= 2).then(host_tools),
        ..AgentBuildConfig::new("claude-sonnet-4-5")
    };
    let mut agent = factory
        .build_agent(config, &Config::default())
        .await
        .expect("the build succeeds");
    let for_the_build = counted.take_list_builds();
    let outcome = agent
        .dispatch_external_tool_call(meerkat_core::types::ToolCall::new(
            "counted-call".to_string(),
            name.to_string(),
            serde_json::json!({}),
        ))
        .await
        .unwrap_or_else(|error| panic!("{name} is answered: {error}"));
    assert!(!outcome.result.is_error, "{name} succeeds: {outcome:?}");
    (for_the_build, counted.take_list_builds())
}

fn assert_additive(label: &str, builds: &[usize]) {
    let first_step = builds[1].saturating_sub(builds[0]);
    for surfaces in 2..builds.len() {
        let step = builds[surfaces].saturating_sub(builds[surfaces - 1]);
        assert!(
            step <= first_step,
            "{label}: surface {surfaces} added {step} list builds, more than the first's \
             {first_step}; by surfaces: {builds:?}"
        );
    }
}

#[tokio::test]
async fn building_an_agent_and_one_call_grow_by_addition_with_the_surfaces() {
    let mut measured = Vec::new();
    for beside_another in [true, false] {
        for exact in [false, true] {
            for name in ["datetime", "counted_007"] {
                let mut build = Vec::new();
                let mut call = Vec::new();
                for surfaces in 0..=2 {
                    let (for_the_build, for_the_call) =
                        list_builds(beside_another, exact, surfaces, name).await;
                    build.push(for_the_build);
                    call.push(for_the_call);
                }
                let form = if beside_another {
                    "beside another source"
                } else {
                    "alone"
                };
                let label = format!("{form}, exact {exact}, {name}");
                eprintln!("{label}: build {build:?}; one call {call:?}");
                measured.push((format!("{label}, build"), build));
                measured.push((format!("{label}, one call"), call));
            }
        }
    }
    for (label, builds) in &measured {
        assert_additive(label, builds);
    }
}
