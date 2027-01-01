//! fork_off and council through the agent-facing surface, over the production
//! persistent session service with a scripted provider.
//!
//! These pin the headline paths of the detached contract: a fork_off returns
//! promptly and its outcome reaches the forker as one durable completion
//! record (a persisted `BackgroundJob` system notice) that wakes an idle
//! forker; one-shot hosts block for the result; the forker can observe and
//! retire its own children without manage scope; ownership follows the spawn
//! tree and retirement cascades down it.
//!
//! Only the LLM is scripted. Each scripted reply is chosen from the last
//! user message of the request, and every request is recorded, so a test can
//! read exactly what a member's next model call carried.
#![cfg(not(target_arch = "wasm32"))]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

mod support;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use meerkat_client::LlmRequest;
use meerkat_core::agent::AgentToolDispatcher;
use meerkat_core::event::BackgroundJobTerminalStatus;
use meerkat_core::service::MobIncarnationId;
use meerkat_core::types::{SystemNoticeBlock, SystemNoticeKind, ToolCallView};
use meerkat_core::{
    ContentInput, HandlingMode, Message, SessionId, ToolDispatchOutcome, ToolError,
};
use meerkat_mob::{
    AgentIdentity, BoundedResultSpec, MobHandle, SpawnMemberSpec, WorkOrigin, WorkSpec,
};
use meerkat_mob_mcp::{
    AgentMobToolSurface, DetachedCompletionDelivery, DetachedDeliveryUnavailable, MobMcpState,
};
use serde_json::{Value, json};
use support::{
    CouncilFixture, GatedClaimCouncilStore, OneShotFailingCouncilStore, ScriptedTurn, TurnGate,
    council_definition, last_user_text, role_in_request, user_text,
};

/// Marker in every child task, so the script can tell a child's turn from
/// the forker's own turns.
const CHILD_TASK: &str = "CHILD-TASK-4X reply with the token";
const CHILD_REPLY: &str = "FORKED-RESULT-7Q";
const FOLLOW_UP_REPLY: &str = "FOLLOW-UP-ACK";
const COUNCIL_SUMMARY: &str = "COUNCIL-SUMMARY-9Z the council agreed";

/// The agent mob tools that take one member of a mob and answer for it.
const MEMBER_ADDRESSED_TOOLS: [&str; 5] = [
    "mob_check_member",
    "mob_member_inbox",
    "mob_member_input_cause",
    "mob_member_load",
    "mob_retire_member",
];

/// The arguments of the member-addressed tool `tool` for member `member_id`
/// of `mob_id`. `mob_member_input_cause` also names an input: an id no
/// member's session holds.
fn member_tool_args(tool: &str, mob_id: &str, member_id: &str) -> Value {
    let mut args = json!({"mob_id": mob_id, "member_id": member_id});
    if tool == "mob_member_input_cause" {
        args["input_id"] = json!("7b1f3c52-6f0e-4c3e-9d2a-0c9f6a1d4e55");
    }
    args
}

// ===========================================================================
// Request log + script
// ===========================================================================

#[derive(Debug, Clone)]
struct RecordedRequest {
    last_user: String,
    rendered: String,
}

/// Every provider request, in issue order.
#[derive(Clone)]
struct RequestLog {
    requests: Arc<Mutex<Vec<RecordedRequest>>>,
    /// Requests recorded so far; a watch, so waiters wake on each record.
    recorded: Arc<tokio::sync::watch::Sender<usize>>,
}

impl Default for RequestLog {
    fn default() -> Self {
        Self {
            requests: Arc::default(),
            recorded: Arc::new(tokio::sync::watch::Sender::new(0)),
        }
    }
}

impl RequestLog {
    fn record(&self, request: &LlmRequest) {
        self.requests.lock().unwrap().push(RecordedRequest {
            last_user: last_user_text(request),
            rendered: format!("{:?}", request.messages),
        });
        self.recorded
            .send_modify(|recorded| *recorded = recorded.saturating_add(1));
    }

    /// Every recorded request matching `filter`.
    fn matching(&self, filter: impl Fn(&RecordedRequest) -> bool) -> Vec<RecordedRequest> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|request| filter(request))
            .cloned()
            .collect()
    }

    /// Wait until at least one recorded request matches `filter`, woken by
    /// each record; the bound is a hang guard only.
    async fn wait_matching(
        &self,
        filter: impl Fn(&RecordedRequest) -> bool,
        what: &str,
    ) -> Vec<RecordedRequest> {
        let mut recorded = self.recorded.subscribe();
        let reached = tokio::time::timeout(
            Duration::from_mins(2),
            recorded.wait_for(|_| !self.matching(&filter).is_empty()),
        )
        .await;
        assert!(matches!(reached, Ok(Ok(_))), "{what}");
        self.matching(filter)
    }

    /// The single request whose last user message carries `prompt`.
    fn request_for(&self, prompt: &str) -> RecordedRequest {
        let matching = self.matching(|request| request.last_user.contains(prompt));
        assert_eq!(
            matching.len(),
            1,
            "expected exactly one model request for prompt {prompt:?}, got {matching:#?}"
        );
        matching.into_iter().next().unwrap()
    }
}

/// Opens a gate when dropped, so a failing test that unwinds does not leave
/// scripted turns blocked forever while the runtime shuts down.
struct OpenOnDrop(Arc<TurnGate>);

impl Drop for OpenOnDrop {
    fn drop(&mut self) {
        self.0.open();
    }
}

