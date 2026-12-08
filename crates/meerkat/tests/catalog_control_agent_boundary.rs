#![allow(
    clippy::expect_used,
    clippy::unnecessary_literal_bound,
    clippy::unwrap_used
)]

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use meerkat::AgentBuilder as FacadeAgentBuilder;
use meerkat_core::types::{AssistantBlock, StopReason, ToolProvenance, ToolSourceKind, Usage};
use meerkat_core::{
    AgentError, AgentLlmClient, AgentSessionStore, AgentToolDispatcher, DynamicToolComposite,
    LlmStreamResult, Provider, Session, ToolCatalogCapabilities, ToolCatalogEntry, ToolDef,
    ToolResult,
};
use meerkat_tools::{CatalogControlDispatcher, CatalogControlVisibilityProvider};
use serde_json::value::RawValue;

const LOAD_TOOL_NAME: &str = "tool_catalog_load";

struct ExactCatalogDispatcher {
    tools: Arc<[Arc<ToolDef>]>,
    catalog: Arc<[ToolCatalogEntry]>,
}

#[async_trait]
impl AgentToolDispatcher for ExactCatalogDispatcher {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        Arc::clone(&self.tools)
    }

    fn tool_catalog_capabilities(&self) -> ToolCatalogCapabilities {
        ToolCatalogCapabilities {
            exact_catalog: true,
            may_require_catalog_control_plane: false,
        }
    }

    fn tool_catalog(&self) -> Arc<[ToolCatalogEntry]> {
        Arc::clone(&self.catalog)
    }

    async fn dispatch(
        &self,
        call: meerkat_core::ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
        Ok(ToolResult::new(
            call.id.to_string(),
            serde_json::json!({ "loaded": call.name }).to_string(),
            false,
        )
        .into())
    }
}

struct NoopAgentStore;

#[async_trait]
impl AgentSessionStore for NoopAgentStore {
    async fn save(&self, _session: &Session) -> Result<(), AgentError> {
        Ok(())
    }

    async fn load(&self, _id: &str) -> Result<Option<Session>, AgentError> {
        Ok(None)
    }
}

struct CatalogLoadRouteClient {
    calls: Mutex<u32>,
    seen_tools: Mutex<Vec<Vec<String>>>,
}

impl CatalogLoadRouteClient {
    fn new() -> Self {
        Self {
            calls: Mutex::new(0),
            seen_tools: Mutex::new(Vec::new()),
        }
    }

    fn seen_tools(&self) -> Vec<Vec<String>> {
        self.seen_tools.lock().unwrap().clone()
    }
}

fn normalized_catalog_usage() -> Usage {
    meerkat_core::TurnUsage::host_declared(Provider::Other, "mock-model", Usage::default())
        .into_inner()
}

#[async_trait]
impl AgentLlmClient for CatalogLoadRouteClient {
    async fn stream_response(
        &self,
        _messages: &[meerkat_core::Message],
        tools: &[Arc<ToolDef>],
        _max_tokens: u32,
        _temperature: Option<f32>,
        _provider_params: Option<&meerkat_core::lifecycle::run_primitive::ProviderParamsOverride>,
    ) -> Result<LlmStreamResult, AgentError> {
        self.seen_tools.lock().unwrap().push(
            tools
                .iter()
                .map(|tool| tool.name.to_string())
                .collect::<Vec<_>>(),
        );
        let mut calls = self.calls.lock().unwrap();
        let response = if *calls == 0 {
            LlmStreamResult::new(
                vec![AssistantBlock::ToolUse {
                    id: "load-deferred".to_string(),
                    name: LOAD_TOOL_NAME.into(),
                    args: RawValue::from_string(
                        serde_json::json!({ "names": ["deferred_mcp_tool"] }).to_string(),
                    )
                    .unwrap(),
                    meta: None,
                }],
                StopReason::ToolUse,
                normalized_catalog_usage(),
            )
        } else {
            LlmStreamResult::new(
                vec![AssistantBlock::Text {
                    text: "done".to_string(),
                    meta: None,
                }],
                StopReason::EndTurn,
                normalized_catalog_usage(),
            )
        };
        *calls += 1;
        Ok(response)
    }

    fn provider(&self) -> meerkat::Provider {
        meerkat::Provider::Other
    }

