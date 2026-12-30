//! Tests what the model is told about its tools when a host is started again
//! and one of its tools joins after the session's agent was built.
//! Real RPC controls over the method router, on a realm on disk; the host's
//! tools are mounted in process, and the scripted model records what each
//! request holds.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use async_trait::async_trait;
use meerkat::{AgentBuildConfig, AgentFactory};
use meerkat_client::{LlmClient, LlmDoneOutcome, LlmError, LlmEvent, LlmRequest};
use meerkat_core::error::ToolError;
use meerkat_core::ops::ToolDispatchOutcome;
use meerkat_core::types::{StopReason, ToolCallView};
use meerkat_core::{
    AgentToolDispatcher, Config, ConfigRuntime, MemoryConfigStore, Message, Provider, SessionId,
    SystemNoticeKind, ToolDef, ToolResult, Usage,
};
use meerkat_rpc::protocol::{RpcId, RpcRequest};
use meerkat_rpc::router::{MethodRouter, NotificationSink};
use meerkat_rpc::session_runtime::SessionRuntime;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const MODEL: &str = "gpt-5.5";
/// The statement a tool-scope notice makes to the model.
const STATEMENT: &str = "Tool configuration changed";

/// The host's tools: `kept` from the start, and `late` once it has joined,
/// as the tools of a server that is still connecting join a host's list.
struct LateHostTools {
    joined: Arc<AtomicBool>,
}
#[async_trait]
impl AgentToolDispatcher for LateHostTools {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        let names: &[&str] = if self.joined.load(Ordering::SeqCst) {
            &["kept", "late"]
        } else {
            &["kept"]
        };
        names
            .iter()
            .map(|name| {
                Arc::new(ToolDef::new(
                    *name,
                    "fixture",
                    json!({"type":"object","properties":{},"additionalProperties":false}),
                ))
            })
            .collect::<Vec<_>>()
            .into()
    }
    async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
        Ok(ToolResult::new(call.id.to_string(), "answered".into(), false).into())
    }
}

/// A scripted model that ends every turn at once. For each request it
/// records the tools the request offers and, for each tool-scope notice in
/// it, how often the text a provider sends of the notice makes
/// [`STATEMENT`].
#[derive(Default)]
struct RecordingClient {
    requests: Mutex<Vec<Value>>,
}
impl RecordingClient {
    fn requests(&self) -> Value {
        Value::Array(self.requests.lock().unwrap().clone())
    }
}
#[async_trait]
impl LlmClient for RecordingClient {
    fn project_replay_messages(&self, messages: &[Message]) -> Result<Vec<Message>, LlmError> {
        Ok(messages.to_vec())
    }
    fn stream<'a>(&'a self, request: &'a LlmRequest) -> meerkat_client::types::LlmStream<'a> {
        // The host's own tools among the offered ones. The tools every
        // session is given are not this row's subject.
        let mut tools: Vec<String> = request
            .tools
            .iter()
            .map(|tool| tool.name.to_string())
            .filter(|name| name == "kept" || name == "late")
            .collect();
        tools.sort();
        let statements: Vec<usize> = request
            .messages
            .iter()
            .filter_map(|message| match message {
                Message::SystemNotice(notice) if notice.kind == SystemNoticeKind::ToolScope => {
                    Some(notice.model_projection_text().matches(STATEMENT).count())
                }
                _ => None,
            })
            .collect();
        self.requests
            .lock()
            .unwrap()
            .push(json!({"tools": tools, "tool_scope_notices": statements}));
        Box::pin(futures::stream::iter(vec![
            Ok(LlmEvent::TextDelta {
                delta: "completed".into(),
                meta: None,
            }),
            Ok(LlmEvent::UsageUpdate {
                usage: meerkat_core::TurnUsage::host_declared(
                    Provider::OpenAI,
                    &request.model,
                    Usage::default(),
                ),
            }),
            Ok(LlmEvent::Done {
                outcome: LlmDoneOutcome::success(StopReason::EndTurn),
            }),
        ]))
    }
    fn provider(&self) -> Provider {
        Provider::OpenAI
    }
    async fn health_check(&self) -> Result<(), LlmError> {
        Ok(())
    }
}

/// One answer of the router: its result, or its error as the wire carries it.
#[derive(Debug)]
struct Answer {
    result: Option<Value>,
    error: Option<Value>,
}

