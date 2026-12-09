//! Tests committed source tool ceilings through RPC session forks.
//! Real standalone RPC branch controls. Authority originates in a factory
//! composition, never from fabricated durable metadata.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use async_trait::async_trait;
use meerkat::{AgentBuildConfig, AgentFactory};
use meerkat_client::{LlmClient, LlmDoneOutcome, LlmError, LlmEvent, LlmRequest};
use meerkat_core::error::ToolError;
use meerkat_core::ops::ToolDispatchOutcome;
use meerkat_core::types::{StopReason, ToolCallView};
use meerkat_core::{
    AgentToolDispatcher, Config, ConfigRuntime, MemoryConfigStore, Message, Provider, SessionId,
    ToolCatalogCapabilities, ToolCatalogEntry, ToolDef, ToolProvenance, ToolResult, ToolSourceKind,
    Usage,
};
use meerkat_rpc::protocol::{RpcId, RpcRequest};
use meerkat_rpc::router::{MethodRouter, NotificationSink};
use meerkat_rpc::session_runtime::SessionRuntime;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const HIDDEN: &str = "branch_control_hidden";
const MODEL: &str = "gpt-5.5";

struct HostTools {
    tools: Arc<[Arc<ToolDef>]>,
    calls: AtomicUsize,
}
impl HostTools {
    fn new() -> Self {
        Self {
            tools: vec![Arc::new(
                ToolDef::new(
                    HIDDEN,
                    "Deferred branch control",
                    json!({"type":"object","properties":{},"additionalProperties":false}),
                )
                .with_provenance(Self::provenance()),
            )]
            .into(),
            calls: AtomicUsize::new(0),
        }
    }
    fn provenance() -> ToolProvenance {
        ToolProvenance {
            kind: ToolSourceKind::Callback,
            source_id: "branch-control-host".into(),
            artifact: None,
        }
    }
}
#[async_trait]
impl AgentToolDispatcher for HostTools {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        self.tools.clone()
    }
    fn tool_catalog_capabilities(&self) -> ToolCatalogCapabilities {
        ToolCatalogCapabilities {
            exact_catalog: true,
            may_require_catalog_control_plane: false,
        }
    }
    fn tool_catalog(&self) -> Arc<[ToolCatalogEntry]> {
        self.tools
            .iter()
            .map(|tool| ToolCatalogEntry::session_deferred(tool.clone(), true, Self::provenance()))
            .collect::<Vec<_>>()
            .into()
    }
    async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
        assert_eq!(call.name, HIDDEN);
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(ToolResult::new(call.id.to_string(), "host executed once".into(), false).into())
    }
}

struct ObservedRequest {
    tools: Vec<String>,
    messages: Vec<Message>,
}
#[derive(Default)]
struct ProbeClient {
    requests: Mutex<Vec<ObservedRequest>>,
}
#[async_trait]
impl LlmClient for ProbeClient {
    fn project_replay_messages(&self, messages: &[Message]) -> Result<Vec<Message>, LlmError> {
        Ok(messages.to_vec())
    }
    fn stream<'a>(&'a self, request: &'a LlmRequest) -> meerkat_client::types::LlmStream<'a> {
        let step = {
            let mut observed = self.requests.lock().unwrap();
            let step = observed.len();
            observed.push(ObservedRequest {
                tools: request
                    .tools
                    .iter()
                    .map(|tool| tool.name.to_string())
                    .collect(),
                messages: request.messages.clone(),
            });
            step
        };
        let mut events = Vec::new();
        let stop = if step % 4 == 3 {
            events.push(Ok(LlmEvent::TextDelta {
                delta: "completed".into(),
                meta: None,
            }));
            StopReason::EndTurn
        } else {
            let load = step % 4 == 1;
            events.push(Ok(LlmEvent::ToolCallComplete {
                id: format!("branch-probe-{step}"),
                name: if load { "tool_catalog_load" } else { HIDDEN }.into(),
                args: if load {
                    json!({"names":[HIDDEN]})
                } else {
                    json!({})
                },
                meta: None,
            }));
            StopReason::ToolUse
        };
        events.push(Ok(LlmEvent::UsageUpdate {
            usage: meerkat_core::TurnUsage::host_declared(
                Provider::OpenAI,
                &request.model,
                Usage::default(),
            ),
        }));
        events.push(Ok(LlmEvent::Done {
            outcome: LlmDoneOutcome::success(stop),
        }));
        Box::pin(futures::stream::iter(events))
    }
    fn provider(&self) -> Provider {
        Provider::OpenAI
    }
    async fn health_check(&self) -> Result<(), LlmError> {
        Ok(())
    }
}

