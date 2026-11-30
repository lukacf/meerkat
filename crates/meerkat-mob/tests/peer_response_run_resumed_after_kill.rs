//! A member's run that a peer's terminal response started, resumed after
//! its process was killed at a committed round, over the built-in SQLite
//! realm.
//!
//! Two autonomous-host members of one mob over the persistent session
//! service. The requester's scripted model lists its peers and sends a typed
//! request over comms; the responder's scripted model answers
//! `send_response` with a completed status and a result. The requester's
//! runtime admits that terminal response and starts a run for it: the run
//! makes one call of a counting tool, commits the round and holds at its
//! next model call. There the first incarnation, a child process (this test
//! binary again), is killed with SIGKILL.
//!
//! A second incarnation reopens the mob over the same files. It must resume
//! the response's run from its committed round: the model is asked once
//! more and the run completes, the response is consumed, its notice stands
//! once in the requester's transcript, and the counting tool ran once across
//! the kill.

#![cfg(all(
    feature = "runtime-adapter",
    any(target_os = "linux", target_os = "macos")
))]
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::disallowed_methods
)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use meerkat::{AgentFactory, Config, FactoryAgentBuilder, PersistentSessionService};
use meerkat_client::{LlmClient, LlmDoneOutcome, LlmError, LlmEvent, LlmRequest};
use meerkat_core::lifecycle::{InputId, RunId};
use meerkat_core::types::{SessionId, ToolCallView, ToolDef, ToolResult};
use meerkat_core::{AssistantBlock, Message};
use meerkat_mob::{
    AgentIdentity, MobBuilder, MobDefinition, MobHandle, MobId, MobRuntimeMode, MobStorage,
    Profile, ProfileBinding, ProfileName, SpawnMemberSpec, ToolConfig,
};
use meerkat_runtime::completion::CompletionOutcome;
use meerkat_runtime::store::InputStateRow;
use meerkat_runtime::{
    Input, InputTerminalOutcome, LogicalRuntimeId, MeerkatMachine, PromptInput,
    RuntimeSessionPersistenceProfile, RuntimeStore,
};

const STEP: Duration = Duration::from_mins(1);
const ANSWER_BOUND: Duration = Duration::from_secs(40);
/// The first incarnation's root, set only in the child process.
const ROOT_ENV: &str = "MEERKAT_PEER_RESPONSE_RESUME_ROOT";
/// The child incarnation's libtest path.
const CHILD_TEST: &str = "peer_response_run_child_incarnation";
const ASK_MARKER: &str = "ASK_PEER";
const REPLY_MARKER: &str = "Reply with send_response with arguments ";
/// The token the responder's result carries: it marks the response's notice
/// in the requester's transcript.
const TOKEN: &str = "birch seventeen";
const PROBE_CALL: &str = "scripted-after-response";
const CONTINUED: &str = "continued after the restart";
const REQUESTER: &str = "requester-1";
const RESPONDER: &str = "responder-1";

/// One scripted model for both members of one incarnation. What it does is
/// decided by the request:
/// - a prompt carrying [`ASK_MARKER`] lists the peers and sends a request;
/// - a peer request is answered with `send_response`, completed, with a
///   result that carries [`TOKEN`];
/// - a request that ends with the response's notice calls the counting tool;
/// - a request that ends with that tool's result is the response's run at
///   its next model call: the first incarnation holds there for good, the
///   second answers [`CONTINUED`];
/// - everything else ends the turn.
struct ScriptedClient {
    after_restart: bool,
    /// Set when the response's run holds at its next model call.
    held: AtomicBool,
    /// How often a request ended with the response's notice: the response's
    /// content met the model as new content.
    response_notice_turns: AtomicUsize,
    /// How often the response's run was continued past its tool round.
    continued: AtomicUsize,
    notes: Mutex<Vec<String>>,
}

