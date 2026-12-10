#![allow(
    clippy::expect_used,
    clippy::panic,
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

const SEARCH_TOOL_NAME: &str = "tool_catalog_search";
const BLOCKED_TOOL: &str = "blocked_mcp_tool";
const BLOCKED_DESCRIPTION: &str = "Deferred MCP tool the session's filter blocks";
const UNKNOWN_TOOL: &str = "never_registered_tool";

/// A scripted model that, in its first response, searches the whole catalog,
/// asks to load the blocked tool, asks to load a name no source registered
/// and calls the blocked tool; then it finishes.
struct BlockedToolProbeClient {
    calls: Mutex<u32>,
    seen_tools: Mutex<Vec<Vec<String>>>,
}

impl BlockedToolProbeClient {
    fn new() -> Self {
        Self {
            calls: Mutex::new(0),
            seen_tools: Mutex::new(Vec::new()),
        }
    }
}

#[async_trait]
impl AgentLlmClient for BlockedToolProbeClient {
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
                    tool_use("search-all", SEARCH_TOOL_NAME, serde_json::json!({})),
                    tool_use(
                        "load-blocked",
                        LOAD_TOOL_NAME,
                        serde_json::json!({ "names": [BLOCKED_TOOL] }),
                    ),
                    tool_use(
                        "load-unknown",
                        LOAD_TOOL_NAME,
                        serde_json::json!({ "names": [UNKNOWN_TOOL] }),
                    ),
                    tool_use("call-blocked", BLOCKED_TOOL, serde_json::json!({})),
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

/// What the probe's session holds afterwards, and what the provider was
/// offered in each request.
struct BlockedToolProbe {
    session: Session,
    seen_tools: Vec<Vec<String>>,
}

impl BlockedToolProbe {
    fn result_of(&self, id: &str) -> ToolResult {
        self.session
            .messages()
            .iter()
            .find_map(|message| match message {
                meerkat_core::Message::ToolResults { results, .. } => {
                    results.iter().find(|result| result.tool_use_id == id)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("a tool result for {id}"))
            .clone()
    }

    fn deferred_catalog_notices(&self) -> Vec<String> {
        self.session
            .messages()
            .iter()
            .filter_map(|message| match message {
                meerkat_core::Message::SystemNotice(notice) => notice.body.clone(),
                _ => None,
            })
            .filter(|body| body.starts_with("Deferred catalog changed at turn boundary:"))
            .collect()
    }

    /// The names each deferred-catalog notice carries in its typed delta
    /// (added and removed), one list per notice, in order.
    fn deferred_catalog_delta_names(&self) -> Vec<Vec<String>> {
        self.session
            .messages()
            .iter()
            .filter_map(|message| match message {
                meerkat_core::Message::SystemNotice(notice) => Some(notice),
                _ => None,
            })
            .flat_map(|notice| notice.blocks.iter())
            .filter_map(|block| match block {
                meerkat_core::types::SystemNoticeBlock::ToolConfig { payload } => {
                    payload.deferred_catalog_delta.as_ref()
                }
                _ => None,
            })
            .map(|delta| {
                delta
                    .added_hidden_names
                    .iter()
                    .chain(delta.removed_hidden_names.iter())
                    .map(ToString::to_string)
                    .collect()
            })
            .collect()
    }
}

/// One session through the composed control plane and the agent loop: three
/// deferrable tools, of which the session's filter (a staged deny list)
/// blocks one, and the scripted probe above as its model.
async fn run_blocked_tool_probe() -> BlockedToolProbe {
    let tools = [
        session_tool("deferred_mcp_tool", "Deferred MCP tool"),
        session_tool("deferred_mcp_tool_two", "Second deferred MCP tool"),
        session_tool(BLOCKED_TOOL, BLOCKED_DESCRIPTION),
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
    let client = Arc::new(BlockedToolProbeClient::new());
    let build_client: Arc<dyn AgentLlmClient> = client.clone();
    let store: Arc<dyn AgentSessionStore> = Arc::new(NoopAgentStore);

    let mut agent = FacadeAgentBuilder::new()
        .model("mock-model")
        .provider(Provider::Other)
        .build(build_client, composed, store)
        .await
        .expect("facade builder should route through AgentFactory");
    visibility_provider.set_scope(agent.tool_scope().clone());
    agent
        .stage_external_tool_filter(meerkat_core::ToolFilter::Deny(
            [BLOCKED_TOOL.to_string()].into_iter().collect(),
        ))
        .expect("stage the deny list");

    let result = agent.run("prompt".to_string().into()).await.unwrap();
    assert_eq!(result.text, "done");

    BlockedToolProbe {
        session: agent.session().clone(),
        seen_tools: client.seen_tools.lock().unwrap().clone(),
    }
}

/// A tool the session's filter blocks is not shown to the model by the
/// catalog: a search returns and counts only the tools the filter allows,
/// with neither the blocked tool's name nor its description, and the
/// deferred-catalog notice does not name it.
#[tokio::test]
async fn a_filter_blocked_deferred_tool_is_not_named_by_search_or_by_the_notice() {
    let probe = run_blocked_tool_probe().await;

    let search = probe.result_of("search-all");
    assert!(!search.is_error);
    let search_text = search.text_content();
    let found: serde_json::Value = serde_json::from_str(&search_text).unwrap();
    assert_eq!(
        found["results"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["name"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["deferred_mcp_tool", "deferred_mcp_tool_two"],
        "search returns only what the session's filter allows: {search_text}"
    );
    assert_eq!(found["total_matches"], 2, "{search_text}");
    assert!(
        !search_text.contains(BLOCKED_TOOL) && !search_text.contains(BLOCKED_DESCRIPTION),
        "neither the name nor the description reaches the model: {search_text}"
    );

    let notices = probe.deferred_catalog_notices();
    assert_eq!(
        notices.first().map(String::as_str),
        Some(
            "Deferred catalog changed at turn boundary: new deferred tools available: \
             deferred_mcp_tool, deferred_mcp_tool_two"
        ),
        "{notices:?}"
    );
    assert!(
        notices.iter().all(|body| !body.contains(BLOCKED_TOOL)),
        "the notice never names the blocked tool: {notices:?}"
    );

    // The notice's typed delta carries the same names as its text.
    let deltas = probe.deferred_catalog_delta_names();
    assert_eq!(
        deltas.first().map(Vec::as_slice),
        Some(
            &[
                "deferred_mcp_tool".to_string(),
                "deferred_mcp_tool_two".to_string()
            ][..]
        ),
        "{deltas:?}"
    );
    assert!(
        deltas.iter().flatten().all(|name| name != BLOCKED_TOOL),
        "the typed delta never names the blocked tool: {deltas:?}"
    );
}

/// CONTROL: tool load and call behavior is unchanged. A tool the session's
/// filter blocks is in no provider request, its load is refused and its
/// call is refused by the session's tool policy; the row pins the answers
/// as they were.
#[tokio::test]
async fn a_filter_blocked_deferred_tool_is_refused_at_load_and_at_call() {
    let probe = run_blocked_tool_probe().await;

    assert!(
        probe
            .seen_tools
            .iter()
            .all(|request| !request.iter().any(|name| name == BLOCKED_TOOL)),
        "the blocked tool is never in a provider request: {:?}",
        probe.seen_tools
    );

    let blocked_load = probe.result_of("load-blocked");
    assert!(!blocked_load.is_error);
    assert_eq!(
        blocked_load.text_content(),
        format!(
            r#"{{"catalog_exact":true,"accepted_names":[],"noop_names":[],"resolutions":[{{"name":"{BLOCKED_TOOL}","accepted":false,"rejected_reason":"not_filterable"}}]}}"#
        ),
        "a load of the blocked tool is refused"
    );

    let unknown_load = probe.result_of("load-unknown");
    assert!(!unknown_load.is_error);
    assert_eq!(
        unknown_load.text_content(),
        format!(
            r#"{{"catalog_exact":true,"accepted_names":[],"noop_names":[],"resolutions":[{{"name":"{UNKNOWN_TOOL}","accepted":false,"rejected_reason":"unknown_key"}}]}}"#
        ),
        "a load of a name no source registered is refused"
    );

    let call = probe.result_of("call-blocked");
    assert!(call.is_error, "a call of the blocked tool is refused");
    assert!(
        call.text_content()
            .contains(&format!("Tool '{BLOCKED_TOOL}' is not allowed by policy")),
        "the refusal is the tool policy's: {}",
        call.text_content()
    );
}

const OVERLAY_TOOL: &str = "ledger_export";
const OVERLAY_OTHER_TOOL: &str = "ledger_import";
const OVERLAY_THIRD_TOOL: &str = "mail_send";

/// One scripted answer: the tool calls the model makes, as (id, name,
/// arguments).
type ScriptedCalls = Vec<(&'static str, &'static str, serde_json::Value)>;

/// A scripted model that answers each request with the next list of tool
/// calls, or with a final text once none is left, and keeps the tool names
/// each request offered.
struct ScriptedCallsClient {
    steps: Mutex<std::collections::VecDeque<ScriptedCalls>>,
    seen_tools: Mutex<Vec<Vec<String>>>,
    /// What happens while the model writes its next answer: after the request
    /// for it was built, before the tool calls of the answer run.
    while_answering: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl ScriptedCallsClient {
    fn new() -> Self {
        Self {
            steps: Mutex::new(std::collections::VecDeque::new()),
            seen_tools: Mutex::new(Vec::new()),
            while_answering: Mutex::new(None),
        }
    }

    fn push(&self, calls: ScriptedCalls) {
        self.steps.lock().unwrap().push_back(calls);
    }

    /// Run `change` once, while the next answer is written.
    fn while_the_next_answer_is_written(&self, change: impl FnOnce() + Send + 'static) {
        *self.while_answering.lock().unwrap() = Some(Box::new(change));
    }

    /// The tool names of every request since the last take.
    fn take_seen(&self) -> Vec<Vec<String>> {
        std::mem::take(&mut *self.seen_tools.lock().unwrap())
    }
}

#[async_trait]
impl AgentLlmClient for ScriptedCallsClient {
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
        let change = self.while_answering.lock().unwrap().take();
        if let Some(change) = change {
            change();
        }
        let calls = self.steps.lock().unwrap().pop_front().unwrap_or_default();
        if calls.is_empty() {
            return Ok(LlmStreamResult::new(
                vec![AssistantBlock::Text {
                    text: "done".to_string(),
                    meta: None,
                }],
                StopReason::EndTurn,
                normalized_catalog_usage(),
            ));
        }
        Ok(LlmStreamResult::new(
            calls
                .into_iter()
                .map(|(id, name, args)| AssistantBlock::ToolUse {
                    id: id.to_string(),
                    name: name.into(),
                    args: RawValue::from_string(args.to_string()).unwrap(),
                    meta: None,
                })
                .collect(),
            StopReason::ToolUse,
            normalized_catalog_usage(),
        ))
    }

    fn provider(&self) -> meerkat::Provider {
        meerkat::Provider::Other
    }

    fn model(&self) -> &str {
        "mock-model"
    }
}

/// Whether the tool result for `id` is an error, and its text.
fn tool_result_of(session: &Session, id: &str) -> (bool, String) {
    session
        .messages()
        .iter()
        .find_map(|message| match message {
            meerkat_core::Message::ToolResults { results, .. } => {
                results.iter().find(|result| result.tool_use_id == id)
            }
            _ => None,
        })
        .map(|result| (result.is_error, result.text_content()))
        .unwrap_or_else(|| panic!("a tool result for {id}"))
}

const GHOST_ASKING_TOOL: &str = "ask_for_a_ghost";

/// A session dispatcher with one inline tool whose outcome carries a session
/// effect the generated authority refuses: a deferred request for a name no
/// tool of the session carries.
struct RefusedEffectDispatcher;

#[async_trait]
impl AgentToolDispatcher for RefusedEffectDispatcher {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        vec![Arc::new(ToolDef {
            audience: Default::default(),
            name: GHOST_ASKING_TOOL.into(),
            description: "asks for a tool that nothing carries".to_string(),
            input_schema: serde_json::json!({ "type": "object" }),
            provenance: None,
        })]
        .into()
    }

    async fn dispatch(
        &self,
        call: meerkat_core::ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
        let mut outcome: meerkat_core::ToolDispatchOutcome =
            ToolResult::new(call.id.to_string(), "asked".to_string(), false).into();
        outcome
            .session_effects
            .push(meerkat_core::ops::SessionEffect::RequestDeferredTools {
                authorities: vec![meerkat_core::DeferredToolLoadAuthority::new(
                    "ghost",
                    meerkat_core::ToolVisibilityWitness {
                        last_seen_provenance: Some(ToolProvenance {
                            kind: ToolSourceKind::Callback,
                            source_id: "nowhere".into(),
                            artifact: None,
                        }),
                    },
                )],
            });
        Ok(outcome)
    }
}

/// A scripted model like [`ScriptedCallsClient`] that also keeps, for each
/// request, the ids of the tool calls and of the tool results it was sent.
struct TranscriptKeepingClient {
    steps: Mutex<std::collections::VecDeque<ScriptedCalls>>,
    sent: Mutex<Vec<(Vec<String>, Vec<String>)>>,
}

#[async_trait]
impl AgentLlmClient for TranscriptKeepingClient {
    async fn stream_response(
        &self,
        messages: &[meerkat_core::Message],
        _tools: &[Arc<ToolDef>],
        _max_tokens: u32,
        _temperature: Option<f32>,
        _provider_params: Option<&meerkat_core::lifecycle::run_primitive::ProviderParamsOverride>,
    ) -> Result<LlmStreamResult, AgentError> {
        let mut calls = Vec::new();
        let mut results = Vec::new();
        for message in messages {
            match message {
                meerkat_core::Message::BlockAssistant(assistant) => {
                    calls.extend(assistant.blocks.iter().filter_map(|block| match block {
                        AssistantBlock::ToolUse { id, .. } => Some(id.clone()),
                        _ => None,
                    }));
                }
                meerkat_core::Message::ToolResults { results: sent, .. } => {
                    results.extend(sent.iter().map(|result| result.tool_use_id.clone()));
                }
                _ => {}
            }
        }
        self.sent.lock().unwrap().push((calls, results));
        let calls = self.steps.lock().unwrap().pop_front().unwrap_or_default();
        if calls.is_empty() {
            return Ok(LlmStreamResult::new(
                vec![AssistantBlock::Text {
                    text: "done".to_string(),
                    meta: None,
                }],
                StopReason::EndTurn,
                normalized_catalog_usage(),
            ));
        }
        Ok(LlmStreamResult::new(
            calls
                .into_iter()
                .map(|(id, name, args)| AssistantBlock::ToolUse {
                    id: id.to_string(),
                    name: name.into(),
                    args: RawValue::from_string(args.to_string()).unwrap(),
                    meta: None,
                })
                .collect(),
            StopReason::ToolUse,
            normalized_catalog_usage(),
        ))
    }

    fn provider(&self) -> meerkat::Provider {
        meerkat::Provider::Other
    }

    fn model(&self) -> &str {
        "mock-model"
    }
}

/// A standalone agent whose run failed because the generated authority
/// refused a session effect of a tool call runs its next turn. The failed run
/// ended its turn: the agent is not left in a running turn that refuses the
/// next start. The call whose effect was refused ran and was answered, so
/// its result stays with it in the session, and the next request sends the
/// call with that result: no request carries a call without one.
#[tokio::test]
async fn a_standalone_agent_runs_again_after_a_run_that_failed_on_a_refused_session_effect() {
    let client = Arc::new(TranscriptKeepingClient {
        steps: Mutex::new(std::collections::VecDeque::new()),
        sent: Mutex::new(Vec::new()),
    });
    let tools: Arc<dyn AgentToolDispatcher> = Arc::new(RefusedEffectDispatcher);
    let build_client: Arc<dyn AgentLlmClient> = client.clone();
    let store: Arc<dyn AgentSessionStore> = Arc::new(NoopAgentStore);
    let mut agent = FacadeAgentBuilder::new()
        .model("mock-model")
        .provider(Provider::Other)
        .build(build_client, tools, store)
        .await
        .expect("the session builds");

    client
        .steps
        .lock()
        .unwrap()
        .push_back(vec![("ask", GHOST_ASKING_TOOL, serde_json::json!({}))]);
    let failed = agent
        .run("ask for it".to_string().into())
        .await
        .expect_err("the authority refuses the effect and the run fails");
    assert!(
        failed
            .to_string()
            .contains("failed to record requested deferred tool authorities"),
        "the run fails on the refused effect: {failed}"
    );
    let answered = agent.session().messages().iter().any(|message| {
        matches!(
            message,
            meerkat_core::Message::ToolResults { results, .. }
                if results.iter().any(|result| result.tool_use_id == "ask")
        )
    });
    assert!(
        answered,
        "the call ran and was answered: its result stays with it in the session"
    );

    let result = agent
        .run("go on".to_string().into())
        .await
        .expect("the same agent runs its next turn");
    assert_eq!(result.text, "done");
    let sent = client.sent.lock().unwrap().clone();
    let (calls, results) = sent.last().expect("the next run asks the model");
    assert_eq!(
        (calls.as_slice(), results.as_slice()),
        (&["ask".to_string()][..], &["ask".to_string()][..]),
        "the next request sends the failed round's call with its result: {sent:?}"
    );
}

const DECLARING_TOOL: &str = "declare_nothing_to_do";

/// A session dispatcher whose one tool declares that its turn takes no
/// action, after it resolved the round's calls on the turn's own handle. The
/// turn's machine takes a declaration only while the round's calls are in
/// flight, so it refuses the declaration that follows.
struct DeclaresAfterResolving {
    handle: std::sync::OnceLock<Arc<dyn meerkat_core::TurnStateHandle>>,
}

#[async_trait]
impl AgentToolDispatcher for DeclaresAfterResolving {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        vec![Arc::new(ToolDef {
            audience: Default::default(),
            name: DECLARING_TOOL.into(),
            description: "declares that the turn takes no action".to_string(),
            input_schema: serde_json::json!({ "type": "object" }),
            provenance: None,
        })]
        .into()
    }

    async fn dispatch(
        &self,
        call: meerkat_core::ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
        let handle = self.handle.get().expect("the agent's turn handle");
        let run_id = handle
            .snapshot()
            .active_run_id
            .expect("a run is active while its tools run");
        handle
            .tool_calls_resolved(run_id)
            .expect("the round's calls resolve while they are in flight");
        Ok(
            meerkat_core::ToolDispatchOutcome::sync_result(ToolResult::new(
                call.id.to_string(),
                "declared".to_string(),
                false,
            ))
            .with_no_action_declaration(meerkat_core::KnownNoActionReason::Superseded),
        )
    }
}

/// A standalone agent whose run failed because the turn's machine refused a
/// declaration of no action runs its next turn. The refusal is a broken
/// invariant (the round's calls were resolved before the declaration reached
/// the machine), and the run fails on it. The failed run ended its turn: the
/// agent is not left in a running turn that refuses the next start. The
/// declaring call ran and was answered, so its result stays with it in the
/// session and the next request sends the call with that result.
#[tokio::test]
async fn a_standalone_agent_runs_again_after_a_run_that_failed_on_a_refused_declaration() {
    let client = Arc::new(TranscriptKeepingClient {
        steps: Mutex::new(std::collections::VecDeque::new()),
        sent: Mutex::new(Vec::new()),
    });
    let dispatcher = Arc::new(DeclaresAfterResolving {
        handle: std::sync::OnceLock::new(),
    });
    let tools: Arc<dyn AgentToolDispatcher> = dispatcher.clone();
    let build_client: Arc<dyn AgentLlmClient> = client.clone();
    let store: Arc<dyn AgentSessionStore> = Arc::new(NoopAgentStore);
    let mut agent = FacadeAgentBuilder::new()
        .model("mock-model")
        .provider(Provider::Other)
        .build(build_client, tools, store)
        .await
        .expect("the session builds");
    assert!(
        dispatcher
            .handle
            .set(
                agent
                    .turn_state_handle()
                    .expect("a standalone agent owns its turn state")
            )
            .is_ok(),
        "the handle is set once"
    );

    client.steps.lock().unwrap().push_back(vec![(
        "declare",
        DECLARING_TOOL,
        serde_json::json!({}),
    )]);
    let failed = agent
        .run("declare it".to_string().into())
        .await
        .expect_err("the machine refuses the declaration and the run fails");
    assert!(
        failed
            .to_string()
            .contains("rejected the declaration of no action"),
        "the run fails on the refused declaration: {failed}"
    );
    let answered = agent.session().messages().iter().any(|message| {
        matches!(
            message,
            meerkat_core::Message::ToolResults { results, .. }
                if results.iter().any(|result| result.tool_use_id == "declare")
        )
    });
    assert!(
        answered,
        "the call ran and was answered: its result stays with it in the session"
    );

    let result = agent
        .run("go on".to_string().into())
        .await
        .expect("the same agent runs its next turn");
    assert_eq!(result.text, "done");
    let sent = client.sent.lock().unwrap().clone();
    let (calls, results) = sent.last().expect("the next run asks the model");
    assert_eq!(
        (calls.as_slice(), results.as_slice()),
        (&["declare".to_string()][..], &["declare".to_string()][..]),
        "the next request sends the failed round's call with its result: {sent:?}"
    );
}

/// A stated limit, pinned: a single turn's overlay is not one of the
/// session's standing filters, and neither the search, the notice nor the
/// load consults it. In a turn whose overlay blocks a deferred tool (by a
/// deny list, or by an allow list that leaves it out) a search still finds
/// the tool, the notice still offers it and a load of it is accepted, while
/// no request of that turn carries its definition and a call of it in that
/// turn is refused by the tool policy. The turn after it, without the
/// overlay, sends the loaded tool and runs its call.
#[tokio::test]
async fn a_turn_overlay_that_blocks_a_deferred_tool_is_not_consulted_by_search_notice_or_load() {
    for allow_list in [false, true] {
        let tools = [
            session_tool(OVERLAY_TOOL, "Export the ledger of an account"),
            session_tool(OVERLAY_OTHER_TOOL, "Import a ledger file"),
            session_tool(OVERLAY_THIRD_TOOL, "Send a mail message"),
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
        let control_dispatcher: Arc<dyn AgentToolDispatcher> =
            Arc::new(CatalogControlDispatcher::new(
                Arc::clone(&session_dispatcher),
                Arc::clone(&visibility_provider),
            ));
        let composed: Arc<dyn AgentToolDispatcher> = Arc::new(DynamicToolComposite::new(vec![
            session_dispatcher,
            control_dispatcher,
        ]));
        let client = Arc::new(ScriptedCallsClient::new());
        let build_client: Arc<dyn AgentLlmClient> = client.clone();
        let store: Arc<dyn AgentSessionStore> = Arc::new(NoopAgentStore);
        let mut agent = FacadeAgentBuilder::new()
            .model("mock-model")
            .provider(Provider::Other)
            .build(build_client, composed, store)
            .await
            .expect("facade builder should route through AgentFactory");
        visibility_provider.set_scope(agent.tool_scope().clone());

        // The overlay of one turn: a deny list that names the tool, or an
        // allow list that leaves it out.
        let overlay = if allow_list {
            meerkat_core::service::TurnToolOverlay {
                allowed_tools: Some(vec![OVERLAY_OTHER_TOOL.into()]),
                ..Default::default()
            }
        } else {
            meerkat_core::service::TurnToolOverlay {
                blocked_tools: Some(vec![OVERLAY_TOOL.into()]),
                ..Default::default()
            }
        };
        agent
            .set_turn_tool_overlay(Some(overlay))
            .expect("set the overlay of the turn");
        client.push(vec![
            ("search-all", SEARCH_TOOL_NAME, serde_json::json!({})),
            (
                "load-overlaid",
                LOAD_TOOL_NAME,
                serde_json::json!({ "names": [OVERLAY_TOOL] }),
            ),
            ("call-first", OVERLAY_TOOL, serde_json::json!({})),
        ]);
        client.push(vec![("call-second", OVERLAY_TOOL, serde_json::json!({}))]);
        let result = agent.run("overlay turn".to_string().into()).await.unwrap();
        assert_eq!(result.text, "done");

        let overlay_turn = client.take_seen();
        assert_eq!(
            overlay_turn.len(),
            3,
            "allow list {allow_list}: two tool rounds, then the end"
        );
        assert!(
            overlay_turn
                .iter()
                .all(|request| !request.iter().any(|name| name == OVERLAY_TOOL)),
            "allow list {allow_list}: no request of the overlay turn carries the tool: \
             {overlay_turn:?}"
        );

        let (search_failed, search_text) = tool_result_of(agent.session(), "search-all");
        assert!(!search_failed, "{search_text}");
        let found: serde_json::Value = serde_json::from_str(&search_text).unwrap();
        assert_eq!(
            found["results"]
                .as_array()
                .unwrap()
                .iter()
                .map(|row| row["name"].as_str().unwrap())
                .collect::<Vec<_>>(),
            vec![OVERLAY_TOOL, OVERLAY_OTHER_TOOL, OVERLAY_THIRD_TOOL],
            "allow list {allow_list}: the search still finds the tool: {search_text}"
        );
        assert_eq!(found["total_matches"], 3, "{search_text}");

        let (load_failed, load_text) = tool_result_of(agent.session(), "load-overlaid");
        assert!(!load_failed, "{load_text}");
        assert_eq!(
            load_text,
            format!(
                r#"{{"catalog_exact":true,"accepted_names":["{OVERLAY_TOOL}"],"noop_names":[],"resolutions":[{{"name":"{OVERLAY_TOOL}","accepted":true}}]}}"#
            ),
            "allow list {allow_list}: a load made in the overlay turn is accepted"
        );

        for id in ["call-first", "call-second"] {
            let (failed, text) = tool_result_of(agent.session(), id);
            assert!(
                failed
                    && text.contains("access_denied")
                    && text.contains(&format!("Tool '{OVERLAY_TOOL}' is not allowed by policy")),
                "allow list {allow_list}: {id} is refused by the tool policy: {text}"
            );
        }

        let notices = agent
            .session()
            .messages()
            .iter()
            .filter_map(|message| match message {
                meerkat_core::Message::SystemNotice(notice) => notice.body.clone(),
                _ => None,
            })
            .filter(|body| body.starts_with("Deferred catalog changed at turn boundary:"))
            .collect::<Vec<_>>();
        assert_eq!(
            notices,
            vec![format!(
                "Deferred catalog changed at turn boundary: new deferred tools available: \
                 {OVERLAY_TOOL}, {OVERLAY_OTHER_TOOL}, {OVERLAY_THIRD_TOOL}"
            )],
            "allow list {allow_list}: the notice still offers the tool"
        );

        // The turn after it, without the overlay: the loaded tool is sent
        // and its call runs.
        agent
            .set_turn_tool_overlay(None)
            .expect("clear the overlay");
        client.push(vec![("call-after", OVERLAY_TOOL, serde_json::json!({}))]);
        let result = agent.run("next turn".to_string().into()).await.unwrap();
        assert_eq!(result.text, "done");
        let next_turn = client.take_seen();
        assert!(
            !next_turn.is_empty()
                && next_turn
                    .iter()
                    .all(|request| request.iter().any(|name| name == OVERLAY_TOOL)),
            "allow list {allow_list}: the turn after the overlay sends the loaded tool: \
             {next_turn:?}"
        );
        let (failed, text) = tool_result_of(agent.session(), "call-after");
        assert!(
            !failed,
            "allow list {allow_list}: the call after the overlay turn runs: {text}"
        );
    }
}

const FOUND_TOOL: &str = "calendar_create_event";
const FOUND_DESCRIPTION: &str = "Create an event on a calendar";
const DENIED_TOOL: &str = "calendar_delete_event";
const DENIED_DESCRIPTION: &str = "Delete an event from a calendar";

/// A scripted model that searches the catalog with a query of several words,
/// asks to load the first tool the search answered, and then finishes. It
/// keeps the tool definitions each of its requests carried.
struct SearchThenLoadClient {
    query: &'static str,
    calls: Mutex<u32>,
    seen_definitions: Mutex<Vec<Vec<ToolDef>>>,
}

impl SearchThenLoadClient {
    fn new(query: &'static str) -> Self {
        Self {
            query,
            calls: Mutex::new(0),
            seen_definitions: Mutex::new(Vec::new()),
        }
    }

    /// The first name the search of this conversation answered, if any.
    fn first_found(messages: &[meerkat_core::Message]) -> Option<String> {
        let answer = messages.iter().rev().find_map(|message| match message {
            meerkat_core::Message::ToolResults { results, .. } => results
                .iter()
                .find(|result| result.tool_use_id == "search-words"),
            _ => None,
        })?;
        let found: serde_json::Value = serde_json::from_str(&answer.text_content()).ok()?;
        found["results"][0]["name"].as_str().map(str::to_string)
    }
}

#[async_trait]
impl AgentLlmClient for SearchThenLoadClient {
    async fn stream_response(
        &self,
        messages: &[meerkat_core::Message],
        tools: &[Arc<ToolDef>],
        _max_tokens: u32,
        _temperature: Option<f32>,
        _provider_params: Option<&meerkat_core::lifecycle::run_primitive::ProviderParamsOverride>,
    ) -> Result<LlmStreamResult, AgentError> {
        self.seen_definitions
            .lock()
            .unwrap()
            .push(tools.iter().map(|tool| tool.as_ref().clone()).collect());
        let mut calls = self.calls.lock().unwrap();
        let tool_use = |id: &str, name: &str, args: serde_json::Value| {
            LlmStreamResult::new(
                vec![AssistantBlock::ToolUse {
                    id: id.to_string(),
                    name: name.into(),
                    args: RawValue::from_string(args.to_string()).unwrap(),
                    meta: None,
                }],
                StopReason::ToolUse,
                normalized_catalog_usage(),
            )
        };
        let text = |text: &str| {
            LlmStreamResult::new(
                vec![AssistantBlock::Text {
                    text: text.to_string(),
                    meta: None,
                }],
                StopReason::EndTurn,
                normalized_catalog_usage(),
            )
        };
        let response = match *calls {
            0 => tool_use(
                "search-words",
                SEARCH_TOOL_NAME,
                serde_json::json!({ "query": self.query }),
            ),
            1 => match Self::first_found(messages) {
                Some(name) => tool_use(
                    "load-found",
                    LOAD_TOOL_NAME,
                    serde_json::json!({ "names": [name] }),
                ),
                None => text("the search found nothing"),
            },
            _ => text("done"),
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

/// The check on what the model is sent: one session through the composed
/// control plane and the agent loop, four deferrable tools of which the
/// session's filter denies one, and a model that searches with two words and
/// loads what the search answered first.
///
/// - Every request carries the two control tools, and no request before the
///   load carries a deferrable tool's definition.
/// - The search, whose two words stand apart in the tools' names and
///   descriptions, answers the permitted tool that holds both, then the
///   permitted tool that holds one. The denied tool holds both words and is
///   neither answered nor counted, by name or by description.
/// - The request after the load carries the loaded tool's definition as its
///   source declared it, and no other deferrable tool's.
/// - No request carries the denied tool's definition.
#[tokio::test]
async fn a_search_of_several_words_finds_a_permitted_tool_and_its_load_sends_the_definition() {
    let tools = [
        session_tool("calendar_list", "List the calendars of an account"),
        session_tool(DENIED_TOOL, DENIED_DESCRIPTION),
        session_tool(FOUND_TOOL, FOUND_DESCRIPTION),
        session_tool("mail_send", "Send a mail message"),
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
    let client = Arc::new(SearchThenLoadClient::new("calendar event"));
    let build_client: Arc<dyn AgentLlmClient> = client.clone();
    let store: Arc<dyn AgentSessionStore> = Arc::new(NoopAgentStore);

    let mut agent = FacadeAgentBuilder::new()
        .model("mock-model")
        .provider(Provider::Other)
        .build(build_client, composed, store)
        .await
        .expect("facade builder should route through AgentFactory");
    visibility_provider.set_scope(agent.tool_scope().clone());
    agent
        .stage_external_tool_filter(meerkat_core::ToolFilter::Deny(
            [DENIED_TOOL.to_string()].into_iter().collect(),
        ))
        .expect("stage the deny list");

    let result = agent.run("prompt".to_string().into()).await.unwrap();

    let search_text = agent
        .session()
        .messages()
        .iter()
        .find_map(|message| match message {
            meerkat_core::Message::ToolResults { results, .. } => results
                .iter()
                .find(|result| result.tool_use_id == "search-words"),
            _ => None,
        })
        .expect("the search's result")
        .text_content();
    let found: serde_json::Value = serde_json::from_str(&search_text).unwrap();
    assert_eq!(
        found["results"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["name"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec![FOUND_TOOL, "calendar_list"],
        "the permitted tool that holds both words, then the one that holds one: {search_text}"
    );
    assert_eq!(found["total_matches"], 2, "{search_text}");
    assert!(
        !search_text.contains(DENIED_TOOL) && !search_text.contains(DENIED_DESCRIPTION),
        "the denied tool is not found, by name or by description: {search_text}"
    );
    assert_eq!(result.text, "done", "the model loaded what it found");

    let seen = client.seen_definitions.lock().unwrap().clone();
    // The names among `wanted` that one request's definitions carry, sorted.
    // A request also carries the build's own tools that never wait (which
    // ones depends on the build's features), so the rows below name the
    // deferrable tools and the control tools, not the whole request.
    let sent = |request: &[ToolDef], wanted: &[&str]| {
        let mut names = request
            .iter()
            .map(|tool| tool.name.to_string())
            .filter(|name| wanted.contains(&name.as_str()))
            .collect::<Vec<_>>();
        names.sort_unstable();
        names
    };
    let deferrable = ["calendar_list", DENIED_TOOL, FOUND_TOOL, "mail_send"];
    let control = [LOAD_TOOL_NAME, SEARCH_TOOL_NAME];
    assert_eq!(seen.len(), 3, "search, load, final answer: {seen:?}");
    for (request, definitions) in seen.iter().enumerate() {
        assert_eq!(
            sent(definitions, &control),
            control,
            "request {request} carries the two control tools"
        );
    }
    for (request, definitions) in seen.iter().take(2).enumerate() {
        assert_eq!(
            sent(definitions, &deferrable),
            Vec::<String>::new(),
            "request {request}, before the load, carries no deferrable tool's definition"
        );
    }
    assert_eq!(
        sent(&seen[2], &deferrable),
        vec![FOUND_TOOL],
        "the request after the load carries the loaded tool and no other deferrable tool"
    );
    let loaded = seen[2]
        .iter()
        .find(|tool| tool.name == FOUND_TOOL)
        .expect("the loaded tool's definition");
    assert_eq!(loaded.description, FOUND_DESCRIPTION);
    assert_eq!(loaded.input_schema, serde_json::json!({ "type": "object" }));
    assert!(
        seen.iter()
            .flatten()
            .all(|tool| tool.name != DENIED_TOOL && tool.description != DENIED_DESCRIPTION),
        "no request carries the denied tool's definition: {seen:?}"
    );
}

const SHADOWED_TOOL: &str = "orders_lookup";
const BESIDE_TOOL: &str = "stock_count";

fn tool_of_source(name: &str, source: &str) -> Arc<ToolDef> {
    Arc::new(ToolDef {
        audience: Default::default(),
        name: name.into(),
        description: format!("{name} of the {source} source"),
        input_schema: serde_json::json!({ "type": "object" }),
        provenance: Some(ToolProvenance {
            kind: ToolSourceKind::Callback,
            source_id: source.into(),
            artifact: None,
        }),
    })
}

/// A session dispatcher with an exact catalog whose source of one name a host
/// can change while the session lives. `orders_lookup` waits behind the
/// catalog and is carried by the source `source` names; `stock_count` waits
/// beside it, so that the catalog keeps deferring.
struct SwappableSourceDispatcher {
    source: Mutex<&'static str>,
}

impl SwappableSourceDispatcher {
    fn tools_now(&self) -> Vec<Arc<ToolDef>> {
        let source = *self.source.lock().unwrap();
        vec![
            tool_of_source(SHADOWED_TOOL, source),
            tool_of_source(BESIDE_TOOL, "first"),
        ]
    }
}

#[async_trait]
impl AgentToolDispatcher for SwappableSourceDispatcher {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        self.tools_now().into()
    }

    fn tool_catalog_capabilities(&self) -> ToolCatalogCapabilities {
        ToolCatalogCapabilities {
            exact_catalog: true,
            may_require_catalog_control_plane: false,
        }
    }

    fn tool_catalog(&self) -> Arc<[ToolCatalogEntry]> {
        self.tools_now()
            .into_iter()
            .map(|tool| {
                let provenance = tool.provenance.clone().expect("a sourced tool");
                ToolCatalogEntry::session_deferred(tool, true, provenance)
            })
            .collect::<Vec<_>>()
            .into()
    }

    async fn dispatch(
        &self,
        call: meerkat_core::ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
        Ok(ToolResult::new(
            call.id.to_string(),
            serde_json::json!({ "ran": call.name }).to_string(),
            false,
        )
        .into())
    }
}

/// An agent over a [`SwappableSourceDispatcher`] and the catalog control
/// tools, with a scripted model, built from `session` when one is given and
/// on a runtime registration when `on_registration` holds its bindings.
async fn agent_over_a_swappable_source(
    source: &Arc<SwappableSourceDispatcher>,
    client: &Arc<ScriptedCallsClient>,
    session: Option<Session>,
    on_registration: Option<meerkat_core::RuntimeBuildMode>,
) -> Result<meerkat::DynAgent, String> {
    agent_over_a_session_dispatcher(source.clone(), client, session, on_registration).await
}

/// An agent over `session_dispatcher` and the catalog control tools, with a
/// scripted model, built from `session` when one is given and on a runtime
/// registration when `on_registration` holds its bindings.
async fn agent_over_a_session_dispatcher(
    session_dispatcher: Arc<dyn AgentToolDispatcher>,
    client: &Arc<ScriptedCallsClient>,
    session: Option<Session>,
    on_registration: Option<meerkat_core::RuntimeBuildMode>,
) -> Result<meerkat::DynAgent, String> {
    let visibility_provider = Arc::new(CatalogControlVisibilityProvider::new());
    let control_dispatcher: Arc<dyn AgentToolDispatcher> = Arc::new(CatalogControlDispatcher::new(
        Arc::clone(&session_dispatcher),
        Arc::clone(&visibility_provider),
    ));
    let tools: Arc<dyn AgentToolDispatcher> = Arc::new(DynamicToolComposite::new(vec![
        session_dispatcher,
        control_dispatcher,
    ]));
    let build_client: Arc<dyn AgentLlmClient> = client.clone();
    let store: Arc<dyn AgentSessionStore> = Arc::new(NoopAgentStore);
    let mut builder = FacadeAgentBuilder::new()
        .model("mock-model")
        .provider(Provider::Other);
    if let Some(session) = session {
        builder = builder.resume_session(session);
    }
    if let Some(mode) = on_registration {
        builder = builder.runtime_build_mode(mode);
    }
    let agent = builder
        .build(build_client, tools, store)
        .await
        .map_err(|err| err.to_string())?;
    visibility_provider.set_scope(agent.tool_scope().clone());
    Ok(agent)
}

/// The next run of an agent built on a runtime registration is stamped as
/// the runtime stamps the run of a content turn.
fn stamp_the_next_run_as_a_runtime_turn(agent: &mut meerkat::DynAgent) {
    agent.set_runtime_execution_kind(Some(
        meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn,
    ));
}

/// The turn in which the session loads `orders_lookup` from the source that
/// carries it then, and is sent it.
async fn load_from_the_first_source(agent: &mut meerkat::DynAgent, client: &ScriptedCallsClient) {
    client.push(vec![(
        "load-first",
        LOAD_TOOL_NAME,
        serde_json::json!({ "names": [SHADOWED_TOOL] }),
    )]);
    let result = agent.run("load it".to_string().into()).await.unwrap();
    assert_eq!(result.text, "done");
    let seen = client.take_seen();
    assert!(
        seen.last()
            .is_some_and(|request| request.iter().any(|name| name == SHADOWED_TOOL)),
        "the session is sent the tool it loaded from the first source: {seen:?}"
    );
}

/// The turn after another source took the name: the model asks to load
/// `orders_lookup` again, with `stock_count` in the same load, and then calls
/// `orders_lookup`. Neither fails the run. The load refuses the held name
/// with `held_by_another_source` and still accepts the other name; the call
/// is refused like any call of a tool that is not offered; no request
/// carries the other source's tool; the other name of the load is sent; and
/// the turn ends.
async fn the_shadowed_name_is_refused_and_the_run_goes_on(
    agent: &mut meerkat::DynAgent,
    client: &ScriptedCallsClient,
) {
    client.push(vec![(
        "load-second",
        LOAD_TOOL_NAME,
        serde_json::json!({ "names": [SHADOWED_TOOL, BESIDE_TOOL] }),
    )]);
    client.push(vec![("call-second", SHADOWED_TOOL, serde_json::json!({}))]);
    let result = agent
        .run("load it again and call it".to_string().into())
        .await
        .expect("the run goes on after the refused load");
    assert_eq!(result.text, "done");

    let (load_failed, load_text) = tool_result_of(agent.session(), "load-second");
    assert!(!load_failed, "the load answers as a load does: {load_text}");
    let load: serde_json::Value = serde_json::from_str(&load_text).expect("the load answers JSON");
    assert_eq!(
        load["accepted_names"],
        serde_json::json!([BESIDE_TOOL]),
        "{load_text}"
    );
    assert_eq!(
        load["resolutions"],
        serde_json::json!([
            {
                "name": SHADOWED_TOOL,
                "accepted": false,
                "rejected_reason": "held_by_another_source"
            },
            { "name": BESIDE_TOOL, "accepted": true }
        ]),
        "the held name is refused with its cause and the other name is judged: {load_text}"
    );

    let (call_failed, call_text) = tool_result_of(agent.session(), "call-second");
    assert!(
        call_failed,
        "a call of the other source's tool is refused: {call_text}"
    );
    let seen = client.take_seen();
    assert!(
        seen.iter().flatten().all(|name| name != SHADOWED_TOOL),
        "no request carries the other source's tool: {seen:?}"
    );
    assert!(
        seen.last()
            .is_some_and(|request| request.iter().any(|name| name == BESIDE_TOOL)),
        "the other name of the load is sent: {seen:?}"
    );
}

const LATE_TOOL: &str = "returns_lookup";

/// A session dispatcher with an exact catalog that a source extends while
/// the session lives. `orders_lookup` and `stock_count` wait behind the
/// catalog from the start; `returns_lookup` waits there once `arrived` is
/// set.
struct GrowingSourceDispatcher {
    arrived: std::sync::atomic::AtomicBool,
}

impl GrowingSourceDispatcher {
    fn tools_now(&self) -> Vec<Arc<ToolDef>> {
        let mut tools = vec![
            tool_of_source(SHADOWED_TOOL, "first"),
            tool_of_source(BESIDE_TOOL, "first"),
        ];
        if self.arrived.load(std::sync::atomic::Ordering::SeqCst) {
            tools.push(tool_of_source(LATE_TOOL, "first"));
        }
        tools
    }
}

#[async_trait]
impl AgentToolDispatcher for GrowingSourceDispatcher {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        self.tools_now().into()
    }

    fn tool_catalog_capabilities(&self) -> ToolCatalogCapabilities {
        ToolCatalogCapabilities {
            exact_catalog: true,
            may_require_catalog_control_plane: false,
        }
    }

    fn tool_catalog(&self) -> Arc<[ToolCatalogEntry]> {
        self.tools_now()
            .into_iter()
            .map(|tool| {
                let provenance = tool.provenance.clone().expect("a sourced tool");
                ToolCatalogEntry::session_deferred(tool, true, provenance)
            })
            .collect::<Vec<_>>()
            .into()
    }

    async fn dispatch(
        &self,
        call: meerkat_core::ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
        Ok(ToolResult::new(
            call.id.to_string(),
            serde_json::json!({ "ran": call.name }).to_string(),
            false,
        )
        .into())
    }
}

/// A tool a source brings while a turn runs. The load reads the dispatcher's
/// catalog as it stands at the call, and the generated authority backs the
/// names the last model-call boundary mounted, so a name that arrived since
/// is in the first and not in the second. The load of that name is put off
/// with `temporarily_unavailable` and does not fail the run, and the other
/// name of the same load is accepted. The load in the model's next answer
/// comes after the boundary that mounts the tool: it is accepted, the tool is
/// sent, and its call runs.
#[tokio::test]
async fn a_load_of_a_name_a_source_brought_since_the_boundary_is_put_off_and_the_run_goes_on() {
    let source = Arc::new(GrowingSourceDispatcher {
        arrived: std::sync::atomic::AtomicBool::new(false),
    });
    let client = Arc::new(ScriptedCallsClient::new());
    let mut agent = agent_over_a_session_dispatcher(source.clone(), &client, None, None)
        .await
        .expect("the session builds");

    let arriving = Arc::clone(&source);
    client.while_the_next_answer_is_written(move || {
        arriving
            .arrived
            .store(true, std::sync::atomic::Ordering::SeqCst);
    });
    client.push(vec![(
        "load-early",
        LOAD_TOOL_NAME,
        serde_json::json!({ "names": [LATE_TOOL, BESIDE_TOOL] }),
    )]);
    client.push(vec![(
        "load-again",
        LOAD_TOOL_NAME,
        serde_json::json!({ "names": [LATE_TOOL] }),
    )]);
    client.push(vec![("call-it", LATE_TOOL, serde_json::json!({}))]);
    let result = agent
        .run("load it and call it".to_string().into())
        .await
        .expect("the run goes on after the load that came before the boundary");
    assert_eq!(result.text, "done");

    let (early_failed, early_text) = tool_result_of(agent.session(), "load-early");
    assert!(
        !early_failed,
        "the load answers as a load does: {early_text}"
    );
    let early: serde_json::Value =
        serde_json::from_str(&early_text).expect("the load answers JSON");
    assert_eq!(
        early["accepted_names"],
        serde_json::json!([BESIDE_TOOL]),
        "{early_text}"
    );
    assert_eq!(
        early["resolutions"],
        serde_json::json!([
            {
                "name": LATE_TOOL,
                "accepted": false,
                "rejected_reason": "temporarily_unavailable"
            },
            { "name": BESIDE_TOOL, "accepted": true }
        ]),
        "the name that is not backed yet is put off and the other name is judged: {early_text}"
    );

    let (again_failed, again_text) = tool_result_of(agent.session(), "load-again");
    assert!(
        !again_failed,
        "the second load answers as a load does: {again_text}"
    );
    let again: serde_json::Value =
        serde_json::from_str(&again_text).expect("the load answers JSON");
    assert_eq!(
        again["accepted_names"],
        serde_json::json!([LATE_TOOL]),
        "after the boundary that mounts the tool the load is accepted: {again_text}"
    );

    let (call_failed, call_text) = tool_result_of(agent.session(), "call-it");
    assert!(!call_failed, "the loaded tool runs: {call_text}");

    let seen = client.take_seen();
    assert_eq!(seen.len(), 4, "the run makes four requests: {seen:?}");
    assert!(
        seen[..2].iter().flatten().all(|name| name != LATE_TOOL),
        "no request before the accepted load carries the tool: {seen:?}"
    );
    assert!(
        seen[1].iter().any(|name| name == BESIDE_TOOL),
        "the other name of the first load is sent: {seen:?}"
    );
    assert!(
        seen[2].iter().any(|name| name == LATE_TOOL),
        "the request after the accepted load carries the tool: {seen:?}"
    );
}

/// A live change of the mounted tools. The session loads `orders_lookup`
/// from one source; the host then mounts a same-name tool of another source
/// in its place. The load stays with the first source, and the model's next
/// load of the name does not fail the run.
#[tokio::test]
async fn a_load_of_a_name_another_source_took_is_refused_and_the_run_goes_on() {
    let source = Arc::new(SwappableSourceDispatcher {
        source: Mutex::new("first"),
    });
    let client = Arc::new(ScriptedCallsClient::new());
    let mut agent = agent_over_a_swappable_source(&source, &client, None, None)
        .await
        .expect("the session builds");
    load_from_the_first_source(&mut agent, &client).await;

    *source.source.lock().unwrap() = "second";
    the_shadowed_name_is_refused_and_the_run_goes_on(&mut agent, &client).await;
}

/// The same after the session is built again on the runtime registration it
/// loaded the tool on, as a recovery path leaves one: the agent ends, the
/// registration stays, and the session is built again from what it stored
/// over tools in which another source carries the name. The registration
/// holds the load, so the build is not refused, and the model's load of the
/// name does not fail the run.
#[tokio::test]
async fn a_session_built_again_on_its_registration_beside_another_source_refuses_its_name() {
    let source = Arc::new(SwappableSourceDispatcher {
        source: Mutex::new("first"),
    });
    let client = Arc::new(ScriptedCallsClient::new());
    let machine = meerkat_runtime::MeerkatMachine::ephemeral();
    let session = Session::new();
    let bindings = machine
        .prepare_bindings(session.id().clone())
        .await
        .expect("the session's runtime registration");
    let on_registration = || {
        Some(meerkat_core::RuntimeBuildMode::SessionOwned(
            bindings.clone(),
        ))
    };

    let mut agent =
        agent_over_a_swappable_source(&source, &client, Some(session), on_registration())
            .await
            .expect("the session builds on its registration");
    stamp_the_next_run_as_a_runtime_turn(&mut agent);
    load_from_the_first_source(&mut agent, &client).await;
    let stored = agent.session().clone();
    drop(agent);

    *source.source.lock().unwrap() = "second";
    let mut rebuilt =
        agent_over_a_swappable_source(&source, &client, Some(stored), on_registration())
            .await
            .expect("the session is built again on its registration beside the other source");
    stamp_the_next_run_as_a_runtime_turn(&mut rebuilt);
    the_shadowed_name_is_refused_and_the_run_goes_on(&mut rebuilt, &client).await;
}

/// A cold start is another matter, and stays as it was. A new owner holds no
/// load, so the load the session stored is held against the tool the build
/// mounts: built again from what it stored over tools in which another
/// source carries the name behind the catalog, the session is refused at the
/// restore of its tool visibility.
#[tokio::test]
async fn a_session_built_again_at_a_cold_start_beside_another_source_is_refused() {
    let source = Arc::new(SwappableSourceDispatcher {
        source: Mutex::new("first"),
    });
    let client = Arc::new(ScriptedCallsClient::new());
    let mut agent = agent_over_a_swappable_source(&source, &client, None, None)
        .await
        .expect("the session builds");
    load_from_the_first_source(&mut agent, &client).await;
    let stored = agent.session().clone();
    drop(agent);

    *source.source.lock().unwrap() = "second";
    let refusal = agent_over_a_swappable_source(&source, &client, Some(stored), None)
        .await
        .err()
        .expect("a cold start beside the other source's waiting tool is refused");
    assert!(
        refusal.contains("failed to restore canonical tool visibility state")
            && refusal.contains("ReplaceVisibilityState"),
        "the refusal is the restore's: {refusal}"
    );
}