/// One host over the realm under a root that outlives it: a host that is
/// started again opens the same realm a second time.
struct Rig {
    runtime: Arc<SessionRuntime>,
    router: MethodRouter,
    client: Arc<RecordingClient>,
    /// Whether the host's second tool has joined.
    joined: Arc<AtomicBool>,
}
impl Rig {
    async fn on_realm_at(root: &std::path::Path, joined: Arc<AtomicBool>) -> Self {
        let (_manifest, persistence) = meerkat::open_realm_persistence_in(
            &root.join("realms"),
            "tool-scope-notice",
            Some(meerkat_store::RealmBackend::Jsonl),
            Some(meerkat_store::RealmOrigin::Explicit),
        )
        .await
        .expect("the realm's persistence opens");
        let factory = AgentFactory::new(root.join("sessions"))
            .builtins(false)
            .mob(false);
        let mut config = Config::default();
        config.agent.model = MODEL.into();
        let runtime = SessionRuntime::new(
            factory,
            config.clone(),
            10,
            persistence,
            NotificationSink::noop(),
        )
        .unwrap();
        let config_store: Arc<dyn meerkat_core::ConfigStore> =
            Arc::new(MemoryConfigStore::new(config, meerkat_models::canonical()));
        let client = Arc::new(RecordingClient::default());
        runtime.set_default_llm_client(Some(client.clone()));
        runtime.set_config_runtime(Arc::new(ConfigRuntime::new(
            config_store.clone(),
            root.join("config_state.json"),
        )));
        let runtime = Arc::new(runtime);
        let router =
            MethodRouter::new(runtime.clone(), config_store, NotificationSink::noop()).unwrap();
        Self {
            runtime,
            router,
            client,
            joined,
        }
    }
    fn build(&self) -> AgentBuildConfig {
        let mut build = AgentBuildConfig::new(MODEL);
        build.provider = Some(Provider::OpenAI);
        build.llm_client_override = Some(self.client.clone());
        build.external_tools = Some(Arc::new(LateHostTools {
            joined: self.joined.clone(),
        }));
        build.override_builtins = meerkat_core::ToolCategoryOverride::Disable;
        build.override_mob = meerkat_core::ToolCategoryOverride::Disable;
        build.override_shell = meerkat_core::ToolCategoryOverride::Disable;
        build.override_comms = meerkat_core::ToolCategoryOverride::Disable;
        build.override_memory = meerkat_core::ToolCategoryOverride::Disable;
        build.override_schedule = meerkat_core::ToolCategoryOverride::Disable;
        build.override_workgraph = meerkat_core::ToolCategoryOverride::Disable;
        build
    }
    /// The session with a live registration and its agent built, and no turn
    /// of this host yet: a new session, or the stored one under `resume`.
    async fn session(&self, resume: Option<SessionId>) -> SessionId {
        self.runtime
            .create_or_resume_session_without_turn(self.build(), resume, None, Default::default())
            .await
            .unwrap()
    }
    async fn turn(&self, session: &SessionId, prompt: &str) -> Answer {
        let response = tokio::time::timeout(
            Duration::from_mins(1),
            self.router.dispatch(RpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(RpcId::Num(1)),
                method: "turn/start".into(),
                params: Some(
                    serde_json::value::RawValue::from_string(
                        json!({"session_id":session,"prompt":prompt}).to_string(),
                    )
                    .unwrap(),
                ),
            }),
        )
        .await
        .expect("bounded RPC completion")
        .unwrap();
        Answer {
            result: response
                .result
                .as_ref()
                .map(|result| serde_json::from_str(result.get()).unwrap()),
            error: response
                .error
                .as_ref()
                .map(|error| serde_json::to_value(error).unwrap()),
        }
    }
}

/// A host is started again over the realm that holds a session, and resumes
/// it. It builds the session's agent while one of its tools has not joined,
/// and the tool joins before the session's next turn. The request of that
/// turn offers both tools and carries no notice of a change: the agent that
/// was built again has offered the model no tool list before this request,
/// so the model meets its tools in the request itself.
#[tokio::test]
async fn rpc_resumed_session_is_not_told_that_a_tool_joined_before_its_first_request() {
    let root = tempfile::tempdir().unwrap();
    let first = Rig::on_realm_at(root.path(), Arc::new(AtomicBool::new(false))).await;
    let session = first.session(None).await;
    let warm = first.turn(&session, "warm up").await;
    assert!(
        warm.error.is_none() && warm.result.is_some(),
        "the first host's turn completes: {warm:?}"
    );
    assert_eq!(
        first.client.requests(),
        json!([{"tools":["kept"],"tool_scope_notices":[]}]),
        "the first host offers its one tool and tells nothing"
    );
    first.runtime.shutdown().await;
    drop(first);

    let second = Rig::on_realm_at(root.path(), Arc::new(AtomicBool::new(false))).await;
    assert_eq!(
        second.session(Some(session.clone())).await,
        session,
        "the second host resumes the stored session"
    );
    second.joined.store(true, Ordering::SeqCst);
    let turn = second.turn(&session, "after the resume").await;
    assert!(
        turn.error.is_none() && turn.result.is_some(),
        "the resumed session's turn completes: {turn:?}"
    );
    assert_eq!(
        second.client.requests(),
        json!([{"tools":["kept","late"],"tool_scope_notices":[]}]),
        "the resumed session's request offers both tools and carries no notice"
    );
    second.runtime.shutdown().await;
}