impl ScriptedClient {
    fn new(after_restart: bool) -> Arc<Self> {
        Arc::new(Self {
            after_restart,
            held: AtomicBool::new(false),
            response_notice_turns: AtomicUsize::new(0),
            continued: AtomicUsize::new(0),
            notes: Mutex::new(Vec::new()),
        })
    }

    fn note(&self, line: String) {
        self.notes.lock().unwrap().push(line);
    }

    fn notes(&self) -> String {
        self.notes.lock().unwrap().join("\n")
    }

    fn tool_call(
        request: &LlmRequest,
        id: &str,
        name: &str,
        args: serde_json::Value,
    ) -> Vec<LlmEvent> {
        vec![
            LlmEvent::ToolCallComplete {
                id: id.to_string(),
                name: name.to_string(),
                args,
                meta: None,
            },
            Self::usage(request),
            LlmEvent::Done {
                outcome: LlmDoneOutcome::success(meerkat_core::StopReason::ToolUse),
            },
        ]
    }

    fn text(request: &LlmRequest, text: &str) -> Vec<LlmEvent> {
        vec![
            LlmEvent::TextDelta {
                delta: text.to_string(),
                meta: None,
            },
            Self::usage(request),
            LlmEvent::Done {
                outcome: LlmDoneOutcome::success(meerkat_core::StopReason::EndTurn),
            },
        ]
    }

    fn usage(request: &LlmRequest) -> LlmEvent {
        LlmEvent::UsageUpdate {
            usage: meerkat_core::TurnUsage::host_declared(
                meerkat_core::Provider::OpenAI,
                &request.model,
                meerkat_core::Usage::default(),
            ),
        }
    }
}

/// The first `peer_id` string in `value`, preferring an object whose text
/// names `prefer`.
fn find_peer_id(value: &serde_json::Value, prefer: &str) -> Option<String> {
    fn walk(
        value: &serde_json::Value,
        prefer: &str,
        preferred: &mut Option<String>,
        any: &mut Option<String>,
    ) {
        match value {
            serde_json::Value::Object(map) => {
                if let Some(serde_json::Value::String(peer_id)) = map.get("peer_id") {
                    if any.is_none() {
                        *any = Some(peer_id.clone());
                    }
                    if preferred.is_none() && value.to_string().contains(prefer) {
                        *preferred = Some(peer_id.clone());
                    }
                }
                for child in map.values() {
                    walk(child, prefer, preferred, any);
                }
            }
            serde_json::Value::Array(items) => {
                for child in items {
                    walk(child, prefer, preferred, any);
                }
            }
            _ => {}
        }
    }
    let mut preferred = None;
    let mut any = None;
    walk(value, prefer, &mut preferred, &mut any);
    preferred.or(any)
}

/// Every string leaf of `value`.
fn string_leaves(value: &serde_json::Value, out: &mut Vec<String>) {
    match value {
        serde_json::Value::String(text) => out.push(text.clone()),
        serde_json::Value::Array(items) => items.iter().for_each(|item| string_leaves(item, out)),
        serde_json::Value::Object(map) => map.values().for_each(|item| string_leaves(item, out)),
        _ => {}
    }
}

/// Whether any string leaf of `message` holds `needle`.
fn message_holds(message: &Message, needle: &str) -> bool {
    let Ok(value) = serde_json::to_value(message) else {
        return false;
    };
    let mut leaves = Vec::new();
    string_leaves(&value, &mut leaves);
    leaves.iter().any(|leaf| leaf.contains(needle))
}

/// The JSON object that starts at the first `{` of `text`.
fn leading_json_object(text: &str) -> Option<serde_json::Value> {
    let start = text.find('{')?;
    let mut stream =
        serde_json::Deserializer::from_str(&text[start..]).into_iter::<serde_json::Value>();
    stream.next()?.ok()
}