/// How a child whose task carries `marker` replies.
#[derive(Clone)]
enum ChildReply {
    Text(&'static str),
    Gated(Arc<TurnGate>, &'static str),
}

/// Route replies by the last user message: a child task gets its configured
/// reply, council rounds answer by role, anything else is a follow-up turn.
fn routed_script(
    log: RequestLog,
    children: Vec<(&'static str, ChildReply)>,
) -> impl Fn(&LlmRequest) -> ScriptedTurn + Send + Sync + 'static {
    move |request| {
        log.record(request);
        let last = last_user_text(request);
        for (marker, reply) in &children {
            if last.contains(marker) {
                return match reply {
                    ChildReply::Text(text) => ScriptedTurn::Text((*text).to_string()),
                    ChildReply::Gated(gate, text) => {
                        ScriptedTurn::Gated(Arc::clone(gate), (*text).to_string())
                    }
                };
            }
        }
        if user_text(request).contains("bounded plain-text summary") {
            return ScriptedTurn::Text(COUNCIL_SUMMARY.to_string());
        }
        if let Some(role) = role_in_request(request) {
            return ScriptedTurn::Text(format!("position from {role}"));
        }
        ScriptedTurn::Text(FOLLOW_UP_REPLY.to_string())
    }
}

// ===========================================================================
// Surfaces and calls
// ===========================================================================

/// The incarnation the live mob `mob_id` runs at in `state`, as its handle's
/// witness: the binding a grant over that mob names.
async fn live_incarnation(
    state: &MobMcpState,
    mob_id: &str,
) -> meerkat_core::service::LiveMobIncarnation {
    state
        .handle_for(&meerkat_mob::MobId::from(mob_id))
        .await
        .expect("live mob handle")
        .live_incarnation()
}

/// A member's fork authority: it may spawn its own role, nothing else. No
/// manage scope, so every observation of another member goes through
/// ownership admission.
fn forker_authority(
    mob_id: &str,
    incarnation: meerkat_core::service::LiveMobIncarnation,
) -> meerkat_core::service::MobToolAuthorityContext {
    let authority = meerkat_runtime::mob_operator_authority::create_only_mob_operator_authority()
        .expect("generated authority");
    let authority =
        meerkat_runtime::mob_operator_authority::set_create_authority(&authority, false)
            .expect("no create scope");
    meerkat_runtime::mob_operator_authority::grant_spawn_profile_in_mob(
        &authority,
        mob_id,
        incarnation,
        "participant",
    )
    .expect("spawnable participant profile, no manage scope")
}

/// A convener's authority: create scope (councils) and manage scope over the
/// source mob whose members participate.
fn convener_authority(
    mob_id: &str,
    incarnation: meerkat_core::service::LiveMobIncarnation,
) -> meerkat_core::service::MobToolAuthorityContext {
    let authority = meerkat_runtime::mob_operator_authority::create_only_mob_operator_authority()
        .expect("generated authority");
    meerkat_runtime::mob_operator_authority::grant_manage_mob(&authority, mob_id, incarnation)
        .expect("manage scope over the source mob")
}

struct BoundSurface {
    surface: Arc<dyn AgentToolDispatcher>,
    session: SessionId,
}

/// The agent-facing surface for `session`, bound to an operation registry
/// the way the agent loop binds every dispatcher.
fn bind_surface(
    state: &Arc<MobMcpState>,
    session: SessionId,
    authority: meerkat_core::service::MobToolAuthorityContext,
) -> BoundSurface {
    let registry = Arc::new(meerkat_runtime::ops_lifecycle::RuntimeOpsLifecycleRegistry::new());
    let surface: Arc<dyn AgentToolDispatcher> = Arc::new(AgentMobToolSurface::new(
        Arc::clone(state),
        None,
        authority,
        "claude-sonnet-4-5".to_string(),
        session.clone(),
        None,
        None,
        None,
    ));
    let surface = surface
        .bind_ops_lifecycle(registry, session.clone())
        .expect("bind ops lifecycle")
        .into_dispatcher();
    BoundSurface { surface, session }
}

/// A real top-level session, admitted by the same service that serves the council.
/// No member build, provider turn, or fabricated session id is involved.
async fn standalone_convener(fixture: &CouncilFixture, mob_id: &str) -> BoundSurface {
    convener_with_build(fixture, mob_id, None).await
}

async fn convener_with_build(
    fixture: &CouncilFixture,
    mob_id: &str,
    build: Option<meerkat_core::service::SessionBuildOptions>,
) -> BoundSurface {
    use meerkat_core::service::SessionService;

    let session = fixture
        .service
        .create_session(convener_request(build))
        .await
        .expect("create the convener session")
        .session_id;
    bind_surface(
        &fixture.state,
        session,
        convener_authority(mob_id, live_incarnation(&fixture.state, mob_id).await),
    )
}

fn convener_request(
    build: Option<meerkat_core::service::SessionBuildOptions>,
) -> meerkat_core::service::CreateSessionRequest {
    use meerkat_core::service::{CreateSessionRequest, DeferredPromptPolicy, InitialTurnPolicy};

    CreateSessionRequest {
        injected_context: Vec::new(),
        model: "claude-haiku-5-5".to_owned(),
        prompt: ContentInput::Text(String::new()),
        system_prompt: meerkat_core::SystemPromptOverride::Inherit,
        max_tokens: None,
        event_tx: None,
        initial_turn: InitialTurnPolicy::Defer,
        deferred_prompt_policy: DeferredPromptPolicy::Discard,
        build,
        labels: None,
    }
}

async fn source_handle(fixture: &CouncilFixture) -> MobHandle {
    fixture
        .state
        .handle_for(&fixture.source_mob_id())
        .await
        .expect("source mob handle")
}

async fn member_session(fixture: &CouncilFixture, member: &str) -> SessionId {
    source_handle(fixture)
        .await
        .resolve_bridge_session_id(&AgentIdentity::from(member))
        .await
        .unwrap_or_else(|| panic!("{member} has a bridge session"))
}

/// The surface of mob member `member`, acting with fork authority only.
async fn member_surface(fixture: &CouncilFixture, member: &str) -> BoundSurface {
    let session = member_session(fixture, member).await;
    bind_surface(
        &fixture.state,
        session,
        forker_authority(
            fixture.source_mob_id().as_str(),
            live_incarnation(&fixture.state, fixture.source_mob_id().as_str()).await,
        ),
    )
}

async fn dispatch(
    surface: &Arc<dyn AgentToolDispatcher>,
    name: &'static str,
    args: Value,
) -> Result<ToolDispatchOutcome, ToolError> {
    let raw = serde_json::value::RawValue::from_string(args.to_string()).unwrap();
    surface
        .dispatch(ToolCallView {
            id: "surface-call",
            name,
            args: &raw,
        })
        .await
}

fn result_json(outcome: &ToolDispatchOutcome) -> Value {
    serde_json::from_str(&outcome.result.text_content()).expect("json tool result")
}

async fn call(
    surface: &Arc<dyn AgentToolDispatcher>,
    name: &'static str,
    args: Value,
) -> Result<Value, ToolError> {
    dispatch(surface, name, args)
        .await
        .map(|outcome| result_json(&outcome))
}

/// `call`, retried while the mob reports a retryable pending admission.
///
/// Only for lifecycle calls on a freshly restored mob, whose resume may still
/// be admitting. Never use it for member-status reads: a status read must
/// succeed on its first attempt (see
/// `forker_checks_its_idle_child_while_an_operator_reads_the_busy_forker`),
/// and a retry loop would hide exactly that failure. Any other error ends the
/// retries.
async fn call_when_admitted(
    surface: &Arc<dyn AgentToolDispatcher>,
    name: &'static str,
    args: Value,
) -> Result<Value, ToolError> {
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        match call(surface, name, args.clone()).await {
            Err(ToolError::ExecutionFailedWithData { data, .. })
                if data["kind"] == "mob_lifecycle_operation_admission_pending"
                    && data["retryable"] == true
                    && std::time::Instant::now() < deadline =>
            {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            other => return other,
        }
    }
}

fn fork_args(member_id: &str, task_marker: &str) -> Value {
    json!({"member_id": member_id, "task": task_marker})
}

/// Start a detached fork_off and return its job id.
async fn start_detached_fork(bound: &BoundSurface, member_id: &str, args: Value) -> String {
    let started = call(&bound.surface, "fork_off", args)
        .await
        .unwrap_or_else(|error| panic!("fork_off {member_id} starts: {error}"));
    assert_eq!(started["status"], "running", "{started}");
    assert_eq!(started["agent_identity"], member_id, "{started}");
    assert!(
        started.get("cache_inheritance").is_none(),
        "prompt-cache accounting is host-facing, not in the model's fork_off result: {started}"
    );
    started["job_id"].as_str().expect("job id").to_string()
}

/// One durable completion record of a detached job, as found in the owner's
/// transcript.
#[derive(Debug)]
struct CompletionRecord {
    status: BackgroundJobTerminalStatus,
    detail: String,
    body: String,
}

/// The durable completion records of `job_id`: `BackgroundJob` system
/// notices whose block is `persisted` for that job.
fn completion_records(messages: &[Message], job_id: &str) -> Vec<CompletionRecord> {
    messages
        .iter()
        .filter_map(|message| match message {
            Message::SystemNotice(notice) if notice.kind == SystemNoticeKind::BackgroundJob => {
                notice.blocks.iter().find_map(|block| match block {
                    SystemNoticeBlock::BackgroundJob {
                        job_id: id,
                        status,
                        detail,
                        persisted: true,
                        ..
                    } if id == job_id => Some(CompletionRecord {
                        status: *status,
                        detail: detail.clone().unwrap_or_default(),
                        body: notice.body.clone().unwrap_or_default(),
                    }),
                    _ => None,
                })
            }
            _ => None,
        })
        .collect()
}

/// Every durable completion record in `messages`, whatever the job.
fn any_completion_records(messages: &[Message]) -> usize {
    messages
        .iter()
        .filter(|message| {
            matches!(message, Message::SystemNotice(notice) if notice.blocks.iter().any(|block| {
                matches!(block, SystemNoticeBlock::BackgroundJob { persisted: true, .. })
            }))
        })
        .count()
}

/// Wait until the owner's durable transcript holds the completion record of
/// `job_id`, and check it is recorded exactly once.
async fn wait_for_completion(
    fixture: &CouncilFixture,
    owner: &SessionId,
    job_id: &str,
) -> CompletionRecord {
    let deadline = std::time::Instant::now() + Duration::from_mins(1);
    loop {
        let mut records = completion_records(
            &persisted_messages(fixture.service.as_ref(), owner).await,
            job_id,
        );
        assert!(
            records.len() <= 1,
            "job {job_id} recorded more than once: {records:?}"
        );
        if let Some(record) = records.pop() {
            return record;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the owner never received the completion of job {job_id}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// Run one exact turn of `member` with `prompt` and return its reply.
async fn drive_turn(fixture: &CouncilFixture, member: &str, prompt: &str) -> String {
    let handle = source_handle(fixture).await;
    let spec = BoundedResultSpec::new("follow-up", 4096).expect("bounded result spec");
    let work = handle
        .start_work_for_identity_bounded(
            AgentIdentity::from(member),
            WorkSpec::new(ContentInput::Text(prompt.to_string()), WorkOrigin::Internal),
            HandlingMode::Queue,
            spec.clone(),
        )
        .await
        .unwrap_or_else(|error| panic!("start a turn for {member}: {error}"));
    match tokio::time::timeout(Duration::from_mins(1), work.wait_bounded(spec)).await {
        Ok(Ok(result)) => result.result().result().text().to_string(),
        Ok(Err(error)) => panic!("turn for {member} failed: {error:?}"),
        Err(elapsed) => panic!("turn for {member} timed out: {elapsed}"),
    }
}

type PersistentService = meerkat_session::PersistentSessionService<meerkat::FactoryAgentBuilder>;

async fn persisted_messages(service: &PersistentService, session: &SessionId) -> Vec<Message> {
    <PersistentService as meerkat_mob::MobSessionService>::load_persisted_session(service, session)
        .await
        .expect("load persisted session")
        .expect("session exists")
        .messages()
        .to_vec()
}

/// Exactly one durable completion record for `job_id`, naming its tool and
/// carrying `needle` in its typed detail.
fn assert_one_completion_record(messages: &[Message], tool: &str, job_id: &str, needle: &str) {
    let records = completion_records(messages, job_id);
    assert_eq!(
        records.len(),
        1,
        "exactly one durable completion record for job {job_id}, transcript: {messages:#?}"
    );
    let record = &records[0];
    assert!(
        record.body.contains(tool) && record.body.contains(job_id),
        "the record names its tool and job: {record:?}"
    );
    assert!(
        record.detail.contains(needle),
        "the record's detail carries {needle:?}: {record:?}"
    );
}

async fn assert_not_seated(handle: &MobHandle, member: &str) {
    assert!(
        handle
            .get_member(&AgentIdentity::from(member))
            .await
            .expect("get member")
            .is_none(),
        "{member} must be retired"
    );
}

async fn spawned_by(handle: &MobHandle, member: &str) -> Option<AgentIdentity> {
    handle
        .get_member(&AgentIdentity::from(member))
        .await
        .expect("get member")
        .unwrap_or_else(|| panic!("{member} is seated"))
        .spawned_by
}

fn member_names(listed: &Value) -> Vec<String> {
    let mut names: Vec<String> = listed["members"]
        .as_array()
        .expect("members")
        .iter()
        .map(|member| {
            member["agent_identity"]
                .as_str()
                .or_else(|| member["member_id"].as_str())
                .unwrap_or_else(|| panic!("member without identity: {member}"))
                .to_string()
        })
        .collect();
    names.sort();
    names
}

// ===========================================================================
// Detached fork_off: the completion reaches the forker durably
// ===========================================================================

/// fork_off returns while the child is still running. When the child
/// finishes, its outcome is recorded once in the forker's transcript, the
/// idle forker is woken for exactly one turn that sees it, and later model
/// requests keep carrying it. The forker here has never run a turn of its
/// own, so this is also the not-live owner case of a member that never ran.
#[tokio::test(flavor = "multi_thread")]
async fn detached_fork_off_completion_reaches_the_forkers_next_model_request() {
    let log = RequestLog::default();
    let gate = TurnGate::new();
    let fixture = CouncilFixture::new_runtime_backed(routed_script(
        log.clone(),
        vec![(CHILD_TASK, ChildReply::Gated(gate.clone(), CHILD_REPLY))],
    ));
    fixture.seed_source_mob(&["forker", "bystander"]).await;
    let forker = member_surface(&fixture, "forker").await;

    let job_id = start_detached_fork(
        &forker,
        "surface-child",
        fork_args("surface-child", CHILD_TASK),
    )
    .await;
    // The call returned while the child's turn is still held open, and
    // nothing is recorded before the child finishes.
    gate.wait_entered(1).await;
    assert!(
        completion_records(
            &persisted_messages(fixture.service.as_ref(), &forker.session).await,
            &job_id
        )
        .is_empty(),
        "no completion before the child finishes"
    );
    let handle = source_handle(&fixture).await;
    assert_eq!(
        spawned_by(&handle, "surface-child").await,
        Some(AgentIdentity::from("forker")),
        "the forker owns its child"
    );

    gate.open();
    let record = wait_for_completion(&fixture, &forker.session, &job_id).await;
    assert_eq!(
        record.status,
        BackgroundJobTerminalStatus::Completed,
        "{record:?}"
    );
    assert!(
        record.detail.contains(CHILD_REPLY) && record.detail.contains("completed"),
        "the record carries the child's typed outcome: {record:?}"
    );

    // The idle forker is woken once, and that turn's request carries it.
    let is_wake = |request: &RecordedRequest| {
        request.rendered.contains(&job_id) && !request.last_user.contains("FOLLOW-UP")
    };
    let wake_requests = || log.matching(is_wake);
    log.wait_matching(
        is_wake,
        "the idle forker was never woken by its child's completion",
    )
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let woken = wake_requests();
    assert_eq!(
        woken.len(),
        1,
        "one wake turn for one completion: {woken:#?}"
    );
    assert!(
        woken[0].rendered.contains(CHILD_REPLY),
        "the wake turn's request carries the child's outcome: {}",
        woken[0].rendered
    );

    let prompt = "FOLLOW-UP-1 what did your fork find?";
    assert_eq!(
        drive_turn(&fixture, "forker", prompt).await,
        FOLLOW_UP_REPLY
    );
    let request = log.request_for(prompt);
    assert!(
        request.rendered.contains(&job_id) && request.rendered.contains(CHILD_REPLY),
        "the forker's next model request must carry the child's outcome: {}",
        request.rendered
    );

    // A completed child stays seated for further work.
    assert_eq!(
        spawned_by(&handle, "surface-child").await,
        Some(AgentIdentity::from("forker"))
    );
    fixture.teardown().await;
}

/// The completion is a durable record, not a refresh notice: it is in the
/// forker's model requests on two later turns, written exactly once, and
/// still there when the session is read back by a fresh service over the
/// same stores.
#[tokio::test(flavor = "multi_thread")]
async fn fork_off_completion_is_a_durable_entry_across_turns_and_reload() {
    let log = RequestLog::default();
    let fixture = CouncilFixture::new_runtime_backed(routed_script(
        log.clone(),
        vec![(CHILD_TASK, ChildReply::Text(CHILD_REPLY))],
    ));
    fixture.seed_source_mob(&["forker"]).await;
    let forker = member_surface(&fixture, "forker").await;

    let job_id = start_detached_fork(
        &forker,
        "durable-child",
        fork_args("durable-child", CHILD_TASK),
    )
    .await;
    let record = wait_for_completion(&fixture, &forker.session, &job_id).await;
    assert_eq!(
        record.status,
        BackgroundJobTerminalStatus::Completed,
        "{record:?}"
    );

    for prompt in [
        "FOLLOW-UP-A first later turn",
        "FOLLOW-UP-B second later turn",
    ] {
        assert_eq!(
            drive_turn(&fixture, "forker", prompt).await,
            FOLLOW_UP_REPLY
        );
        let request = log.request_for(prompt);
        assert!(
            request.rendered.contains(&job_id) && request.rendered.contains(CHILD_REPLY),
            "turn {prompt:?} must still carry the child's outcome: {}",
            request.rendered
        );
    }

    let messages = persisted_messages(fixture.service.as_ref(), &forker.session).await;
    assert_one_completion_record(&messages, "fork_off", &job_id, CHILD_REPLY);

    // A fresh service over the same stores has no live actor: what it reads
    // is what was persisted.
    let reopened = fixture.reopen_session_service();
    let reloaded = persisted_messages(reopened.as_ref(), &forker.session).await;
    assert_one_completion_record(&reloaded, "fork_off", &job_id, CHILD_REPLY);
    fixture.teardown().await;
}

/// The result does not depend on the child staying alive: after the forker
/// retires its child, the forker's next request still carries the result.
#[tokio::test(flavor = "multi_thread")]
async fn fork_off_result_outlives_the_retired_child() {
    let log = RequestLog::default();
    let fixture = CouncilFixture::new_runtime_backed(routed_script(
        log.clone(),
        vec![(CHILD_TASK, ChildReply::Text(CHILD_REPLY))],
    ));
    fixture.seed_source_mob(&["forker"]).await;
    let forker = member_surface(&fixture, "forker").await;
    let mob_id = fixture.source_mob_id().to_string();

    let job_id = start_detached_fork(
        &forker,
        "short-lived-child",
        fork_args("short-lived-child", CHILD_TASK),
    )
    .await;
    wait_for_completion(&fixture, &forker.session, &job_id).await;

    call(
        &forker.surface,
        "mob_retire_member",
        json!({"mob_id": mob_id, "member_id": "short-lived-child"}),
    )
    .await
    .expect("the forker retires its own child");
    let handle = source_handle(&fixture).await;
    assert_not_seated(&handle, "short-lived-child").await;

    let prompt = "FOLLOW-UP-R after the child is gone";
    assert_eq!(
        drive_turn(&fixture, "forker", prompt).await,
        FOLLOW_UP_REPLY
    );
    let request = log.request_for(prompt);
    assert!(
        request.rendered.contains(&job_id) && request.rendered.contains(CHILD_REPLY),
        "the result must survive the child's retirement: {}",
        request.rendered
    );
    assert_one_completion_record(
        &persisted_messages(fixture.service.as_ref(), &forker.session).await,
        "fork_off",
        &job_id,
        CHILD_REPLY,
    );
    fixture.teardown().await;
}

// ===========================================================================
// Detached council: the sealed result reaches the convener
// ===========================================================================

/// Council arguments over alice and bob. With `council_id: None` the tool
/// derives the id from the call, which is what a model does by default.
fn council_args(fixture: &CouncilFixture, council_id: Option<&str>) -> Value {
    let mob_id = fixture.source_mob_id();
    let mob_id = mob_id.as_str();
    let mut args = json!({
        "topic": "Should we ship the migration this week?",
        "participants": [
            {"mob_id": mob_id, "member_id": "alice", "role": "analyst"},
            {"mob_id": mob_id, "member_id": "bob", "role": "critic"},
        ],
        "max_rounds": 1,
        "timeout_seconds": 120,
    });
    if let Some(label) = council_id {
        args["council_id"] = json!(fixture.council_id(label).as_str());
    }
    args
}

/// The convener's council runs detached and its sealed result reaches the
/// convener's next model request. The council id is left to the tool, so this
/// also pins that a derived id seats its participants (it once did not: the
/// derived id was not a valid comms name component).
#[tokio::test(flavor = "multi_thread")]
async fn detached_council_completion_reaches_the_convener() {
    let log = RequestLog::default();
    let fixture = CouncilFixture::new_runtime_backed(routed_script(log.clone(), Vec::new()));
    fixture.seed_source_mob(&["convener", "alice", "bob"]).await;
    let mob_id = fixture.source_mob_id().to_string();
    let convener = bind_surface(
        &fixture.state,
        member_session(&fixture, "convener").await,
        convener_authority(&mob_id, live_incarnation(&fixture.state, &mob_id).await),
    );

    let started = call(&convener.surface, "council", council_args(&fixture, None))
        .await
        .expect("council starts");
    assert_eq!(started["status"], "running", "{started}");
    assert!(started["council_id"].as_str().is_some(), "{started}");
    let job_id = started["job_id"].as_str().expect("job id").to_string();

    let record = wait_for_completion(&fixture, &convener.session, &job_id).await;
    assert_eq!(
        record.status,
        BackgroundJobTerminalStatus::Completed,
        "a council that seated and merged completes its job: {record:?}"
    );
    assert_one_completion_record(
        &persisted_messages(fixture.service.as_ref(), &convener.session).await,
        "council",
        &job_id,
        "COUNCIL-SUMMARY-9Z",
    );
    let outcome: Value = serde_json::from_str(&record.detail).expect("typed council outcome");
    assert_eq!(
        outcome["result"]["exit_reason"]["reason"], "completed",
        "{outcome}"
    );
    let participants = outcome["result"]["participants"]
        .as_array()
        .expect("participants");
    assert_eq!(participants.len(), 2, "{outcome}");
    assert!(
        participants
            .iter()
            .all(|participant| participant["seated"] == true),
        "every participant of a council with a derived id is seated: {outcome}"
    );
    assert!(
        outcome["result"]["exchanges"]
            .as_array()
            .is_some_and(|exchanges| exchanges.len() >= 2),
        "the participants ran their exchanges: {outcome}"
    );

    let prompt = "FOLLOW-UP-C what did the council decide?";
    assert_eq!(
        drive_turn(&fixture, "convener", prompt).await,
        FOLLOW_UP_REPLY
    );
    let request = log.request_for(prompt);
    assert!(
        request.rendered.contains(&job_id) && request.rendered.contains("COUNCIL-SUMMARY-9Z"),
        "the convener's next model request must carry the council result: {}",
        request.rendered
    );
    fixture.teardown().await;
}

// ===========================================================================
// One-shot hosts: blocking contract, tool-owned deadline
// ===========================================================================

/// Without detached delivery, fork_off waits for the child however long it
/// takes and returns its result in the call itself; no completion record is
/// written for a result the call already returned.
#[tokio::test(flavor = "multi_thread")]
async fn one_shot_hosts_block_for_the_fork_off_result() {
    let log = RequestLog::default();
    let gate = TurnGate::new();
    let fixture = CouncilFixture::new_runtime_backed(routed_script(
        log,
        vec![(CHILD_TASK, ChildReply::Gated(gate.clone(), CHILD_REPLY))],
    ));
    fixture.seed_source_mob(&["forker"]).await;
    fixture
        .state
        .set_detached_completion_delivery(DetachedCompletionDelivery::Unavailable);
    let forker = member_surface(&fixture, "forker").await;

    let surface = Arc::clone(&forker.surface);
    let pending = tokio::spawn(async move {
        dispatch(
            &surface,
            "fork_off",
            fork_args("blocking-child", CHILD_TASK),
        )
        .await
    });
    gate.wait_entered(1).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        !pending.is_finished(),
        "a one-shot host's fork_off must wait for the child's turn"
    );
    gate.open();
    let outcome = tokio::time::timeout(Duration::from_mins(1), pending)
        .await
        .expect("the blocking call returns once the child finishes")
        .expect("join")
        .expect("blocking fork_off returns the result");
    let result = result_json(&outcome);
    assert_eq!(result["agent_identity"], "blocking-child", "{result}");
    assert_eq!(result["bounded_result"]["text"], CHILD_REPLY, "{result}");
    assert!(
        result.get("cache_inheritance").is_none(),
        "prompt-cache accounting is host-facing, not in the model's fork_off result: {result}"
    );
    assert_eq!(
        result["blocked_because"], "host_declared_unavailable",
        "the result says, typed, why the call blocked: {result}"
    );
    assert!(
        result.get("job_id").is_none(),
        "no job on the blocking path: {result}"
    );
    assert_eq!(
        any_completion_records(
            &persisted_messages(fixture.service.as_ref(), &forker.session).await
        ),
        0,
        "no completion record on the blocking path"
    );
    fixture.teardown().await;
}

/// max_run_secs still bounds the blocking call: the child is cancelled and
/// retired, and the call reports the elapsed limit instead of hanging.
#[tokio::test(flavor = "multi_thread")]
async fn one_shot_fork_off_honours_max_run_secs() {
    let log = RequestLog::default();
    // Never opened while the test runs: without max_run_secs this child would
    // run forever.
    let gate = TurnGate::new();
    let _release_on_exit = OpenOnDrop(gate.clone());
    let fixture = CouncilFixture::new_runtime_backed(routed_script(
        log,
        vec![(CHILD_TASK, ChildReply::Gated(gate.clone(), CHILD_REPLY))],
    ));
    fixture.seed_source_mob(&["forker"]).await;
    fixture
        .state
        .set_detached_completion_delivery(DetachedCompletionDelivery::Unavailable);
    let forker = member_surface(&fixture, "forker").await;

    let error = tokio::time::timeout(
        Duration::from_mins(1),
        dispatch(
            &forker.surface,
            "fork_off",
            json!({"member_id": "bounded-child", "task": CHILD_TASK, "max_run_secs": 1}),
        ),
    )
    .await
    .expect("max_run_secs must end the blocking call")
    .expect_err("an autokilled child reports an error");
    assert!(
        error.to_string().contains("max_run_elapsed"),
        "the error names the elapsed limit: {error}"
    );
    assert_not_seated(&source_handle(&fixture).await, "bounded-child").await;
    fixture.teardown().await;
}

/// A one-shot host's council returns the sealed result in the call itself.
#[tokio::test(flavor = "multi_thread")]
async fn one_shot_hosts_block_for_the_council_result() {
    let fixture =
        CouncilFixture::new_runtime_backed(routed_script(RequestLog::default(), Vec::new()));
    fixture.seed_source_mob(&["convener", "alice", "bob"]).await;
    fixture
        .state
        .set_detached_completion_delivery(DetachedCompletionDelivery::Unavailable);
    let mob_id = fixture.source_mob_id().to_string();
    let convener = bind_surface(
        &fixture.state,
        member_session(&fixture, "convener").await,
        convener_authority(&mob_id, live_incarnation(&fixture.state, &mob_id).await),
    );

    let outcome = dispatch(
        &convener.surface,
        "council",
        council_args(&fixture, Some("blocking")),
    )
    .await
    .expect("blocking council returns the sealed result");
    let result = result_json(&outcome);
    assert!(
        result.get("job_id").is_none(),
        "no job on the blocking path: {result}"
    );
    assert!(
        result["result"].to_string().contains("COUNCIL-SUMMARY-9Z"),
        "the sealed result is in the call: {result}"
    );
    assert_eq!(
        result["blocked_because"], "host_declared_unavailable",
        "the result says, typed, why the call blocked: {result}"
    );
    assert_eq!(
        any_completion_records(
            &persisted_messages(fixture.service.as_ref(), &convener.session).await
        ),
        0,
        "no completion record on the blocking path"
    );
    fixture.teardown().await;
}

/// A council seats forks of the source mob its convener was admitted to, or
/// nothing: when that mob is destroyed and another is created under its id
/// with members of the same identities between the admission and the
/// seating, the council refuses the participant, typed, and never forks a
/// member of the new mob.
#[tokio::test(flavor = "multi_thread")]
async fn a_council_never_seats_a_member_of_a_mob_recreated_under_its_source_id() {
    let gate = TurnGate::new();
    let _open_on_drop = OpenOnDrop(Arc::clone(&gate));
    let council_store: Arc<dyn meerkat_mob::store::TemporaryCouncilStore> =
        Arc::new(GatedClaimCouncilStore::new(
            Arc::new(meerkat_mob::store::InMemoryTemporaryCouncilStore::new()),
            Arc::clone(&gate),
        ));
    let fixture = CouncilFixture::new_runtime_backed_with(
        routed_script(RequestLog::default(), Vec::new()),
        move |state, _root| state.with_temporary_council_store(council_store),
    );
    fixture.seed_source_mob(&["alice", "bob"]).await;
    fixture
        .state
        .set_detached_completion_delivery(DetachedCompletionDelivery::Unavailable);
    let mob_id = fixture.source_mob_id();
    let convener = standalone_convener(&fixture, mob_id.as_str()).await;

    let council = dispatch(
        &convener.surface,
        "council",
        council_args(&fixture, Some("recreated-source")),
    );
    let recreate = async {
        gate.wait_entered(1).await;
        fixture
            .state
            .mob_destroy(&mob_id)
            .await
            .expect("the console destroys the admitted source mob");
        fixture.seed_source_mob(&["alice", "bob"]).await;
        gate.open();
    };
    let (outcome, ()) = tokio::join!(council, recreate);

    let result = result_json(&outcome.expect("the council returns its sealed result"));
    let rendered = result.to_string();
    for member in ["alice", "bob"] {
        let replacement = member_session(&fixture, member).await;
        assert!(
            !rendered.contains(&replacement.to_string()),
            "the council forked {member} of the mob created under its source id: {result}"
        );
    }
    assert_eq!(
        result["result"]["exit_reason"]["reason"], "participant_source_replaced",
        "{result}"
    );
    assert_eq!(
        result["result"]["exit_reason"]["participant_order"], 0,
        "{result}"
    );
    let participants = result["result"]["participants"]
        .as_array()
        .expect("participants");
    assert!(
        participants.iter().all(|participant| {
            participant["seated"] == false && participant.get("capability").is_none()
        }),
        "no participant holds a capability or a seat: {result}"
    );
    fixture.teardown().await;
}

/// fork_off and council own their lifetime bound, so the agent loop's
/// default tool deadline (600 s unless configured) must not cut them, while
/// every other tool keeps it. This is the plan the agent loop resolves for a
/// call, both on the bare surface and through the dynamic composite the
/// factory mounts the mob family in.
#[tokio::test(flavor = "multi_thread")]
async fn fork_off_and_council_are_not_cut_by_the_core_tool_deadline() {
    let fixture =
        CouncilFixture::new_runtime_backed(routed_script(RequestLog::default(), Vec::new()));
    fixture.seed_source_mob(&["forker"]).await;
    let forker = member_surface(&fixture, "forker").await;
    let composed: Arc<dyn AgentToolDispatcher> = Arc::new(meerkat_core::DynamicToolComposite::new(
        vec![Arc::clone(&forker.surface)],
    ));
    let core_default = Duration::from_mins(10);
    let resolution = meerkat_core::ToolExecutionResolutionContext::new(
        meerkat_core::ToolDeadlineChain::new(vec![meerkat_core::ToolDeadlineContributor::finite(
            meerkat_core::ToolDeadlineOwner::CoreToolDispatch,
            core_default,
        )])
        .expect("deadline chain"),
    );
    let args = serde_json::value::RawValue::from_string("{}".to_string()).unwrap();
    for dispatcher in [&forker.surface, &composed] {
        for (tool, expected) in [
            ("fork_off", None),
            ("council", None),
            ("mob_list_members", Some(core_default)),
        ] {
            let plan = meerkat_core::resolve_tool_execution_plan_fenced(
                dispatcher,
                ToolCallView {
                    id: "plan",
                    name: tool,
                    args: &args,
                },
                &meerkat_core::ToolDispatchContext::default(),
                &resolution,
            )
            .unwrap_or_else(|error| panic!("resolve {tool}: {error:?}"));
            assert_eq!(
                plan.effective_timeout(),
                expected,
                "{tool}: effective deadline the agent loop enforces"
            );
        }
    }
    fixture.teardown().await;
}

/// Drop the tool future after insertion but before the first claim commits.
/// The coordinator and completion custodian must already own their work.
#[tokio::test(flavor = "multi_thread")]
async fn detached_council_survives_caller_drop_before_claim_commit() {
    let gate = TurnGate::new();
    let _open_on_drop = OpenOnDrop(Arc::clone(&gate));
    let store = Arc::new(GatedClaimCouncilStore::new(
        Arc::new(meerkat_mob::store::InMemoryTemporaryCouncilStore::new()),
        Arc::clone(&gate),
    ));
    let fixture = CouncilFixture::new_runtime_backed_with(
        routed_script(RequestLog::default(), Vec::new()),
        move |state, _root| state.with_temporary_council_store(store),
    );
    fixture.seed_source_mob(&["convener", "alice", "bob"]).await;
    let convener = convener_surface(&fixture, "convener").await;
    let id = fixture.council_id("cancel-before-claim");
    let args = council_args(&fixture, Some("cancel-before-claim"));
    // The losing future is dropped before we release the store gate.
    tokio::select! {
        biased;
        early = call(&convener.surface, "council", args) => panic!("reply before claim commit: {early:?}"),
        () = gate.wait_entered(1) => {}
    }
    let inserted = council_record(&fixture.state, &id).await;
    assert!(inserted.result.is_none());
    let pending = inserted
        .detached_job
        .expect("binding persisted before claim");
    assert_eq!(pending.owner_session_id, convener.session);
    assert!(pending.terminal.is_none() && pending.settled_at.is_none());
    gate.open();

    // No retry or recovery drives this delivery.
    let delivered = wait_for_completion(&fixture, &convener.session, &pending.job_id).await;
    assert_eq!(delivered.status, BackgroundJobTerminalStatus::Completed);
    let sealed = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let record = council_record(&fixture.state, &id).await;
            if record
                .detached_job
                .as_ref()
                .is_some_and(|job| job.settled_at.is_some())
            {
                break record;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the live custodian settled the original job");
    let job = sealed.detached_job.expect("settled binding");
    assert_eq!(job.job_id, pending.job_id);
    assert_eq!(job.owner_session_id, pending.owner_session_id);
    assert_eq!(job.retained_work, pending.retained_work);
    let terminal = job.terminal.expect("recorded terminal");
    assert_eq!(terminal.status, delivered.status);
    assert_eq!(
        terminal.outcome["result"],
        json!(sealed.result.expect("owner seal"))
    );
    assert_eq!(
        terminal.result_digest,
        meerkat_mob::detached_outcome_digest(&terminal.outcome)
    );
    assert_eq!(
        terminal.outcome,
        serde_json::from_str::<Value>(&delivered.detail).expect("delivered outcome")
    );
    assert_one_completion_record(
        &persisted_messages(fixture.service.as_ref(), &convener.session).await,
        "council",
        &pending.job_id,
        "COUNCIL-SUMMARY-9Z",
    );
    fixture.teardown().await;
}

/// With the store offline, an initial read failure leaves no job to
/// recover. A lost insertion acknowledgment or first claim failure
/// requires the owner's seal, even if the job binding is present.
#[tokio::test(flavor = "multi_thread")]
async fn detached_council_promises_a_job_only_after_confirmed_insertion() {
    use support::CouncilCommitFault;
    for fault in [
        CouncilCommitFault::AdmissionReadUnavailable,
        CouncilCommitFault::LostInsertAck,
        CouncilCommitFault::BeforeCommit(0),
    ] {
        let store = Arc::new(OneShotFailingCouncilStore::with_fault(
            Arc::new(meerkat_mob::store::InMemoryTemporaryCouncilStore::new()),
            fault,
        ));
        let injected = Arc::clone(&store);
        let fixture = CouncilFixture::new_runtime_backed_with(
            routed_script(RequestLog::default(), Vec::new()),
            move |state, _root| state.with_temporary_council_store(injected),
        );
        fixture.seed_source_mob(&["convener", "alice", "bob"]).await;
        let convener = convener_surface(&fixture, "convener").await;
        let error = call(&convener.surface, "council", council_args(&fixture, None))
            .await
            .expect_err("an unconfirmed job cannot be reported running");
        assert!(store.fired());
        if matches!(fault, CouncilCommitFault::AdmissionReadUnavailable) {
            assert!(
                error
                    .to_string()
                    .contains("council admission read unavailable"),
                "{error}"
            );
            assert_eq!(owed_council_jobs(&fixture).await, 0);
        } else {
            assert!(
                error
                    .to_string()
                    .contains("admission could not be confirmed"),
                "{error}"
            );
            let data = error.structured_data().expect("retry identity");
            let id = meerkat_mob::temporary_council::TemporaryCouncilId::new(
                data["council_id"].as_str().expect("derived council id"),
            )
            .expect("valid council id");
            assert!(error.to_string().contains(id.as_str()), "{error}");
            assert!(data.get("job_id").is_none());
            let inserted = council_record(&fixture.state, &id).await;
            let job = inserted.detached_job.expect("the write landed");
            assert!(job.terminal.is_none() && job.settled_at.is_none());
            // Recovery can race the end of the live admission task. Its
            // reservation must be released before the sweep can claim it.
            let sealed = tokio::time::timeout(Duration::from_secs(10), async {
                loop {
                    fixture
                        .state
                        .temporary_council()
                        .recover_unfinished()
                        .await
                        .expect("recover");
                    let record = council_record(&fixture.state, &id).await;
                    if record.result.is_some() {
                        break record;
                    }
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("the owner sealed the interrupted execution");
            let mut retry = council_args(&fixture, None);
            retry["council_id"] = data["council_id"].clone();
            let replay = call(&convener.surface, "council", retry)
                .await
                .expect("retry by emitted id");
            assert_eq!(replay["replayed"], true, "{replay}");
            assert_eq!(
                replay["result"]["exit_reason"]["reason"],
                "coordinator_interrupted"
            );
            assert!(replay.get("job_id").is_none(), "{replay}");
            assert_eq!(owed_council_jobs(&fixture).await, 1);
            meerkat_mob_mcp::council_relink::relink_council(&fixture.state, sealed).await;
            let completion = wait_for_completion(&fixture, &convener.session, &job.job_id).await;
            assert!(
                completion.detail.contains("coordinator_interrupted"),
                "{completion:?}"
            );
            assert_one_completion_record(
                &persisted_messages(fixture.service.as_ref(), &convener.session).await,
                "council",
                &job.job_id,
                "coordinator_interrupted",
            );
        }
        fixture.teardown().await;
    }
}

/// A council that fails (every participant's provider call errors) completes
/// its job as failed, and the durable record carries the typed outcome.
#[tokio::test(flavor = "multi_thread")]
async fn a_failing_detached_council_completes_its_job_as_failed() {
    let log = RequestLog::default();
    let recorder = log.clone();
    let fixture = CouncilFixture::new_runtime_backed(move |request| {
        recorder.record(request);
        let council_turn = role_in_request(request).is_some()
            || user_text(request).contains("bounded plain-text summary");
        if council_turn {
            ScriptedTurn::Fail("participant provider unavailable".to_string())
        } else {
            ScriptedTurn::Text(FOLLOW_UP_REPLY.to_string())
        }
    });
    fixture.seed_source_mob(&["convener", "alice", "bob"]).await;
    let mob_id = fixture.source_mob_id().to_string();
    let convener = bind_surface(
        &fixture.state,
        member_session(&fixture, "convener").await,
        convener_authority(&mob_id, live_incarnation(&fixture.state, &mob_id).await),
    );

    let started = call(&convener.surface, "council", council_args(&fixture, None))
        .await
        .expect("council starts");
    assert_eq!(started["status"], "running", "{started}");
    let job_id = started["job_id"].as_str().expect("job id").to_string();

    let record = wait_for_completion(&fixture, &convener.session, &job_id).await;
    assert_eq!(
        record.status,
        BackgroundJobTerminalStatus::Failed,
        "a council whose exit is a failure fails its job: {record:?}"
    );
    let outcome: Value = serde_json::from_str(&record.detail).expect("typed council outcome");
    let reason = outcome["result"]["exit_reason"]["reason"]
        .as_str()
        .unwrap_or_else(|| panic!("typed exit reason in the record: {outcome}"));
    assert_ne!(reason, "completed", "{outcome}");
    assert_one_completion_record(
        &persisted_messages(fixture.service.as_ref(), &convener.session).await,
        "council",
        &job_id,
        reason,
    );
    fixture.teardown().await;
}

// ===========================================================================
// Implicit runtime delivery and owners that are not live
// ===========================================================================

/// Omitting an explicit adapter uses the persistent service's retained owner.
/// Both detached tools record their outcome once and preserve it for later turns.
#[tokio::test(flavor = "multi_thread")]
async fn an_implicit_service_runtime_delivers_fork_and_council_completions() {
    let log = RequestLog::default();
    let fixture = CouncilFixture::new_with_implicit_runtime_adapter(routed_script(
        log.clone(),
        vec![(CHILD_TASK, ChildReply::Text(CHILD_REPLY))],
    ));
    assert!(
        fixture.runtime_adapter.is_none(),
        "no explicit adapter supplied"
    );
    fixture.seed_source_mob(&["forker", "alice", "bob"]).await;
    assert_eq!(fixture.state.detached_delivery_blocked_because(), None);
    let runtime = <PersistentService as meerkat_mob::MobSessionService>::acquire_runtime_adapter(
        fixture.service.as_ref(),
        None,
    )
    .expect("acquire the service's retained runtime")
    .expect("persistent service has a runtime owner");
    let mob_id = fixture.source_mob_id().to_string();
    let forker = member_surface(&fixture, "forker").await;

    let fork_job = start_detached_fork(
        &forker,
        "implicit-owner-child",
        fork_args("implicit-owner-child", CHILD_TASK),
    )
    .await;
    let fork_record = wait_for_completion(&fixture, &forker.session, &fork_job).await;
    assert_eq!(
        fork_record.status,
        BackgroundJobTerminalStatus::Completed,
        "{fork_record:?}"
    );

    let convener = bind_surface(
        &fixture.state,
        forker.session.clone(),
        convener_authority(&mob_id, live_incarnation(&fixture.state, &mob_id).await),
    );
    let council = call(
        &convener.surface,
        "council",
        council_args(&fixture, Some("implicit-owner")),
    )
    .await
    .expect("council starts detached");
    assert_eq!(council["status"], "running", "{council}");
    assert!(council.get("blocked_because").is_none(), "{council}");
    let council_job = council["job_id"].as_str().expect("council job id");
    assert_ne!(fork_job, council_job);
    let council_record = wait_for_completion(&fixture, &convener.session, council_job).await;
    assert_eq!(
        council_record.status,
        BackgroundJobTerminalStatus::Completed,
        "{council_record:?}"
    );

    let prompt = "FOLLOW-UP-I what did the fork and council find?";
    assert_eq!(
        drive_turn(&fixture, "forker", prompt).await,
        FOLLOW_UP_REPLY
    );
    let request = log.request_for(prompt);
    assert!(
        request.rendered.contains(&fork_job)
            && request.rendered.contains(CHILD_REPLY)
            && request.rendered.contains(council_job)
            && request.rendered.contains(COUNCIL_SUMMARY),
        "the implicit owner carries both completions into its next model request: {}",
        request.rendered
    );
    assert!(
        runtime.contains_session(&forker.session).await,
        "the service's retained owner runs the member"
    );
    let messages = persisted_messages(fixture.service.as_ref(), &forker.session).await;
    assert_one_completion_record(&messages, "fork_off", &fork_job, CHILD_REPLY);
    assert_one_completion_record(&messages, "council", council_job, COUNCIL_SUMMARY);
    assert_eq!(any_completion_records(&messages), 2);
    fixture.teardown().await;
}

/// The owner has run a turn and the runtime has since retired its executor
/// when the child finishes: the completion still lands once and wakes it.
#[tokio::test(flavor = "multi_thread")]
async fn detached_completion_reaches_an_owner_whose_executor_was_torn_down() {
    let log = RequestLog::default();
    let gate = TurnGate::new();
    let _release_on_exit = OpenOnDrop(gate.clone());
    let fixture = CouncilFixture::new_runtime_backed(routed_script(
        log.clone(),
        vec![(CHILD_TASK, ChildReply::Gated(gate.clone(), CHILD_REPLY))],
    ));
    fixture.seed_source_mob(&["forker"]).await;
    let forker = member_surface(&fixture, "forker").await;
    assert_eq!(
        drive_turn(&fixture, "forker", "FOLLOW-UP-W warm up").await,
        FOLLOW_UP_REPLY
    );

    let job_id =
        start_detached_fork(&forker, "late-child", fork_args("late-child", CHILD_TASK)).await;
    gate.wait_entered(1).await;
    fixture
        .runtime_adapter
        .as_ref()
        .expect("runtime-backed fixture")
        .unregister_session(&forker.session)
        .await
        .expect("the runtime retires the owner's idle executor");
    gate.open();

    let record = wait_for_completion(&fixture, &forker.session, &job_id).await;
    assert_eq!(
        record.status,
        BackgroundJobTerminalStatus::Completed,
        "{record:?}"
    );
    log.wait_matching(
        |request| request.rendered.contains(&job_id) && !request.last_user.contains("FOLLOW-UP-A"),
        "the revived owner was never woken",
    )
    .await;
    let prompt = "FOLLOW-UP-A after the revival";
    assert_eq!(
        drive_turn(&fixture, "forker", prompt).await,
        FOLLOW_UP_REPLY
    );
    let request = log.request_for(prompt);
    assert!(
        request.rendered.contains(&job_id) && request.rendered.contains(CHILD_REPLY),
        "{}",
        request.rendered
    );
    assert_one_completion_record(
        &persisted_messages(fixture.service.as_ref(), &forker.session).await,
        "fork_off",
        &job_id,
        CHILD_REPLY,
    );
    fixture.teardown().await;
}

/// A convener that is a mob member has run a turn, and the runtime retires
/// its idle executor while its detached council runs: the council's
/// completion still lands once, revives the convener through its mob, and
/// wakes it for one turn, as for a fork_off owner.
#[tokio::test(flavor = "multi_thread")]
async fn detached_council_completion_revives_a_convener_whose_executor_was_torn_down() {
    let log = RequestLog::default();
    let gate = TurnGate::new();
    let _release_on_exit = OpenOnDrop(gate.clone());
    let inner = routed_script(log.clone(), Vec::new());
    let gate_for_script = gate.clone();
    // Participants' discussion turns wait on the gate, so the convener's
    // executor is retired while the council is still running.
    let fixture = CouncilFixture::new_runtime_backed(move |request: &LlmRequest| {
        if !support::user_text(request).contains("bounded plain-text summary")
            && let Some(role) = support::role_in_request(request)
        {
            return ScriptedTurn::Gated(gate_for_script.clone(), format!("position from {role}"));
        }
        inner(request)
    });
    fixture.seed_source_mob(&["convener", "alice", "bob"]).await;
    let mob_id = fixture.source_mob_id().to_string();
    let convener = bind_surface(
        &fixture.state,
        member_session(&fixture, "convener").await,
        convener_authority(&mob_id, live_incarnation(&fixture.state, &mob_id).await),
    );
    assert_eq!(
        drive_turn(&fixture, "convener", "FOLLOW-UP-W warm up").await,
        FOLLOW_UP_REPLY
    );

    let started = call(&convener.surface, "council", council_args(&fixture, None))
        .await
        .expect("council starts");
    let job_id = started["job_id"].as_str().expect("job id").to_string();
    gate.wait_entered(1).await;
    let runtime = fixture
        .runtime_adapter
        .as_ref()
        .expect("runtime-backed fixture");
    runtime
        .unregister_session(&convener.session)
        .await
        .expect("the runtime retires the convener's idle executor");
    assert!(!runtime.contains_session(&convener.session).await);
    gate.open();

    let record = wait_for_completion(&fixture, &convener.session, &job_id).await;
    assert_eq!(
        record.status,
        BackgroundJobTerminalStatus::Completed,
        "{record:?}"
    );
    let woken = log
        .wait_matching(
            |request| {
                request.rendered.contains(&job_id) && !request.last_user.contains("FOLLOW-UP-C")
            },
            "the revived convener was never woken",
        )
        .await
        .len();
    assert_eq!(woken, 1, "the convener is woken for one turn");
    assert!(
        runtime.contains_session(&convener.session).await,
        "the convener was revived"
    );
    let prompt = "FOLLOW-UP-C after the revival";
    assert_eq!(
        drive_turn(&fixture, "convener", prompt).await,
        FOLLOW_UP_REPLY
    );
    let request = log.request_for(prompt);
    assert!(
        request.rendered.contains(&job_id) && request.rendered.contains("COUNCIL-SUMMARY-9Z"),
        "{}",
        request.rendered
    );
    assert_one_completion_record(
        &persisted_messages(fixture.service.as_ref(), &convener.session).await,
        "council",
        &job_id,
        "COUNCIL-SUMMARY-9Z",
    );
    fixture.teardown().await;
}

/// The live custodian's completion outlives an owner that cannot be served
/// when the job ends: the convener is not live and its mob is stopped, so it
/// cannot be revived. The outcome is committed and submitted durably, nothing
/// is recorded while the mob is stopped, and once the mob runs again the
/// completion is applied exactly once, with no restart (P3-B B1 and B2: the
/// live path waited on a bounded revival loop and then dropped the outcome
/// until the next restart).
#[tokio::test(flavor = "multi_thread")]
async fn a_live_completion_for_an_unservable_owner_is_applied_once_it_can_be_served() {
    let log = RequestLog::default();
    let gate = TurnGate::new();
    let _release_on_exit = OpenOnDrop(gate.clone());
    let inner = routed_script(log.clone(), Vec::new());
    let gate_for_script = gate.clone();
    let fixture = CouncilFixture::new_runtime_backed(move |request: &LlmRequest| {
        if !support::user_text(request).contains("bounded plain-text summary")
            && let Some(role) = support::role_in_request(request)
        {
            return ScriptedTurn::Gated(gate_for_script.clone(), format!("position from {role}"));
        }
        inner(request)
    });
    fixture.seed_source_mob(&["convener", "alice", "bob"]).await;
    let mob_id = fixture.source_mob_id().to_string();
    let convener = bind_surface(
        &fixture.state,
        member_session(&fixture, "convener").await,
        convener_authority(&mob_id, live_incarnation(&fixture.state, &mob_id).await),
    );
    let started = call(&convener.surface, "council", council_args(&fixture, None))
        .await
        .expect("council starts");
    let job_id = started["job_id"].as_str().expect("job id").to_string();
    gate.wait_entered(1).await;

    // The convener's mob stops and its executor is retired while the council
    // runs: when the council ends, the convener cannot be revived.
    let handle = source_handle(&fixture).await;
    handle.stop().await.expect("stop the convener's mob");
    let runtime = fixture
        .runtime_adapter
        .clone()
        .expect("runtime-backed fixture");
    runtime
        .unregister_session(&convener.session)
        .await
        .expect("the convener is not live");
    gate.open();

    // The council's terminal is committed on its custody record.
    let council_store = fixture.state.temporary_council_store_for_tests();
    let deadline = tokio::time::Instant::now() + Duration::from_mins(1);
    loop {
        let committed = council_store
            .list_all()
            .await
            .expect("council records")
            .into_iter()
            .any(|record| {
                record
                    .detached_job
                    .is_some_and(|job| job.job_id == job_id && job.terminal.is_some())
            });
        if committed {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the council's outcome was never committed"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        completion_records(
            &persisted_messages(fixture.service.as_ref(), &convener.session).await,
            &job_id
        )
        .is_empty(),
        "nothing is recorded while the convener cannot be served"
    );

    handle.resume().await.expect("the mob runs again");
    // Stopping the mob also ends the council's participants, so the council
    // itself may fail; what is delivered is whatever outcome it committed.
    wait_for_completion(&fixture, &convener.session, &job_id).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        completion_records(
            &persisted_messages(fixture.service.as_ref(), &convener.session).await,
            &job_id
        )
        .len(),
        1,
        "applied exactly once"
    );
    fixture.teardown().await;
}

/// P3-B B.4 at the producer: a completion the job's owner session already
/// took under `{tool}:{job_id}` (delivered live before an upgrade, or before
/// the member was repointed to another session) is not submitted again,
/// wherever the owner serves now: no continuation is committed and nothing
/// reaches the owner's current session. A completion not yet taken is
/// submitted, and once applied a repeat submission is skipped too.
#[tokio::test(flavor = "multi_thread")]
async fn the_sink_skips_a_completion_the_owner_session_already_took_even_after_a_repoint() {
    let fixture =
        CouncilFixture::new_runtime_backed(routed_script(RequestLog::default(), Vec::new()));
    fixture.seed_source_mob(&["forker", "successor"]).await;
    let handle = source_handle(&fixture).await;
    let taken = member_session(&fixture, "forker").await;
    let current = member_session(&fixture, "successor").await;
    let runtime = fixture
        .runtime_adapter
        .clone()
        .expect("runtime-backed fixture");
    let outcome = json!({"status": "completed", "text": CHILD_REPLY});
    support::admit_pre_upgrade_completion(
        &runtime,
        &handle,
        &AgentIdentity::from("forker"),
        &taken,
        "fork_off",
        "job-b4",
        BackgroundJobTerminalStatus::Completed,
        outcome.clone(),
    )
    .await
    .expect("the job's session takes the completion");
    wait_for_completion(&fixture, &taken, "job-b4").await;

    // The owner now serves on another session (as after a repoint).
    let skipped = fixture
        .state
        .submit_detached_completion_for_tests(
            Some((handle.clone(), AgentIdentity::from("successor"))),
            &taken,
            "fork_off",
            "job-b4",
            BackgroundJobTerminalStatus::Completed,
            outcome.clone(),
        )
        .await
        .expect("submit");
    assert_eq!(
        skipped,
        meerkat_mob_mcp::DetachedCompletionDelivered::AlreadyDelivered
    );
    let continuations = fixture.continuations.as_ref().expect("continuations");
    let status_reader = meerkat::ContinuationOwnerService::new(
        continuations.inbox.clone(),
        continuations.bindings.resolver().expect("bound resolver"),
        Arc::clone(&runtime),
    );
    assert_eq!(
        status_reader
            .continuation_status(
                &meerkat::ContinuationOwner::Member {
                    mob_id: fixture.source_mob_id().to_string(),
                    identity: "successor".to_string(),
                },
                &meerkat::ContinuationKey::new("fork_off:job-b4").expect("key"),
            )
            .await
            .expect("status"),
        meerkat::ContinuationStatus::NotCommitted,
        "nothing is committed for a completion already taken"
    );
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        completion_records(
            &persisted_messages(fixture.service.as_ref(), &current).await,
            "job-b4"
        )
        .is_empty(),
        "the owner's current session never sees it"
    );

    // A completion not yet taken is submitted, applied once, and a repeat
    // submission after it was applied is skipped.
    let submit = || {
        fixture.state.submit_detached_completion_for_tests(
            Some((handle.clone(), AgentIdentity::from("successor"))),
            &current,
            "fork_off",
            "job-b4-new",
            BackgroundJobTerminalStatus::Completed,
            outcome.clone(),
        )
    };
    assert_eq!(
        submit().await.expect("submit"),
        meerkat_mob_mcp::DetachedCompletionDelivered::Delivered
    );
    wait_for_completion(&fixture, &current, "job-b4-new").await;
    assert_eq!(
        submit().await.expect("submit again"),
        meerkat_mob_mcp::DetachedCompletionDelivered::AlreadyDelivered
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        completion_records(
            &persisted_messages(fixture.service.as_ref(), &current).await,
            "job-b4-new"
        )
        .len(),
        1
    );
    fixture.teardown().await;
}

/// The job owner confirms a fork_off outcome only from the mob that ran the
/// job, and a restarted host binds its continuations before it restores its
/// mobs. Until the restore is done a job it cannot find waits (a governed
/// completion stays pending instead of being refused for a mob that comes
/// back); once the mob set is complete the job is found, and a job no mob
/// holds is absent for good.
#[tokio::test(flavor = "multi_thread")]
async fn the_job_owner_waits_for_the_restore_before_calling_a_fork_job_absent() {
    let fixture = CouncilFixture::new_runtime_backed(routed_script(
        RequestLog::default(),
        vec![(CHILD_TASK, ChildReply::Text(CHILD_REPLY))],
    ));
    fixture.seed_source_mob(&["forker"]).await;
    let forker = member_surface(&fixture, "forker").await;
    let job_id = start_detached_fork(
        &forker,
        "restore-child",
        fork_args("restore-child", CHILD_TASK),
    )
    .await;
    wait_for_completion(&fixture, &forker.session, &job_id).await;

    let bindings = Arc::clone(
        &fixture
            .continuations
            .as_ref()
            .expect("continuations")
            .bindings,
    );
    let lookup = |job_id: &str| {
        let (bindings, job_id) = (Arc::clone(&bindings), job_id.to_string());
        async move {
            bindings
                .job_source()
                .expect("a bound job owner")
                .retained_job(&meerkat::ContinuationProducer::ForkOff, &job_id)
                .await
        }
    };
    assert!(matches!(
        lookup(&job_id).await,
        meerkat::RetainedJobLookup::Found(_)
    ));

    // The process dies; the restarted host binds before anything restores.
    fixture.shut_down_predecessor().await;
    let restarted = fixture.restart_state();
    assert!(
        matches!(
            lookup(&job_id).await,
            meerkat::RetainedJobLookup::Unavailable(_)
        ),
        "a job in a mob not restored yet waits"
    );
    assert!(matches!(
        lookup("never-forked").await,
        meerkat::RetainedJobLookup::Unavailable(_)
    ));

    // Any mob verb restores the mobs, and the set is complete.
    restarted
        .mob_handles_snapshot()
        .await
        .expect("restore the mobs");
    match lookup(&job_id).await {
        meerkat::RetainedJobLookup::Found(facts) => {
            assert_eq!(facts.owner_session_id, forker.session);
        }
        _ => panic!("the restored mob confirms its job"),
    }
    assert!(
        matches!(
            lookup("never-forked").await,
            meerkat::RetainedJobLookup::Absent
        ),
        "a job no mob holds once the set is complete is absent"
    );
    fixture.teardown().await;
}

/// Under the on-demand restore policy the mob that ran a fork_off job can be
/// known and not loaded when its completion is verified. The job owner then
/// answers that it cannot tell yet, never that the job is absent: an absent
/// job refuses the completion for good, and the mob that holds it is only
/// dormant. Once the mob is loaded the job is found where it ran, and with
/// every mob loaded a job none holds is absent.
#[tokio::test(flavor = "multi_thread")]
async fn a_fork_job_of_a_dormant_mob_waits_and_is_found_once_its_mob_is_loaded() {
    let fixture = CouncilFixture::new_runtime_backed(routed_script(
        RequestLog::default(),
        vec![(CHILD_TASK, ChildReply::Text(CHILD_REPLY))],
    ));
    fixture.seed_source_mob(&["forker"]).await;
    let forker = member_surface(&fixture, "forker").await;
    let job_id = start_detached_fork(
        &forker,
        "dormant-child",
        fork_args("dormant-child", CHILD_TASK),
    )
    .await;
    wait_for_completion(&fixture, &forker.session, &job_id).await;

    let bindings = Arc::clone(
        &fixture
            .continuations
            .as_ref()
            .expect("continuations")
            .bindings,
    );
    let lookup = |job_id: &str| {
        let (bindings, job_id) = (Arc::clone(&bindings), job_id.to_string());
        async move {
            bindings
                .job_source()
                .expect("a bound job owner")
                .retained_job(&meerkat::ContinuationProducer::ForkOff, &job_id)
                .await
        }
    };

    // The process dies; the restarted host restores on demand.
    fixture.shut_down_predecessor().await;
    let restarted = fixture.restart_state_on_demand();
    let inventory = restarted.mob_inventory().await.expect("the census");
    assert!(
        !inventory.dormant.is_empty(),
        "the job's mob is known and not loaded after the restart: managed {:?}",
        inventory.managed
    );
    assert!(
        matches!(
            lookup(&job_id).await,
            meerkat::RetainedJobLookup::Unavailable(_)
        ),
        "a job whose mob is not loaded waits; it is never absent"
    );
    assert!(
        matches!(
            lookup("never-forked").await,
            meerkat::RetainedJobLookup::Unavailable(_)
        ),
        "no job is absent while a mob that may hold it is not loaded"
    );

    // Something addresses the mob, and it is loaded.
    for mob_id in &inventory.dormant {
        restarted.mob_status(mob_id).await.expect("load the mob");
    }
    match lookup(&job_id).await {
        meerkat::RetainedJobLookup::Found(facts) => {
            assert_eq!(facts.owner_session_id, forker.session);
        }
        _ => panic!("the loaded mob confirms its job"),
    }
    assert!(
        matches!(
            lookup("never-forked").await,
            meerkat::RetainedJobLookup::Absent
        ),
        "with every mob loaded, a job none holds is absent"
    );
    fixture.teardown().await;
}

/// A member convenes a detached council whose participants live in another
/// mob. Its turn is over and its own mob holds no work, so the idle unload
/// makes that mob dormant while the council still runs. The council's outcome
/// is owed to the member all the same: the completion loads the member's mob
/// and reaches the member. It is never refused as owed to an owner that is
/// gone because the owner's mob was not loaded.
#[tokio::test(flavor = "multi_thread")]
async fn a_council_convened_by_a_member_reaches_it_after_its_mob_was_unloaded() {
    let log = RequestLog::default();
    let gate = TurnGate::new();
    let _release_on_exit = OpenOnDrop(gate.clone());
    let inner = routed_script(log.clone(), Vec::new());
    let gate_for_script = gate.clone();
    // The participants' discussion turns wait on the gate, so the council is
    // still running when the convener's mob is unloaded.
    let fixture = CouncilFixture::new_runtime_backed(move |request: &LlmRequest| {
        if !user_text(request).contains("bounded plain-text summary")
            && let Some(role) = role_in_request(request)
        {
            return ScriptedTurn::Gated(gate_for_script.clone(), format!("position from {role}"));
        }
        inner(request)
    });
    // A host that restores its mobs on demand. The participants' mob, and the
    // convener's own mob beside it, are created in it.
    let lazy = fixture.restart_state_on_demand();
    let source = fixture.source_mob_id();
    let convener_mob = meerkat_mob::MobId::from(format!("council-convener-{}", fixture.scope));
    for (mob_id, members) in [
        (&source, &["alice", "bob"][..]),
        (&convener_mob, &["convener"][..]),
    ] {
        lazy.mob_create_definition(council_definition(mob_id.as_str()))
            .await
            .expect("create the mob");
        for member in members {
            lazy.mob_spawn(
                mob_id,
                meerkat_mob::ProfileName::from("participant"),
                AgentIdentity::from(*member),
                Some(meerkat_mob::MobRuntimeMode::TurnDriven),
                Some(meerkat_mob::MobBackendKind::Session),
                None,
            )
            .await
            .unwrap_or_else(|error| panic!("seat {member}: {error}"));
        }
    }
    let convener_session = lazy
        .handle_for(&convener_mob)
        .await
        .expect("the convener's mob")
        .resolve_bridge_session_id(&AgentIdentity::from("convener"))
        .await
        .expect("the convener's session");
    // The participants' mob stays loaded: a host service holds it.
    let _participants_held = lazy
        .handle_for(&source)
        .await
        .expect("the participants' mob")
        .acquire_owner()
        .expect("an owner lease on the participants' mob");
    let convener = bind_surface(
        &lazy,
        convener_session,
        convener_authority(
            source.as_str(),
            live_incarnation(&lazy, source.as_str()).await,
        ),
    );

    let started = call(&convener.surface, "council", council_args(&fixture, None))
        .await
        .expect("council starts");
    assert_eq!(started["status"], "running", "{started}");
    let job_id = started["job_id"].as_str().expect("job id").to_string();
    gate.wait_entered(1).await;

    // A member that waits for a detached council holds no work in its mob:
    // the mob is idle, and the unload pass makes it dormant.
    let unloaded = lazy.unload_idle_mobs_for_tests().await;
    assert_eq!(
        unloaded,
        vec![convener_mob.clone()],
        "the convener's mob is idle while its council runs, and is unloaded"
    );
    assert!(
        lazy.mob_inventory()
            .await
            .expect("the inventory reads")
            .dormant
            .contains(&convener_mob),
        "the convener's mob is dormant"
    );
    gate.open();

    let record = wait_for_completion(&fixture, &convener.session, &job_id).await;
    assert_eq!(
        record.status,
        BackgroundJobTerminalStatus::Completed,
        "the council's outcome reaches the convener: {record:?}"
    );
    assert!(
        lazy.mob_inventory()
            .await
            .expect("the inventory reads")
            .managed
            .iter()
            .any(|(mob_id, _)| mob_id == &convener_mob),
        "the completion loaded the convener's mob"
    );
    // The fixture's own state was never used: the mobs are this state's.
    for (mob_id, handle) in lazy.mob_handles_snapshot().await.unwrap_or_default() {
        if lazy.mob_destroy(&mob_id).await.is_err() {
            let _ = handle.shutdown().await;
        }
    }
}

/// A continuation owed to a member of a mob this host does not manage waits
/// (the host may insert the mob's handle later), but only while the mob can
/// still come back. A mob this state destroyed, or one missing once the mob
/// set is known complete (persistent restore finished, or the host declared
/// its own restore done), is retired, so its rows strand instead of waiting
/// for good.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_address_of_a_mob_gone_for_good_is_retired() {
    let fixture =
        CouncilFixture::new_runtime_backed(routed_script(RequestLog::default(), Vec::new()));
    fixture.seed_source_mob(&["worker"]).await;
    let handle = source_handle(&fixture).await;
    let generation = handle
        .roster()
        .await
        .get_by_identity(&AgentIdentity::from("worker"))
        .expect("worker")
        .generation
        .get();
    let mob_id = fixture.source_mob_id();
    let address = meerkat::member_delivery_address(
        mob_id.as_str(),
        handle.incarnation(),
        "worker",
        generation,
    )
    .expect("address");
    let bindings = Arc::clone(
        &fixture
            .continuations
            .as_ref()
            .expect("continuations")
            .bindings,
    );
    assert!(matches!(
        bindings.resolve_address(&address).await,
        meerkat::AddressResolution::Session(_)
    ));

    // A handle kept here would own the mob database's observer, and the
    // destroy would leave its storage cleanup outstanding.
    drop(handle);
    fixture
        .state
        .mob_destroy(&mob_id)
        .await
        .expect("destroy the mob");
    assert_eq!(
        bindings.resolve_address(&address).await,
        meerkat::AddressResolution::Retired,
        "a mob this state destroyed never serves again"
    );
    let never =
        meerkat::member_delivery_address("never-existed", MobIncarnationId::mint(), "worker", 1)
            .expect("address");
    assert_eq!(
        bindings.resolve_address(&never).await,
        meerkat::AddressResolution::Retired,
        "a mob missing after the persistent restore is gone for good"
    );

    // A host that inserts restored handles itself (no persistent root): an
    // unknown mob waits until the host declares its restore done.
    let inserting = MobMcpState::new_with_runtime_adapter(
        fixture.service.clone(),
        fixture.runtime_adapter.clone(),
        meerkat_mob::MobControlPrincipal::Owner,
    )
    .expect("construct runtime authority")
    .into_shared();
    fixture.bind_continuations(&inserting);
    let late = meerkat::member_delivery_address("late-mob", MobIncarnationId::mint(), "worker", 1)
        .expect("address");
    assert_eq!(
        bindings.resolve_address(&late).await,
        meerkat::AddressResolution::NotServed,
        "its handle may still be inserted"
    );
    inserting.declare_mob_set_restored();
    assert_eq!(
        bindings.resolve_address(&late).await,
        meerkat::AddressResolution::Retired
    );
    fixture.teardown().await;
}

/// The fixture's role profile defaults to autonomous_host, which cannot run a
/// tracked turn. fork_off still works: the child runs turn-driven.
#[tokio::test(flavor = "multi_thread")]
async fn fork_off_of_an_autonomous_host_role_runs_the_child_turn_driven() {
    let fixture = CouncilFixture::new_runtime_backed(routed_script(
        RequestLog::default(),
        vec![(CHILD_TASK, ChildReply::Text(CHILD_REPLY))],
    ));
    fixture.seed_source_mob(&["forker"]).await;
    let handle = source_handle(&fixture).await;
    let role = handle
        .definition()
        .profiles
        .get(&meerkat_mob::ProfileName::from("participant"))
        .and_then(|binding| binding.as_inline())
        .expect("inline participant profile")
        .clone();
    assert_eq!(
        role.runtime_mode,
        meerkat_mob::MobRuntimeMode::AutonomousHost,
        "precondition: the role defaults to autonomous_host"
    );
    let forker = member_surface(&fixture, "forker").await;

    let job_id =
        start_detached_fork(&forker, "role-child", fork_args("role-child", CHILD_TASK)).await;
    let record = wait_for_completion(&fixture, &forker.session, &job_id).await;
    assert_eq!(
        record.status,
        BackgroundJobTerminalStatus::Completed,
        "{record:?}"
    );
    assert!(record.detail.contains(CHILD_REPLY), "{record:?}");
    let child = handle
        .get_member(&AgentIdentity::from("role-child"))
        .await
        .expect("get member")
        .expect("the completed child stays seated");
    assert_eq!(child.runtime_mode, meerkat_mob::MobRuntimeMode::TurnDriven);
    fixture.teardown().await;
}

// ===========================================================================
// Ownership on the agent surface
// ===========================================================================

/// Without manage scope the forker checks, lists and retires its own
/// children and nothing else; a session that is not a mob member and holds
/// no manage scope is denied outright.
#[tokio::test(flavor = "multi_thread")]
async fn forker_checks_lists_and_retires_only_its_own_children() {
    let fixture = CouncilFixture::new_runtime_backed(routed_script(
        RequestLog::default(),
        vec![(CHILD_TASK, ChildReply::Text(CHILD_REPLY))],
    ));
    fixture.seed_source_mob(&["forker", "bystander"]).await;
    let mob_id = fixture.source_mob_id().to_string();
    let forker = member_surface(&fixture, "forker").await;
    let bystander = member_surface(&fixture, "bystander").await;

    let job_id =
        start_detached_fork(&forker, "owned-child", fork_args("owned-child", CHILD_TASK)).await;
    wait_for_completion(&fixture, &forker.session, &job_id).await;

    let checked = call(
        &forker.surface,
        "mob_check_member",
        json!({"mob_id": mob_id, "member_id": "owned-child"}),
    )
    .await
    .expect("the forker checks its own child");
    assert_eq!(checked["output_preview"], CHILD_REPLY, "{checked}");
    for (surface, target) in [
        (&forker.surface, "bystander"),
        (&bystander.surface, "owned-child"),
    ] {
        for tool in MEMBER_ADDRESSED_TOOLS {
            assert!(
                matches!(
                    call(surface, tool, member_tool_args(tool, &mob_id, target)).await,
                    Err(ToolError::AccessDenied { .. })
                ),
                "{tool} on {target} must be denied to a non-owner without manage scope"
            );
        }
    }

    let listed = call(
        &forker.surface,
        "mob_list_members",
        json!({"mob_id": mob_id}),
    )
    .await
    .expect("owner view of the member list");
    assert_eq!(member_names(&listed), vec!["owned-child"], "{listed}");
    let listed = call(
        &bystander.surface,
        "mob_list_members",
        json!({"mob_id": mob_id}),
    )
    .await
    .expect("a member without children gets an empty owner view");
    assert!(member_names(&listed).is_empty(), "{listed}");

    let outsider = bind_surface(
        &fixture.state,
        SessionId::new(),
        forker_authority(&mob_id, live_incarnation(&fixture.state, &mob_id).await),
    );
    assert!(
        matches!(
            call(
                &outsider.surface,
                "mob_list_members",
                json!({"mob_id": mob_id})
            )
            .await,
            Err(ToolError::AccessDenied { .. })
        ),
        "a session that is not a member and has no manage scope sees nothing"
    );

    call(
        &forker.surface,
        "mob_retire_member",
        json!({"mob_id": mob_id, "member_id": "owned-child"}),
    )
    .await
    .expect("the forker retires its own child");
    let handle = source_handle(&fixture).await;
    assert_not_seated(&handle, "owned-child").await;
    assert!(
        handle
            .get_member(&AgentIdentity::from("bystander"))
            .await
            .unwrap()
            .is_some()
    );
    fixture.teardown().await;
}

/// A member's hold on its own children, and its owner view of the member
/// list, rest on its seat in the mob and on the spawn record, not on an
/// authority that names the mob. The forker's session with an authority
/// that names no mob at all checks, lists and retires its own child, is
/// still denied a member it does not own, and a bystander with such an
/// authority still gets its empty owner view: none of them is answered as
/// a caller of a mob it has nothing to do with.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_whose_authority_names_no_mob_keeps_its_owner_view_and_its_children() {
    let fixture = CouncilFixture::new_runtime_backed(routed_script(
        RequestLog::default(),
        vec![(CHILD_TASK, ChildReply::Text(CHILD_REPLY))],
    ));
    fixture.seed_source_mob(&["forker", "bystander"]).await;
    let mob_id = fixture.source_mob_id().to_string();
    let forker = member_surface(&fixture, "forker").await;
    let job_id =
        start_detached_fork(&forker, "kept-child", fork_args("kept-child", CHILD_TASK)).await;
    wait_for_completion(&fixture, &forker.session, &job_id).await;

    let names_no_mob = || {
        let authority =
            meerkat_runtime::mob_operator_authority::create_only_mob_operator_authority()
                .expect("generated authority");
        let authority =
            meerkat_runtime::mob_operator_authority::set_create_authority(&authority, false)
                .expect("no create scope");
        assert!(
            authority.managed_mob_scope().is_empty()
                && authority.spawn_profile_scope().is_empty()
                && authority.mob_incarnations().is_empty(),
            "the authority names no mob"
        );
        authority
    };
    let forker = bind_surface(&fixture.state, forker.session.clone(), names_no_mob());
    let bystander = bind_surface(
        &fixture.state,
        member_session(&fixture, "bystander").await,
        names_no_mob(),
    );

    let checked = call(
        &forker.surface,
        "mob_check_member",
        json!({"mob_id": mob_id, "member_id": "kept-child"}),
    )
    .await
    .expect("the forker checks its own child");
    assert_eq!(checked["output_preview"], CHILD_REPLY, "{checked}");
    let listed = call(
        &forker.surface,
        "mob_list_members",
        json!({"mob_id": mob_id}),
    )
    .await
    .expect("owner view of the member list");
    assert_eq!(member_names(&listed), vec!["kept-child"], "{listed}");
    let listed = call(
        &bystander.surface,
        "mob_list_members",
        json!({"mob_id": mob_id}),
    )
    .await
    .expect("a member without children gets an empty owner view");
    assert!(member_names(&listed).is_empty(), "{listed}");
    for (surface, target) in [
        (&forker.surface, "bystander"),
        (&bystander.surface, "kept-child"),
    ] {
        for tool in MEMBER_ADDRESSED_TOOLS {
            assert!(
                matches!(
                    call(surface, tool, member_tool_args(tool, &mob_id, target)).await,
                    Err(ToolError::AccessDenied { .. })
                ),
                "{tool} on {target} is denied to a member that does not own it"
            );
        }
    }

    call(
        &forker.surface,
        "mob_retire_member",
        json!({"mob_id": mob_id, "member_id": "kept-child"}),
    )
    .await
    .expect("the forker retires its own child");
    assert_not_seated(&source_handle(&fixture).await, "kept-child").await;
    fixture.teardown().await;
}

fn assert_member_absence(
    result: Result<Value, ToolError>,
    kind: &str,
    member: &str,
    context: &str,
) {
    match result {
        Err(ToolError::ExecutionFailedWithData { data, .. }) => {
            assert_eq!(data["kind"], kind, "{context}: {data}");
            assert_eq!(data["member_id"], member, "{context}: {data}");
            assert_eq!(data["retryable"], false, "{context}: {data}");
        }
        other => panic!("{context}: expected a typed {kind} error, got {other:?}"),
    }
}

/// #1234: a retired or missing target is typed not-found before ownership,
/// for manage-scope and non-manage callers alike. The spawner of a retired
/// child gets member_retired (the event log records the retirement), an
/// identity the mob never held gets member_not_found, and access_denied is
/// kept for a present member the caller does not own.
#[tokio::test(flavor = "multi_thread")]
async fn owned_member_tools_type_a_retired_or_missing_target_as_not_found() {
    let fixture = CouncilFixture::new_runtime_backed(routed_script(
        RequestLog::default(),
        vec![(CHILD_TASK, ChildReply::Text(CHILD_REPLY))],
    ));
    fixture.seed_source_mob(&["forker", "bystander"]).await;
    let mob_id = fixture.source_mob_id().to_string();
    let forker = member_surface(&fixture, "forker").await;
    let bystander = member_surface(&fixture, "bystander").await;
    let manager = bind_surface(
        &fixture.state,
        SessionId::new(),
        convener_authority(&mob_id, live_incarnation(&fixture.state, &mob_id).await),
    );

    let job_id =
        start_detached_fork(&forker, "gone-child", fork_args("gone-child", CHILD_TASK)).await;
    wait_for_completion(&fixture, &forker.session, &job_id).await;
    call(
        &forker.surface,
        "mob_check_member",
        json!({"mob_id": mob_id, "member_id": "gone-child"}),
    )
    .await
    .expect("the forker checks its present child");

    // Retired out from under its spawner, as by the idle sweep.
    let handle = source_handle(&fixture).await;
    handle
        .retire(AgentIdentity::from("gone-child"))
        .await
        .expect("retire the child");
    assert_not_seated(&handle, "gone-child").await;

    for tool in MEMBER_ADDRESSED_TOOLS {
        for (surface, who) in [
            (&forker.surface, "its spawner"),
            (&bystander.surface, "a non-owner"),
            (&manager.surface, "a manage-scope caller"),
        ] {
            assert_member_absence(
                call(surface, tool, member_tool_args(tool, &mob_id, "gone-child")).await,
                "member_retired",
                "gone-child",
                &format!("{tool} on a retired child by {who}"),
            );
        }
        for (surface, who) in [
            (&forker.surface, "a non-manage member"),
            (&manager.surface, "a manage-scope caller"),
        ] {
            assert_member_absence(
                call(
                    surface,
                    tool,
                    member_tool_args(tool, &mob_id, "never-seated"),
                )
                .await,
                "member_not_found",
                "never-seated",
                &format!("{tool} on an unknown identity by {who}"),
            );
        }
        assert!(
            matches!(
                call(
                    &forker.surface,
                    tool,
                    member_tool_args(tool, &mob_id, "bystander"),
                )
                .await,
                Err(ToolError::AccessDenied { .. })
            ),
            "{tool}: a present member the caller does not own stays access_denied"
        );
    }
    fixture.teardown().await;
}

/// A forks C, C forks D from inside its own running turn. A owns D through
/// C: it lists and checks D, which a bystander cannot. When C's opt-in
/// max_run elapses, C is cancelled and retired and so is its running child D.
#[tokio::test(flavor = "multi_thread")]
async fn autokill_cascades_down_the_spawn_tree_the_root_forker_owns() {
    const C_TASK: &str = "C-TASK-2K keep working";
    const D_TASK: &str = "D-TASK-8M keep working";
    // Never opened while the test runs: C and D run until something ends them.
    let gate = TurnGate::new();
    let _release_on_exit = OpenOnDrop(gate.clone());
    let fixture = CouncilFixture::new_runtime_backed(routed_script(
        RequestLog::default(),
        vec![
            (D_TASK, ChildReply::Gated(gate.clone(), "D done")),
            (C_TASK, ChildReply::Gated(gate.clone(), "C done")),
        ],
    ));
    fixture.seed_source_mob(&["tree-a", "bystander"]).await;
    let mob_id = fixture.source_mob_id().to_string();
    let a = member_surface(&fixture, "tree-a").await;
    let bystander = member_surface(&fixture, "bystander").await;

    let c_job = start_detached_fork(
        &a,
        "tree-c",
        json!({"member_id": "tree-c", "task": C_TASK, "max_run_secs": 4}),
    )
    .await;
    gate.wait_entered(1).await;
    let c = member_surface(&fixture, "tree-c").await;
    start_detached_fork(&c, "tree-d", fork_args("tree-d", D_TASK)).await;
    gate.wait_entered(2).await;
    let handle = source_handle(&fixture).await;
    assert_eq!(
        spawned_by(&handle, "tree-d").await,
        Some(AgentIdentity::from("tree-c"))
    );

    let listed = call(&a.surface, "mob_list_members", json!({"mob_id": mob_id}))
        .await
        .expect("owner view");
    assert_eq!(
        member_names(&listed),
        vec!["tree-c", "tree-d"],
        "the root forker's view covers its whole subtree: {listed}"
    );
    call(
        &a.surface,
        "mob_check_member",
        json!({"mob_id": mob_id, "member_id": "tree-d"}),
    )
    .await
    .expect("the root forker checks its grandchild");
    assert!(matches!(
        call(
            &bystander.surface,
            "mob_check_member",
            json!({"mob_id": mob_id, "member_id": "tree-d"}),
        )
        .await,
        Err(ToolError::AccessDenied { .. })
    ));

    let record = wait_for_completion(&fixture, &a.session, &c_job).await;
    // An autokill is Terminated, live as after a restart (the re-link).
    assert_eq!(
        record.status,
        BackgroundJobTerminalStatus::Terminated,
        "{record:?}"
    );
    assert!(record.detail.contains("max_run_elapsed"), "{record:?}");
    assert_not_seated(&handle, "tree-c").await;
    assert_not_seated(&handle, "tree-d").await;
    assert!(
        handle
            .get_member(&AgentIdentity::from("tree-a"))
            .await
            .unwrap()
            .is_some(),
        "the root forker is untouched"
    );
    fixture.teardown().await;
}

/// The root forker retires a grandchild directly, and retiring a child
/// through the tool retires the child's own children too.
#[tokio::test(flavor = "multi_thread")]
async fn root_forker_retires_a_grandchild_and_retirement_cascades() {
    let fixture = CouncilFixture::new_runtime_backed(routed_script(
        RequestLog::default(),
        vec![(CHILD_TASK, ChildReply::Text(CHILD_REPLY))],
    ));
    fixture.seed_source_mob(&["tree-a"]).await;
    let mob_id = fixture.source_mob_id().to_string();
    let a = member_surface(&fixture, "tree-a").await;

    let c_job = start_detached_fork(&a, "tree-c", fork_args("tree-c", CHILD_TASK)).await;
    wait_for_completion(&fixture, &a.session, &c_job).await;
    let c = member_surface(&fixture, "tree-c").await;
    for grandchild in ["tree-d1", "tree-d2"] {
        let job = start_detached_fork(&c, grandchild, fork_args(grandchild, CHILD_TASK)).await;
        wait_for_completion(&fixture, &c.session, &job).await;
    }
    let handle = source_handle(&fixture).await;

    call(
        &a.surface,
        "mob_retire_member",
        json!({"mob_id": mob_id, "member_id": "tree-d1"}),
    )
    .await
    .expect("the root forker retires its grandchild");
    assert_not_seated(&handle, "tree-d1").await;
    assert_eq!(
        spawned_by(&handle, "tree-c").await,
        Some(AgentIdentity::from("tree-a")),
        "retiring a grandchild leaves its parent seated"
    );

    call(
        &a.surface,
        "mob_retire_member",
        json!({"mob_id": mob_id, "member_id": "tree-c"}),
    )
    .await
    .expect("the root forker retires its child");
    assert_not_seated(&handle, "tree-c").await;
    assert_not_seated(&handle, "tree-d2").await;
    fixture.teardown().await;
}

/// Ownership is durable: it survives a mob stop/resume, a restart of the
/// mob state over the same durable stores, and a successor-spec respawn.
#[tokio::test(flavor = "multi_thread")]
async fn spawned_by_survives_resume_restart_and_successor_respawn() {
    let fixture = CouncilFixture::new_runtime_backed(routed_script(
        RequestLog::default(),
        vec![(CHILD_TASK, ChildReply::Text(CHILD_REPLY))],
    ));
    fixture.seed_source_mob(&["forker"]).await;
    let mob_id = fixture.source_mob_id();
    let forker = member_surface(&fixture, "forker").await;
    let job = start_detached_fork(&forker, "kept-child", fork_args("kept-child", CHILD_TASK)).await;
    wait_for_completion(&fixture, &forker.session, &job).await;
    let owner = Some(AgentIdentity::from("forker"));

    fixture.state.mob_stop(&mob_id).await.expect("stop");
    fixture.state.mob_resume(&mob_id).await.expect("resume");
    let handle = source_handle(&fixture).await;
    assert_eq!(
        spawned_by(&handle, "kept-child").await,
        owner,
        "after resume"
    );
    call(
        &forker.surface,
        "mob_check_member",
        json!({"mob_id": mob_id.as_str(), "member_id": "kept-child"}),
    )
    .await
    .expect("the forker still owns its child after resume");

    // Restart: quiesce this state's actors, then reopen the same stores.
    handle.shutdown().await.expect("quiesce the source mob");
    let restarted = fixture.restart_state();
    let restored = restarted.handle_for(&mob_id).await.expect("restored mob");
    assert_eq!(
        spawned_by(&restored, "kept-child").await,
        owner,
        "after restart"
    );
    let forker_after_restart = bind_surface(
        &restarted,
        forker.session.clone(),
        forker_authority(mob_id.as_str(), restored.live_incarnation()),
    );
    // The restored mob's fork re-link pass reads its children's status
    // concurrently; the forker's check neither waits on it nor is refused.
    call(
        &forker_after_restart.surface,
        "mob_check_member",
        json!({"mob_id": mob_id.as_str(), "member_id": "kept-child"}),
    )
    .await
    .expect("the forker still owns its child after a restart");

    let mut successor = SpawnMemberSpec::new("participant", AgentIdentity::from("kept-child"));
    successor.runtime_mode = Some(meerkat_mob::MobRuntimeMode::TurnDriven);
    restored
        .respawn_with_successor_spec(successor)
        .await
        .expect("successor respawn");
    assert_eq!(
        spawned_by(&restored, "kept-child").await,
        owner,
        "after a successor-spec respawn"
    );
    call_when_admitted(
        &forker_after_restart.surface,
        "mob_retire_member",
        json!({"mob_id": mob_id.as_str(), "member_id": "kept-child"}),
    )
    .await
    .expect("the forker retires its respawned child");
    assert_not_seated(&restored, "kept-child").await;

    let handles = restarted.mob_handles_snapshot().await.unwrap_or_default();
    for (id, handle) in handles {
        if restarted.mob_destroy(&id).await.is_err() {
            let _ = handle.shutdown().await;
        }
    }
    fixture.teardown().await;
}

/// A detached fork_off whose tool call is dropped while the child's handoff
/// is in flight never strands the child (lifecycle review: the relieved
/// task's synchronous tail can finish after the call was dropped). The test
/// stops polling the call once the child is seated, lets the fork finish on
/// its own task, then drops the call: the child's completion must still
/// reach the forker, although the forker never saw the job id.
#[tokio::test(flavor = "multi_thread")]
async fn a_fork_off_call_dropped_mid_handoff_still_delivers_its_child() {
    let fixture = CouncilFixture::new_runtime_backed(routed_script(
        RequestLog::default(),
        vec![(CHILD_TASK, ChildReply::Text(CHILD_REPLY))],
    ));
    fixture.seed_source_mob(&["forker"]).await;
    let forker = member_surface(&fixture, "forker").await;
    let handle = source_handle(&fixture).await;
    let child = AgentIdentity::from("dropped-call-child");
    let raw = serde_json::value::RawValue::from_string(
        fork_args("dropped-call-child", CHILD_TASK).to_string(),
    )
    .unwrap();
    let mut call_future = forker.surface.dispatch(ToolCallView {
        id: "dropped-call",
        name: "fork_off",
        args: &raw,
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        if futures::poll!(call_future.as_mut()).is_ready() {
            // The call finished before it could be dropped mid-handoff; the
            // delivery below must hold either way.
            break;
        }
        if handle.get_member(&child).await.unwrap().is_some() {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the child was never seated"
        );
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    // Stop polling: the fork finishes on its relieved task. Then drop.
    tokio::time::sleep(Duration::from_millis(500)).await;
    drop(call_future);

    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        let messages = persisted_messages(fixture.service.as_ref(), &forker.session).await;
        let delivered = messages.iter().any(|message| {
            matches!(message, Message::SystemNotice(notice) if notice.blocks.iter().any(|block| {
                matches!(
                    block,
                    SystemNoticeBlock::BackgroundJob { persisted: true, detail: Some(detail), .. }
                        if detail.contains(CHILD_REPLY)
                )
            }))
        });
        if delivered {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the dropped call's child was stranded: no completion reached the forker"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    fixture.teardown().await;
}

/// Observation must not wait for the child's turn: the forker checks a child
/// that is still mid-turn and gets its status back promptly. (mob_check_member
/// is how the fork_off description tells the forker to watch a running child.)
#[tokio::test(flavor = "multi_thread")]
async fn forker_observes_a_running_child_without_waiting_for_its_turn() {
    let gate = TurnGate::new();
    let _release_on_exit = OpenOnDrop(gate.clone());
    let fixture = CouncilFixture::new_runtime_backed(routed_script(
        RequestLog::default(),
        vec![(CHILD_TASK, ChildReply::Gated(gate.clone(), CHILD_REPLY))],
    ));
    fixture.seed_source_mob(&["forker"]).await;
    let mob_id = fixture.source_mob_id().to_string();
    let forker = member_surface(&fixture, "forker").await;
    start_detached_fork(&forker, "busy-child", fork_args("busy-child", CHILD_TASK)).await;
    gate.wait_entered(1).await;

    let checked = tokio::time::timeout(
        Duration::from_secs(10),
        call(
            &forker.surface,
            "mob_check_member",
            json!({"mob_id": mob_id, "member_id": "busy-child"}),
        ),
    )
    .await
    .expect("mob_check_member must not wait for the child's running turn")
    .expect("the forker checks its running child");
    assert_eq!(checked["is_final"], false, "{checked}");
    assert_ne!(
        checked["output_preview"], CHILD_REPLY,
        "the child has not replied yet: {checked}"
    );
    // The read says, typed, that the child is mid-turn, and in plain words
    // which fields are as of its last completed turn.
    assert_eq!(checked["progress"]["run_state"], "run_open", "{checked}");
    assert!(
        checked["note"]
            .as_str()
            .is_some_and(|note| note.contains("still running")),
        "{checked}"
    );
    gate.open();
    fixture.teardown().await;
}

/// Marker of a forker turn held open at its model call.
const FORKER_HOLD: &str = "FORKER-HOLD-3K keep this turn open";

/// The field incident: an operator harness polled the forker's status
/// while the forker was mid-turn, each read of the busy forker held the mob's
/// single status permit, and the forker's own `mob_check_member` on its idle
/// fork child was refused (`observation_lane_saturated`). The check must
/// succeed on its first attempt, with no retry loop to hide a refusal.
#[tokio::test(flavor = "multi_thread")]
async fn forker_checks_its_idle_child_while_an_operator_reads_the_busy_forker() {
    let gate = TurnGate::new();
    let _release_on_exit = OpenOnDrop(gate.clone());
    let fixture = CouncilFixture::new_runtime_backed(routed_script(
        RequestLog::default(),
        vec![
            (CHILD_TASK, ChildReply::Text(CHILD_REPLY)),
            (
                FORKER_HOLD,
                ChildReply::Gated(gate.clone(), FOLLOW_UP_REPLY),
            ),
        ],
    ));
    fixture.seed_source_mob(&["forker"]).await;
    let mob_id = fixture.source_mob_id();
    let forker = member_surface(&fixture, "forker").await;
    let job_id =
        start_detached_fork(&forker, "idle-child", fork_args("idle-child", CHILD_TASK)).await;
    wait_for_completion(&fixture, &forker.session, &job_id).await;

    // The forker is mid-turn: its session task serves no status request.
    let handle = source_handle(&fixture).await;
    let spec = BoundedResultSpec::new("held", 4096).expect("bounded result spec");
    let held_turn = handle
        .start_work_for_identity_bounded(
            AgentIdentity::from("forker"),
            WorkSpec::new(
                ContentInput::Text(FORKER_HOLD.to_string()),
                WorkOrigin::Internal,
            ),
            HandlingMode::Queue,
            spec.clone(),
        )
        .await
        .expect("start the held forker turn");
    gate.wait_entered(1).await;

    // An operator keeps reading the busy forker's status, as the harness's
    // once-a-second identity inspection did; each read of a busy member runs
    // for at least the execution-snapshot bound.
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let operator = {
        let state = Arc::clone(&fixture.state);
        let mob_id = mob_id.clone();
        let stop = Arc::clone(&stop);
        tokio::spawn(async move {
            let mut longest = Duration::ZERO;
            while !stop.load(std::sync::atomic::Ordering::SeqCst) {
                let started = std::time::Instant::now();
                let _ = state
                    .mob_member_status(&mob_id, &AgentIdentity::from("forker"))
                    .await;
                longest = longest.max(started.elapsed());
            }
            longest
        })
    };
    tokio::time::sleep(Duration::from_millis(50)).await;

    let checked = tokio::time::timeout(
        Duration::from_secs(10),
        call(
            &forker.surface,
            "mob_check_member",
            json!({"mob_id": mob_id.as_str(), "member_id": "idle-child"}),
        ),
    )
    .await
    .expect("the check does not wait on the operator's read of the forker")
    .expect("the forker's check of its idle child succeeds on the first attempt");
    assert_eq!(checked["output_preview"], CHILD_REPLY, "{checked}");
    assert!(
        checked.get("preview_unavailable").is_none(),
        "the idle child's preview is observed: {checked}"
    );

    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    let longest_operator_read = operator.await.expect("operator poller");
    assert!(
        longest_operator_read >= Duration::from_millis(200),
        "the operator's reads of the busy forker were held open: {longest_operator_read:?}"
    );
    gate.open();
    tokio::time::timeout(Duration::from_mins(1), held_turn.wait_bounded(spec))
        .await
        .expect("the held forker turn finishes once released")
        .expect("the held forker turn completes");
    fixture.teardown().await;
}

// ===========================================================================
// A result is never owed where it cannot be delivered
// ===========================================================================

/// An owner hook that never has to act in these tests: it reports the owner
/// gone if the custodian ever asks.
struct AbsentOwnerHost;

#[async_trait::async_trait]
impl meerkat_mob_mcp::DetachedOwnerHost for AbsentOwnerHost {
    async fn ensure_owner_live(
        &self,
        _session_id: &SessionId,
    ) -> Result<(), meerkat_mob_mcp::DetachedOwnerError> {
        Err(meerkat_mob_mcp::DetachedOwnerError::OwnerGone {
            detail: "a test session with no durable record".to_string(),
        })
    }
}

/// The detached route is decided per caller. On a host without an owner
/// hook, a mob member's call runs detached (its mob revives it to receive the
/// result) and a plain session's call does not (`no_owner_revival_host`);
/// with an owner hook a plain session's call runs detached too. fork_off and
/// council share this decision (fork_off already requires a member caller).
#[tokio::test(flavor = "multi_thread")]
async fn the_detached_route_requires_an_owner_that_can_be_revived() {
    let fixture =
        CouncilFixture::new_runtime_backed(routed_script(RequestLog::default(), Vec::new()));
    fixture.seed_source_mob(&["forker"]).await;
    let member = member_session(&fixture, "forker").await;
    let plain = SessionId::new();

    assert_eq!(
        fixture
            .state
            .detached_delivery_blocked_because_for(&member)
            .await,
        None,
        "a member's result is delivered detached"
    );
    assert_eq!(
        fixture
            .state
            .detached_delivery_blocked_because_for(&plain)
            .await,
        Some(DetachedDeliveryUnavailable::NoOwnerRevivalHost),
        "a plain session on a hookless host is not owed a detached result"
    );
    fixture
        .state
        .set_detached_owner_host(Some(Arc::new(AbsentOwnerHost)));
    assert_eq!(
        fixture
            .state
            .detached_delivery_blocked_because_for(&plain)
            .await,
        None,
        "an owner hook makes a plain session's result deliverable"
    );
    fixture.teardown().await;
}

/// No detached job is bound to any council in the state's council store.
async fn owed_council_jobs(fixture: &CouncilFixture) -> usize {
    fixture
        .state
        .temporary_council_store_for_tests()
        .list_all()
        .await
        .expect("list councils")
        .iter()
        .filter(|record| record.detached_job.is_some())
        .count()
}

/// A plain-session convener (a top-level REST, MCP-server or keep-alive CLI
/// session) on a host without an owner hook: the council runs in the turn and
/// its sealed result comes back in the call, with the typed reason, and no
/// job is owed.
#[tokio::test(flavor = "multi_thread")]
async fn a_plain_session_convener_on_a_hookless_host_gets_the_council_in_turn() {
    let fixture =
        CouncilFixture::new_runtime_backed(routed_script(RequestLog::default(), Vec::new()));
    fixture.seed_source_mob(&["alice", "bob"]).await;
    let mob_id = fixture.source_mob_id().to_string();
    let convener = standalone_convener(&fixture, &mob_id).await;

    let outcome = dispatch(
        &convener.surface,
        "council",
        council_args(&fixture, Some("plain-in-turn")),
    )
    .await
    .expect("the council returns its sealed result in the call");
    let result = result_json(&outcome);
    assert!(
        result.get("job_id").is_none(),
        "no job for a convener the result could not reach later: {result}"
    );
    assert!(
        result["result"].to_string().contains("COUNCIL-SUMMARY-9Z"),
        "the sealed result is in the call: {result}"
    );
    assert_eq!(
        result["blocked_because"], "no_owner_revival_host",
        "the result says, typed, why the call ran in the turn: {result}"
    );
    assert_eq!(owed_council_jobs(&fixture).await, 0, "no job is owed");
    fixture.teardown().await;
}

const WRITER_PARENT: &str = "MEERKAT_TEST_COUNCIL_WRITER_PARENT";
const WRITER_MEMBER_SCOPE: &str = "MEERKAT_TEST_COUNCIL_MEMBER_SCOPE";
const ADOPTED_CONVENER: &str = "adopted-convener";
const WRITER_MARKER: &str = "Fixture: this session was created in the writer process.";
const WRITER_RECEIPT: &str = "writer-session.json";

fn assert_writer_marker(session: &meerkat_core::Session) {
    assert!(
        session.messages().iter().any(|message| {
            matches!(message, Message::System(row) if row.content.contains(WRITER_MARKER))
        }),
        "the committed session must contain the writer's System row"
    );
}

/// The writer opens only a directory it creates. An unfiltered run of ignored
/// tests without a parent leaves no state. The parent requires the receipt,
/// not just a successful libtest exit.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "writer subprocess of the prior-process council caller test"]
async fn prior_process_council_writer() {
    use meerkat_core::service::SessionService;

    let Some(parent) = std::env::var_os(WRITER_PARENT) else {
        return;
    };
    let parent = std::path::PathBuf::from(parent);
    let root = parent.join("realm");
    std::fs::create_dir(&root).expect("writer requires a fresh fixture realm");
    let mut fixture =
        CouncilFixture::open_on_disk(&root, |_| panic!("a deferred create has no turn"));
    let service = fixture.state.session_service();
    let id = if let Ok(scope) = std::env::var(WRITER_MEMBER_SCOPE) {
        // The writer's mob journal is process-local, but its session is not.
        // A real member birth writes the member binding. The reader must
        // explicitly seat and wake that session on its own mob journal.
        fixture.scope = scope;
        let definition = council_definition(fixture.source_mob_id().as_str());
        let mob = meerkat_mob::MobBuilder::new(definition, meerkat_mob::MobStorage::in_memory())
            .with_session_service(service.clone())
            .with_runtime_adapter(fixture.runtime_adapter.clone().expect("writer runtime"))
            .create()
            .await
            .expect("create writer mob");
        let member = AgentIdentity::from(ADOPTED_CONVENER);
        mob.spawn_spec(
            SpawnMemberSpec::new("participant", member.clone())
                .with_additional_instructions(vec![WRITER_MARKER.to_owned()])
                .with_runtime_mode(meerkat_mob::MobRuntimeMode::TurnDriven),
        )
        .await
        .expect("provision writer member");
        let id = mob
            .resolve_bridge_session_id(&member)
            .await
            .expect("writer member session");
        assert!(service.standalone_tool_caller_actor(&id).await.is_none());
        mob.shutdown().await.expect("stop writer mob");
        id
    } else {
        let mut request = convener_request(None);
        request.system_prompt = meerkat_core::SystemPromptOverride::Set(WRITER_MARKER.into());
        let id = fixture
            .service
            .create_session(request)
            .await
            .expect("mint session")
            .session_id;
        let actor = service
            .standalone_tool_caller_actor(&id)
            .await
            .expect("writer's fresh mint");
        assert_eq!(actor.session_id(), &id);
        assert!(actor.is_current_standalone_mint());
        id
    };
    let saved = service
        .load_persisted_session(&id)
        .await
        .expect("read committed session")
        .expect("writer committed its session");
    assert_eq!(saved.id(), &id);
    assert_writer_marker(&saved);
    fixture
        .service
        .try_shutdown()
        .await
        .expect("close the writer service");
    std::fs::write(root.join(WRITER_RECEIPT), serde_json::to_vec(&id).unwrap())
        .expect("record the session ID, not its contents or actor witness");
}

async fn session_from_exited_writer(
    parent: &std::path::Path,
    member_scope: Option<&str>,
) -> SessionId {
    #[expect(
        clippy::disallowed_methods,
        reason = "the cold-restart fixture must run this test executable in a separate process"
    )]
    let mut command = tokio::process::Command::new(std::env::current_exe().expect("test binary"));
    command.env_clear();
    if let Some(scope) = member_scope {
        command.env(WRITER_MEMBER_SCOPE, scope);
    }
    // Keep the native test binary's loader configuration and test stack, not
    // provider keys or host configuration. All fixture data is disposable.
    for key in [
        "PATH",
        "SystemRoot",
        "LD_LIBRARY_PATH",
        "DYLD_LIBRARY_PATH",
        "DYLD_FALLBACK_LIBRARY_PATH",
        "RUST_MIN_STACK",
    ] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    let mut child = command
        .args([
            "--exact",
            "prior_process_council_writer",
            "--ignored",
            "--test-threads=1",
        ])
        .env(WRITER_PARENT, parent)
        .env("HOME", parent)
        .env("USERPROFILE", parent)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .expect("start the writer process");
    let status = match tokio::time::timeout(Duration::from_mins(2), child.wait()).await {
        Ok(result) => result.expect("wait for writer exit"),
        Err(_) => {
            child
                .kill()
                .await
                .expect("kill and reap the timed-out writer");
            panic!("the writer did not exit within its deadline");
        }
    };
    assert!(status.success(), "writer failed: {status}");
    let receipt =
        std::fs::read(parent.join("realm").join(WRITER_RECEIPT)).expect("writer ran to completion");
    serde_json::from_slice(&receipt).expect("writer's session ID")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_resumed_prior_process_session_is_not_a_standalone_council_mint() {
    let temp = tempfile::tempdir().expect("parent-owned temporary directory");
    let id = session_from_exited_writer(temp.path(), None).await;
    let fixture = CouncilFixture::open_on_disk(
        &temp.path().join("realm"),
        routed_script(RequestLog::default(), Vec::new()),
    );
    let service = fixture.state.session_service();
    assert!(
        !service
            .live_session_actor_registered(&id)
            .await
            .expect("cold actor table")
    );
    let saved = service
        .load_persisted_session(&id)
        .await
        .expect("read the writer's session")
        .expect("the committed session survived writer exit");
    assert_eq!(saved.id(), &id);
    assert_writer_marker(&saved);

    fixture.seed_source_mob(&["alice", "bob"]).await;
    let mob_id = fixture.source_mob_id().to_string();
    let mut build = meerkat_core::service::SessionBuildOptions::default();
    build.resume_existing_session(saved);
    let resumed = convener_with_build(&fixture, &mob_id, Some(build)).await;
    assert_eq!(resumed.session, id);
    assert!(
        service
            .live_session_actor_registered(&id)
            .await
            .expect("resumed actor is registered")
    );
    let live = fixture
        .service
        .export_live_session(&id)
        .await
        .expect("read the resumed actor");
    assert_eq!(live.id(), &id);
    assert_writer_marker(&live);
    assert!(service.standalone_tool_caller_actor(&id).await.is_none());
    let label = "after-writer-exit";
    let args = council_args(&fixture, Some(label));
    assert!(
        matches!(dispatch(&resumed.surface, "council", args.clone()).await,
        Err(ToolError::AccessDenied { name }) if name == "council")
    );
    let store = fixture.state.temporary_council_store_for_tests();
    assert!(
        store
            .load(&fixture.council_id(label))
            .await
            .expect("read council after refusal")
            .is_none()
    );
    assert_eq!(owed_council_jobs(&fixture).await, 0);

    // Hold the source, grants, tool arguments and even the council ID fixed.
    // On the same reader host an actual new allocation can complete this call.
    let fresh = standalone_convener(&fixture, &mob_id).await;
    assert_ne!(fresh.session, id);
    assert!(
        service
            .standalone_tool_caller_actor(&fresh.session)
            .await
            .is_some()
    );
    let outcome = dispatch(&fresh.surface, "council", args)
        .await
        .expect("fresh convener's council");
    let result = result_json(&outcome);
    assert_eq!(
        result["blocked_because"], "no_owner_revival_host",
        "{result}"
    );
    assert!(
        result["result"].to_string().contains(COUNCIL_SUMMARY),
        "{result}"
    );
    assert!(
        store
            .load(&fixture.council_id(label))
            .await
            .expect("read completed council")
            .is_some()
    );
    fixture.teardown().await;
}

/// The reader can seat a cold session that a previous host built for this
/// same member. No standalone mint, live actor or prior mob journal is carried.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_adopted_prior_process_session_receives_its_own_completed_council() {
    let temp = tempfile::tempdir().expect("reader owns the fixture realm");
    let scope = uuid::Uuid::new_v4().simple().to_string()[..12].to_owned();
    let id = session_from_exited_writer(temp.path(), Some(&scope)).await;
    let mut fixture = CouncilFixture::open_on_disk(
        &temp.path().join("realm"),
        routed_script(RequestLog::default(), Vec::new()),
    );
    fixture.scope = scope;
    let service = fixture.state.session_service();
    let saved = service
        .load_persisted_session(&id)
        .await
        .expect("read the writer's session")
        .expect("committed session");
    assert_eq!(saved.id(), &id);
    assert_writer_marker(&saved);
    assert!(
        !service
            .live_session_actor_registered(&id)
            .await
            .expect("cold actor table")
    );

    let metadata = saved.session_metadata().expect("writer's durable metadata");
    let binding = metadata
        .mob_member_binding
        .as_ref()
        .expect("writer's member binding");
    assert_eq!(binding.mob_id, fixture.source_mob_id().as_str());
    assert_eq!(binding.member, ADOPTED_CONVENER);
    assert_eq!(binding.role, "participant");
    fixture.seed_source_mob(&["alice", "bob"]).await;
    let handle = source_handle(&fixture).await;
    let member = AgentIdentity::from(ADOPTED_CONVENER);
    let outcomes = handle
        .seat_dormant_members(vec![
            SpawnMemberSpec::new(
                meerkat_mob::ProfileName::from("participant"),
                member.clone(),
            )
            .with_runtime_mode(meerkat_mob::MobRuntimeMode::TurnDriven)
            .with_launch_mode(meerkat_mob::MemberLaunchMode::Resume {
                bridge_session_id: id.clone(),
                resume_from_role: None,
            }),
        ])
        .await
        .expect("host seats the cold member");
    assert!(
        matches!(outcomes.as_slice(), [meerkat_mob::DormantSeatOutcome::Seated {
        agent_identity, session_id,
    }] if agent_identity == &member && session_id == &id),
        "{outcomes:?}"
    );
    assert!(
        !service
            .live_session_actor_registered(&id)
            .await
            .expect("seating runs no actor")
    );
    handle
        .ensure_member_live(&member)
        .await
        .expect("wake the seated member");
    let session = handle
        .resolve_bridge_session_id(&member)
        .await
        .expect("member session");
    assert_eq!(session, id);
    assert!(
        service
            .live_session_actor_registered(&id)
            .await
            .expect("member actor")
    );
    assert!(service.standalone_tool_caller_actor(&id).await.is_none());

    let source = fixture.source_mob_id();
    let convener = bind_surface(
        &fixture.state,
        session,
        convener_authority(source.as_str(), handle.live_incarnation()),
    );
    let label = "adopted-after-writer-exit";
    let started = call(
        &convener.surface,
        "council",
        council_args(&fixture, Some(label)),
    )
    .await
    .expect("the live member starts its council");
    assert_eq!(started["council_id"], fixture.council_id(label).as_str());
    assert_eq!(started["status"], "running");
    let job = started["job_id"]
        .as_str()
        .expect("the member owns a detached job");
    let completion = wait_for_completion(&fixture, &id, job).await;
    assert_eq!(completion.status, BackgroundJobTerminalStatus::Completed);
    let outcome: Value = serde_json::from_str(&completion.detail).expect("sealed council");
    assert_eq!(outcome["result"]["exit_reason"]["reason"], "completed");
    let saved = service
        .load_persisted_session(&id)
        .await
        .expect("read owner")
        .expect("owner still exists");
    assert_writer_marker(&saved);
    assert_one_completion_record(saved.messages(), "council", job, COUNCIL_SUMMARY);
    fixture.teardown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_dormant_adoption_leaves_the_live_standalone_actor_unchanged() {
    let fixture =
        CouncilFixture::new_runtime_backed(routed_script(RequestLog::default(), Vec::new()));
    fixture.seed_source_mob(&["alice", "bob"]).await;
    let mob_id = fixture.source_mob_id().to_string();
    let root = standalone_convener(&fixture, &mob_id).await;
    let service = fixture.state.session_service();
    let actor = service
        .standalone_tool_caller_actor(&root.session)
        .await
        .expect("fresh actor");
    let handle = source_handle(&fixture).await;
    let member = AgentIdentity::from("proposed-member");
    let outcomes = handle
        .seat_dormant_members(vec![
            SpawnMemberSpec::new(
                meerkat_mob::ProfileName::from("participant"),
                member.clone(),
            )
            .with_launch_mode(meerkat_mob::MemberLaunchMode::Resume {
                bridge_session_id: root.session.clone(),
                resume_from_role: None,
            }),
        ])
        .await
        .expect("per-member seat result");
    assert!(
        matches!(outcomes.as_slice(), [meerkat_mob::DormantSeatOutcome::Refused {
        agent_identity, error: meerkat_mob::MobError::SessionError(meerkat_core::SessionError::Busy { id }),
    }] if agent_identity == &member && id == &root.session),
        "{outcomes:?}"
    );
    assert!(handle.resolve_bridge_session_id(&member).await.is_none());
    assert_eq!(
        service.standalone_tool_caller_actor(&root.session).await,
        Some(actor)
    );
    fixture.teardown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_id_supplied_without_its_allocation_does_not_attest_a_standalone_convener() {
    let fixture =
        CouncilFixture::new_runtime_backed(routed_script(RequestLog::default(), Vec::new()));
    fixture.seed_source_mob(&["alice", "bob"]).await;
    let mob_id = fixture.source_mob_id().to_string();
    let id = SessionId::new();
    let bindings = fixture
        .runtime_adapter
        .as_ref()
        .expect("runtime-backed fixture")
        .prepare_bindings(id.clone())
        .await
        .expect("prepare the host's session bindings");
    let mut build = meerkat_core::service::SessionBuildOptions {
        runtime_build_mode: meerkat_core::RuntimeBuildMode::SessionOwned(bindings),
        ..Default::default()
    };
    build.mint_session_with_id(id.clone());
    let convener = convener_with_build(&fixture, &mob_id, Some(build)).await;
    assert_eq!(convener.session, id);
    let service = fixture.state.session_service();
    assert!(
        service
            .live_session_actor_registered(&id)
            .await
            .expect("actor registration")
    );
    assert!(service.standalone_tool_caller_actor(&id).await.is_none());
    assert!(matches!(
        dispatch(
            &convener.surface,
            "council",
            council_args(&fixture, Some("supplied-id"))
        )
        .await,
        Err(ToolError::AccessDenied { .. })
    ));
    assert!(
        fixture
            .state
            .temporary_council_store_for_tests()
            .load(&fixture.council_id("supplied-id"))
            .await
            .expect("read council")
            .is_none()
    );
    assert_eq!(owed_council_jobs(&fixture).await, 0);
    fixture.teardown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_live_convener_that_relinquished_its_standalone_mint_creates_no_council() {
    let fixture =
        CouncilFixture::new_runtime_backed(routed_script(RequestLog::default(), Vec::new()));
    fixture.seed_source_mob(&["alice", "bob"]).await;
    let mob_id = fixture.source_mob_id().to_string();
    let convener = standalone_convener(&fixture, &mob_id).await;
    let service = fixture.state.session_service();
    let root = service
        .standalone_tool_caller_actor(&convener.session)
        .await
        .expect("the service attests its fresh standalone actor");
    root.relinquish_standalone_mint();
    assert!(root.is_live());
    assert!(
        service
            .standalone_tool_caller_actor(&convener.session)
            .await
            .is_none()
    );
    assert!(matches!(
        dispatch(
            &convener.surface,
            "council",
            council_args(&fixture, Some("relinquished"))
        )
        .await,
        Err(ToolError::AccessDenied { .. })
    ));
    assert!(
        fixture
            .state
            .temporary_council_store_for_tests()
            .load(&fixture.council_id("relinquished"))
            .await
            .expect("read council")
            .is_none()
    );
    assert_eq!(owed_council_jobs(&fixture).await, 0);
    fixture.teardown().await;
}

/// A mob member convener on the same hookless host runs its council
/// detached: its mob revives it to receive the result.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_convener_on_a_hookless_host_runs_the_council_detached() {
    let fixture =
        CouncilFixture::new_runtime_backed(routed_script(RequestLog::default(), Vec::new()));
    fixture.seed_source_mob(&["convener", "alice", "bob"]).await;
    let mob_id = fixture.source_mob_id().to_string();
    let convener = bind_surface(
        &fixture.state,
        member_session(&fixture, "convener").await,
        convener_authority(&mob_id, live_incarnation(&fixture.state, &mob_id).await),
    );

    let started = result_json(
        &dispatch(
            &convener.surface,
            "council",
            council_args(&fixture, Some("member-detached")),
        )
        .await
        .expect("council starts"),
    );
    assert_eq!(started["status"], "running", "{started}");
    assert!(started.get("blocked_because").is_none(), "{started}");
    let job_id = started["job_id"].as_str().expect("job id").to_string();
    wait_for_completion(&fixture, &convener.session, &job_id).await;
    fixture.teardown().await;
}

/// With an owner hook installed, a plain-session convener's council runs
/// detached as well.
#[tokio::test(flavor = "multi_thread")]
async fn an_owner_hook_lets_a_plain_session_convener_run_the_council_detached() {
    let fixture =
        CouncilFixture::new_runtime_backed(routed_script(RequestLog::default(), Vec::new()));
    fixture.seed_source_mob(&["alice", "bob"]).await;
    fixture
        .state
        .set_detached_owner_host(Some(Arc::new(AbsentOwnerHost)));
    let mob_id = fixture.source_mob_id().to_string();
    // The build allocates its own id, as a host does before it creates a
    // fresh session, and the host's machine creates that session's runtime
    // before the build: a carrier with no durable metadata is admitted
    // only so.
    let mut build = meerkat_core::service::SessionBuildOptions::default();
    let id = build.mint_fresh_session();
    build.runtime_build_mode = meerkat_core::RuntimeBuildMode::SessionOwned(
        fixture
            .runtime_adapter
            .as_ref()
            .expect("runtime-backed fixture")
            .prepare_bindings(id.clone())
            .await
            .expect("prepare the host's session bindings"),
    );
    let convener = convener_with_build(&fixture, &mob_id, Some(build)).await;
    assert_eq!(convener.session, id);

    let started = result_json(
        &dispatch(
            &convener.surface,
            "council",
            council_args(&fixture, Some("hooked-detached")),
        )
        .await
        .expect("council starts"),
    );
    assert_eq!(started["status"], "running", "{started}");
    assert!(started.get("blocked_because").is_none(), "{started}");
    assert!(started["job_id"].as_str().is_some(), "{started}");
    // The council seals on its own task, with the convener's job bound.
    let store = fixture.state.temporary_council_store_for_tests();
    let council_id = fixture.council_id("hooked-detached");
    let deadline = std::time::Instant::now() + Duration::from_mins(1);
    while store
        .load(&council_id)
        .await
        .expect("load council")
        .and_then(|record| record.result)
        .is_none()
    {
        assert!(
            std::time::Instant::now() < deadline,
            "the council never sealed"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(owed_council_jobs(&fixture).await, 1, "the job is bound");
    fixture.teardown().await;
}

/// An owner hook that counts its calls and cannot make anything live.
#[derive(Default)]
struct CountingOwnerHost(std::sync::atomic::AtomicUsize);

#[async_trait::async_trait]
impl meerkat_mob_mcp::DetachedOwnerHost for CountingOwnerHost {
    async fn ensure_owner_live(
        &self,
        _session_id: &SessionId,
    ) -> Result<(), meerkat_mob_mcp::DetachedOwnerError> {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Err(meerkat_mob_mcp::DetachedOwnerError::Failed {
            detail: "this hook is not the way to revive a mob member".to_string(),
        })
    }
}

/// On a host with an owner hook, a member convener is still revived through
/// its mob: the route's one membership read decides the custodian's owner,
/// and the hook is never asked (lifecycle review: the gate skipped the read
/// when a hook existed, and a second read decided the owner separately).
#[tokio::test(flavor = "multi_thread")]
async fn a_hooked_host_revives_a_member_convener_through_its_mob() {
    let gate = TurnGate::new();
    let _release_on_exit = OpenOnDrop(gate.clone());
    let inner = routed_script(RequestLog::default(), Vec::new());
    let gate_for_script = gate.clone();
    let fixture = CouncilFixture::new_runtime_backed(move |request: &LlmRequest| {
        if !support::user_text(request).contains("bounded plain-text summary")
            && let Some(role) = support::role_in_request(request)
        {
            return ScriptedTurn::Gated(gate_for_script.clone(), format!("position from {role}"));
        }
        inner(request)
    });
    fixture.seed_source_mob(&["convener", "alice", "bob"]).await;
    let host = Arc::new(CountingOwnerHost::default());
    fixture.state.set_detached_owner_host(Some(host.clone()));
    let mob_id = fixture.source_mob_id().to_string();
    let convener = bind_surface(
        &fixture.state,
        member_session(&fixture, "convener").await,
        convener_authority(&mob_id, live_incarnation(&fixture.state, &mob_id).await),
    );
    assert_eq!(
        drive_turn(&fixture, "convener", "FOLLOW-UP-W warm up").await,
        FOLLOW_UP_REPLY
    );

    let started = call(&convener.surface, "council", council_args(&fixture, None))
        .await
        .expect("council starts");
    let job_id = started["job_id"].as_str().expect("job id").to_string();
    gate.wait_entered(1).await;
    let runtime = fixture
        .runtime_adapter
        .as_ref()
        .expect("runtime-backed fixture");
    runtime
        .unregister_session(&convener.session)
        .await
        .expect("the runtime retires the convener's idle executor");
    gate.open();

    let record = wait_for_completion(&fixture, &convener.session, &job_id).await;
    assert_eq!(
        record.status,
        BackgroundJobTerminalStatus::Completed,
        "{record:?}"
    );
    assert_eq!(
        host.0.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "the owner hook is not asked for a mob member"
    );
    fixture.teardown().await;
}

// ===========================================================================
// A status read observes the owner; only delivery serves it
// ===========================================================================

/// The committed owner of one host setup result, in its own namespace.
struct OneSetupJob(meerkat::RetainedJobFacts);

#[async_trait::async_trait]
impl meerkat::RetainedJobSource for OneSetupJob {
    async fn retained_job(
        &self,
        producer: &meerkat::ContinuationProducer,
        job_id: &str,
    ) -> meerkat::RetainedJobLookup {
        if *producer == setup_producer() && job_id == "setup-1" {
            meerkat::RetainedJobLookup::Found(self.0.clone())
        } else {
            meerkat::RetainedJobLookup::Absent
        }
    }
}

fn setup_producer() -> meerkat::ContinuationProducer {
    meerkat::ContinuationProducer::Host {
        namespace: "status-read".to_string(),
    }
}

/// The host setup result owed to its owner as a continuation.
fn setup_completion() -> meerkat::ContinuationDelivery {
    meerkat::ContinuationDelivery {
        key: meerkat::ContinuationKey::new("setup:setup-1").expect("key"),
        result: meerkat::ContinuationResultRef {
            producer: setup_producer(),
            producer_id: "setup-1".to_string(),
            result_digest: "sha256:status-read".to_string(),
            summary: None,
        },
        body: "the setup finished".into(),
        handling: meerkat::ContinuationHandling::Queue,
    }
}

/// An owner hook whose first ask, the delivery owner's own resolution,
/// parks until the test releases it (`true`: the owner is made live). Every
/// later ask is counted and refused at once.
struct ParkedOwnerHost {
    asks: std::sync::atomic::AtomicUsize,
    entered: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    release: tokio::sync::Mutex<Option<tokio::sync::oneshot::Receiver<bool>>>,
}

impl ParkedOwnerHost {
    fn new() -> (
        Arc<Self>,
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<bool>,
    ) {
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        (
            Arc::new(Self {
                asks: std::sync::atomic::AtomicUsize::new(0),
                entered: Mutex::new(Some(entered_tx)),
                release: tokio::sync::Mutex::new(Some(release_rx)),
            }),
            entered_rx,
            release_tx,
        )
    }

    fn asks(&self) -> usize {
        self.asks.load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[async_trait::async_trait]
impl meerkat_mob_mcp::DetachedOwnerHost for ParkedOwnerHost {
    async fn ensure_owner_live(
        &self,
        _session_id: &SessionId,
    ) -> Result<(), meerkat_mob_mcp::DetachedOwnerError> {
        if self.asks.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
            if let Some(entered) = self.entered.lock().expect("entered").take() {
                let _ = entered.send(());
            }
            let release = self.release.lock().await.take();
            if let Some(release) = release
                && release.await == Ok(true)
            {
                return Ok(());
            }
        }
        Err(meerkat_mob_mcp::DetachedOwnerError::Failed {
            detail: "the owner is not live".to_string(),
        })
    }
}

/// Reading a continuation's status never makes its owner live. The delivery
/// owner's own resolution of the row is parked inside the owner hook, an
/// acknowledged cutpoint after which no delivery work can ask the hook
/// again. Through the bound service (which outlives its binding), the status
/// read and the read-only retained observation report the row pending and
/// never ask the hook. Delivery still serves the owner: released as live,
/// the parked resolution applies the completion to its exact session, and
/// the hook was asked that one time only.
#[tokio::test(flavor = "multi_thread")]
async fn a_status_read_never_revives_the_owner_and_delivery_still_does() {
    let fixture =
        CouncilFixture::new_runtime_backed(routed_script(RequestLog::default(), Vec::new()));
    fixture.seed_source_mob(&["forker"]).await;
    let session_id = member_session(&fixture, "forker").await;
    let (host, entered, release) = ParkedOwnerHost::new();
    fixture.state.set_detached_owner_host(Some(host.clone()));
    let continuations = fixture
        .state
        .continuation_service()
        .expect("the bound continuation service");
    let owner = meerkat::ContinuationOwner::Session {
        session_id: session_id.clone(),
    };
    let jobs = OneSetupJob(meerkat::RetainedJobFacts {
        owner_session_id: session_id.clone(),
        retained_work: None,
        result_digest: "sha256:status-read".to_string(),
    });
    let record = meerkat::RetainedJobRecord::from_owner(&jobs, setup_producer(), "setup-1")
        .await
        .expect("read the setup owner")
        .expect("the setup result is committed");
    let delivery = setup_completion();
    continuations
        .submit_retained_completion(&owner, delivery.clone(), &record, 1)
        .await
        .expect("commit the completion");
    tokio::time::timeout(Duration::from_mins(1), entered)
        .await
        .expect("the delivery owner resolves the row")
        .expect("the hook remains owned");

    let status = continuations
        .continuation_status(&owner, &delivery.key)
        .await
        .expect("status");
    assert!(
        matches!(
            status,
            meerkat::ContinuationStatus::Pending { admitted: None, .. }
        ),
        "{status:?}"
    );
    let observed = continuations
        .observe_retained_completion(&owner, &delivery, &record)
        .await
        .expect("observe");
    assert!(
        matches!(
            observed,
            meerkat::ContinuationObservation::Matched {
                status: meerkat::ContinuationStatus::Pending { admitted: None, .. },
                ..
            }
        ),
        "{observed:?}"
    );
    assert_eq!(
        host.asks(),
        1,
        "only the delivery owner's resolution asked the owner hook"
    );

    release
        .send(true)
        .expect("release the parked resolution as live");
    let applied = tokio::time::timeout(Duration::from_mins(1), async {
        loop {
            if let meerkat::ContinuationStatus::Applied { session, .. } = continuations
                .continuation_status(&owner, &delivery.key)
                .await
                .expect("status")
            {
                break session;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("delivery applies the completion");
    assert_eq!(applied, session_id, "applied to its exact owner session");
    assert_eq!(
        host.asks(),
        1,
        "delivery served the owner once; no status read asked"
    );
    fixture.teardown().await;
}

/// A row for a member of a mob this host does not manage, committed through
/// a service that resolves only that member's address.
struct ForeignMember(meerkat_runtime::LogicalRuntimeId);

#[async_trait::async_trait]
impl meerkat::ContinuationAddressResolver for ForeignMember {
    async fn current_address(
        &self,
        _owner: &meerkat::ContinuationOwner,
    ) -> Result<Option<meerkat_runtime::LogicalRuntimeId>, String> {
        Ok(Some(self.0.clone()))
    }

    async fn resolve_address(
        &self,
        _address: &meerkat_runtime::LogicalRuntimeId,
    ) -> Result<meerkat::AddressResolution, String> {
        Ok(meerkat::AddressResolution::NotServed)
    }
}

/// A status read strands a row only when the owner's records prove it gone.
/// A plain session that does not read proves nothing (it may not be
/// persisted yet), so its row stays pending. A member of a mob this host
/// does not manage stays pending while the host may still register that
/// mob, and is stranded once the host declared every mob it will have.
#[tokio::test(flavor = "multi_thread")]
async fn a_status_read_strands_only_an_owner_whose_records_prove_it_gone() {
    let fixture =
        CouncilFixture::new_runtime_backed(routed_script(RequestLog::default(), Vec::new()));
    let continuations = fixture
        .state
        .continuation_service()
        .expect("the bound continuation service");

    let absent = meerkat::ContinuationOwner::Session {
        session_id: SessionId::new(),
    };
    let delivery = setup_completion();
    let receipt = continuations
        .submit(&absent, delivery.clone(), 1)
        .await
        .expect("commit the continuation");
    let status = continuations
        .continuation_status(&absent, &delivery.key)
        .await
        .expect("status");
    assert!(
        matches!(
            &status,
            meerkat::ContinuationStatus::Pending { receipt: pending, admitted: None, .. }
                if pending == &receipt
        ),
        "mere absence is not retirement: {status:?}"
    );

    let address =
        meerkat::member_delivery_address("foreign-mob", MobIncarnationId::mint(), "absent", 1)
            .expect("foreign member address");
    let member = meerkat::ContinuationOwner::Member {
        mob_id: "foreign-mob".to_string(),
        identity: "absent".to_string(),
    };
    let foreign = meerkat::ContinuationOwnerService::new(
        fixture
            .continuations
            .as_ref()
            .expect("the fixture's continuations")
            .inbox
            .clone(),
        Arc::new(ForeignMember(address)),
        fixture
            .runtime_adapter
            .clone()
            .expect("runtime-backed fixture"),
    );
    let foreign_receipt = foreign
        .submit(&member, delivery.clone(), 1)
        .await
        .expect("commit the foreign member's continuation");
    let status = continuations
        .continuation_status(&member, &delivery.key)
        .await
        .expect("status");
    assert!(
        matches!(
            &status,
            meerkat::ContinuationStatus::Pending { receipt: pending, admitted: None, .. }
                if pending == &foreign_receipt
        ),
        "the host may still register that mob: {status:?}"
    );
    fixture.state.declare_mob_set_restored();
    assert_eq!(
        continuations
            .continuation_status(&member, &delivery.key)
            .await
            .expect("status"),
        meerkat::ContinuationStatus::Stranded {
            receipt: foreign_receipt,
            cause: meerkat::StrandedCause::OwnerRetired,
        },
        "the host's complete mob set proves that mob gone"
    );
    fixture.teardown().await;
}

/// A mob destroyed and created again under its id is a new mob incarnation
/// whose generations start over. A row still owed to the destroyed mob's
/// member (a detached job's late completion, say) names that mob
/// incarnation, so the delivery pass finds it retired and the row strands:
/// it never reaches the new member under the same identity and generation,
/// whose own rows the pass applies.
#[tokio::test(flavor = "multi_thread")]
async fn a_row_owed_to_a_destroyed_mobs_member_never_reaches_the_mob_created_again() {
    let fixture =
        CouncilFixture::new_runtime_backed(routed_script(RequestLog::default(), Vec::new()));
    fixture.seed_source_mob(&["worker"]).await;
    let mob_id = fixture.source_mob_id();
    let worker = AgentIdentity::from("worker");
    let handle = source_handle(&fixture).await;
    let destroyed = handle.incarnation();
    let generation = handle
        .roster()
        .await
        .get_by_identity(&worker)
        .expect("worker")
        .generation
        .get();
    let owed_address =
        meerkat::member_delivery_address(mob_id.as_str(), destroyed, "worker", generation)
            .expect("address");
    // A handle kept here would own the mob database's observer, and the
    // destroy would leave its storage cleanup outstanding.
    drop(handle);
    fixture
        .state
        .mob_destroy(&mob_id)
        .await
        .expect("destroy the mob");

    fixture.seed_source_mob(&["worker"]).await;
    let handle = source_handle(&fixture).await;
    assert_ne!(
        handle.incarnation(),
        destroyed,
        "a create starts a new mob incarnation"
    );
    assert_eq!(
        handle
            .roster()
            .await
            .get_by_identity(&worker)
            .expect("worker")
            .generation
            .get(),
        generation,
        "the new mob's generations start over"
    );
    drop(handle);
    let successor_session = member_session(&fixture, "worker").await;

    let owner = meerkat::ContinuationOwner::Member {
        mob_id: mob_id.to_string(),
        identity: "worker".to_string(),
    };
    let late = meerkat::ContinuationOwnerService::new(
        fixture
            .continuations
            .as_ref()
            .expect("the fixture's continuations")
            .inbox
            .clone(),
        Arc::new(ForeignMember(owed_address.clone())),
        fixture
            .runtime_adapter
            .clone()
            .expect("runtime-backed fixture"),
    );
    let owed = late
        .submit(&owner, member_result("owed"), 1)
        .await
        .expect("commit the destroyed member's row");
    assert_eq!(owed.address, owed_address.0);
    let continuations = fixture
        .state
        .continuation_service()
        .expect("the bound continuation service");
    let current = continuations
        .submit(&owner, member_result("current"), 2)
        .await
        .expect("commit the new member's row");
    assert_ne!(
        current.address, owed.address,
        "the new member has its own address"
    );

    let applied = tokio::time::timeout(Duration::from_mins(1), async {
        loop {
            if let meerkat::ContinuationStatus::Applied { session, .. } = continuations
                .continuation_status(&owner, &current.key)
                .await
                .expect("status")
            {
                break session;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("the delivery pass applies the new member's row");
    assert_eq!(applied, successor_session);
    assert_eq!(
        continuations
            .continuation_status(&owner, &owed.key)
            .await
            .expect("status"),
        meerkat::ContinuationStatus::Stranded {
            receipt: owed.clone(),
            cause: meerkat::StrandedCause::OwnerRetired,
        },
        "the destroyed member's row is never applied to the new member"
    );
    fixture.teardown().await;
}

/// A host result owed to a mob member under the key `tasks:{key}`.
fn member_result(key: &str) -> meerkat::ContinuationDelivery {
    meerkat::ContinuationDelivery {
        key: meerkat::ContinuationKey::new(format!("tasks:{key}")).expect("key"),
        result: meerkat::ContinuationResultRef {
            producer: meerkat::ContinuationProducer::Host {
                namespace: "tasks".to_string(),
            },
            producer_id: key.to_string(),
            result_digest: format!("sha256:{key}"),
            summary: None,
        },
        body: format!("task {key} finished").into(),
        handling: meerkat::ContinuationHandling::Queue,
    }
}

/// An ephemeral session whose live actor is discarded without archiving
/// reads as absent, and the host restores it under the same id from the
/// snapshot it kept. A retained continuation owed to it stays pending through
/// that absence (its status and its read-only retained observation), never
/// stranded, and the same-id restore succeeds.
#[tokio::test(flavor = "multi_thread")]
async fn a_status_read_keeps_a_discarded_ephemeral_owner_pending_through_its_same_id_restore() {
    use meerkat_core::service::SessionService as _;

    let temp = tempfile::tempdir().expect("temp dir");
    let mut builder = meerkat::FactoryAgentBuilder::new(
        meerkat::AgentFactory::new(temp.path().join("sessions")).builtins(false),
        meerkat::Config::default(),
    );
    builder.default_llm_client = Some(Arc::new(support::ScriptedCouncilClient::new(
        routed_script(RequestLog::default(), Vec::new()),
    )));
    let service = Arc::new(meerkat_session::EphemeralSessionService::new(builder, 4));
    let state = MobMcpState::new_with_runtime_adapter(
        service.clone(),
        None,
        meerkat_mob::MobControlPrincipal::Owner,
    )
    .expect("the ephemeral service supplies its runtime")
    .into_shared();
    let bindings = meerkat::ContinuationHostBindings::default();
    state
        .bind_continuations(
            meerkat_runtime::RuntimeDeliveryInbox::new(Arc::new(
                meerkat_runtime::InMemoryRuntimeStore::new(),
            )),
            &bindings,
        )
        .expect("bind the continuation services");
    let continuations = state
        .continuation_service()
        .expect("the bound continuation service");
    let request = |build| meerkat_core::service::CreateSessionRequest {
        injected_context: Vec::new(),
        model: "claude-haiku-4-5-20251001".to_string(),
        prompt: ContentInput::Text(String::new()),
        system_prompt: meerkat_core::SystemPromptOverride::Inherit,
        max_tokens: None,
        event_tx: None,
        initial_turn: meerkat_core::service::InitialTurnPolicy::Defer,
        deferred_prompt_policy: meerkat_core::service::DeferredPromptPolicy::Discard,
        build: Some(build),
        labels: None,
    };
    let session_id = service
        .create_session(request(
            meerkat_core::service::SessionBuildOptions::default(),
        ))
        .await
        .expect("create the ephemeral session")
        .session_id;
    let owner = meerkat::ContinuationOwner::Session {
        session_id: session_id.clone(),
    };
    let jobs = OneSetupJob(meerkat::RetainedJobFacts {
        owner_session_id: session_id.clone(),
        retained_work: None,
        result_digest: "sha256:status-read".to_string(),
    });
    let record = meerkat::RetainedJobRecord::from_owner(&jobs, setup_producer(), "setup-1")
        .await
        .expect("read the setup owner")
        .expect("the setup result is committed");
    let delivery = setup_completion();
    let receipt = continuations
        .submit_retained_completion(&owner, delivery.clone(), &record, 1)
        .await
        .expect("commit the retained continuation");

    let snapshot = service
        .export_session(&session_id)
        .await
        .expect("the host keeps the session's snapshot");
    service
        .discard_live_session(&session_id)
        .await
        .expect("discard the live actor without archiving");
    assert!(
        matches!(
            service.read(&session_id).await,
            Err(meerkat_core::service::SessionError::NotFound { .. })
        ),
        "the discarded session reads as absent"
    );
    let pending = |status: &meerkat::ContinuationStatus| {
        matches!(
            status,
            meerkat::ContinuationStatus::Pending { receipt: pending, admitted: None, .. }
                if pending == &receipt
        )
    };
    let status = continuations
        .continuation_status(&owner, &delivery.key)
        .await
        .expect("status");
    assert!(
        pending(&status),
        "a recoverable absence is not retirement: {status:?}"
    );
    let observed = continuations
        .observe_retained_completion(&owner, &delivery, &record)
        .await
        .expect("observe");
    assert!(
        matches!(
            &observed,
            meerkat::ContinuationObservation::Matched { status, .. } if pending(status)
        ),
        "{observed:?}"
    );

    let mut restore = meerkat_core::service::SessionBuildOptions::default();
    restore.resume_existing_session(snapshot);
    let restored = tokio::time::timeout(
        Duration::from_mins(1),
        service.create_session(request(restore)),
    )
    .await
    .expect("the restore is bounded")
    .expect("the session is restored under the same id");
    assert_eq!(restored.session_id, session_id);
    service
        .read(&session_id)
        .await
        .expect("the restored session reads");
    let status = continuations
        .continuation_status(&owner, &delivery.key)
        .await
        .expect("status");
    assert!(
        pending(&status),
        "still owed to the restored session: {status:?}"
    );
}

// ===========================================================================
// Delivery strands a session owner only on its own lifecycle proof
// ===========================================================================

/// An owner hook the test toggles: while the host does not hold the owner it
/// answers "gone", which a host answers for a session it holds no record of
/// right now (an RPC host answers `SESSION_NOT_FOUND` for a temporary absence
/// as for a deleted session); while it holds it, the owner is live. Counts
/// every ask.
struct TogglingOwnerHost {
    holds: std::sync::atomic::AtomicBool,
    asks: std::sync::atomic::AtomicUsize,
}

impl TogglingOwnerHost {
    fn holding(holds: bool) -> Arc<Self> {
        Arc::new(Self {
            holds: std::sync::atomic::AtomicBool::new(holds),
            asks: std::sync::atomic::AtomicUsize::new(0),
        })
    }

    fn hold(&self) {
        self.holds.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    fn asks(&self) -> usize {
        self.asks.load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[async_trait::async_trait]
impl meerkat_mob_mcp::DetachedOwnerHost for TogglingOwnerHost {
    async fn ensure_owner_live(
        &self,
        _session_id: &SessionId,
    ) -> Result<(), meerkat_mob_mcp::DetachedOwnerError> {
        self.asks.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if self.holds.load(std::sync::atomic::Ordering::SeqCst) {
            Ok(())
        } else {
            Err(meerkat_mob_mcp::DetachedOwnerError::OwnerGone {
                detail: "the host holds no record of the session right now".to_string(),
            })
        }
    }
}

/// Commit the host setup result owed to `session_id`, and return the row's
/// receipt with the delivery owner's first pass that holds the owner's
/// address blocked: the row is owed, not retired.
async fn owe_setup_result(
    continuations: &meerkat::ContinuationOwnerService,
    passes: &mut tokio::sync::watch::Receiver<meerkat::RuntimeDeliveryPass>,
    session_id: &SessionId,
) -> (meerkat::ContinuationReceipt, meerkat::RuntimeDeliveryPass) {
    let jobs = OneSetupJob(meerkat::RetainedJobFacts {
        owner_session_id: session_id.clone(),
        retained_work: None,
        result_digest: "sha256:status-read".to_string(),
    });
    let record = meerkat::RetainedJobRecord::from_owner(&jobs, setup_producer(), "setup-1")
        .await
        .expect("read the setup owner")
        .expect("the setup result is committed");
    let receipt = continuations
        .submit_retained_completion(
            &meerkat::ContinuationOwner::Session {
                session_id: session_id.clone(),
            },
            setup_completion(),
            &record,
            1,
        )
        .await
        .expect("commit the retained setup result");
    let address = meerkat_runtime::LogicalRuntimeId::for_session(session_id);
    let blocked =
        support::wait_for_pass(passes, "the owed row held blocked, not retired", |pass| {
            pass.blocked_runtimes.contains(&address)
        })
        .await;
    (receipt, blocked)
}

/// Whether `status` is the owed row `receipt`, pending and never admitted.
fn owed(status: &meerkat::ContinuationStatus, receipt: &meerkat::ContinuationReceipt) -> bool {
    matches!(
        status,
        meerkat::ContinuationStatus::Pending { receipt: pending, admitted: None, .. }
            if pending == receipt
    )
}

/// Delivery keeps a retained completion owed to an ephemeral session whose
/// live actor was discarded without archiving: the session reads as absent,
/// which proves no retirement, so the delivery owner holds its runtime
/// blocked instead of dropping it as drained. Restored under the same id from
/// the host's snapshot, the session reads again, and the bound source's hint
/// retries the blocked row, which admits the completion as that session's
/// input exactly once. The owner is a session of the service's own runtime
/// machine, prepared the way a surface prepares one (native bindings, no
/// executor), because only such a session can be admitted a continuation:
/// this proves the admission, not a processed turn. The raw restore commits
/// no attachment, so it proves the restore together with the hint, not a
/// wake from the restore.
#[tokio::test(flavor = "multi_thread")]
async fn delivery_keeps_a_discarded_ephemeral_owner_owed_until_a_hint_after_its_restore() {
    use meerkat_core::service::SessionService as _;

    let temp = tempfile::tempdir().expect("temp dir");
    let mut builder = meerkat::FactoryAgentBuilder::new(
        meerkat::AgentFactory::new(temp.path().join("sessions")).builtins(false),
        meerkat::Config::default(),
    );
    builder.default_llm_client = Some(Arc::new(support::ScriptedCouncilClient::new(
        routed_script(RequestLog::default(), Vec::new()),
    )));
    let service = Arc::new(meerkat_session::EphemeralSessionService::new(builder, 4));
    let state = MobMcpState::new_with_runtime_adapter(
        service.clone(),
        None,
        meerkat_mob::MobControlPrincipal::Owner,
    )
    .expect("the ephemeral service supplies its runtime")
    .into_shared();
    let machine = meerkat_mob::MobSessionService::acquire_runtime_adapter(service.as_ref(), None)
        .expect("acquire the service's machine")
        .expect("an ephemeral service owns its machine");
    let delivery_host = support::FixtureContinuations::arm_over(
        &service,
        &machine,
        meerkat_runtime::RuntimeDeliveryInbox::new(Arc::new(
            meerkat_runtime::InMemoryRuntimeStore::new(),
        )),
        true,
    );
    delivery_host.bind(&state);
    let mut passes = delivery_host.passes.clone();
    let continuations = state
        .continuation_service()
        .expect("the bound continuation service");
    let request = |build| meerkat_core::service::CreateSessionRequest {
        injected_context: Vec::new(),
        model: "claude-haiku-4-5-20251001".to_string(),
        prompt: ContentInput::Text(String::new()),
        system_prompt: meerkat_core::SystemPromptOverride::Inherit,
        max_tokens: None,
        event_tx: None,
        initial_turn: meerkat_core::service::InitialTurnPolicy::Defer,
        deferred_prompt_policy: meerkat_core::service::DeferredPromptPolicy::Discard,
        build: Some(build),
        labels: None,
    };
    let prepared = meerkat::surface::prepare_surface_session(&machine)
        .await
        .expect("prepare the owner's runtime bindings");
    let mut build = meerkat_core::service::SessionBuildOptions::default();
    build.mint_session_with_id(prepared.session_id.clone());
    build.runtime_build_mode = meerkat_core::RuntimeBuildMode::SessionOwned(prepared.bindings);
    let session_id = service
        .create_session(request(build))
        .await
        .expect("create the owner session in the service's machine")
        .session_id;
    assert_eq!(session_id, prepared.session_id);
    let owner = meerkat::ContinuationOwner::Session {
        session_id: session_id.clone(),
    };
    let address = meerkat_runtime::LogicalRuntimeId::for_session(&session_id);
    let key = setup_completion().key;

    let snapshot = service
        .export_session(&session_id)
        .await
        .expect("the host keeps the session's snapshot");
    service
        .discard_live_session(&session_id)
        .await
        .expect("discard the live actor without archiving");
    assert!(
        matches!(
            service.read(&session_id).await,
            Err(meerkat_core::service::SessionError::NotFound { .. })
        ),
        "the discarded session reads as absent"
    );

    let (receipt, blocked) = owe_setup_result(&continuations, &mut passes, &session_id).await;
    assert_eq!(
        (blocked.applied, blocked.refused),
        (0, 0),
        "never settled: {blocked:?}"
    );
    let status = continuations
        .continuation_status(&owner, &key)
        .await
        .expect("status");
    assert!(owed(&status, &receipt), "{status:?}");

    let mut restore = meerkat_core::service::SessionBuildOptions::default();
    restore.resume_existing_session(snapshot);
    let restored = tokio::time::timeout(
        Duration::from_mins(1),
        service.create_session(request(restore)),
    )
    .await
    .expect("the restore is bounded")
    .expect("the session is restored under the same id");
    assert_eq!(restored.session_id, session_id);
    service
        .read(&session_id)
        .await
        .expect("the restored session reads");

    let hinted = passes.borrow().generation;
    delivery_host.bindings.source_custody_changed();
    let applied =
        support::wait_for_pass(&mut passes, "the hinted retry admitted the row", |pass| {
            pass.applied > 0
        })
        .await;
    assert!(
        applied.generation > hinted,
        "admitted by the owner's retry after the hint: {applied:?}"
    );
    assert_eq!(applied.applied, 1, "admitted exactly once: {applied:?}");
    assert!(
        !applied.blocked_runtimes.contains(&address),
        "nothing stays blocked: {applied:?}"
    );
    let status = continuations
        .continuation_status(&owner, &key)
        .await
        .expect("status");
    assert!(
        matches!(
            &status,
            meerkat::ContinuationStatus::Applied { receipt: applied_receipt, session, .. }
                if applied_receipt == &receipt && session == &session_id
        ),
        "admitted as its exact owner session's input: {status:?}"
    );
}

/// The owner hook's "gone" is not a retirement proof. The owner session
/// reads, but the hook answers it gone (a host answers so for a session
/// absent only for the moment); its lifecycle proves no retirement, so the
/// delivery owner keeps the row owed and its runtime blocked instead of
/// dropping it as drained. Once the host holds the session again, the bound
/// source's hint retries the blocked row, and the hook serves the owner,
/// which is applied the completion exactly once.
#[tokio::test(flavor = "multi_thread")]
async fn an_owner_hook_gone_answer_without_lifecycle_proof_keeps_the_row_owed_until_a_hint() {
    let fixture = CouncilFixture::new_runtime_backed_with_source_hints(
        routed_script(RequestLog::default(), Vec::new()),
        Arc::new(meerkat_runtime::InMemoryRuntimeStore::new()),
    );
    fixture.seed_source_mob(&["forker"]).await;
    let session_id = member_session(&fixture, "forker").await;
    let host = TogglingOwnerHost::holding(false);
    fixture.state.set_detached_owner_host(Some(host.clone()));
    let bound = fixture
        .continuations
        .as_ref()
        .expect("the runtime-backed fixture's continuations");
    let mut passes = bound.passes.clone();
    let continuations = fixture
        .state
        .continuation_service()
        .expect("the bound continuation service");
    let owner = meerkat::ContinuationOwner::Session {
        session_id: session_id.clone(),
    };
    let address = meerkat_runtime::LogicalRuntimeId::for_session(&session_id);
    let key = setup_completion().key;

    let (receipt, blocked) = owe_setup_result(&continuations, &mut passes, &session_id).await;
    assert_eq!(
        (blocked.applied, blocked.refused),
        (0, 0),
        "never settled: {blocked:?}"
    );
    assert!(host.asks() >= 1, "delivery asked the owner hook");
    let status = continuations
        .continuation_status(&owner, &key)
        .await
        .expect("status");
    assert!(owed(&status, &receipt), "{status:?}");

    host.hold();
    let hinted = passes.borrow().generation;
    bound.bindings.source_custody_changed();
    let applied = support::wait_for_pass(&mut passes, "the hinted retry applied the row", |pass| {
        pass.applied > 0
    })
    .await;
    assert!(
        applied.generation > hinted,
        "applied by the owner's retry after the hint: {applied:?}"
    );
    assert_eq!(applied.applied, 1, "applied exactly once: {applied:?}");
    assert!(
        !applied.blocked_runtimes.contains(&address),
        "nothing stays blocked: {applied:?}"
    );
    let status = continuations
        .continuation_status(&owner, &key)
        .await
        .expect("status");
    assert!(
        matches!(
            &status,
            meerkat::ContinuationStatus::Applied { receipt: applied_receipt, session, .. }
                if applied_receipt == &receipt && session == &session_id
        ),
        "applied to its exact owner session: {status:?}"
    );
    fixture.teardown().await;
}

/// A failed read of the owner session answers nothing about the owner:
/// delivery keeps the row owed and its runtime blocked, never asks the owner
/// hook and admits nothing, though the hook would serve the owner. Once the
/// session reads again, the bound source's hint retries the blocked row, the
/// hook serves the owner, and the completion is applied exactly once.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_owner_read_keeps_the_row_owed_without_asking_the_owner_hook() {
    let store = Arc::new(support::commit_gate::CommitGateRuntimeStore::new());
    let fixture = CouncilFixture::new_runtime_backed_with_source_hints(
        routed_script(RequestLog::default(), Vec::new()),
        store.clone(),
    );
    fixture.seed_source_mob(&["forker"]).await;
    let session_id = member_session(&fixture, "forker").await;
    let host = TogglingOwnerHost::holding(true);
    fixture.state.set_detached_owner_host(Some(host.clone()));
    let bound = fixture
        .continuations
        .as_ref()
        .expect("the runtime-backed fixture's continuations");
    let mut passes = bound.passes.clone();
    let continuations = fixture
        .state
        .continuation_service()
        .expect("the bound continuation service");
    let owner = meerkat::ContinuationOwner::Session {
        session_id: session_id.clone(),
    };
    let address = meerkat_runtime::LogicalRuntimeId::for_session(&session_id);
    let key = setup_completion().key;

    store.fail_session_reads(address.clone());
    let unreadable = fixture.state.session_service().read(&session_id).await;
    assert!(
        matches!(
            &unreadable,
            Err(error) if !matches!(error, meerkat_core::service::SessionError::NotFound { .. })
        ),
        "the owner session cannot be read: {:?}",
        unreadable.map(|_| ())
    );
    let (receipt, blocked) = owe_setup_result(&continuations, &mut passes, &session_id).await;
    assert_eq!(
        (blocked.applied, blocked.refused),
        (0, 0),
        "nothing was admitted: {blocked:?}"
    );
    assert_eq!(
        host.asks(),
        0,
        "the owner hook is not asked for an unreadable owner"
    );
    let status = continuations
        .continuation_status(&owner, &key)
        .await
        .expect("status");
    assert!(owed(&status, &receipt), "{status:?}");

    store.restore_session_reads();
    let hinted = passes.borrow().generation;
    bound.bindings.source_custody_changed();
    let applied = support::wait_for_pass(&mut passes, "the hinted retry applied the row", |pass| {
        pass.applied > 0
    })
    .await;
    assert!(
        applied.generation > hinted,
        "applied by the owner's retry after the hint: {applied:?}"
    );
    assert_eq!(applied.applied, 1, "applied exactly once: {applied:?}");
    assert!(
        host.asks() >= 1,
        "the retry served the owner through the hook"
    );
    let status = continuations
        .continuation_status(&owner, &key)
        .await
        .expect("status");
    assert!(
        matches!(
            &status,
            meerkat::ContinuationStatus::Applied { receipt: applied_receipt, session, .. }
                if applied_receipt == &receipt && session == &session_id
        ),
        "applied to its exact owner session: {status:?}"
    );
    fixture.teardown().await;
}

/// The observer-failure control: a lifecycle that cannot be observed proves
/// nothing. The owner hook answers the owner gone while the owner's resume
/// authority cannot be read, so delivery keeps the row owed and its runtime
/// blocked instead of settling it on a failed observation, and a status read
/// reports the owner unavailable, typed. Once the lifecycle reads again it
/// proves no retirement (the owner is active): the hint's retry still keeps
/// the row owed, and the status reads it pending.
#[tokio::test(flavor = "multi_thread")]
async fn an_unobservable_owner_lifecycle_never_retires_its_row() {
    let store = Arc::new(support::commit_gate::CommitGateRuntimeStore::new());
    let fixture = CouncilFixture::new_runtime_backed_with_source_hints(
        routed_script(RequestLog::default(), Vec::new()),
        store.clone(),
    );
    fixture.seed_source_mob(&["forker"]).await;
    let session_id = member_session(&fixture, "forker").await;
    let host = TogglingOwnerHost::holding(false);
    fixture.state.set_detached_owner_host(Some(host.clone()));
    let bound = fixture
        .continuations
        .as_ref()
        .expect("the runtime-backed fixture's continuations");
    let mut passes = bound.passes.clone();
    let continuations = fixture
        .state
        .continuation_service()
        .expect("the bound continuation service");
    let owner = meerkat::ContinuationOwner::Session {
        session_id: session_id.clone(),
    };
    let address = meerkat_runtime::LogicalRuntimeId::for_session(&session_id);
    let key = setup_completion().key;

    store.fail_resume_observations(address.clone());
    let (receipt, blocked) = owe_setup_result(&continuations, &mut passes, &session_id).await;
    assert_eq!(
        (blocked.applied, blocked.refused),
        (0, 0),
        "never settled: {blocked:?}"
    );
    assert!(host.asks() >= 1, "delivery asked the owner hook");
    let unavailable = continuations.continuation_status(&owner, &key).await;
    assert!(
        matches!(
            unavailable,
            Err(meerkat::ContinuationStatusError::Unavailable(_))
        ),
        "{unavailable:?}"
    );

    store.restore_resume_observations();
    let hinted = passes.borrow().generation;
    let asked = host.asks();
    let retry_host = Arc::clone(&host);
    bound.bindings.source_custody_changed();
    // The retry resolved the row again: the hook was asked once more.
    let retried =
        support::wait_for_pass(&mut passes, "the hinted retry resolved the row", |pass| {
            pass.generation > hinted && retry_host.asks() > asked
        })
        .await;
    assert!(
        retried.blocked_runtimes.contains(&address),
        "an active owner is not retired: the row stays owed: {retried:?}"
    );
    assert_eq!(
        (retried.applied, retried.refused),
        (0, 0),
        "never settled: {retried:?}"
    );
    let status = continuations
        .continuation_status(&owner, &key)
        .await
        .expect("status");
    assert!(owed(&status, &receipt), "{status:?}");
    fixture.teardown().await;
}

// ===========================================================================
// fork_off of a member with an activated host instruction
// ===========================================================================

const POLICY_CHILD_TASK: &str = "policy-child-task-marker";
const POLICY_CHILD_REPLY: &str = "policy child reply";
const STANDING_BODY: &str = "Always state your uncertainty explicitly.";

/// Seed the forker on a model that can represent an ordered mid-conversation
/// System activation, and activate one host instruction on it.
async fn seed_activated_forker(fixture: &CouncilFixture) {
    let mut definition = council_definition(fixture.source_mob_id().as_str());
    for binding in definition.profiles.values_mut() {
        if let Some(profile) = meerkat_mob::ProfileBinding::as_inline_mut(binding) {
            profile.model = "claude-opus-5".to_string();
        }
    }
    fixture.seed_source_mob_from(definition, &["forker"]).await;
    source_handle(fixture)
        .await
        .activate_member_instruction(
            &AgentIdentity::from("forker"),
            meerkat_core::InstructionActivationRequest {
                revision: meerkat_core::InstructionRevisionRef {
                    namespace: meerkat_core::InstructionNamespace::new("host.standing").unwrap(),
                    key: meerkat_core::InstructionKey::new("member").unwrap(),
                    revision_id: meerkat_core::InstructionRevisionId::new("rev-standing-1")
                        .unwrap(),
                    content_sha256: meerkat_core::InstructionContentDigest::for_body(STANDING_BODY),
                },
                activation_id: meerkat_core::InstructionActivationId::new("standing-1").unwrap(),
                expectation: meerkat_core::InstructionActivationExpectation::Absent,
                supersedes: None,
                body: STANDING_BODY.to_string(),
            },
        )
        .await
        .expect("the host activates an instruction on the forker");
}

/// fork_off starts the child's turn itself, so under the default policy the
/// tool call is refused, typed, before any child is committed or seated.
#[tokio::test(flavor = "multi_thread")]
async fn fork_off_of_an_activated_member_is_refused_typed_by_default() {
    let log = RequestLog::default();
    let fixture = CouncilFixture::new_runtime_backed(routed_script(
        log.clone(),
        vec![(POLICY_CHILD_TASK, ChildReply::Text(POLICY_CHILD_REPLY))],
    ));
    seed_activated_forker(&fixture).await;
    fixture
        .state
        .set_detached_completion_delivery(DetachedCompletionDelivery::Unavailable);
    let forker = member_surface(&fixture, "forker").await;

    let outcome = dispatch(
        &forker.surface,
        "fork_off",
        fork_args("policy-child", POLICY_CHILD_TASK),
    )
    .await;
    match outcome {
        Err(ToolError::ExecutionFailedWithData { data, .. }) => {
            assert_eq!(data["kind"], "fork_instruction_refused", "{data}");
            assert_eq!(
                data["fork_instruction_refusal"]["cause"]["kind"], "policy_refuses",
                "{data}"
            );
        }
        other => panic!("expected the typed fork instruction refusal, got {other:?}"),
    }
    assert!(
        log.matching(|request| request.last_user.contains(POLICY_CHILD_TASK))
            .is_empty(),
        "no child turn reached the model"
    );
    assert_not_seated(&source_handle(&fixture).await, "policy-child").await;
    fixture.teardown().await;
}

/// With `ReactivateInherited` the child runs its task with the instruction.
#[tokio::test(flavor = "multi_thread")]
async fn fork_off_of_an_activated_member_runs_when_the_host_opts_in() {
    let log = RequestLog::default();
    let fixture = CouncilFixture::new_runtime_backed_with(
        routed_script(
            log.clone(),
            vec![(POLICY_CHILD_TASK, ChildReply::Text(POLICY_CHILD_REPLY))],
        ),
        |state, _root| {
            state.with_fork_instruction_policy(
                meerkat_core::ForkInstructionPolicy::ReactivateInherited,
            )
        },
    );
    seed_activated_forker(&fixture).await;
    fixture
        .state
        .set_detached_completion_delivery(DetachedCompletionDelivery::Unavailable);
    let forker = member_surface(&fixture, "forker").await;

    let outcome = dispatch(
        &forker.surface,
        "fork_off",
        fork_args("policy-child", POLICY_CHILD_TASK),
    )
    .await
    .unwrap_or_else(|error| panic!("the child runs its task: {error:?}"));
    let result = result_json(&outcome);
    assert_eq!(
        result["bounded_result"]["text"], POLICY_CHILD_REPLY,
        "{result}"
    );
    let child_request = log.request_for(POLICY_CHILD_TASK);
    // The inherited row reaches the model as a header that names the key;
    // the body comes once, from the child's own re-activation.
    assert_eq!(
        child_request.rendered.matches(STANDING_BODY).count(),
        1,
        "the child's request carries the body once, from its own activation"
    );
    assert_eq!(
        child_request
            .rendered
            .matches("[meerkat-inherited-instruction-v2]")
            .count(),
        1,
        "the inherited history row is a header without its body"
    );
    fixture.teardown().await;
}

// ===========================================================================
// Council convener: who convened a council, as its create and record say it
// ===========================================================================

/// Record every request the host's create hook is asked, in order, and
/// admit them all.
fn record_create_requests(
    state: &MobMcpState,
) -> Arc<Mutex<Vec<meerkat_mob_mcp::MobCreateRequest>>> {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let recorder = Arc::clone(&asked);
    state
        .set_before_create(Arc::new(
            move |request: meerkat_mob_mcp::MobCreateRequest| {
                recorder.lock().unwrap().push(request);
                Box::pin(async { Ok(()) })
            },
        ))
        .expect("bind the create hook");
    asked
}

/// The one request the create hook was asked for the mob of `council_id`.
fn council_create_request(
    asked: &Mutex<Vec<meerkat_mob_mcp::MobCreateRequest>>,
    council_id: &meerkat_mob::temporary_council::TemporaryCouncilId,
) -> meerkat_mob_mcp::MobCreateRequest {
    let mob_id = council_id.temporary_mob_id();
    let mut asked: Vec<_> = asked
        .lock()
        .unwrap()
        .iter()
        .filter(|request| request.mob_id == mob_id)
        .cloned()
        .collect();
    assert_eq!(
        asked.len(),
        1,
        "the create hook is asked once for the council's mob: {asked:?}"
    );
    asked.remove(0)
}

/// `request` says the mob is the mob of `council_id`, convened by the
/// session `convener`, and the mob's owner session is another session.
fn assert_names_convener(
    request: &meerkat_mob_mcp::MobCreateRequest,
    council_id: &meerkat_mob::temporary_council::TemporaryCouncilId,
    convener: &SessionId,
) {
    let origin = request
        .council
        .as_ref()
        .unwrap_or_else(|| panic!("the create hook is told the mob is a council's: {request:?}"));
    assert_eq!(&origin.council_id, council_id, "{request:?}");
    assert_eq!(
        origin.convener_session_id.as_ref(),
        Some(convener),
        "the create hook is told the session that convened the council: {request:?}"
    );
    let owner = request
        .owner_bridge_session_id
        .as_ref()
        .unwrap_or_else(|| panic!("a council's mob has an owner session: {request:?}"));
    assert_ne!(
        owner, convener,
        "the mob's owner session stays a session of the council's own"
    );
    assert!(!request.implicit_delegation_mob, "{request:?}");
}

async fn council_record(
    state: &Arc<MobMcpState>,
    council_id: &meerkat_mob::temporary_council::TemporaryCouncilId,
) -> meerkat_mob::store::TemporaryCouncilRecord {
    state
        .temporary_council()
        .load(council_id)
        .await
        .expect("load the council record")
        .expect("the council record exists")
}

/// A second surface with a convener's authority, bound to `member`'s
/// session.
async fn convener_surface(fixture: &CouncilFixture, member: &str) -> BoundSurface {
    let mob_id = fixture.source_mob_id().to_string();
    bind_surface(
        &fixture.state,
        member_session(fixture, member).await,
        convener_authority(&mob_id, live_incarnation(&fixture.state, &mob_id).await),
    )
}

/// A script whose council round turns wait at `gate`, so a council can be
/// observed and joined while it runs.
fn gated_rounds_script(
    gate: Arc<TurnGate>,
) -> impl Fn(&LlmRequest) -> ScriptedTurn + Send + Sync + 'static {
    move |request| {
        if user_text(request).contains("bounded plain-text summary") {
            return ScriptedTurn::Text(COUNCIL_SUMMARY.to_string());
        }
        if let Some(role) = role_in_request(request) {
            return ScriptedTurn::Gated(Arc::clone(&gate), format!("position from {role}"));
        }
        ScriptedTurn::Text(FOLLOW_UP_REPLY.to_string())
    }
}

/// An authorized second presentation answers while the original execution
/// is gated. It gets neither a new job nor the other convener's binding.
#[tokio::test(flavor = "multi_thread")]
async fn detached_council_join_returns_while_execution_is_gated() {
    let gate = TurnGate::new();
    let _open_on_drop = OpenOnDrop(Arc::clone(&gate));
    let fixture = CouncilFixture::new_runtime_backed(gated_rounds_script(Arc::clone(&gate)));
    fixture
        .seed_source_mob(&["convener", "second", "alice", "bob"])
        .await;
    let first = convener_surface(&fixture, "convener").await;
    let second = convener_surface(&fixture, "second").await;
    let args = council_args(&fixture, Some("detached-join"));
    let started = call(&first.surface, "council", args.clone())
        .await
        .expect("first call");
    assert_eq!(started["status"], "running", "{started}");
    let job_id = started["job_id"].as_str().expect("first job");
    gate.wait_entered(1).await;
    for surface in [&second.surface, &first.surface] {
        let joined = tokio::time::timeout(
            Duration::from_secs(10),
            call(surface, "council", args.clone()),
        )
        .await
        .expect("join must not wait for execution")
        .expect("join");
        assert_eq!(joined["status"], "in_flight", "{joined}");
        assert_eq!(joined["council_id"], args["council_id"]);
        assert!(joined.get("job_id").is_none(), "{joined}");
        assert!(!joined.to_string().contains(job_id), "{joined}");
    }
    let mut conflict = args.clone();
    conflict["topic"] = json!("A different question");
    call(&second.surface, "council", conflict)
        .await
        .expect_err("different request cannot join");
    let owned = council_record(&fixture.state, &fixture.council_id("detached-join")).await;
    assert!(owned.result.is_none());
    let job = owned.detached_job.expect("original job");
    assert_eq!(job.owner_session_id, first.session);
    assert_eq!(job.job_id, job_id);
    gate.open();
    let completion = wait_for_completion(&fixture, &first.session, job_id).await;
    assert_eq!(completion.status, BackgroundJobTerminalStatus::Completed);
    let replay = call(&second.surface, "council", args)
        .await
        .expect("sealed replay");
    assert_eq!(replay["replayed"], true, "{replay}");
    assert!(replay.get("job_id").is_none(), "{replay}");
    assert_eq!(gate.entered(), 2, "one round per participant");
    fixture.teardown().await;
}

/// Execution and job custody can belong to different coordinators.
#[tokio::test(flavor = "multi_thread")]
async fn detached_council_losing_insert_can_claim_execution_without_claiming_the_job() {
    let gate = TurnGate::new();
    let _open_on_drop = OpenOnDrop(Arc::clone(&gate));
    let store = Arc::new(OneShotFailingCouncilStore::with_fault(
        Arc::new(meerkat_mob::store::InMemoryTemporaryCouncilStore::new()),
        support::CouncilCommitFault::OtherInsert,
    ));
    let injected = Arc::clone(&store);
    let fixture = CouncilFixture::new_runtime_backed_with(
        gated_rounds_script(Arc::clone(&gate)),
        move |state, _root| state.with_temporary_council_store(injected),
    );
    fixture.seed_source_mob(&["convener", "alice", "bob"]).await;
    let second = convener_surface(&fixture, "convener").await;
    let args = council_args(&fixture, Some("lost-insert"));
    let joined = tokio::time::timeout(
        Duration::from_secs(10),
        call(&second.surface, "council", args.clone()),
    )
    .await
    .expect("claiming the execution must not block the tool")
    .expect("join");
    assert!(store.fired());
    assert_eq!(joined["status"], "in_flight", "{joined}");
    assert_eq!(joined["council_id"], args["council_id"]);
    assert!(joined.get("job_id").is_none(), "{joined}");
    assert!(!joined.to_string().contains("other-coordinator-job"));
    gate.wait_entered(1).await;
    let id = fixture.council_id("lost-insert");
    let running = council_record(&fixture.state, &id).await;
    assert!(running.result.is_none());
    let job = running.detached_job.expect("other coordinator's job");
    assert_ne!(job.owner_session_id, second.session);
    assert_eq!(job.job_id, "other-coordinator-job");
    gate.open();
    let sealed = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let record = council_record(&fixture.state, &id).await;
            if record.result.is_some() {
                break record;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the registered execution seals");
    assert_eq!(sealed.detached_job.as_ref(), Some(&job));
    fixture.teardown().await;
}

/// A council convened through the `council` tool tells the host's create
/// hook who convened it: the session the tool's surface is bound to. The
/// mob's owner session is still a session of the council's own. Here the
/// council runs detached.
#[tokio::test(flavor = "multi_thread")]
async fn a_tool_convened_council_tells_the_create_hook_its_convener() {
    let fixture =
        CouncilFixture::new_runtime_backed(routed_script(RequestLog::default(), Vec::new()));
    let asked = record_create_requests(&fixture.state);
    fixture.seed_source_mob(&["convener", "alice", "bob"]).await;
    let convener = convener_surface(&fixture, "convener").await;

    let started = call(
        &convener.surface,
        "council",
        council_args(&fixture, Some("convened-detached")),
    )
    .await
    .expect("council starts");
    assert_eq!(started["status"], "running", "{started}");
    let job_id = started["job_id"].as_str().expect("job id").to_string();
    let record = wait_for_completion(&fixture, &convener.session, &job_id).await;
    assert_eq!(
        record.status,
        BackgroundJobTerminalStatus::Completed,
        "{record:?}"
    );

    let council_id = fixture.council_id("convened-detached");
    assert_names_convener(
        &council_create_request(&asked, &council_id),
        &council_id,
        &convener.session,
    );
    fixture.teardown().await;
}

/// The same on a host that cannot deliver later, where the council runs in
/// the convener's call: that route records no job, and the create hook is
/// still told the convener.
#[tokio::test(flavor = "multi_thread")]
async fn a_blocking_tool_convened_council_tells_the_create_hook_its_convener() {
    let fixture =
        CouncilFixture::new_runtime_backed(routed_script(RequestLog::default(), Vec::new()));
    let asked = record_create_requests(&fixture.state);
    fixture.seed_source_mob(&["convener", "alice", "bob"]).await;
    fixture
        .state
        .set_detached_completion_delivery(DetachedCompletionDelivery::Unavailable);
    let convener = convener_surface(&fixture, "convener").await;

    let result = call(
        &convener.surface,
        "council",
        council_args(&fixture, Some("convened-blocking")),
    )
    .await
    .expect("blocking council returns the sealed result");
    assert!(result.get("job_id").is_none(), "{result}");

    let council_id = fixture.council_id("convened-blocking");
    assert_names_convener(
        &council_create_request(&asked, &council_id),
        &council_id,
        &convener.session,
    );
    let record = council_record(&fixture.state, &council_id).await;
    assert!(
        record.detached_job.is_none(),
        "the blocking route records no job"
    );
    assert_eq!(
        record
            .convener
            .as_ref()
            .map(|convener| &convener.session_id),
        Some(&convener.session),
        "the blocking route records its convener"
    );
    fixture.teardown().await;
}

/// What a council convened by one session and then presented again, by
/// that session and by another one, leaves behind.
struct TwiceConvened {
    fixture: CouncilFixture,
    asked: Arc<Mutex<Vec<meerkat_mob_mcp::MobCreateRequest>>>,
    council_id: meerkat_mob::temporary_council::TemporaryCouncilId,
    first: SessionId,
    second: SessionId,
    /// The council record while the first convener's council was running.
    while_running: meerkat_mob::store::TemporaryCouncilRecord,
    /// The second session's result of the same request, presented while the
    /// council ran.
    joined: Value,
    /// Round turns the model ran in all.
    round_turns: usize,
}

/// Convene one council from the session of `convener`, present the same id
/// and request from the session of `second` while it runs, and then present
/// it once more from each after it sealed.
async fn convene_twice(label: &str) -> TwiceConvened {
    let gate = TurnGate::new();
    let _open_on_drop = OpenOnDrop(Arc::clone(&gate));
    let fixture = CouncilFixture::new_runtime_backed(gated_rounds_script(Arc::clone(&gate)));
    let asked = record_create_requests(&fixture.state);
    fixture
        .seed_source_mob(&["convener", "second", "alice", "bob"])
        .await;
    fixture
        .state
        .set_detached_completion_delivery(DetachedCompletionDelivery::Unavailable);
    let first = convener_surface(&fixture, "convener").await;
    let second = convener_surface(&fixture, "second").await;
    let council_id = fixture.council_id(label);
    let args = council_args(&fixture, Some(label));

    let surface = Arc::clone(&first.surface);
    let first_args = args.clone();
    let first_call = tokio::spawn(async move { call(&surface, "council", first_args).await });
    gate.wait_entered(1).await;
    let while_running = council_record(&fixture.state, &council_id).await;
    assert!(
        while_running.result.is_none(),
        "the council is still running"
    );

    let surface = Arc::clone(&second.surface);
    let second_args = args.clone();
    let second_call = tokio::spawn(async move { call(&surface, "council", second_args).await });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        !second_call.is_finished(),
        "the same request from another session waits for the running council"
    );
    gate.open();
    let first_result = tokio::time::timeout(Duration::from_mins(2), first_call)
        .await
        .expect("the convener's call returns")
        .expect("join")
        .expect("the convener's council seals");
    let joined = tokio::time::timeout(Duration::from_mins(2), second_call)
        .await
        .expect("the second session's call returns")
        .expect("join")
        .expect("the same request from another session is no conflict");
    assert_eq!(first_result["replayed"], false, "{first_result}");

    for surface in [&first.surface, &second.surface] {
        let replayed = call(surface, "council", args.clone())
            .await
            .expect("a sealed council replays");
        assert_eq!(replayed["replayed"], true, "{replayed}");
        assert_eq!(replayed["result"], first_result["result"], "{replayed}");
    }
    let round_turns = gate.entered();
    TwiceConvened {
        asked,
        council_id,
        first: first.session,
        second: second.session,
        while_running,
        joined,
        round_turns,
        fixture,
    }
}

/// The convener is outside the request fingerprint: the same council id and
/// request from another bound session joins the running council (or replays
/// its result) and is never a conflicting request, and the council's model
/// work runs once.
#[tokio::test(flavor = "multi_thread")]
async fn the_same_council_request_from_another_session_joins() {
    let convened = convene_twice("joined-by-another-session").await;
    assert!(
        convened.joined["result"]
            .to_string()
            .contains("COUNCIL-SUMMARY-9Z"),
        "the second session gets the council's sealed result: {}",
        convened.joined
    );
    assert_eq!(
        convened.round_turns, 2,
        "two participants ran one round once, whoever presented the request"
    );
    assert_ne!(convened.first, convened.second);
    convened.fixture.teardown().await;
}

/// The council record names its convener from its first durable write, and
/// nothing changes it afterwards: not the seal, not a second session that
/// presents the same request while the council runs, and not a replay from
/// either session. The create hook is asked once, with the first convener.
#[tokio::test(flavor = "multi_thread")]
async fn the_council_record_keeps_its_convener() {
    let convened = convene_twice("keeps-its-convener").await;
    let convener =
        meerkat_mob::temporary_council::TemporaryCouncilConvener::new(convened.first.clone());
    assert_eq!(
        convened.while_running.convener.as_ref(),
        Some(&convener),
        "the record names its convener before any participant is seated"
    );
    let sealed = council_record(&convened.fixture.state, &convened.council_id).await;
    assert!(sealed.result.is_some(), "the council sealed");
    assert_eq!(
        sealed.convener.as_ref(),
        Some(&convener),
        "the seal, the join and the replays left the first convener in place"
    );
    assert_names_convener(
        &council_create_request(&convened.asked, &convened.council_id),
        &convened.council_id,
        &convened.first,
    );
    convened.fixture.teardown().await;
}

/// A council whose coordinator died is sealed by recovery, which never
/// creates the mob again and leaves the record's convener as it was.
#[tokio::test(flavor = "multi_thread")]
async fn a_recovered_council_keeps_its_convener() {
    // Fail the custody commit that follows the second seating: a real
    // temporary mob and two seated members exist and no result is sealed.
    // Commit order: claim, the temporary mob's create intent, then per
    // participant {acquire-intent, capability, seated}, then phase=Running:
    // index 8 is that last advance.
    let failing = Arc::new(std::sync::OnceLock::<Arc<OneShotFailingCouncilStore>>::new());
    let failing_slot = Arc::clone(&failing);
    let mut fixture = CouncilFixture::new_with(
        routed_script(RequestLog::default(), Vec::new()),
        move |state, root| {
            let path = MobMcpState::persistent_forked_participant_store_path(root);
            let inner: Arc<dyn meerkat_mob::store::TemporaryCouncilStore> = Arc::new(
                meerkat_mob::store::SqliteTemporaryCouncilStore::open(&path)
                    .expect("open durable council custody"),
            );
            let store = Arc::new(OneShotFailingCouncilStore::new(inner, 8));
            let _ = failing_slot.set(Arc::clone(&store));
            state.with_temporary_council_store(store)
        },
    );
    let asked = record_create_requests(&fixture.state);
    fixture.seed_source_mob(&["convener", "alice", "bob"]).await;
    fixture
        .state
        .set_detached_completion_delivery(DetachedCompletionDelivery::Unavailable);
    let convener = convener_surface(&fixture, "convener").await;
    let council_id = fixture.council_id("recovered");

    call(
        &convener.surface,
        "council",
        council_args(&fixture, Some("recovered")),
    )
    .await
    .expect_err("the injected custody fault ends the council's task");
    assert!(failing.get().expect("store installed").fired());
    let interrupted = council_record(&fixture.state, &council_id).await;
    assert!(interrupted.result.is_none(), "no result was sealed");
    let expected =
        meerkat_mob::temporary_council::TemporaryCouncilConvener::new(convener.session.clone());
    assert_eq!(interrupted.convener.as_ref(), Some(&expected));
    assert_names_convener(
        &council_create_request(&asked, &council_id),
        &council_id,
        &convener.session,
    );

    // Quiesce this lifetime's mob actors, then recover as a restarted
    // process would: another coordinator, once the dead one's lease is
    // observed expired.
    let temporary_mob_id = council_id.temporary_mob_id();
    if let Ok(handle) = fixture.state.handle_for(&temporary_mob_id).await {
        handle.shutdown().await.expect("quiesce the temporary mob");
    }
    if let Ok(handle) = fixture.state.handle_for(&fixture.source_mob_id()).await {
        handle.shutdown().await.expect("quiesce the source mob");
    }
    drop(convener);
    let restarted = fixture.restart_state();
    drop(std::mem::replace(
        &mut fixture.state,
        Arc::clone(&restarted),
    ));
    let recreated = record_create_requests(&restarted);
    let held = restarted.temporary_council_store_for_tests();
    fixture.expire_claim_lease(&held, &council_id).await;
    // The post-restore sweep may take the record before this call does:
    // either way the record ends sealed by recovery.
    let deadline = std::time::Instant::now() + Duration::from_mins(1);
    let recovered = loop {
        restarted
            .temporary_council()
            .recover_unfinished()
            .await
            .expect("the recovery sweep runs");
        let record = council_record(&restarted, &council_id).await;
        if record.result.is_some() {
            break record;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "recovery never sealed the interrupted council"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert_eq!(
        recovered.result.as_ref().map(|result| &result.exit_reason),
        Some(&meerkat_mob::temporary_council::TemporaryCouncilExitReason::CoordinatorInterrupted)
    );
    assert_eq!(
        recovered.convener.as_ref(),
        Some(&expected),
        "recovery leaves the record's convener as it was written"
    );
    assert!(
        recreated
            .lock()
            .unwrap()
            .iter()
            .all(|request| request.mob_id != temporary_mob_id),
        "recovery never creates the council's mob again"
    );
    fixture.teardown().await;
}

/// The `council` tool takes no convener: its schema names none, and an
/// argument that claims one (under any of the names the record and the
/// create request use) changes nothing that is stored or told to the host.
#[tokio::test(flavor = "multi_thread")]
async fn the_council_tool_takes_no_convener_argument() {
    let fixture =
        CouncilFixture::new_runtime_backed(routed_script(RequestLog::default(), Vec::new()));
    let asked = record_create_requests(&fixture.state);
    fixture.seed_source_mob(&["convener", "alice", "bob"]).await;
    fixture
        .state
        .set_detached_completion_delivery(DetachedCompletionDelivery::Unavailable);
    let convener = convener_surface(&fixture, "convener").await;

    let tools = convener.surface.tools();
    let council_tool = tools
        .iter()
        .find(|tool| tool.name.as_str() == "council")
        .expect("the council tool is listed");
    let schema = council_tool.input_schema.to_string().to_lowercase();
    assert!(
        !schema.contains("convener"),
        "the council tool's schema names no convener: {schema}"
    );

    let claimed = member_session(&fixture, "alice").await;
    let mut args = council_args(&fixture, Some("claimed-convener"));
    args["convener"] = json!({ "session_id": claimed });
    args["convener_session_id"] = json!(claimed);
    args["council"] = json!({
        "council_id": fixture.council_id("claimed-convener").as_str(),
        "convener_session_id": claimed,
    });
    call(&convener.surface, "council", args)
        .await
        .expect("the claimed keys are not arguments of the tool");

    let council_id = fixture.council_id("claimed-convener");
    assert_names_convener(
        &council_create_request(&asked, &council_id),
        &council_id,
        &convener.session,
    );
    let record = council_record(&fixture.state, &council_id).await;
    assert_eq!(
        record
            .convener
            .as_ref()
            .map(|convener| &convener.session_id),
        Some(&convener.session),
        "the record names the session the tool's surface is bound to"
    );
    fixture.teardown().await;
}

// ===========================================================================
// A member's turn that declares no action
// ===========================================================================

/// The step or turn prompt the scripted member answers by declaring.
const DECLARE_PROMPT: &str = "DECLARE-NA-3K look at this and decide";
/// The turn prompt it answers in prose.
const ANSWER_PROMPT: &str = "ANSWER-5T report what you did";
const EARLIER_ANSWER: &str = "EARLIER-ANSWER-2M the report is filed";
/// What it answers when it is asked again after a declaring call's result.
const ANSWER_IN_FORM: &str = r#"{"decision":"none"}"#;

/// A member that answers [`ANSWER_PROMPT`] in prose and [`DECLARE_PROMPT`]
/// with one call of the builtin `no_action` tool and no text. Asked again
/// after that call's result in the same turn (the declaration was refused),
/// it answers [`ANSWER_IN_FORM`]; `asked_again` counts those requests. A
/// declared turn ends without one.
fn declaring_script(
    log: RequestLog,
    asked_again: Arc<std::sync::atomic::AtomicUsize>,
) -> impl Fn(&LlmRequest) -> ScriptedTurn + Send + Sync + 'static {
    let calls = std::sync::atomic::AtomicUsize::new(0);
    move |request| {
        log.record(request);
        let last = last_user_text(request);
        if last.contains(DECLARE_PROMPT) {
            return declaration_reply(request, &calls, &asked_again);
        }
        if last.contains(ANSWER_PROMPT) {
            return ScriptedTurn::Text(EARLIER_ANSWER.to_string());
        }
        ScriptedTurn::Text(FOLLOW_UP_REPLY.to_string())
    }
}

fn declaration_reply(
    request: &LlmRequest,
    calls: &std::sync::atomic::AtomicUsize,
    asked_again: &std::sync::atomic::AtomicUsize,
) -> ScriptedTurn {
    if matches!(request.messages.last(), Some(Message::ToolResults { .. })) {
        asked_again.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        return ScriptedTurn::Text(ANSWER_IN_FORM.to_string());
    }
    let call = calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    ScriptedTurn::ToolCall {
        id: format!("declare-{call}"),
        name: "no_action".to_string(),
        args: json!({ "reason": "nothing_to_do" }),
    }
}

/// A tracked flow delivers a runtime notice, not a user turn. Count only
/// requests carrying the exact step, including the turn after a refusal.
fn declaring_flow_script(
    requests: Arc<std::sync::atomic::AtomicUsize>,
    asked_again: Arc<std::sync::atomic::AtomicUsize>,
) -> impl Fn(&LlmRequest) -> ScriptedTurn + Send + Sync + 'static {
    let calls = std::sync::atomic::AtomicUsize::new(0);
    move |request| {
        let is_step = request.messages.iter().any(|message| {
            let Message::SystemNotice(notice) = message else {
                return false;
            };
            notice.kind == SystemNoticeKind::Generic
                && notice.body.as_deref() == Some("Flow step decide")
                && matches!(notice.blocks.as_slice(),
                    [SystemNoticeBlock::RuntimeNotice { category, detail: Some(prompt), .. }]
                    if category == "flow_step" && prompt == DECLARE_PROMPT)
        });
        if !is_step {
            return ScriptedTurn::Text(FOLLOW_UP_REPLY.to_string());
        }
        requests.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        declaration_reply(request, &calls, &asked_again)
    }
}

/// A flow of one step that sends [`DECLARE_PROMPT`] to the `participant`
/// role and keeps the step's output in `format`.
fn declaring_flow(
    format: meerkat_mob::definition::StepOutputFormat,
) -> meerkat_mob::definition::FlowSpec {
    let mut steps = meerkat_mob::definition::FlowSpec::default().steps;
    steps.insert(
        meerkat_mob::StepId::from("decide"),
        meerkat_mob::definition::FlowStepSpec {
            role: meerkat_mob::ProfileName::from("participant"),
            message: DECLARE_PROMPT.into(),
            depends_on: Vec::new(),
            dispatch_mode: Default::default(),
            collection_policy: Default::default(),
            condition: None,
            timeout_ms: None,
            expected_schema_ref: None,
            branch: None,
            depends_on_mode: Default::default(),
            allowed_tools: None,
            blocked_tools: None,
            output_format: Some(format),
            failure_policy: Default::default(),
        },
    );
    meerkat_mob::definition::FlowSpec::new(None, steps, None)
}

/// Seat `worker`, a real member whose profile has the builtin tools on, in
/// a source mob that carries `flows`.
async fn seed_declaring_member(
    fixture: &CouncilFixture,
    flows: Vec<(&'static str, meerkat_mob::definition::StepOutputFormat)>,
) {
    seed_declaring_member_as(fixture, flows, false).await;
}

/// [`seed_declaring_member`] without flows, with `worker` externally
/// addressable: a mob admits host human input only for such a member.
async fn seed_addressable_declaring_member(fixture: &CouncilFixture) {
    seed_declaring_member_as(fixture, Vec::new(), true).await;
}

async fn seed_declaring_member_as(
    fixture: &CouncilFixture,
    flows: Vec<(&'static str, meerkat_mob::definition::StepOutputFormat)>,
    external_addressable: bool,
) {
    let mob_id = fixture.source_mob_id();
    let mut definition = council_definition(mob_id.as_str());
    for binding in definition.profiles.values_mut() {
        if let meerkat_mob::ProfileBinding::Inline(profile) = binding {
            profile.tools.builtins = true;
            if external_addressable {
                profile.external_addressable = true;
            }
        }
    }
    for (flow, format) in flows {
        definition
            .flows
            .insert(meerkat_mob::FlowId::from(flow), declaring_flow(format));
    }
    fixture.seed_source_mob_from(definition, &["worker"]).await;
}

/// Run flow `flow` of the source mob to its terminal status.
async fn run_flow_to_terminal(fixture: &CouncilFixture, flow: &str) -> meerkat_mob::MobRun {
    let handle = source_handle(fixture).await;
    let run_id = handle
        .run_flow(meerkat_mob::FlowId::from(flow), json!({}))
        .await
        .expect("the flow starts");
    let deadline = std::time::Instant::now() + Duration::from_mins(2);
    loop {
        let run = handle
            .flow_status(run_id.clone())
            .await
            .expect("flow status reads")
            .expect("the run exists");
        if matches!(
            run.status,
            meerkat_mob::MobRunStatus::Completed
                | meerkat_mob::MobRunStatus::Failed
                | meerkat_mob::MobRunStatus::Canceled
        ) {
            return run;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the flow run never ended; last status {:?}, steps {:?}",
            run.status,
            run.step_ledger
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// The record the persistent session service answers for `member`'s session:
/// the reason word of the run on record, if a run ended by declaring.
async fn recorded_reason(fixture: &CouncilFixture, member: &str) -> Option<String> {
    let session = member_session(fixture, member).await;
    meerkat_core::service::SessionService::read_no_action_record(fixture.service.as_ref(), &session)
        .await
        .expect("the persistent service reads the session's record")
        .map(|record| record.declaration.reason.as_str().to_string())
}

/// A flow step that keeps its output as text, run by a real member on the
/// persistent session service: the member's turn declares no action, the
/// tracked step's one completion is published and read, and the step
/// completes with the declaring reply's text, which is empty. The model is
/// asked once, and the session's record, read through the service, names
/// the reason.
#[tokio::test(flavor = "multi_thread")]
async fn a_text_flow_step_whose_member_declares_no_action_completes() {
    let requests = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let asked_again = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let fixture = CouncilFixture::new_runtime_backed(declaring_flow_script(
        Arc::clone(&requests),
        Arc::clone(&asked_again),
    ));
    seed_declaring_member(
        &fixture,
        vec![(
            "decide-text",
            meerkat_mob::definition::StepOutputFormat::Text,
        )],
    )
    .await;

    let run = run_flow_to_terminal(&fixture, "decide-text").await;
    assert_eq!(
        run.status,
        meerkat_mob::MobRunStatus::Completed,
        "failures: {:?}",
        run.failure_ledger
    );
    assert!(
        run.step_ledger.iter().any(|entry| {
            entry.step_id.as_str() == "decide"
                && entry.status == meerkat_mob::StepRunStatus::Completed
                && entry.output == Some(json!({ "worker": "" }))
        }),
        "the step completes with the declaring reply's empty text: {:?}",
        run.step_ledger
    );
    assert_eq!(
        requests.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "the model is asked once"
    );
    assert_eq!(
        asked_again.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "a declared turn does not ask the model again"
    );
    assert_eq!(
        recorded_reason(&fixture, "worker").await.as_deref(),
        Some("nothing_to_do"),
        "the member's session records the declared end of its last run"
    );
    fixture.teardown().await;
}

/// A flow step whose output is JSON owes the flow an answer in that form,
/// so its turn cannot end by declaring no action: the engine says so to the
/// turn, the declaring call is answered with the typed refusal a run with
/// an output schema gets, the turn goes on, and the step completes with the
/// answer the member then gives in the form. Nothing is on record as a
/// declared end.
#[tokio::test(flavor = "multi_thread")]
async fn a_json_flow_step_refuses_a_declaration_and_gets_its_answer() {
    let requests = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let asked_again = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let fixture = CouncilFixture::new_runtime_backed(declaring_flow_script(
        Arc::clone(&requests),
        Arc::clone(&asked_again),
    ));
    seed_declaring_member(
        &fixture,
        vec![(
            "decide-json",
            meerkat_mob::definition::StepOutputFormat::Json,
        )],
    )
    .await;

    let run = run_flow_to_terminal(&fixture, "decide-json").await;
    assert_eq!(
        run.status,
        meerkat_mob::MobRunStatus::Completed,
        "failures: {:?}",
        run.failure_ledger
    );
    assert!(
        run.step_ledger.iter().any(|entry| {
            entry.step_id.as_str() == "decide"
                && entry.status == meerkat_mob::StepRunStatus::Completed
                && entry.output == Some(json!({ "worker": { "decision": "none" } }))
        }),
        "the step completes with the answer in its form: {:?}",
        run.step_ledger
    );
    assert_eq!(
        asked_again.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "the refused declaration is answered and the model is asked again, once"
    );

    assert_eq!(
        requests.load(std::sync::atomic::Ordering::SeqCst),
        2,
        "the model declares once and answers the refusal once"
    );

    // The declaring call's own answer in the member's transcript is the
    // typed refusal, not "the turn ends".
    let session = member_session(&fixture, "worker").await;
    let refusals: Vec<Value> = persisted_messages(fixture.service.as_ref(), &session)
        .await
        .iter()
        .filter_map(|message| match message {
            Message::ToolResults { results, .. } => Some(results),
            _ => None,
        })
        .flatten()
        .filter(|result| result.is_error)
        .filter_map(|result| serde_json::from_str::<Value>(&result.text_content()).ok())
        .filter(|body| body["declared"] == "no_action")
        .collect();
    assert_eq!(refusals.len(), 1, "one refused declaration: {refusals:?}");
    assert_eq!(refusals[0]["recorded"], false);
    assert_eq!(refusals[0]["refusal"], "output_form_required");
    assert_eq!(
        recorded_reason(&fixture, "worker").await,
        None,
        "the run did not end as declared"
    );
    fixture.teardown().await;
}

/// `mob_check_member` beside a turn that declared no action without text:
/// its `output_preview` is the most recent assistant text in the member's
/// session, so the earlier turn's answer is still there, and the tool's own
/// description says so and names the read that tells how the last run
/// ended, instead of calling the preview the member's latest output.
#[tokio::test(flavor = "multi_thread")]
async fn the_status_tool_says_what_its_preview_is_beside_a_turn_that_declared_no_action() {
    let log = RequestLog::default();
    let asked_again = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let fixture =
        CouncilFixture::new_runtime_backed(declaring_script(log.clone(), Arc::clone(&asked_again)));
    seed_declaring_member(&fixture, Vec::new()).await;
    let mob_id = fixture.source_mob_id().to_string();

    assert_eq!(
        drive_turn(&fixture, "worker", ANSWER_PROMPT).await,
        EARLIER_ANSWER
    );
    assert_eq!(
        drive_turn(&fixture, "worker", DECLARE_PROMPT).await,
        "",
        "the declared turn said nothing"
    );
    assert_eq!(asked_again.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert_eq!(
        recorded_reason(&fixture, "worker").await.as_deref(),
        Some("nothing_to_do")
    );

    let operator = bind_surface(
        &fixture.state,
        member_session(&fixture, "worker").await,
        convener_authority(&mob_id, live_incarnation(&fixture.state, &mob_id).await),
    );
    let checked = call(
        &operator.surface,
        "mob_check_member",
        json!({ "mob_id": mob_id, "member_id": "worker" }),
    )
    .await
    .expect("the operator checks the member");
    assert_eq!(
        checked["output_preview"], EARLIER_ANSWER,
        "the preview is the earlier turn's answer, not the declared turn's: {checked}"
    );

    let tools = operator.surface.tools();
    let description = tools
        .iter()
        .find(|tool| tool.name.as_str() == "mob_check_member")
        .map(|tool| tool.description.clone())
        .expect("the surface lists mob_check_member");
    for said in [
        "most recent assistant text",
        "declared no action without text",
        "session/no_action_record",
    ] {
        assert!(description.contains(said), "{said}: {description}");
    }
    assert!(
        !description.contains("latest output"),
        "the description does not call the preview the member's latest output: {description}"
    );
    fixture.teardown().await;
}

/// Send `spec` to `member` as host human input, through the mob's host-human
/// submit, and wait for its exact turn to end.
async fn drive_host_human_turn(fixture: &CouncilFixture, member: &str, spec: WorkSpec) {
    let handle = source_handle(fixture).await;
    let entry = handle
        .get_member(&AgentIdentity::from(member))
        .await
        .expect("roster read")
        .unwrap_or_else(|| panic!("{member} is a member"));
    let delivery = meerkat_mob::MobDeliveryIdentity::new(
        format!("host-human-{member}"),
        uuid::Uuid::new_v4().to_string(),
    )
    .expect("stable delivery identity");
    let turn = handle
        .start_host_human_input_bounded(
            entry.agent_runtime_id.clone(),
            entry.fence_token,
            spec,
            HandlingMode::Queue,
            delivery,
            std::time::Instant::now() + Duration::from_mins(1),
        )
        .await
        .unwrap_or_else(|error| panic!("host human input for {member} is admitted: {error}"));
    match tokio::time::timeout(Duration::from_mins(1), turn.wait()).await {
        Ok(Ok(_)) => {}
        Ok(Err(error)) => panic!("the host human turn of {member} failed: {error:?}"),
        Err(elapsed) => panic!("the host human turn of {member} timed out: {elapsed}"),
    }
}

/// The typed refusals of a declaration of no action in `member`'s
/// transcript: the answers of its `no_action` calls that recorded nothing.
async fn refused_declarations(fixture: &CouncilFixture, member: &str) -> Vec<Value> {
    let session = member_session(fixture, member).await;
    persisted_messages(fixture.service.as_ref(), &session)
        .await
        .iter()
        .filter_map(|message| match message {
            Message::ToolResults { results, .. } => Some(results),
            _ => None,
        })
        .flatten()
        .filter_map(|result| serde_json::from_str::<Value>(&result.text_content()).ok())
        .filter(|body| body["declared"] == "no_action" && body["recorded"] == false)
        .collect()
}

/// Host human input answers a person. The member's turn starts with a
/// caller's prompt, so a declaration of no action in it is refused with the
/// typed word, the member is asked again and answers, and nothing is on
/// record as a declared end. Work the mob gives the same member in any other
/// way keeps the declaration: the rows above and below declare on it.
#[tokio::test(flavor = "multi_thread")]
async fn host_human_input_to_a_member_does_not_end_by_a_declaration_of_no_action() {
    let log = RequestLog::default();
    let asked_again = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let fixture =
        CouncilFixture::new_runtime_backed(declaring_script(log.clone(), Arc::clone(&asked_again)));
    seed_addressable_declaring_member(&fixture).await;

    drive_host_human_turn(
        &fixture,
        "worker",
        WorkSpec::new(
            ContentInput::Text(DECLARE_PROMPT.to_string()),
            WorkOrigin::External,
        ),
    )
    .await;

    assert_eq!(
        asked_again.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "the refused declaration is answered and the model is asked again, once"
    );
    let refusals = refused_declarations(&fixture, "worker").await;
    assert_eq!(refusals.len(), 1, "one refused declaration: {refusals:?}");
    assert_eq!(refusals[0]["refusal"], "answers_operator_prompt");
    assert_eq!(
        recorded_reason(&fixture, "worker").await,
        None,
        "the run did not end as declared"
    );
    fixture.teardown().await;
}

/// A scheduled send is host human input no person waits on: the host says
/// so, typed, on the work it submits, and the member's turn may then end by
/// declaring no action, as a turn a schedule wakes may. The model is asked
/// once and the session's record names the reason.
#[tokio::test(flavor = "multi_thread")]
async fn a_scheduled_host_human_send_to_a_member_may_end_by_a_declaration_of_no_action() {
    let log = RequestLog::default();
    let asked_again = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let fixture =
        CouncilFixture::new_runtime_backed(declaring_script(log.clone(), Arc::clone(&asked_again)));
    seed_addressable_declaring_member(&fixture).await;

    drive_host_human_turn(
        &fixture,
        "worker",
        WorkSpec::new(
            ContentInput::Text(DECLARE_PROMPT.to_string()),
            WorkOrigin::External,
        )
        .as_scheduled_send(),
    )
    .await;

    assert_eq!(
        asked_again.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "a declared turn does not ask the model again"
    );
    assert_eq!(
        refused_declarations(&fixture, "worker").await,
        Vec::<Value>::new(),
        "the declaration is not refused"
    );
    assert_eq!(
        recorded_reason(&fixture, "worker").await.as_deref(),
        Some("nothing_to_do"),
        "the member's session records the declared end of its run"
    );
    fixture.teardown().await;
}

/// A scheduled send says something about host human input only. Work that
/// is not host human input never answers a person: with the statement it is
/// admitted and ends by a declaration exactly as without it.
#[tokio::test(flavor = "multi_thread")]
async fn a_scheduled_send_changes_nothing_on_work_that_is_not_host_human_input() {
    let log = RequestLog::default();
    let asked_again = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let fixture =
        CouncilFixture::new_runtime_backed(declaring_script(log.clone(), Arc::clone(&asked_again)));
    seed_declaring_member(&fixture, Vec::new()).await;

    let handle = source_handle(&fixture).await;
    let spec = BoundedResultSpec::new("not-host-human", 4096).expect("bounded result spec");
    let work = handle
        .start_work_for_identity_bounded(
            AgentIdentity::from("worker"),
            WorkSpec::new(
                ContentInput::Text(DECLARE_PROMPT.to_string()),
                WorkOrigin::Internal,
            )
            .as_scheduled_send(),
            HandlingMode::Queue,
            spec.clone(),
        )
        .await
        .unwrap_or_else(|error| panic!("the work is admitted as any other: {error}"));
    match tokio::time::timeout(Duration::from_mins(1), work.wait_bounded(spec)).await {
        Ok(Ok(result)) => assert_eq!(
            result.result().result().text(),
            "",
            "the declared turn said nothing"
        ),
        Ok(Err(error)) => panic!("the turn failed: {error:?}"),
        Err(elapsed) => panic!("the turn timed out: {elapsed}"),
    }
    assert_eq!(
        asked_again.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "a declared turn does not ask the model again"
    );
    assert_eq!(
        recorded_reason(&fixture, "worker").await.as_deref(),
        Some("nothing_to_do"),
        "the member's session records the declared end of its run"
    );
    fixture.teardown().await;
}

/// The run id of `member`'s next run, read from its event stream.
async fn next_run_started(
    events: &mut (
             impl futures::Stream<Item = meerkat_core::EventEnvelope<meerkat_core::AgentEvent>> + Unpin
         ),
) -> meerkat_core::lifecycle::RunId {
    tokio::time::timeout(Duration::from_mins(1), async {
        while let Some(envelope) = futures::StreamExt::next(events).await {
            if let meerkat_core::AgentEvent::RunStarted { identity, .. } = envelope.payload
                && let Some(run_id) = identity.run_id
            {
                return run_id;
            }
        }
        panic!("the member's event stream ended before a run started");
    })
    .await
    .expect("a run starts")
}

/// The record a session service answers for `member`'s session.
async fn stored_record(
    service: &PersistentService,
    session: &SessionId,
) -> Option<meerkat_core::NoActionRecord> {
    meerkat_core::service::SessionService::read_no_action_record(service, session)
        .await
        .expect("the service reads the session's record")
}

/// The stated limit, on the hosted path, and where it ends. A later run
/// that stored nothing is not in the stored document. With the later run
/// stopped at its first model call, before any commit:
/// - the service that HOSTS the later run knows it runs and answers no
///   record;
/// - a second service over the same stores (a restarted process reads no
///   more than this, and so does another process) still answers the
///   declared run's record, under THAT run's id. A reader that holds the
///   later run's id is answered nothing for it, never the earlier run's
///   reason.
#[tokio::test(flavor = "multi_thread")]
async fn a_later_run_that_stored_nothing_is_answered_under_the_earlier_runs_id_only() {
    const STALL_PROMPT: &str = "STALL-6R think for a long time";
    let log = RequestLog::default();
    let asked_again = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let gate = TurnGate::new();
    let _open_on_drop = OpenOnDrop(Arc::clone(&gate));
    let declaring = declaring_script(log.clone(), Arc::clone(&asked_again));
    let stalled = Arc::clone(&gate);
    let fixture = CouncilFixture::new_runtime_backed(move |request| {
        if last_user_text(request).contains(STALL_PROMPT) {
            return ScriptedTurn::Gated(Arc::clone(&stalled), "late answer".to_string());
        }
        declaring(request)
    });
    seed_declaring_member(&fixture, Vec::new()).await;
    let session = member_session(&fixture, "worker").await;
    let mut events = source_handle(&fixture)
        .await
        .subscribe_agent_events(&AgentIdentity::from("worker"))
        .await
        .expect("the member's event stream");

    // The declared run, and its stored record.
    assert_eq!(drive_turn(&fixture, "worker", DECLARE_PROMPT).await, "");
    let declared_run = next_run_started(&mut events).await;
    let earlier = stored_record(fixture.reopen_session_service().as_ref(), &session)
        .await
        .expect("the declared run's record is stored");
    assert_eq!(earlier.run_id, declared_run);
    assert_eq!(earlier.declaration.reason.as_str(), "nothing_to_do");

    // A later run starts and stops at its first model call: nothing of it
    // is committed. Whoever started it does not wait for it.
    let in_flight = source_handle(&fixture)
        .await
        .start_work_for_identity_bounded(
            AgentIdentity::from("worker"),
            WorkSpec::new(
                ContentInput::Text(STALL_PROMPT.to_string()),
                WorkOrigin::Internal,
            ),
            HandlingMode::Queue,
            BoundedResultSpec::new("stalled", 4096).expect("bounded result spec"),
        )
        .await
        .expect("the later turn is admitted");
    let later_run = next_run_started(&mut events).await;
    gate.wait_entered(1).await;
    assert_ne!(later_run, declared_run);
    assert!(
        !fixture
            .service
            .provisional_tail_stands(&session)
            .await
            .expect("the store's tail record reads"),
        "nothing of the later run is stored"
    );

    // The service that hosts the later run knows that it runs.
    assert_eq!(
        stored_record(fixture.service.as_ref(), &session).await,
        None,
        "the hosting service answers no record while the later run runs"
    );

    // What the stores hold now is what a process cut here would leave.
    let after = stored_record(fixture.reopen_session_service().as_ref(), &session).await;
    assert_eq!(
        after.as_ref().map(|record| &record.run_id),
        Some(&declared_run),
        "the stored read answers the earlier run, by its own run id"
    );
    assert_eq!(
        after.clone().and_then(|record| record.for_run(&later_run)),
        None,
        "a reader that holds the later run's id is answered nothing for it"
    );
    assert_eq!(
        after.and_then(|record| record.for_run(&declared_run)),
        Some(earlier),
        "a reader that holds the declared run's id is answered its record"
    );

    gate.open();
    drop(in_flight);
    fixture.teardown().await;
}

/// The limit is no wider than "stored nothing". A later run that fails
/// terminally at its first model call, before any round commit, commits the
/// session with its failure: the stored document then holds the later
/// run's prompt and no record, so the stored read answers nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_later_run_that_fails_terminally_before_any_commit_stores_the_removal() {
    const FAIL_PROMPT: &str = "FAIL-9D the provider refuses this";
    let log = RequestLog::default();
    let asked_again = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let declaring = declaring_script(log.clone(), Arc::clone(&asked_again));
    let fixture = CouncilFixture::new_runtime_backed(move |request| {
        if last_user_text(request).contains(FAIL_PROMPT) {
            return ScriptedTurn::Fail("the provider refuses the request".to_string());
        }
        declaring(request)
    });
    seed_declaring_member(&fixture, Vec::new()).await;
    let session = member_session(&fixture, "worker").await;

    assert_eq!(drive_turn(&fixture, "worker", DECLARE_PROMPT).await, "");
    assert!(
        stored_record(fixture.reopen_session_service().as_ref(), &session)
            .await
            .is_some(),
        "the declared run's record is stored"
    );

    // The later run fails at its first model call.
    let handle = source_handle(&fixture).await;
    let spec = BoundedResultSpec::new("failing", 4096).expect("bounded result spec");
    let work = handle
        .start_work_for_identity_bounded(
            AgentIdentity::from("worker"),
            WorkSpec::new(
                ContentInput::Text(FAIL_PROMPT.to_string()),
                WorkOrigin::Internal,
            ),
            HandlingMode::Queue,
            spec.clone(),
        )
        .await
        .expect("the failing turn is admitted");
    let ended = tokio::time::timeout(Duration::from_mins(1), work.wait_bounded(spec))
        .await
        .expect("the failing turn ends");
    assert!(ended.is_err(), "the later run failed");

    let reopened = fixture.reopen_session_service();
    assert_eq!(
        stored_record(reopened.as_ref(), &session).await,
        None,
        "the stored read answers nothing after the failed run"
    );
    let persisted = <PersistentService as meerkat_mob::MobSessionService>::load_persisted_session(
        reopened.as_ref(),
        &session,
    )
    .await
    .expect("load persisted session")
    .expect("session exists");
    assert!(
        !persisted
            .metadata()
            .contains_key("session_no_action_record_v1"),
        "the failed run's commit stored the removal"
    );
    assert!(
        persisted.messages().iter().any(|message| matches!(
            message,
            Message::User(user) if user.text_content().contains(FAIL_PROMPT)
        )),
        "and the failed run's prompt"
    );
    fixture.teardown().await;
}

/// A later run that has committed a round ends the answer before its own
/// end, for every service. The read is of the committed snapshot, which a
/// later run does not change until its boundary commit; what says that
/// something came after the record is the store's own tail record: the
/// run's round commits standing ahead of that snapshot. With the later run
/// held at its SECOND model call, after one tool round, the hosting service
/// and a second service over the same stores (a restarted process reads no
/// more than this) both answer no record.
#[tokio::test(flavor = "multi_thread")]
async fn a_later_run_that_committed_a_round_ends_the_answer_for_every_service() {
    const WORK_PROMPT: &str = "WORK-8V look at the clock, then think";
    let log = RequestLog::default();
    let asked_again = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let gate = TurnGate::new();
    let _open_on_drop = OpenOnDrop(Arc::clone(&gate));
    let declaring = declaring_script(log.clone(), Arc::clone(&asked_again));
    let stalled = Arc::clone(&gate);
    let fixture = CouncilFixture::new_runtime_backed(move |request| {
        if last_user_text(request).contains(WORK_PROMPT) {
            if matches!(request.messages.last(), Some(Message::ToolResults { .. })) {
                return ScriptedTurn::Gated(Arc::clone(&stalled), "late answer".to_string());
            }
            return ScriptedTurn::ToolCall {
                id: "clock-1".to_string(),
                name: "datetime".to_string(),
                args: json!({}),
            };
        }
        declaring(request)
    });
    seed_declaring_member(&fixture, Vec::new()).await;
    let session = member_session(&fixture, "worker").await;
    let mut events = source_handle(&fixture)
        .await
        .subscribe_agent_events(&AgentIdentity::from("worker"))
        .await
        .expect("the member's event stream");

    // The declared run, and its record as the hosting service answers it.
    assert_eq!(drive_turn(&fixture, "worker", DECLARE_PROMPT).await, "");
    let declared_run = next_run_started(&mut events).await;
    let earlier = stored_record(fixture.service.as_ref(), &session)
        .await
        .expect("the hosting service answers the declared run's record");
    assert_eq!(earlier.run_id, declared_run);

    // A later run runs one tool round and stops at its second model call:
    // the round is committed, the run's boundary is not.
    let in_flight = source_handle(&fixture)
        .await
        .start_work_for_identity_bounded(
            AgentIdentity::from("worker"),
            WorkSpec::new(
                ContentInput::Text(WORK_PROMPT.to_string()),
                WorkOrigin::Internal,
            ),
            HandlingMode::Queue,
            BoundedResultSpec::new("working", 4096).expect("bounded result spec"),
        )
        .await
        .expect("the later turn is admitted");
    let later_run = next_run_started(&mut events).await;
    gate.wait_entered(1).await;
    assert_ne!(later_run, declared_run);
    assert!(
        fixture
            .service
            .provisional_tail_stands(&session)
            .await
            .expect("the store's tail record reads"),
        "the later run's round commit stands ahead of the committed snapshot"
    );

    // A second service hosts nothing: what it knows is what the stores hold.
    assert_eq!(
        stored_record(fixture.reopen_session_service().as_ref(), &session).await,
        None,
        "a second service over the same stores answers no record: the round's commit is stored"
    );
    assert_eq!(
        stored_record(fixture.service.as_ref(), &session).await,
        None,
        "the hosting service answers no record once the later run committed a round"
    );

    gate.open();
    drop(in_flight);
    fixture.teardown().await;
}

/// The answer of `mob/standing` for the fixture's source mob, as the wire
/// carries it: the surface's bounded ask of the mob's actor.
async fn wire_standing(fixture: &CouncilFixture) -> Value {
    wire_standing_of(&fixture.state, &fixture.source_mob_id()).await
}

/// The answer of `mob/standing` for the mob `mob_id` of `state`, as the wire
/// carries it.
async fn wire_standing_of(state: &MobMcpState, mob_id: &meerkat_mob::MobId) -> Value {
    let answered = state
        .mob_standing(mob_id)
        .await
        .expect("the surface answers the mob's standing");
    serde_json::to_value(&answered).expect("the standing as the wire carries it")
}

/// [`wire_standing`], asked until it says `idle`: what a create, a spawn or
/// an ended turn left behind drains on the actor's own loop, and reads
/// `busy` until then. An `unknown` on the way is a correct answer only with
/// its cause: one without a cause fails the row.
async fn idle_wire_standing(fixture: &CouncilFixture, when: &str) -> Value {
    idle_wire_standing_of(&fixture.state, &fixture.source_mob_id(), when).await
}

/// [`wire_standing_of`], asked until it says `idle`, by the rule of
/// [`idle_wire_standing`].
async fn idle_wire_standing_of(
    state: &MobMcpState,
    mob_id: &meerkat_mob::MobId,
    when: &str,
) -> Value {
    let mut last = Value::Null;
    let waited = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let answered = wire_standing_of(state, mob_id).await;
            if answered["standing"] == json!("idle") {
                break answered;
            }
            if answered["standing"] == json!("unknown") {
                assert!(
                    answered["causes"]
                        .as_array()
                        .is_some_and(|causes| !causes.is_empty()),
                    "{when}: an unknown standing names its cause: {answered}"
                );
                eprintln!("ROW {when}: unknown on the way to idle: {answered}");
            }
            last = answered;
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    let Ok(idle) = waited else {
        panic!("{when}: the mob never stood idle on the wire; last answer: {last}");
    };
    idle
}

/// A POPULATED MOB STANDS IDLE THROUGH THE SURFACE, AND BUSY WHILE A MEMBER
/// WORKS. Two members are seated through the surface on the production
/// persistent session service with a runtime adapter. Asked through the
/// surface's bounded ask (`MobMcpState::mob_standing`, the answer of
/// `mob/standing`):
///
/// - at rest, before any turn and after a turn has ended, the mob stands
///   `idle`: nothing in flight, every member read, no cause, and the idle
///   close's four counts at zero;
/// - while one member runs a turn the script holds open, the mob stands
///   `busy`, and its count of runs is not zero.
///
/// The row prints each answer as the wire carries it.
#[tokio::test(flavor = "multi_thread")]
async fn a_populated_mob_stands_idle_through_the_surface_and_busy_while_a_member_works() {
    const HELD_TASK: &str = "hold this turn for the standing row";
    const HELD_REPLY: &str = "STANDING-ROW-REPLY";
    let zero_counts = json!({
        "roster_transitions": 0,
        "runs": 0,
        "parked_admission": 0,
        "foreground_owners": 0,
    });
    let log = RequestLog::default();
    let gate = TurnGate::new();
    let _open_on_unwind = OpenOnDrop(gate.clone());
    let fixture = CouncilFixture::new_runtime_backed(routed_script(
        log.clone(),
        vec![(HELD_TASK, ChildReply::Gated(gate.clone(), HELD_REPLY))],
    ));
    fixture.seed_source_mob(&["first", "second"]).await;

    let at_rest = idle_wire_standing(&fixture, "at rest before any turn").await;
    eprintln!("ROW a populated mob through the surface, at rest before any turn: {at_rest}");
    assert!(at_rest.get("causes").is_none(), "{at_rest}");
    assert!(at_rest.get("reason").is_none(), "{at_rest}");
    assert_eq!(at_rest["counts"], zero_counts, "{at_rest}");

    // One member's turn, held open by the script.
    let handle = source_handle(&fixture).await;
    let spec = BoundedResultSpec::new("standing-row", 4096).expect("bounded result spec");
    let work = handle
        .start_work_for_identity_bounded(
            AgentIdentity::from("first"),
            WorkSpec::new(
                ContentInput::Text(HELD_TASK.to_string()),
                WorkOrigin::Internal,
            ),
            HandlingMode::Queue,
            spec.clone(),
        )
        .await
        .expect("start the held turn");
    gate.wait_entered(1).await;
    let held = wire_standing(&fixture).await;
    eprintln!("ROW a populated mob through the surface, a member's turn held: {held}");
    assert_eq!(
        held["standing"],
        json!("busy"),
        "a mob whose member runs a turn stands busy on the wire: {held}"
    );
    assert!(held.get("causes").is_none(), "{held}");
    assert_ne!(
        held["counts"]["runs"],
        json!(0),
        "the idle close's count of runs reads the member's accepted input: {held}"
    );

    gate.open();
    tokio::time::timeout(Duration::from_mins(1), work.wait_bounded(spec))
        .await
        .expect("the held turn ends in time")
        .expect("the held turn ends with its reply");
    let after = idle_wire_standing(&fixture, "after the turn ended").await;
    eprintln!("ROW a populated mob through the surface, after the turn ended: {after}");
    assert!(after.get("causes").is_none(), "{after}");
    assert_eq!(after["counts"], zero_counts, "{after}");
    fixture.teardown().await;
}

/// A POPULATED MOB OVER THE EPHEMERAL SESSION SERVICE STANDS IDLE, AND BUSY
/// WHILE A MEMBER WORKS. The scene of
/// `a_populated_mob_stands_idle_through_the_surface_and_busy_while_a_member_works`
/// over the ephemeral session service instead of the persistent one: two
/// members seated through the surface, the standing asked through the
/// surface's bounded ask. A mob is observed idle only if its session service
/// answers which removed session actors are still exiting
/// (`MobSessionService::removed_actor_exits_read`; "cannot say" reads
/// `unknown` with `session_exit_unread`), so this row holds the ephemeral
/// service's answer to that read: idle at rest and after a turn, busy while
/// a member's turn is held.
#[tokio::test(flavor = "multi_thread")]
async fn a_populated_mob_over_the_ephemeral_service_stands_idle_and_busy_while_a_member_works() {
    const HELD_TASK: &str = "hold this turn for the ephemeral standing row";
    const HELD_REPLY: &str = "EPHEMERAL-STANDING-ROW-REPLY";
    let zero_counts = json!({
        "roster_transitions": 0,
        "runs": 0,
        "parked_admission": 0,
        "foreground_owners": 0,
    });
    let log = RequestLog::default();
    let gate = TurnGate::new();
    let _open_on_unwind = OpenOnDrop(gate.clone());
    let temp = tempfile::tempdir().expect("temp dir");
    let mut builder = meerkat::FactoryAgentBuilder::new(
        meerkat::AgentFactory::new(temp.path().join("sessions")).builtins(false),
        meerkat::Config::default(),
    );
    builder.default_llm_client = Some(Arc::new(support::ScriptedCouncilClient::new(
        routed_script(
            log.clone(),
            vec![(HELD_TASK, ChildReply::Gated(gate.clone(), HELD_REPLY))],
        ),
    )));
    let service = Arc::new(meerkat_session::EphemeralSessionService::new(builder, 8));
    let state = MobMcpState::new_with_runtime_adapter(
        service,
        None,
        meerkat_mob::MobControlPrincipal::Owner,
    )
    .expect("the ephemeral service supplies its runtime")
    .into_shared();
    let mob_id = meerkat_mob::MobId::from(format!(
        "ephemeral-standing-{}",
        &uuid::Uuid::new_v4().simple().to_string()[..12]
    ));
    state
        .mob_create_definition(council_definition(mob_id.as_str()))
        .await
        .expect("create the mob over the ephemeral service");
    for member in ["first", "second"] {
        state
            .mob_spawn(
                &mob_id,
                meerkat_mob::ProfileName::from("participant"),
                AgentIdentity::from(member),
                // Turn-driven: no kickoff turn of its own.
                Some(meerkat_mob::MobRuntimeMode::TurnDriven),
                Some(meerkat_mob::MobBackendKind::Session),
                None,
            )
            .await
            .unwrap_or_else(|error| panic!("spawn member {member}: {error}"));
    }

    let at_rest = idle_wire_standing_of(&state, &mob_id, "at rest before any turn").await;
    eprintln!("ROW a populated mob over the ephemeral service, at rest before any turn: {at_rest}");
    assert!(at_rest.get("causes").is_none(), "{at_rest}");
    assert!(at_rest.get("reason").is_none(), "{at_rest}");
    assert_eq!(at_rest["counts"], zero_counts, "{at_rest}");

    // One member's turn, held open by the script.
    let handle = state.handle_for(&mob_id).await.expect("the mob's handle");
    let spec = BoundedResultSpec::new("ephemeral-standing-row", 4096).expect("bounded result spec");
    let work = handle
        .start_work_for_identity_bounded(
            AgentIdentity::from("first"),
            WorkSpec::new(
                ContentInput::Text(HELD_TASK.to_string()),
                WorkOrigin::Internal,
            ),
            HandlingMode::Queue,
            spec.clone(),
        )
        .await
        .expect("start the held turn");
    gate.wait_entered(1).await;
    let held = wire_standing_of(&state, &mob_id).await;
    eprintln!("ROW a populated mob over the ephemeral service, a member's turn held: {held}");
    assert_eq!(
        held["standing"],
        json!("busy"),
        "a mob whose member runs a turn stands busy on the wire: {held}"
    );
    assert!(held.get("causes").is_none(), "{held}");
    assert_ne!(
        held["counts"]["runs"],
        json!(0),
        "the idle close's count of runs reads the member's accepted input: {held}"
    );

    gate.open();
    tokio::time::timeout(Duration::from_mins(1), work.wait_bounded(spec))
        .await
        .expect("the held turn ends in time")
        .expect("the held turn ends with its reply");
    let after = idle_wire_standing_of(&state, &mob_id, "after the turn ended").await;
    eprintln!("ROW a populated mob over the ephemeral service, after the turn ended: {after}");
    assert!(after.get("causes").is_none(), "{after}");
    assert_eq!(after["counts"], zero_counts, "{after}");
    if state.mob_destroy(&mob_id).await.is_err() {
        let _ = handle.shutdown().await;
    }
}

// ===========================================================================
// Source scope as the stock build gives it: a paired admit and refusal
// ===========================================================================

/// Marker of the convener's own probe turn.
const SCOPE_PAIR_PROBE: &str = "SCOPE-PAIR-PROBE convene";

/// A host-created mob whose `convener` profile mounts the agent mob tools
/// (`tools.mob`), beside a `witness` profile that does not.
fn scope_pair_host_definition(mob_id: &meerkat_mob::MobId) -> meerkat_mob::MobDefinition {
    let mut convener = support::participant_profile("synthetic convener");
    convener.tools.mob = true;
    let witness = support::participant_profile("synthetic witness");
    let mut definition = meerkat_mob::MobDefinition::explicit(mob_id.clone());
    definition.profiles.insert(
        meerkat_mob::ProfileName::from("convener"),
        meerkat_mob::ProfileBinding::Inline(Box::new(convener)),
    );
    definition.profiles.insert(
        meerkat_mob::ProfileName::from("witness"),
        meerkat_mob::ProfileBinding::Inline(Box::new(witness)),
    );
    definition
}

/// One `council` call over one participant of `mob_id`.
fn scope_pair_council(council_id: &str, mob_id: &str, member_id: &str) -> Value {
    json!({
        "council_id": council_id,
        "topic": "Should we ship the migration this week?",
        "participants": [{ "mob_id": mob_id, "member_id": member_id, "role": "witness" }],
        "max_rounds": 1,
        "timeout_seconds": 120,
    })
}

/// The same `council` call from the same member session, with nothing but
/// the rights the stock build gives it, is admitted where the session holds
/// manage scope over the participant's mob and refused where it does not.
///
/// The convener is a member of a mob the HOST created, of a profile with
/// `tools.mob`. Its build gives it the create capability and spawn scope
/// over the profiles of its own mob, and no manage scope. No test code
/// grants it anything: its calls are made by its own model turn, through the
/// agent mob tools the production composition mounts for it.
///
/// - Refusal: a council over a visible member of its own, host-created mob
///   is answered `access_denied`, and nothing is seated: no council record,
///   no temporary mob, no new member.
/// - Admit: the convener creates a mob with its own `mob_create` (which
///   gives it manage scope over that mob), spawns a member into it, and its
///   council over that member is admitted, seats the participant and
///   completes.
/// - The refused call, repeated after the admit, is refused again: the scope
///   over the created mob says nothing about the host's mob.
#[tokio::test(flavor = "multi_thread")]
async fn a_council_is_admitted_over_a_mob_its_convener_created_and_refused_over_its_hosts_mob() {
    let scope = uuid::Uuid::new_v4().simple().to_string()[..12].to_string();
    let host_mob = format!("scope-pair-host-{scope}");
    let created_mob = format!("scope-pair-created-{scope}");
    let refused_id = format!("scope-pair-refused-{scope}");
    let admitted_id = format!("scope-pair-admitted-{scope}");
    let repeated_id = format!("scope-pair-repeated-{scope}");

    // The convener's probe turn makes these calls in order, each after the
    // result of the one before.
    let calls: Vec<(&'static str, &'static str, Value)> = vec![
        (
            "refused",
            "council",
            scope_pair_council(&refused_id, &host_mob, "host-witness"),
        ),
        (
            "create",
            "mob_create",
            json!({ "definition": {
                "id": created_mob,
                "profiles": { "witness": {
                    "model": "claude-haiku-4-5-20251001",
                    "tools": { "comms": true },
                    "peer_description": "synthetic witness",
                    "runtime_mode": "turn_driven"
                } }
            } }),
        ),
        (
            "spawn",
            "mob_spawn_member",
            json!({
                "mob_id": created_mob,
                "profile": "witness",
                "member_id": "created-witness",
            }),
        ),
        (
            "admitted",
            "council",
            scope_pair_council(&admitted_id, &created_mob, "created-witness"),
        ),
        (
            "repeated",
            "council",
            scope_pair_council(&repeated_id, &host_mob, "host-witness"),
        ),
    ];
    let seen: Arc<Mutex<Option<Vec<(bool, String)>>>> = Arc::default();
    let sink = Arc::clone(&seen);
    let script = move |request: &LlmRequest| {
        if !last_user_text(request).contains(SCOPE_PAIR_PROBE) {
            // A council participant's turns: the summary, then its position.
            if user_text(request).contains("bounded plain-text summary") {
                return ScriptedTurn::Text(COUNCIL_SUMMARY.to_string());
            }
            if let Some(role) = role_in_request(request) {
                return ScriptedTurn::Text(format!("position from {role}"));
            }
            return ScriptedTurn::Text(FOLLOW_UP_REPLY.to_string());
        }
        let results: Vec<(bool, String)> = request
            .messages
            .iter()
            .filter_map(|message| match message {
                Message::ToolResults { results, .. } => Some(results),
                _ => None,
            })
            .flatten()
            .map(|result| (result.is_error, result.text_content()))
            .collect();
        match calls.get(results.len()) {
            Some((label, tool, args)) => ScriptedTurn::ToolCall {
                id: format!("call-{label}"),
                name: (*tool).to_string(),
                args: args.clone(),
            },
            None => {
                *sink.lock().unwrap() = Some(results);
                ScriptedTurn::Text("probed".to_string())
            }
        }
    };

    let temp = tempfile::tempdir().expect("temp dir");
    let state = support::agent_mob_tools_state(
        temp.path(),
        Arc::new(support::ScriptedCouncilClient::new(script)),
        |state| state,
    );
    // The council's sealed result is the answer of the call itself.
    state.set_detached_completion_delivery(DetachedCompletionDelivery::Unavailable);

    let host_mob_id = meerkat_mob::MobId::from(host_mob.as_str());
    state
        .mob_create_definition(scope_pair_host_definition(&host_mob_id))
        .await
        .expect("the host creates its mob");
    for (profile, member) in [("convener", "host-convener"), ("witness", "host-witness")] {
        state
            .mob_spawn(
                &host_mob_id,
                meerkat_mob::ProfileName::from(profile),
                AgentIdentity::from(member),
                Some(meerkat_mob::MobRuntimeMode::TurnDriven),
                Some(meerkat_mob::MobBackendKind::Session),
                None,
            )
            .await
            .unwrap_or_else(|error| panic!("the host seats {member}: {error}"));
    }
    let host = state.handle_for(&host_mob_id).await.expect("host mob");
    let convener_session = host
        .resolve_bridge_session_id(&AgentIdentity::from("host-convener"))
        .await
        .expect("the convener's session");

    // What the stock build gave the convener, read before any call: spawn
    // scope over its mob's profiles, and no manage scope over its mob.
    assert!(
        host.member_spawn_profile_scope_contains(&convener_session, "witness"),
        "a `tools.mob` member holds spawn scope over its own mob's profiles"
    );
    assert!(
        !host.member_manage_scope_contains(&convener_session),
        "a `tools.mob` member holds no manage scope over the mob its host created"
    );

    let spec = BoundedResultSpec::new("scope-pair", 4096).expect("bounded result spec");
    let work = host
        .start_work_for_identity_bounded(
            AgentIdentity::from("host-convener"),
            WorkSpec::new(
                ContentInput::Text(SCOPE_PAIR_PROBE.to_string()),
                WorkOrigin::Internal,
            ),
            HandlingMode::Queue,
            spec.clone(),
        )
        .await
        .expect("the convener's turn starts");
    tokio::time::timeout(Duration::from_mins(3), work.wait_bounded(spec))
        .await
        .expect("the convener's turn ends within the hang guard")
        .expect("a refused call does not fail the turn");

    let results = seen
        .lock()
        .unwrap()
        .clone()
        .expect("the convener's turn reached its last request");
    assert_eq!(results.len(), 5, "one result per call: {results:#?}");
    for (label, (is_error, text)) in ["refused", "create", "spawn", "admitted", "repeated"]
        .iter()
        .zip(&results)
    {
        eprintln!("SCOPE-PAIR ACTUAL {label}: is_error={is_error} {text}");
    }
    let council = state.temporary_council();
    let council_id = |raw: &str| {
        meerkat_mob::temporary_council::TemporaryCouncilId::new(raw).expect("council id")
    };

    // The refusal, before and after the admit, and what it left behind.
    for (index, raw_id) in [(0, &refused_id), (4, &repeated_id)] {
        let (is_error, text) = &results[index];
        assert!(
            *is_error && text.contains("access_denied"),
            "a council over the host's mob is refused access_denied: {text}"
        );
        let id = council_id(raw_id);
        assert!(
            council
                .load(&id)
                .await
                .expect("read the council store")
                .is_none(),
            "a refused council leaves no council record"
        );
        assert!(
            state.handle_for(&id.temporary_mob_id()).await.is_err(),
            "a refused council creates no temporary mob"
        );
    }
    let mut host_members: Vec<String> = host
        .list_members()
        .await
        .into_iter()
        .map(|member| member.agent_identity.to_string())
        .collect();
    host_members.sort();
    assert_eq!(
        host_members,
        ["host-convener", "host-witness"],
        "a refused council forks no member of the host's mob"
    );

    // The convener's own create and spawn.
    for (index, what) in [(1, "mob_create"), (2, "mob_spawn_member")] {
        let (is_error, text) = &results[index];
        assert!(!*is_error, "the convener's own {what} is admitted: {text}");
    }

    // The admit: seated and completed.
    let (is_error, text) = &results[3];
    assert!(
        !*is_error,
        "a council over the mob the convener created is admitted: {text}"
    );
    let admitted: Value = serde_json::from_str(text).expect("json council result");
    assert_eq!(
        admitted["result"]["exit_reason"]["reason"], "completed",
        "{admitted}"
    );
    let participants = admitted["result"]["participants"]
        .as_array()
        .expect("participants");
    assert_eq!(participants.len(), 1, "{admitted}");
    assert_eq!(participants[0]["seated"], true, "{admitted}");
    assert!(
        admitted["result"].to_string().contains(COUNCIL_SUMMARY),
        "{admitted}"
    );
    let record = council
        .load(&council_id(&admitted_id))
        .await
        .expect("read the council store")
        .expect("the admitted council has its record");
    assert_eq!(
        record
            .convener
            .as_ref()
            .map(|convener| &convener.session_id),
        Some(&convener_session),
        "the record names the convener's own session"
    );

    let _ = state
        .mob_destroy(&meerkat_mob::MobId::from(created_mob.as_str()))
        .await;
    let _ = state.mob_destroy(&host_mob_id).await;
}
