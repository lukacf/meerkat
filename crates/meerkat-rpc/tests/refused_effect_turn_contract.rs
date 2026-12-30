//! Tests what a JSON-RPC caller gets when a turn fails after its tool round
//! ran: the answer, the session's next turn, the stored history, and the
//! stored end of the turn's input.
//! Real RPC controls over the method router; the failing tool is the host's
//! own, mounted in process.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use async_trait::async_trait;
use meerkat::{AgentBuildConfig, AgentFactory};
use meerkat_client::{LlmClient, LlmDoneOutcome, LlmError, LlmEvent, LlmRequest};
use meerkat_core::error::ToolError;
use meerkat_core::ops::ToolDispatchOutcome;
use meerkat_core::types::{StopReason, ToolCallView};
use meerkat_core::{
    AgentToolDispatcher, Config, ConfigRuntime, MemoryConfigStore, Message, Provider, SessionId,
    ToolDef, ToolProvenance, ToolResult, ToolSourceKind, Usage,
};
use meerkat_rpc::protocol::{RpcId, RpcRequest};
use meerkat_rpc::router::{MethodRouter, NotificationSink};
use meerkat_rpc::session_runtime::SessionRuntime;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const MODEL: &str = "gpt-5.5";
/// A host tool whose outcome carries a session effect the generated
/// authority refuses: a deferred request for a name no tool of the session
/// carries.
const ASKING: &str = "ask_for_a_ghost";
/// A host tool that answers and carries nothing.
const PLAIN: &str = "plain_lookup";
/// The prompt of a turn whose model calls [`ASKING`].
const ASK_PROMPT: &str = "ask for it";
/// The prompt of a turn whose model calls [`PLAIN`] and whose provider then
/// refuses the next request.
const LATER_FAILURE_PROMPT: &str = "look it up, then fail";

/// The host's tools. `asking_runs` counts the runs of [`ASKING`].
struct HostTools {
    asking_runs: Arc<AtomicUsize>,
}
#[async_trait]
impl AgentToolDispatcher for HostTools {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        [ASKING, PLAIN]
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
        let mut outcome: ToolDispatchOutcome =
            ToolResult::new(call.id.to_string(), "answered".into(), false).into();
        if call.name == ASKING {
            self.asking_runs.fetch_add(1, Ordering::SeqCst);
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
        }
        Ok(outcome)
    }
}