#[async_trait::async_trait]
impl LlmClient for ScriptedClient {
    fn project_replay_messages(&self, messages: &[Message]) -> Result<Vec<Message>, LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(
        &'a self,
        request: &'a LlmRequest,
    ) -> std::pin::Pin<Box<dyn futures::Stream<Item = Result<LlmEvent, LlmError>> + Send + 'a>>
    {
        // The newest text of any message that carries a peer request's reply
        // affordance, unless a reply was already sent after it. The request
        // is not rendered as a user message, so every string leaf is read.
        let mut unanswered_request: Option<String> = None;
        // The last user message, and the tool results that follow it.
        let mut last_user = String::new();
        let mut results_after: Vec<(String, String)> = Vec::new();
        for message in &request.messages {
            if let Message::ToolResults { results, .. } = message
                && results
                    .iter()
                    .any(|result| result.tool_use_id == "scripted-reply")
            {
                unanswered_request = None;
            }
            if let Ok(value) = serde_json::to_value(message) {
                let mut leaves = Vec::new();
                string_leaves(&value, &mut leaves);
                if let Some(text) = leaves.into_iter().find(|leaf| leaf.contains(REPLY_MARKER)) {
                    unanswered_request = Some(text);
                }
            }
            match message {
                Message::User(user) => {
                    last_user = user.text_content();
                    results_after.clear();
                }
                Message::ToolResults { results, .. } => {
                    for result in results {
                        results_after.push((result.tool_use_id.clone(), result.text_content()));
                    }
                }
                _ => {}
            }
        }
        let last = request.messages.last();
        let ends_with_the_probe_result = matches!(
            last,
            Some(Message::ToolResults { results, .. })
                if results.iter().any(|result| result.tool_use_id == PROBE_CALL)
        );
        let ends_with_the_response_notice = last.is_some_and(|message| {
            !matches!(
                message,
                Message::ToolResults { .. } | Message::BlockAssistant(_) | Message::User(_)
            ) && message_holds(message, TOKEN)
        });
        if request
            .messages
            .iter()
            .any(|message| message_holds(message, TOKEN))
        {
            self.note(format!(
                "a request that holds the response: {} messages, ends with the probe result: \
                 {ends_with_the_probe_result}, ends with the response's notice: \
                 {ends_with_the_response_notice}",
                request.messages.len()
            ));
        }

        let events = if ends_with_the_probe_result {
            if !self.after_restart {
                // The response's run committed its tool round and is at its
                // next model call: the incarnation is killed here.
                self.held.store(true, Ordering::SeqCst);
                return Box::pin(futures::stream::pending());
            }
            self.continued.fetch_add(1, Ordering::SeqCst);
            Self::text(request, CONTINUED)
        } else if ends_with_the_response_notice {
            self.response_notice_turns.fetch_add(1, Ordering::SeqCst);
            Self::tool_call(request, PROBE_CALL, "probe", serde_json::json!({}))
        } else if let Some((id, text)) = results_after.last() {
            let peer_id = (id == "scripted-peers")
                .then(|| serde_json::from_str::<serde_json::Value>(text).ok())
                .flatten()
                .and_then(|value| find_peer_id(&value, "responder"));
            match peer_id {
                Some(peer_id) => Self::tool_call(
                    request,
                    "scripted-request",
                    "send_request",
                    serde_json::json!({
                        "peer_id": peer_id,
                        "intent": "checksum_token",
                        "params": {"subject": "status"},
                        "handling_mode": "queue",
                    }),
                ),
                None => {
                    self.note(format!(
                        "tool result {id}: {}",
                        text.chars().take(200).collect::<String>()
                    ));
                    Self::text(request, "done")
                }
            }
        } else if last_user.contains(ASK_MARKER) {
            Self::tool_call(request, "scripted-peers", "peers", serde_json::json!({}))
        } else if let Some(request_text) = unanswered_request.as_deref()
            && let Some(at) = request_text.find(REPLY_MARKER)
            && let Some(serde_json::Value::Object(mut args)) =
                leading_json_object(&request_text[at + REPLY_MARKER.len()..])
        {
            args.insert(
                "status".to_string(),
                serde_json::Value::String("completed".to_string()),
            );
            args.insert(
                "result".to_string(),
                serde_json::json!({
                    "request_intent": "checksum_token",
                    "request_subject": "status",
                    "token": TOKEN,
                }),
            );
            self.note(format!(
                "reply: {}",
                serde_json::Value::Object(args.clone())
            ));
            Self::tool_call(
                request,
                "scripted-reply",
                "send_response",
                serde_json::Value::Object(args),
            )
        } else {
            Self::text(request, "ok")
        };
        Box::pin(futures::stream::iter(events.into_iter().map(Ok)))
    }