struct CeilingMintTools(Arc<[Arc<ToolDef>]>);
#[async_trait]
impl AgentToolDispatcher for CeilingMintTools {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        self.0.clone()
    }
    async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
        Err(ToolError::not_found(call.name))
    }
}
struct CaptureCeilingAuthority(Arc<Mutex<Option<meerkat_core::service::MobToolSnapshotContext>>>);
#[async_trait]
impl meerkat_core::service::MobToolsFactory for CaptureCeilingAuthority {
    async fn build_mob_tools(
        &self,
        args: meerkat_core::service::MobToolsBuildArgs,
    ) -> Result<Arc<dyn AgentToolDispatcher>, Box<dyn std::error::Error + Send + Sync>> {
        *self.0.lock().unwrap() = Some(args.snapshot_context);
        Ok(Arc::new(CeilingMintTools(Arc::from([]))))
    }
}
async fn source_deny_ceiling(host: &HostTools) -> meerkat_core::InheritedToolVisibilityAuthority {
    let captured = Arc::new(Mutex::new(None));
    let mob_factory = Arc::new(CaptureCeilingAuthority(captured.clone()));
    let state = tempfile::tempdir().unwrap();
    let factory = AgentFactory::new(state.path())
        .builtins(false)
        .mob(true)
        .mob_tools_factory(mob_factory.clone());
    let mut build = AgentBuildConfig::new(MODEL);
    build.provider = Some(Provider::OpenAI);
    build.llm_client_override = Some(Arc::new(ProbeClient::default()));
    build.override_mob = meerkat_core::ToolCategoryOverride::Enable;
    build.mob_tool_authority_context = Some(
        meerkat_runtime::mob_operator_authority::create_only_mob_operator_authority().unwrap(),
    );
    build.mob_tools = Some(mob_factory);
    build.tool_dispatcher_override = Some(Arc::new(CeilingMintTools(host.tools())));
    let _parent = factory
        .build_agent(build, &Config::default())
        .await
        .unwrap();
    let context = captured.lock().unwrap().take().unwrap();
    let meerkat_core::service::MobToolSnapshotContext::ParentOwned(authority) = context else {
        panic!("real parent authority required")
    };
    authority
        .authorize_inherited_tool_visibility(meerkat_core::tool_scope::ToolFilter::Deny(
            [HIDDEN.to_string()].into_iter().collect(),
        ))
        .unwrap()
}