    fn model(&self) -> &str {
        "mock-model"
    }
}

fn session_tool(name: &str, description: &str) -> Arc<ToolDef> {
    Arc::new(ToolDef {
        audience: Default::default(),
        name: name.into(),
        description: description.to_string(),
        input_schema: serde_json::json!({ "type": "object" }),
        provenance: Some(ToolProvenance {
            kind: ToolSourceKind::Callback,
            source_id: "test".into(),
            artifact: None,
        }),
    })
}

const APP_ONLY_TOOL: &str = "app_only_tool";
const HIDDEN_AUDIENCE_TOOL: &str = "hidden_audience_tool";

/// A scripted model that, in its first response, searches the whole catalog
/// and asks to load the two tools whose audience is not the model; then it
/// finishes.
struct AudienceProbeClient {
    calls: Mutex<u32>,
    seen_tools: Mutex<Vec<Vec<String>>>,
}

#[async_trait]
impl AgentLlmClient for AudienceProbeClient {
    async fn stream_response(
        &self,
        _messages: &[meerkat_core::Message],
        tools: &[Arc<ToolDef>],
        _max_tokens: u32,
        _temperature: Option<f32>,
        _provider_params: Option<&meerkat_core::lifecycle::run_primitive::ProviderParamsOverride>,
    ) -> Result<LlmStreamResult, AgentError> {
        self.seen_tools.lock().unwrap().push(
            tools
                .iter()
                .map(|tool| tool.name.to_string())
                .collect::<Vec<_>>(),
        );
        let mut calls = self.calls.lock().unwrap();
        let tool_use = |id: &str, name: &str, args: serde_json::Value| AssistantBlock::ToolUse {
            id: id.to_string(),
            name: name.into(),
            args: RawValue::from_string(args.to_string()).unwrap(),
            meta: None,
        };
        let response = if *calls == 0 {
            LlmStreamResult::new(
                vec![
                    tool_use("search-all", "tool_catalog_search", serde_json::json!({})),
                    tool_use(
                        "load-outside",
                        LOAD_TOOL_NAME,
                        serde_json::json!({ "names": [APP_ONLY_TOOL, HIDDEN_AUDIENCE_TOOL] }),
                    ),
                ],
                StopReason::ToolUse,
                normalized_catalog_usage(),
            )
        } else {
            LlmStreamResult::new(
                vec![AssistantBlock::Text {
                    text: "done".to_string(),
                    meta: None,
                }],
                StopReason::EndTurn,
                normalized_catalog_usage(),
            )
        };
        *calls += 1;
        Ok(response)
    }

    fn provider(&self) -> meerkat::Provider {
        meerkat::Provider::Other
    }

    fn model(&self) -> &str {
        "mock-model"
    }
}