    fn provider(&self) -> meerkat_core::Provider {
        meerkat_core::Provider::OpenAI
    }

    async fn health_check(&self) -> Result<(), LlmError> {
        Ok(())
    }
}

/// The counting tool. Every execution appends one line to a file under the
/// row's root, so the count holds across the first incarnation's death.
struct ProbeTools {
    runs: PathBuf,
}

impl ProbeTools {
    fn new(root: &Path) -> Arc<Self> {
        Arc::new(Self {
            runs: root.join("probe-runs"),
        })
    }
}

/// How often the counting tool was executed, by every incarnation.
fn probe_runs(root: &Path) -> usize {
    std::fs::read_to_string(root.join("probe-runs"))
        .map(|text| text.lines().count())
        .unwrap_or(0)
}

#[async_trait::async_trait]
impl meerkat_core::agent::AgentToolDispatcher for ProbeTools {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        vec![Arc::new(ToolDef::new(
            "probe",
            "probe",
            serde_json::json!({"type": "object"}),
        ))]
        .into()
    }

    async fn dispatch(
        &self,
        call: ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
        use std::io::Write as _;
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.runs)
            .expect("open the probe's run file");
        writeln!(file, "{}", call.id).expect("record the probe's run");
        file.sync_all().expect("sync the probe's run file");
        Ok(meerkat_core::ToolDispatchOutcome::sync_result(
            ToolResult::new(call.id.into(), "probe-result".into(), false),
        ))
    }
}

type Service = Arc<PersistentSessionService<FactoryAgentBuilder>>;

async fn build_service(
    root: &Path,
    client: Arc<ScriptedClient>,
) -> (Service, Arc<MeerkatMachine>, Arc<dyn RuntimeStore>) {
    let (_manifest, persistence) = meerkat::open_realm_persistence_in(
        root,
        "peer-response-run-resumed",
        Some(meerkat_store::RealmBackend::Sqlite),
        Some(meerkat_store::RealmOrigin::Explicit),
    )
    .await
    .expect("open realm persistence");
    let runtime_store = persistence.runtime_store();
    let project = root.join("project");
    std::fs::create_dir_all(&project).expect("project dir");
    let factory = AgentFactory::new(root.join("sessions"))
        .runtime_root(root.join("realm"))
        .project_root(&project)
        .comms(true);
    let mut builder = FactoryAgentBuilder::new(factory, Config::default());
    builder.default_llm_client = Some(client);
    let (service, machine) =
        meerkat::surface::build_runtime_backed_service_with_default_reconfigure_host(
            builder,
            8,
            persistence,
            root.join("config-state.json"),
        )
        .expect("compose the runtime-backed service");
    (service, machine, runtime_store)
}

fn profile(bundles: Vec<String>) -> ProfileBinding {
    ProfileBinding::Inline(Box::new(Profile {
        model_fallback: None,
        model: "gpt-5.5".to_string(),
        provider: None,
        self_hosted_server_id: None,
        auth_binding: None,
        image_generation_provider: None,
        auto_compact_threshold: None,
        resume_overrides: Vec::new(),
        skills: vec![],
        tools: ToolConfig {
            comms: true,
            rust_bundles: bundles,
            ..Default::default()
        },
        peer_description: "team member".to_string(),
        external_addressable: true,
        backend: None,
        runtime_mode: MobRuntimeMode::AutonomousHost,
        max_inline_peer_notifications: None,
        output_schema: None,
        provider_params: None,
        durable: false,
    }))
}