struct Rig {
    runtime: Arc<SessionRuntime>,
    router: MethodRouter,
    client: Arc<ProbeClient>,
    host: Arc<HostTools>,
    _temp: tempfile::TempDir,
}
impl Rig {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let factory = AgentFactory::new(temp.path().join("sessions"))
            .builtins(false)
            .mob(false);
        let mut config = Config::default();
        config.agent.model = MODEL.into();
        let store: Arc<dyn meerkat::SessionStore> = Arc::new(meerkat::MemoryStore::new());
        let runtime = SessionRuntime::new(
            factory,
            config.clone(),
            10,
            meerkat::PersistenceBundle::new(
                store,
                Arc::new(meerkat_runtime::InMemoryRuntimeStore::new()),
                Arc::new(meerkat_store::MemoryBlobStore::new()),
            )
            .unwrap(),
            NotificationSink::noop(),
        )
        .unwrap();
        let config_store: Arc<dyn meerkat_core::ConfigStore> =
            Arc::new(MemoryConfigStore::new(config, meerkat_models::canonical()));
        let client = Arc::new(ProbeClient::default());
        runtime.set_default_llm_client(Some(client.clone()));
        runtime.set_config_runtime(Arc::new(ConfigRuntime::new(
            config_store.clone(),
            temp.path().join("config_state.json"),
        )));
        let runtime = Arc::new(runtime);
        let router =
            MethodRouter::new(runtime.clone(), config_store, NotificationSink::noop()).unwrap();
        Self {
            runtime,
            router,
            client,
            host: Arc::new(HostTools::new()),
            _temp: temp,
        }
    }
    fn build(&self) -> AgentBuildConfig {
        let mut build = AgentBuildConfig::new(MODEL);
        build.provider = Some(Provider::OpenAI);
        build.llm_client_override = Some(self.client.clone());
        build.external_tools = Some(self.host.clone());
        build.override_builtins = meerkat_core::ToolCategoryOverride::Disable;
        build.override_mob = meerkat_core::ToolCategoryOverride::Disable;
        build.override_shell = meerkat_core::ToolCategoryOverride::Disable;
        build.override_comms = meerkat_core::ToolCategoryOverride::Disable;
        build.override_memory = meerkat_core::ToolCategoryOverride::Disable;
        build.override_schedule = meerkat_core::ToolCategoryOverride::Disable;
        build.override_workgraph = meerkat_core::ToolCategoryOverride::Disable;
        build
    }
    async fn ok(&self, method: &str, params: Value) -> Value {
        let response = tokio::time::timeout(
            Duration::from_mins(1),
            self.router.dispatch(RpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(RpcId::Num(1)),
                method: method.into(),
                params: Some(serde_json::value::RawValue::from_string(params.to_string()).unwrap()),
            }),
        )
        .await
        .expect("bounded RPC completion")
        .unwrap();
        assert!(response.error.is_none(), "{method}: {:?}", response.error);
        serde_json::from_str(response.result.as_ref().unwrap().get()).unwrap()
    }
    async fn persisted(&self, id: &SessionId) -> meerkat_core::Session {
        self.runtime
            .load_persisted_session(id)
            .await
            .unwrap()
            .unwrap()
    }
}
fn result_text(request: &ObservedRequest, step: usize) -> String {
    let id = format!("branch-probe-{step}");
    request
        .messages
        .iter()
        .filter_map(|message| match message {
            Message::ToolResults { results, .. } => Some(results),
            _ => None,
        })
        .flatten()
        .find(|result| result.tool_use_id == id)
        .expect("real tool result")
        .text_content()
}
fn bound(state: &meerkat_core::SessionToolVisibilityState) -> Value {
    json!({"filter":state.inherited_base_filter,"witnesses":state.filter_witnesses})
}
async fn branch_contract(method: &str) {
    let rig = Rig::new();
    let ceiling = source_deny_ceiling(&rig.host).await;
    let expected = json!({"filter":ceiling.filter(),"witnesses":ceiling.witnesses()});
    let mut source_build = rig.build();
    source_build.initial_tool_visibility_state = Some(ceiling);
    let source_id = rig
        .runtime
        .create_or_resume_session_without_turn(source_build, None, None, Default::default())
        .await
        .unwrap();
    let generation_zero = rig.persisted(&source_id).await;
    assert_eq!(
        bound(
            &generation_zero
                .try_tool_visibility_state()
                .unwrap()
                .unwrap()
        ),
        expected
    );
    assert!(
        generation_zero
            .session_metadata()
            .unwrap()
            .mob_member_binding
            .is_none(),
        "generic RPC source is standalone"
    );
    rig.ok(
        "turn/start",
        json!({"session_id":source_id,"prompt":"try the hidden tool, load it, and retry"}),
    )
    .await;
    assert_eq!(
        rig.host.calls.load(Ordering::SeqCst),
        0,
        "source bound is enforced"
    );
    {
        let requests = rig.client.requests.lock().unwrap();
        assert_eq!(requests.len(), 4);
        assert!(
            requests
                .iter()
                .all(|request| !request.tools.iter().any(|name| name == HIDDEN)),
            "source never offers its ceiling-denied tool"
        );
        assert!(result_text(&requests[3], 0).contains("access_denied"));
        assert!(result_text(&requests[3], 1).contains("not_filterable"));
        assert!(result_text(&requests[3], 2).contains("access_denied"));
    }
    let source_before = rig.persisted(&source_id).await;
    let source_visibility = source_before.try_tool_visibility_state().unwrap().unwrap();
    let mut params = json!({"session_id":source_id,"message_index":source_before.messages().len(),"running_behavior":"reject"});
    if method == "session/fork_replace" {
        params["message_index"] = json!(1);
        params["replacement"] = json!({"type":"message","message":{"role":"user","content":"edited standalone branch"}});
    }
    let forked = rig.ok(method, params.clone()).await;
    assert_eq!(forked["source_session_id"], source_id.to_string());
    let child_id: SessionId = serde_json::from_value(forked["session_id"].clone()).unwrap();
    assert_ne!(source_id, child_id);
    // This read is before ANY child build: the fork's own atomic document must carry the bound.
    let child_committed = rig.persisted(&child_id).await;
    let committed_bound = child_committed
        .try_tool_visibility_state()
        .unwrap()
        .as_ref()
        .map(bound);
    assert!(rig.build().initial_tool_visibility_state.is_none());
    rig.runtime
        .create_or_resume_session_without_turn(
            rig.build(),
            Some(child_id.clone()),
            None,
            Default::default(),
        )
        .await
        .unwrap();
    let first_build_bound = rig
        .persisted(&child_id)
        .await
        .try_tool_visibility_state()
        .unwrap()
        .as_ref()
        .map(bound);
    rig.ok(
        "turn/start",
        json!({"session_id":child_id,"prompt":"try the hidden tool, load it, and retry"}),
    )
    .await;
    let source_after = rig.persisted(&source_id).await;
    let child_after = rig.persisted(&child_id).await;
    let effects = rig.host.calls.load(Ordering::SeqCst);
    rig.runtime.shutdown().await;
    let requests = rig.client.requests.lock().unwrap();
    assert_eq!(requests.len(), 8);
    let first_hidden = requests[4].tools.iter().any(|name| name == HIDDEN);
    let child_results = [
        result_text(&requests[7], 4),
        result_text(&requests[7], 5),
        result_text(&requests[7], 6),
    ];
    println!(
        "RPC_BRANCH_RECEIPT {}",
        json!({"method":method,"request":params,"source_standalone":true,"source_bound":expected,"committed_child_bound":committed_bound,"first_build_bound":first_build_bound,"first_child_hidden_present":first_hidden,"child_results":child_results,"host_effects":effects})
    );
    assert_eq!(
        serde_json::to_value(source_after.try_tool_visibility_state().unwrap().unwrap()).unwrap(),
        serde_json::to_value(source_visibility).unwrap(),
        "fork cannot mutate source visibility"
    );
    assert!(!first_hidden, "hidden tool absent from first child request");
    assert_eq!(
        effects, 0,
        "forked child must not execute a tool its source ceiling denies"
    );
    assert!(child_results[0].contains("access_denied"));
    assert!(child_results[1].contains("not_filterable"));
    assert!(child_results[2].contains("access_denied"));
    assert_eq!(
        committed_bound,
        Some(expected.clone()),
        "fork commit owns bound before first build"
    );
    assert_eq!(
        first_build_bound,
        Some(expected.clone()),
        "real owner restore preserves standalone writer's bound and witnesses"
    );
    assert_eq!(
        bound(&child_after.try_tool_visibility_state().unwrap().unwrap()),
        expected
    );
}
#[tokio::test]
async fn rpc_fork_at_preserves_standalone_source_ceiling() {
    branch_contract("session/fork_at").await;
}
#[tokio::test]
async fn rpc_fork_replace_preserves_standalone_source_ceiling() {
    branch_contract("session/fork_replace").await;
}