/// A scripted model keyed by the turn's prompt (the request's last user
/// message). For [`ASK_PROMPT`] it asks for [`ASKING`] whenever the request
/// carries no tool result after the prompt, so that a second run of the tool
/// would show. For [`LATER_FAILURE_PROMPT`] it is keyed by how many requests
/// the prompt has had.
#[derive(Default)]
struct ScriptedClient {
    asked: Mutex<HashMap<String, usize>>,
}
#[async_trait]
impl LlmClient for ScriptedClient {
    fn project_replay_messages(&self, messages: &[Message]) -> Result<Vec<Message>, LlmError> {
        Ok(messages.to_vec())
    }
    fn stream<'a>(&'a self, request: &'a LlmRequest) -> meerkat_client::types::LlmStream<'a> {
        let prompt = request
            .messages
            .iter()
            .rev()
            .find_map(|message| match message {
                Message::User(user) => Some(user.text_content()),
                _ => None,
            })
            .expect("a user prompt");
        let answered = request
            .messages
            .iter()
            .rev()
            .take_while(|message| !matches!(message, Message::User(_)))
            .any(|message| matches!(message, Message::ToolResults { .. }));
        let nth = {
            let mut asked = self.asked.lock().unwrap();
            let count = asked.entry(prompt.clone()).or_insert(0);
            *count += 1;
            *count
        };
        let call = |name: &str, id: &str| {
            Ok(LlmEvent::ToolCallComplete {
                id: id.into(),
                name: name.into(),
                args: json!({}),
                meta: None,
            })
        };
        let (first, stop) = if prompt.ends_with(ASK_PROMPT) && !answered {
            (call(ASKING, "ask"), StopReason::ToolUse)
        } else if prompt.ends_with(LATER_FAILURE_PROMPT) && nth == 1 {
            (call(PLAIN, "look"), StopReason::ToolUse)
        } else if prompt.ends_with(LATER_FAILURE_PROMPT) && nth == 2 {
            return Box::pin(futures::stream::iter(vec![Err(LlmError::InvalidRequest {
                message: "the scripted provider refuses this request".into(),
            })]));
        } else {
            (
                Ok(LlmEvent::TextDelta {
                    delta: "completed".into(),
                    meta: None,
                }),
                StopReason::EndTurn,
            )
        };
        Box::pin(futures::stream::iter(vec![
            first,
            Ok(LlmEvent::UsageUpdate {
                usage: meerkat_core::TurnUsage::host_declared(
                    Provider::OpenAI,
                    &request.model,
                    Usage::default(),
                ),
            }),
            Ok(LlmEvent::Done {
                outcome: LlmDoneOutcome::success(stop),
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

struct Rig {
    runtime: Arc<SessionRuntime>,
    router: MethodRouter,
    client: Arc<ScriptedClient>,
    /// The store the runtime keeps the session's inputs in.
    runtime_store: Arc<dyn meerkat_runtime::RuntimeStore>,
    /// How often [`ASKING`] ran.
    asking_runs: Arc<AtomicUsize>,
    _temp: tempfile::TempDir,
}
impl Rig {
    /// Over stores in memory.
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let store: Arc<dyn meerkat::SessionStore> = Arc::new(meerkat::MemoryStore::new());
        let persistence = meerkat::PersistenceBundle::new(
            store,
            Arc::new(meerkat_runtime::InMemoryRuntimeStore::new()),
            Arc::new(meerkat_store::MemoryBlobStore::new()),
        )
        .unwrap();
        Self::over(temp, persistence)
    }
    /// Over a realm on disk whose stores are of `backend`.
    async fn on_realm(backend: meerkat_store::RealmBackend) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let (_manifest, persistence) = meerkat::open_realm_persistence_in(
            &temp.path().join("realms"),
            "refused-effect",
            Some(backend),
            Some(meerkat_store::RealmOrigin::Explicit),
        )
        .await
        .expect("the realm's persistence opens");
        Self::over(temp, persistence)
    }
    fn over(temp: tempfile::TempDir, persistence: meerkat::PersistenceBundle) -> Self {
        let runtime_store = persistence.runtime_store();
        let factory = AgentFactory::new(temp.path().join("sessions"))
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
        let client = Arc::new(ScriptedClient::default());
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
            runtime_store,
            asking_runs: Arc::new(AtomicUsize::new(0)),
            _temp: temp,
        }
    }
    fn build(&self) -> AgentBuildConfig {
        let mut build = AgentBuildConfig::new(MODEL);
        build.provider = Some(Provider::OpenAI);
        build.llm_client_override = Some(self.client.clone());
        build.external_tools = Some(Arc::new(HostTools {
            asking_runs: self.asking_runs.clone(),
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
    /// A session with a live registration and no turn yet.
    async fn session(&self) -> SessionId {
        self.runtime
            .create_or_resume_session_without_turn(self.build(), None, None, Default::default())
            .await
            .unwrap()
    }
    async fn call(&self, method: &str, params: Value) -> Answer {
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
    async fn turn(&self, session: &SessionId, prompt: &str) -> Answer {
        self.call("turn/start", json!({"session_id":session,"prompt":prompt}))
            .await
    }
    /// The stored session, or none when the store holds none under the id.
    async fn persisted(&self, id: &SessionId) -> Option<meerkat_core::Session> {
        self.runtime.load_persisted_session(id).await.ok().flatten()
    }
    /// Each stored input of the session: its phase and its count of attempts.
    async fn stored_inputs(&self, id: &SessionId) -> Vec<Value> {
        self.runtime_store
            .load_input_states(&meerkat_runtime::LogicalRuntimeId::for_session(id))
            .await
            .expect("the store serves the session's inputs")
            .iter()
            .map(|row| match row {
                meerkat_runtime::InputStateRow::Decoded(stored) => json!({
                    "phase": format!("{:?}", stored.seed.phase),
                    "attempts": stored.seed.attempt_count,
                }),
                _ => json!("a row that does not decode"),
            })
            .collect()
    }
}

/// A turn's answer as a caller reads it: its text, or its error code.
fn turn_answer(answer: &Answer) -> Value {
    match (&answer.error, &answer.result) {
        (Some(error), _) => json!({"error_code":error["code"]}),
        (None, Some(result)) => json!({"text":result["text"]}),
        (None, None) => Value::Null,
    }
}

/// What a stored session holds of the turn that `prompt` started: whether
/// the prompt is there, the tool calls of the turn and the results of the
/// turn.
fn stored_turn(session: &meerkat_core::Session, prompt: &str) -> Value {
    let mut within = false;
    let mut found = false;
    let mut calls = Vec::new();
    let mut results = Vec::new();
    for message in session.messages() {
        match message {
            Message::User(user) => {
                within = user.text_content().ends_with(prompt);
                found |= within;
            }
            Message::BlockAssistant(assistant) if within => {
                calls.extend(assistant.tool_calls().map(|call| call.id.to_string()));
            }
            Message::ToolResults { results: sent, .. } if within => {
                results.extend(sent.iter().map(|result| result.tool_use_id.clone()));
            }
            _ => {}
        }
    }
    json!({"prompt":found,"calls":calls,"results":results})
}

/// What a caller observes of a turn that fails and of the session after it,
/// as one value: the failed turn's answer (code and typed turn error), the
/// answer of the session's next turn, and what the stored session holds of
/// the failed turn. The runtime is shut down afterwards.
async fn failed_turn_facts(rig: &Rig, session: &SessionId, prompt: &str) -> Value {
    let failed = rig.turn(session, prompt).await;
    let next = rig.turn(session, "go on").await;
    let stored = rig.persisted(session).await;
    rig.runtime.shutdown().await;
    let error = failed.error.unwrap_or(Value::Null);
    let message = error["message"].as_str().unwrap_or_default();
    json!({
        "failed_turn": {
            "code": error["code"],
            "kind": error["data"]["error"]["kind"],
            "outcome": error["data"]["error"]["outcome"],
            "terminal": error["data"]["error"]["terminal"],
            "message_names_the_refused_effect":
                message.contains("failed to record requested deferred tool authorities"),
            "message_begins_turn_abandoned_agent_error":
                message.starts_with("turn abandoned: agent error: "),
        },
        "next_turn": turn_answer(&next),
        "stored_turn": stored.as_ref().map(|session| stored_turn(session, prompt)),
    })
}

/// A turn whose tool call carries a session effect the authority refuses is
/// a failed turn like any other: the caller is answered the internal error
/// code with the typed turn error of a fatal failure; the session serves
/// its next turn; and the session keeps the failed turn, its prompt, the
/// model's call and the call's result, since the call ran and was answered.
fn a_refused_effect_as_a_failed_turn() -> Value {
    json!({
        "failed_turn": {
            "code": -32603,
            "kind": "fatal_failure",
            "outcome": "failed",
            "terminal": true,
            "message_names_the_refused_effect": true,
            "message_begins_turn_abandoned_agent_error": false,
        },
        "next_turn": {"text":"completed"},
        "stored_turn": {"prompt":true,"calls":["ask"],"results":["ask"]},
    })
}

/// On a session that finished a turn before.
#[tokio::test]
async fn rpc_turn_failed_on_a_refused_effect_is_a_failed_turn_and_the_session_keeps_it() {
    let rig = Rig::new();
    let session = rig.session().await;
    let first = rig.turn(&session, "warm up").await;
    assert!(first.error.is_none(), "the first turn completes: {first:?}");
    assert_eq!(
        failed_turn_facts(&rig, &session, ASK_PROMPT).await,
        a_refused_effect_as_a_failed_turn()
    );
}

/// On a session with a live registration whose first turn it is. A session
/// whose registration is made by its first turn (a create with a deferred
/// first turn) is not held here: the host's own tool cannot be mounted on
/// such a session from this file.
#[tokio::test]
async fn rpc_first_turn_failed_on_a_refused_effect_is_a_failed_turn_and_the_session_keeps_it() {
    let rig = Rig::new();
    let session = rig.session().await;
    assert_eq!(
        failed_turn_facts(&rig, &session, ASK_PROMPT).await,
        a_refused_effect_as_a_failed_turn()
    );
}

/// The control beside the refused effect: a turn that fails for another
/// reason after its tool round ran (the provider refuses the turn's second
/// request). The session keeps that turn too, its prompt, the call and the
/// call's result, and serves its next turn. This is what the rows above
/// hold a refused effect to.
#[tokio::test]
async fn rpc_turn_failed_at_a_later_model_call_keeps_its_prompt_call_and_result() {
    let rig = Rig::new();
    let session = rig.session().await;
    let first = rig.turn(&session, "warm up").await;
    assert!(first.error.is_none(), "the first turn completes: {first:?}");
    let facts = failed_turn_facts(&rig, &session, LATER_FAILURE_PROMPT).await;
    assert_eq!(
        json!({
            "outcome": facts["failed_turn"]["outcome"],
            "terminal": facts["failed_turn"]["terminal"],
            "next_turn": facts["next_turn"],
            "stored_turn": facts["stored_turn"],
        }),
        json!({
            "outcome": "failed",
            "terminal": true,
            "next_turn": {"text":"completed"},
            "stored_turn": {"prompt":true,"calls":["look"],"results":["look"]},
        }),
        "a turn that fails at a later model call: {facts}"
    );
}

/// What the store holds of a turn that failed on a refused effect after its
/// tool round ran, through the runtime on a realm whose stores are of
/// `backend`, as one value: the failed turn's code and kind; the session's
/// stored inputs and the runs of the tool after the failed turn; the answer
/// of a later prompt; the same two after it; and what the stored session
/// holds of the failed turn. The two answers are printed whole, so a run
/// that fails shows what the caller was told. The runtime is shut down
/// afterwards.
async fn stored_end_facts(backend: meerkat_store::RealmBackend) -> Value {
    let rig = Rig::on_realm(backend).await;
    let session = rig.session().await;
    let failed = rig.turn(&session, ASK_PROMPT).await;
    eprintln!("the turn whose effect is refused, on {backend:?}: {failed:?}");
    let inputs_after_the_failed_turn = rig.stored_inputs(&session).await;
    let runs_after_the_failed_turn = rig.asking_runs.load(Ordering::SeqCst);
    let next = rig.turn(&session, "go on").await;
    eprintln!("the next turn, on {backend:?}: {next:?}");
    let inputs_after_the_next_turn = rig.stored_inputs(&session).await;
    let runs_after_the_next_turn = rig.asking_runs.load(Ordering::SeqCst);
    let stored = rig.persisted(&session).await;
    rig.runtime.shutdown().await;
    let error = failed.error.unwrap_or(Value::Null);
    json!({
        "failed_turn": {
            "code": error["code"],
            "kind": error["data"]["error"]["kind"],
        },
        "after_the_failed_turn": {
            "inputs": inputs_after_the_failed_turn,
            "tool_runs": runs_after_the_failed_turn,
        },
        "next_turn": turn_answer(&next),
        "after_the_next_turn": {
            "inputs": inputs_after_the_next_turn,
            "tool_runs": runs_after_the_next_turn,
        },
        "stored_turn": stored.as_ref().map(|session| stored_turn(session, ASK_PROMPT)),
    })
}

/// The stored end of a turn that failed on a refused effect: its input is
/// consumed with the failed turn, and the tool ran once. A later prompt
/// completes and is consumed in its own turn, and the tool still ran once.
/// The stored session keeps the failed turn, its prompt, the model's call
/// and the call's result.
fn a_failed_turn_consumed_once() -> Value {
    json!({
        "failed_turn": {"code": -32603, "kind": "fatal_failure"},
        "after_the_failed_turn": {
            "inputs": [{"phase":"Consumed","attempts":1}],
            "tool_runs": 1,
        },
        "next_turn": {"text":"completed"},
        "after_the_next_turn": {
            "inputs": [
                {"phase":"Consumed","attempts":1},
                {"phase":"Consumed","attempts":1},
            ],
            "tool_runs": 1,
        },
        "stored_turn": {"prompt":true,"calls":["ask"],"results":["ask"]},
    })
}

/// On a JSONL realm, whose sessions are stored whole.
#[tokio::test]
async fn rpc_turn_failed_on_a_refused_effect_is_consumed_once_on_a_jsonl_realm() {
    assert_eq!(
        stored_end_facts(meerkat_store::RealmBackend::Jsonl).await,
        a_failed_turn_consumed_once()
    );
}

/// On a SQLite realm, whose sessions are stored by their head.
#[tokio::test]
async fn rpc_turn_failed_on_a_refused_effect_is_consumed_once_on_a_sqlite_realm() {
    assert_eq!(
        stored_end_facts(meerkat_store::RealmBackend::Sqlite).await,
        a_failed_turn_consumed_once()
    );
}