fn mob_definition(mob_id: &str) -> MobDefinition {
    let mut profiles = BTreeMap::new();
    profiles.insert(
        ProfileName::from("requester"),
        profile(vec!["probe".to_string()]),
    );
    profiles.insert(ProfileName::from("responder"), profile(Vec::new()));
    let mut definition = MobDefinition::explicit(MobId::from(mob_id.to_string()));
    definition.profiles = profiles;
    definition
}

/// One incarnation over the row's root: the first creates the mob, the
/// second resumes it.
struct Incarnation {
    client: Arc<ScriptedClient>,
    service: Service,
    machine: Arc<MeerkatMachine>,
    runtime_store: Arc<dyn RuntimeStore>,
    mob: MobHandle,
}

impl Incarnation {
    async fn open(root: &Path, restart: bool) -> Self {
        let client = ScriptedClient::new(restart);
        let (service, machine, runtime_store) = build_service(root, Arc::clone(&client)).await;
        let storage = MobStorage::persistent(root.join("mob.db")).expect("mob storage");
        let builder = if restart {
            MobBuilder::for_resume(storage).notify_orchestrator_on_resume(false)
        } else {
            let mob_id = std::fs::read_to_string(root.join("mob-id")).expect("mob id");
            MobBuilder::new(mob_definition(mob_id.trim()), storage)
        }
        .with_session_service(Arc::clone(&service) as Arc<dyn meerkat_mob::MobSessionService>)
        .with_runtime_adapter(Arc::clone(&machine))
        .with_default_llm_client(Arc::clone(&client) as Arc<dyn LlmClient>)
        .register_tool_bundle(
            "probe",
            ProbeTools::new(root) as Arc<dyn meerkat_core::agent::AgentToolDispatcher>,
        );
        let mob = if restart {
            tokio::time::timeout(STEP, builder.resume())
                .await
                .expect("the mob resume answers")
                .expect("resume the mob")
        } else {
            builder.create().await.expect("create the mob")
        };
        Self {
            client,
            service,
            machine,
            runtime_store,
            mob,
        }
    }

    async fn requester_session(&self) -> SessionId {
        self.mob
            .resolve_bridge_session_id(&AgentIdentity::from(REQUESTER))
            .await
            .expect("the requester is session-backed")
    }
}

/// The run of the provisional tail the store holds for `session`, if any.
async fn provisional_tail_run(
    runtime_store: &dyn RuntimeStore,
    session: &SessionId,
) -> Option<RunId> {
    let runtime = LogicalRuntimeId::for_session(session);
    match runtime_store.session_persistence_profile() {
        RuntimeSessionPersistenceProfile::HeadCanonicalV1 => runtime_store
            .load_head_canonical_provisional_tail(&runtime)
            .await
            .expect("read the head-canonical tail")
            .map(|tail| tail.run_id().clone()),
        RuntimeSessionPersistenceProfile::WholeBlobV1 => runtime_store
            .load_whole_blob_provisional_tail(&runtime)
            .await
            .expect("read the whole-blob tail")
            .map(|tail| tail.authority().run_id().clone()),
        other => panic!("no provisional tail read for the {other} profile"),
    }
}