/// The deferred-catalog notice offers the model only tools whose audience
/// includes the model. A deferred-eligible tool for the app audience alone,
/// or for no audience, is in no notice text and in no typed delta, as it is
/// in no model request, in no search answer and in no accepted load.
#[tokio::test]
async fn deferred_catalog_notice_names_only_tools_offered_to_the_model() {
    let outside_tool = |name: &str, audience: meerkat_core::ToolAudience| {
        Arc::new(ToolDef {
            audience,
            name: name.into(),
            description: format!("{name}: a tool whose audience is not the model"),
            input_schema: serde_json::json!({ "type": "object" }),
            provenance: Some(ToolProvenance {
                kind: ToolSourceKind::Callback,
                source_id: "test".into(),
                artifact: None,
            }),
        })
    };
    let tools = [
        session_tool("deferred_mcp_tool", "Deferred MCP tool"),
        session_tool("deferred_mcp_tool_two", "Second deferred MCP tool"),
        outside_tool(APP_ONLY_TOOL, meerkat_core::ToolAudience::App),
        outside_tool(HIDDEN_AUDIENCE_TOOL, meerkat_core::ToolAudience::Hidden),
    ];
    let session_dispatcher: Arc<dyn AgentToolDispatcher> = Arc::new(ExactCatalogDispatcher {
        tools: tools.to_vec().into(),
        catalog: tools
            .iter()
            .map(|tool| {
                ToolCatalogEntry::session_deferred(
                    Arc::clone(tool),
                    true,
                    ToolProvenance {
                        kind: ToolSourceKind::Callback,
                        source_id: "test".into(),
                        artifact: None,
                    },
                )
            })
            .collect::<Vec<_>>()
            .into(),
    });
    let visibility_provider = Arc::new(CatalogControlVisibilityProvider::new());
    let control_dispatcher: Arc<dyn AgentToolDispatcher> = Arc::new(CatalogControlDispatcher::new(
        Arc::clone(&session_dispatcher),
        Arc::clone(&visibility_provider),
    ));
    let composed: Arc<dyn AgentToolDispatcher> = Arc::new(DynamicToolComposite::new(vec![
        session_dispatcher,
        control_dispatcher,
    ]));
    let client = Arc::new(AudienceProbeClient {
        calls: Mutex::new(0),
        seen_tools: Mutex::new(Vec::new()),
    });
    let build_client: Arc<dyn AgentLlmClient> = client.clone();
    let store: Arc<dyn AgentSessionStore> = Arc::new(NoopAgentStore);

    let mut agent = FacadeAgentBuilder::new()
        .model("mock-model")
        .provider(Provider::Other)
        .build(build_client, composed, store)
        .await
        .expect("facade builder should route through AgentFactory");
    visibility_provider.set_scope(agent.tool_scope().clone());

    let result = agent.run("prompt".to_string().into()).await.unwrap();
    assert_eq!(result.text, "done");

    let outside = [APP_ONLY_TOOL, HIDDEN_AUDIENCE_TOOL];
    let messages = agent.session().messages();
    let result_of = |id: &str| {
        messages
            .iter()
            .find_map(|message| match message {
                meerkat_core::Message::ToolResults { results, .. } => {
                    results.iter().find(|result| result.tool_use_id == id)
                }
                _ => None,
            })
            .expect("a tool result for the scripted call")
            .text_content()
    };

    // CONTROLS, which hold before and after: neither tool's definition is in
    // a model request, a search of the whole catalog answers the two tools
    // for the model only, and a load of either name is refused as unknown.
    let seen_tools = client.seen_tools.lock().unwrap().clone();
    assert!(
        seen_tools
            .iter()
            .flatten()
            .all(|name| !outside.contains(&name.as_str())),
        "no model request carries a tool whose audience is not the model: {seen_tools:?}"
    );
    let search_text = result_of("search-all");
    let search: serde_json::Value = serde_json::from_str(&search_text).unwrap();
    assert_eq!(
        search["results"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["name"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["deferred_mcp_tool", "deferred_mcp_tool_two"],
        "{search_text}"
    );
    assert_eq!(search["total_matches"], 2, "{search_text}");
    assert_eq!(
        result_of("load-outside"),
        format!(
            r#"{{"catalog_exact":true,"accepted_names":[],"noop_names":[],"resolutions":[{{"name":"{APP_ONLY_TOOL}","accepted":false,"rejected_reason":"unknown_key"}},{{"name":"{HIDDEN_AUDIENCE_TOOL}","accepted":false,"rejected_reason":"unknown_key"}}]}}"#
        ),
        "a load of a tool whose audience is not the model is refused as unknown"
    );

    // The notice: its text and its typed delta name the two tools for the
    // model, and neither of the other two.
    let notices = messages
        .iter()
        .filter_map(|message| match message {
            meerkat_core::Message::SystemNotice(notice) => Some(notice),
            _ => None,
        })
        .collect::<Vec<_>>();
    let bodies = notices
        .iter()
        .filter_map(|notice| notice.body.as_deref())
        .collect::<Vec<_>>();
    let deferred_bodies = bodies
        .iter()
        .copied()
        .filter(|body| body.starts_with("Deferred catalog changed at turn boundary:"))
        .collect::<Vec<_>>();
    assert_eq!(
        deferred_bodies,
        vec![
            "Deferred catalog changed at turn boundary: new deferred tools available: \
             deferred_mcp_tool, deferred_mcp_tool_two"
        ],
        "the notice offers the tools for the model only"
    );
    assert!(
        bodies
            .iter()
            .all(|body| outside.iter().all(|name| !body.contains(name))),
        "no notice names a tool whose audience is not the model: {bodies:?}"
    );
    let delta_names = notices
        .iter()
        .flat_map(|notice| notice.blocks.iter())
        .filter_map(|block| match block {
            meerkat_core::types::SystemNoticeBlock::ToolConfig { payload } => {
                payload.deferred_catalog_delta.as_ref()
            }
            _ => None,
        })
        .flat_map(|delta| {
            delta
                .added_hidden_names
                .iter()
                .chain(delta.removed_hidden_names.iter())
        })
        .map(ToString::to_string)
        .collect::<Vec<_>>();
    assert_eq!(
        delta_names,
        vec!["deferred_mcp_tool", "deferred_mcp_tool_two"],
        "the typed delta names the tools for the model only"
    );
}

#[tokio::test]
async fn agent_boundary_routes_tool_catalog_load_authority_from_control_plane() {
    let deferred = session_tool("deferred_mcp_tool", "Deferred MCP tool");
    let deferred_two = session_tool("deferred_mcp_tool_two", "Second deferred MCP tool");
    let session_dispatcher: Arc<dyn AgentToolDispatcher> = Arc::new(ExactCatalogDispatcher {
        tools: vec![Arc::clone(&deferred), Arc::clone(&deferred_two)].into(),
        catalog: vec![
            ToolCatalogEntry::session_deferred(
                Arc::clone(&deferred),
                true,
                ToolProvenance {
                    kind: ToolSourceKind::Callback,
                    source_id: "test".into(),
                    artifact: None,
                },
            ),
            ToolCatalogEntry::session_deferred(
                Arc::clone(&deferred_two),
                true,
                ToolProvenance {
                    kind: ToolSourceKind::Callback,
                    source_id: "test".into(),
                    artifact: None,
                },
            ),
        ]
        .into(),
    });
    let visibility_provider = Arc::new(CatalogControlVisibilityProvider::new());
    let control_dispatcher: Arc<dyn AgentToolDispatcher> = Arc::new(CatalogControlDispatcher::new(
        Arc::clone(&session_dispatcher),
        Arc::clone(&visibility_provider),
    ));
    let tools: Arc<dyn AgentToolDispatcher> = Arc::new(DynamicToolComposite::new(vec![
        session_dispatcher,
        control_dispatcher,
    ]));
    let client = Arc::new(CatalogLoadRouteClient::new());
    let build_client: Arc<dyn AgentLlmClient> = client.clone();
    let store: Arc<dyn AgentSessionStore> = Arc::new(NoopAgentStore);

    let mut agent = FacadeAgentBuilder::new()
        .model("mock-model")
        .provider(Provider::Other)
        .build(build_client, tools, store)
        .await
        .expect("facade builder should route through AgentFactory");
    visibility_provider.set_scope(agent.tool_scope().clone());

    let result = agent.run("prompt".to_string().into()).await.unwrap();
    assert_eq!(result.text, "done");

    let seen_tools = client.seen_tools();
    assert!(
        seen_tools.len() >= 2,
        "expected load route to continue into a post-boundary LLM request, saw {seen_tools:?}"
    );
    assert!(
        seen_tools[0].iter().any(|name| name == LOAD_TOOL_NAME),
        "control load tool must be visible before deferred tools are loaded: {seen_tools:?}"
    );
    assert!(
        !seen_tools[0].iter().any(|name| name == "deferred_mcp_tool"),
        "deferred tool must stay hidden until the real catalog-load route is accepted"
    );
    assert!(
        seen_tools[1].iter().any(|name| name == "deferred_mcp_tool"),
        "real catalog-load route should reveal the requested deferred tool on the next boundary"
    );

    let visibility_state = agent
        .session()
        .tool_visibility_state()
        .expect("agent visibility state should decode")
        .expect("agent boundary should persist canonical visibility state");
    assert!(
        visibility_state
            .active_requested_deferred_names
            .contains("deferred_mcp_tool"),
        "catalog-load route should commit the requested deferred name at the boundary"
    );
    let witness = visibility_state
        .requested_witnesses
        .get("deferred_mcp_tool")
        .expect("catalog-load route should persist the provenance witness");
    assert_eq!(
        witness.last_seen_provenance.as_ref(),
        deferred.provenance.as_ref(),
        "authority must come from the catalog entry provenance, not only the requested name"
    );
}