/// The child incarnation: the mob is created, the requester asks, the
/// responder answers, and the response's run reaches its hold. The
/// incarnation records what the parent reads and waits to be killed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn peer_response_run_child_incarnation() {
    let Some(root) = std::env::var_os(ROOT_ENV).map(PathBuf::from) else {
        return;
    };
    let first = Incarnation::open(&root, false).await;
    let requester = AgentIdentity::from(REQUESTER);
    let responder = AgentIdentity::from(RESPONDER);
    for (profile, identity) in [("requester", &requester), ("responder", &responder)] {
        tokio::time::timeout(
            STEP,
            first
                .mob
                .spawn_spec(SpawnMemberSpec::new(profile, identity.clone())),
        )
        .await
        .expect("the spawn completes")
        .expect("spawn the member");
    }
    tokio::time::timeout(STEP, first.mob.wire(requester, responder))
        .await
        .expect("the wiring completes")
        .expect("wire the requester to the responder");
    // The two kickoff turns run and end. Nothing the row can observe marks
    // their end, so this stays a fixed settle.
    tokio::time::sleep(Duration::from_secs(3)).await;

    let session = first.requester_session().await;
    let (_outcome, completion) = first
        .machine
        .accept_input_with_completion(
            &session,
            Input::Prompt(PromptInput::new(
                format!("{ASK_MARKER}: ask the responder"),
                None,
            )),
        )
        .await
        .expect("the ask is admitted");
    let asked = tokio::time::timeout(
        ANSWER_BOUND,
        completion.expect("a prompt has a completion").wait(),
    )
    .await
    .unwrap_or_else(|_| panic!("the ask never ended\n{}", first.client.notes()));
    assert!(
        matches!(asked, Ok(CompletionOutcome::Completed(_))),
        "the ask ended as {asked:?}\n{}",
        first.client.notes()
    );

    // The request goes out, the responder answers, the requester's runtime
    // admits the terminal response and runs it: one tool round, then the
    // hold at the run's next model call.
    let deadline = Instant::now() + STEP;
    while !first.client.held.load(Ordering::SeqCst) {
        assert!(
            Instant::now() < deadline,
            "the response's run never reached its hold\n{}",
            first.client.notes()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let run = provisional_tail_run(first.runtime_store.as_ref(), &session)
        .await
        .expect("the response's run holds a provisional tail: its round is committed");
    let rows = first
        .runtime_store
        .load_input_states(&LogicalRuntimeId::for_session(&session))
        .await
        .expect("read the requester's input rows");
    let bound: Vec<InputId> = rows
        .into_iter()
        .filter_map(|row| match row {
            InputStateRow::Decoded(stored)
                if stored.seed.last_run_id.as_ref() == Some(&run)
                    && stored.seed.terminal_outcome.is_none() =>
            {
                Some(stored.state.input_id.clone())
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        bound.len(),
        1,
        "exactly one open input is bound to the response's run: {bound:?}"
    );
    std::fs::write(root.join("session-id"), session.to_string()).expect("record the session");
    std::fs::write(
        root.join("input-id"),
        serde_json::to_string(&bound[0]).expect("the input id serializes"),
    )
    .expect("record the response's input");
    std::fs::write(
        root.join("run-id"),
        serde_json::to_string(&run).expect("the run id serializes"),
    )
    .expect("record the response's run");
    std::fs::write(root.join("killed"), "held").expect("record the hold");
    // The parent kills this process.
    std::future::pending::<()>().await;
}

/// The rows of `session`'s committed transcript that hold the response's
/// token and are no tool call or tool result, and the transcript's last
/// assistant text.
async fn response_notices_and_last_answer(
    service: &Service,
    session: &SessionId,
) -> (usize, Option<String>) {
    let committed = service
        .load_authoritative_session(session)
        .await
        .expect("read the committed session")
        .expect("the session is committed");
    let notices = committed
        .messages()
        .iter()
        .filter(|message| {
            !matches!(
                message,
                Message::ToolResults { .. } | Message::BlockAssistant(_) | Message::User(_)
            ) && message_holds(message, TOKEN)
        })
        .count();
    let last_answer = committed.messages().iter().rev().find_map(|message| {
        let Message::BlockAssistant(assistant) = message else {
            return None;
        };
        (!assistant
            .blocks
            .iter()
            .any(|block| matches!(block, AssistantBlock::ToolUse { .. })))
        .then(|| assistant.text_blocks().collect::<String>())
    });
    (notices, last_answer)
}

/// Mob: a peer answers a member's request, the member's run of that answer
/// commits a tool round, the host is killed, and the restarted mob resumes
/// the run from its committed round to completion.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_members_run_of_a_peers_terminal_response_continues_after_a_kill_at_a_committed_round() {
    let base = tempfile::tempdir().expect("tempdir");
    let root = base.path().join("root");
    std::fs::create_dir_all(&root).expect("root dir");
    std::fs::write(
        root.join("mob-id"),
        format!(
            "peer-response-run-resumed-{}",
            uuid::Uuid::new_v4().simple()
        ),
    )
    .expect("record the mob id");
    let log = std::fs::File::create(root.join("child.log")).expect("child log");
    let mut child = std::process::Command::new(std::env::current_exe().expect("current_exe"))
        .args(["--exact", CHILD_TEST, "--nocapture", "--test-threads=1"])
        .env(ROOT_ENV, &root)
        .stdout(log.try_clone().expect("child log"))
        .stderr(log)
        .spawn()
        .expect("spawn the child incarnation");
    let started = Instant::now();
    let reached = loop {
        if root.join("killed").exists() {
            break Ok(());
        }
        match child.try_wait() {
            Ok(Some(status)) => break Err(format!("the child exited ({status}) first")),
            Ok(None) => {}
            Err(error) => break Err(format!("poll the child: {error}")),
        }
        if started.elapsed() > STEP * 2 {
            break Err("the child never reached its hold".to_string());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    // SIGKILL: the incarnation ends without any shutdown or cancellation.
    let _ = child.kill();
    let _ = child.wait();
    if let Err(error) = reached {
        panic!(
            "{error}: {}",
            std::fs::read_to_string(root.join("child.log")).unwrap_or_default()
        );
    }
    let read = |name: &str| std::fs::read_to_string(root.join(name)).expect(name);
    let session = SessionId::parse(read("session-id").trim()).expect("the session id parses");
    let answered: InputId = serde_json::from_str(&read("input-id")).expect("the input id parses");
    let run: RunId = serde_json::from_str(&read("run-id")).expect("the run id parses");
    assert_eq!(
        probe_runs(&root),
        1,
        "before the kill the response's run made its one tool call"
    );

    let second = Incarnation::open(&root, true).await;
    assert_eq!(
        second.requester_session().await,
        session,
        "the restarted mob serves the requester on its session"
    );
    let runtime = LogicalRuntimeId::for_session(&session);
    let deadline = Instant::now() + STEP;
    let settled = loop {
        let row = second
            .runtime_store
            .load_input_state(&runtime, &answered)
            .await
            .expect("read the response's row")
            .expect("the response's row is durable");
        if row.seed.terminal_outcome.is_some() || Instant::now() >= deadline {
            break row;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    let receipt = meerkat_runtime::SessionServiceRuntimeExt::input_terminal_completion(
        second.machine.as_ref(),
        &session,
        &answered,
    )
    .await
    .map(|receipt| receipt.map(|receipt| serde_json::to_value(&receipt).ok()));
    assert_eq!(
        (
            settled.seed.last_run_id.as_ref(),
            settled.seed.terminal_outcome.clone(),
            second.client.continued.load(Ordering::SeqCst),
        ),
        (Some(&run), Some(InputTerminalOutcome::Consumed), 1),
        "the restarted mob resumes the response's run from its committed round: the model is \
         asked once more and the response is consumed; the response's final receipt reads \
         {receipt:?}\n{}",
        second.client.notes()
    );
    assert_eq!(
        provisional_tail_run(second.runtime_store.as_ref(), &session).await,
        None,
        "the resumed run commits its boundary"
    );
    assert_eq!(
        (
            second.client.response_notice_turns.load(Ordering::SeqCst),
            probe_runs(&root),
        ),
        (0, 1),
        "nothing of the response is issued again: its notice never meets the model as new \
         content after the restart, and the committed round's tool ran once across the kill"
    );
    assert_eq!(
        response_notices_and_last_answer(&second.service, &session).await,
        (1, Some(CONTINUED.to_string())),
        "the response's notice stands once in the requester's transcript, and the run's answer \
         is the one given after the restart"
    );
    tokio::time::timeout(STEP, second.mob.shutdown())
        .await
        .expect("the shutdown returns")
        .expect("the mob shuts down");
}
