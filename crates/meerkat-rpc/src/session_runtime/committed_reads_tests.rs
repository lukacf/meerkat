//! Committed reads while a durable run holds its provisional tail, on the
//! JSON-RPC session runtime.
//!
//! From a durable run's first tool round until its boundary commit, each
//! round commit applies the run's provisional tail to the physical head while
//! the RuntimeStore boundary stays at the committed snapshot. On a
//! HeadCanonical store (the SQLite realm) a body read of that boundary then
//! refuses with `TranscriptRevisionConflict`, and so does every operation
//! that read the body only to learn presence or archive state.
//!
//! Each row holds a real run after one round commit: a scripted model answers
//! one tool call, then holds its second model call until the test releases
//! it. The row drives one RPC operation against the running session and then
//! lets the run complete. An operation that waits for the run's turn boundary
//! (as it did before rounds were committed) is run across the held run: it
//! starts while the run holds and answers once the run is released. A read
//! the session serves mid-run must answer while the run holds.
//!
//! The WholeBlob twin of a row (in-memory stores) is the oracle: there the
//! tail is a separate row and the committed document never moves, so nothing
//! conflicts and the operation answers as it did before rounds were
//! committed. The HeadCanonical row pins the same exact answer.
//!
//! The last rows stand over a host store realm instead. The host keeps the
//! batch of a save, or refuses one, and the reads a client makes of one
//! session answer the committed state meanwhile: they wait for no save, and
//! a session beside a refused one still answers.

use super::*;
use meerkat_client::{LlmDoneOutcome, LlmEvent, LlmRequest};
use meerkat_runtime::RuntimeStore as _;
use std::collections::VecDeque;
use std::sync::atomic::AtomicUsize;
use tokio::sync::Semaphore;

/// Bound on one step of a row: it only turns a hang into a failure.
const DEADLINE: Duration = Duration::from_mins(1);
/// How long an operation run across the held run is given to answer before
/// the run is released: one that waits for the run's turn boundary is still
/// waiting then.
const GRACE: Duration = Duration::from_millis(500);
/// Bound on a read that must answer while the run holds.
const MID_RUN_BOUND: Duration = Duration::from_secs(15);
/// The realm every SQLite row opens.
const REALM: &str = "committed-reads-under-tail";
/// The model id every row's session runs.
const MODEL: &str = "claude-sonnet-4-5";
/// The scripted tool call: a name no catalog has, so the call is answered
/// with its typed refusal and the round closes without any tool.
const PROBE_TOOL: &str = "committed_reads_probe";

/// What the scripted model answers to one request.
#[derive(Clone, Copy, Debug)]
enum Step {
    /// One call of [`PROBE_TOOL`].
    Tool,
    /// Text, once the test releases the model.
    Held,
    /// Text at once.
    Text(&'static str),
}

struct ScriptedModel {
    steps: StdMutex<VecDeque<Step>>,
    requests: AtomicUsize,
    entered: Semaphore,
    release: Semaphore,
}

impl ScriptedModel {
    fn new(steps: impl IntoIterator<Item = Step>) -> Arc<Self> {
        Arc::new(Self {
            steps: StdMutex::new(steps.into_iter().collect()),
            requests: AtomicUsize::new(0),
            entered: Semaphore::new(0),
            release: Semaphore::new(0),
        })
    }

    fn push(&self, step: Step) {
        self.steps
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push_back(step);
    }

    /// Wait until the held model call is in flight.
    async fn wait_entered(&self) {
        tokio::time::timeout(DEADLINE, self.entered.acquire())
            .await
            .expect("the run reaches its held model call")
            .expect("model gate")
            .forget();
    }

    fn release(&self) {
        self.release.add_permits(1);
    }
}

#[async_trait::async_trait]
impl LlmClient for ScriptedModel {
    fn project_replay_messages(
        &self,
        messages: &[meerkat_core::Message],
    ) -> Result<Vec<meerkat_core::Message>, meerkat_client::LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(
        &'a self,
        request: &'a LlmRequest,
    ) -> std::pin::Pin<
        Box<dyn futures::Stream<Item = Result<LlmEvent, meerkat_client::LlmError>> + Send + 'a>,
    > {
        let n = self
            .requests
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let step = self
            .steps
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .pop_front()
            .unwrap_or(Step::Text("unscripted"));
        let usage = meerkat_core::TurnUsage::host_declared(
            meerkat_core::Provider::Anthropic,
            &request.model,
            Default::default(),
        );
        let text = move |text: &str| {
            vec![
                Ok(LlmEvent::TextDelta {
                    delta: text.into(),
                    meta: None,
                }),
                Ok(LlmEvent::UsageUpdate {
                    usage: usage.clone(),
                }),
                Ok(LlmEvent::Done {
                    outcome: LlmDoneOutcome::success(meerkat_core::StopReason::EndTurn),
                }),
            ]
        };
        match step {
            Step::Tool => Box::pin(futures::stream::iter(vec![
                Ok(LlmEvent::ToolCallComplete {
                    id: format!("probe-call-{n}"),
                    name: PROBE_TOOL.into(),
                    args: serde_json::json!({}),
                    meta: None,
                }),
                Ok(LlmEvent::UsageUpdate {
                    usage: meerkat_core::TurnUsage::host_declared(
                        meerkat_core::Provider::Anthropic,
                        &request.model,
                        Default::default(),
                    ),
                }),
                Ok(LlmEvent::Done {
                    outcome: LlmDoneOutcome::success(meerkat_core::StopReason::ToolUse),
                }),
            ])),
            Step::Held => {
                let events = text("held answer");
                Box::pin(
                    futures::stream::once(async move {
                        self.entered.add_permits(1);
                        self.release
                            .acquire()
                            .await
                            .expect("release the model")
                            .forget();
                        events
                    })
                    .flat_map(futures::stream::iter),
                )
            }
            Step::Text(answer) => Box::pin(futures::stream::iter(text(answer))),
        }
    }

    fn provider(&self) -> meerkat_core::Provider {
        meerkat_core::Provider::Anthropic
    }

    async fn health_check(&self) -> Result<(), meerkat_client::LlmError> {
        Ok(())
    }
}

/// An RPC runtime over a HeadCanonical SQLite realm in `root`.
pub(super) async fn sqlite_runtime(root: &std::path::Path) -> Arc<SessionRuntime> {
    let (_manifest, bundle) = meerkat::open_realm_persistence_in(
        root,
        REALM,
        Some(meerkat_store::RealmBackend::Sqlite),
        None,
    )
    .await
    .expect("open the SQLite realm");
    let runtime = Arc::new(
        SessionRuntime::new(
            AgentFactory::new(root.join("agent-sessions")),
            Config::default(),
            10,
            bundle,
            crate::router::NotificationSink::noop(),
        )
        .expect("compose the RPC session runtime"),
    );
    runtime.set_realm_context(
        Some(meerkat_core::connection::RealmId::parse(REALM).expect("realm id")),
        None,
        None,
    );
    runtime
}

/// An RPC runtime over WholeBlob in-memory stores.
fn whole_blob_runtime(root: &std::path::Path) -> Arc<SessionRuntime> {
    let store: Arc<dyn meerkat::SessionStore> = Arc::new(meerkat::MemoryStore::new());
    let runtime_store: Arc<dyn meerkat_runtime::RuntimeStore> =
        Arc::new(meerkat_runtime::InMemoryRuntimeStore::new());
    let blob_store: Arc<dyn meerkat_core::BlobStore> =
        Arc::new(meerkat_store::MemoryBlobStore::new());
    Arc::new(
        SessionRuntime::new(
            AgentFactory::new(root.join("agent-sessions")),
            Config::default(),
            10,
            meerkat::PersistenceBundle::new(store, runtime_store, blob_store)
                .expect("construct runtime authority"),
            crate::router::NotificationSink::noop(),
        )
        .expect("compose the RPC session runtime"),
    )
}

/// The run of the store's provisional tail, if one stands.
async fn tail_run(runtime: &SessionRuntime, id: &SessionId) -> Option<RunId> {
    let runtime_store = runtime.service.runtime_store();
    let runtime_id = meerkat_runtime::LogicalRuntimeId::for_session(id);
    match runtime_store.session_persistence_profile() {
        meerkat_runtime::RuntimeSessionPersistenceProfile::HeadCanonicalV1 => runtime_store
            .load_head_canonical_provisional_tail(&runtime_id)
            .await
            .expect("read the provisional tail")
            .map(|tail| tail.run_id().clone()),
        _ => runtime_store
            .load_whole_blob_provisional_tail(&runtime_id)
            .await
            .expect("read the provisional tail")
            .map(|tail| tail.authority().run_id().clone()),
    }
}

/// One runtime-routed turn on `id`, as `turn/start` admits it.
async fn run_turn(
    runtime: &Arc<SessionRuntime>,
    id: &SessionId,
    prompt: &str,
) -> Result<RunResult, RpcError> {
    let (event_tx, mut event_rx) = mpsc::channel(256);
    let drain = tokio::spawn(async move { while event_rx.recv().await.is_some() {} });
    let result = runtime
        .start_turn_via_runtime(
            id,
            prompt.into(),
            Vec::new(),
            event_tx,
            None,
            None,
            None,
            None,
        )
        .await;
    let _ = drain.await;
    result
}

/// The committed message count of `id`, read once its run has ended.
async fn committed_message_count(runtime: &SessionRuntime, id: &SessionId) -> usize {
    runtime
        .service
        .load_authoritative_session(id)
        .await
        .expect("read the committed session")
        .expect("the session is committed")
        .messages()
        .len()
}

/// How many assistant messages of the committed transcript of `id` say
/// `text`.
async fn committed_text_count(runtime: &SessionRuntime, id: &SessionId, text: &str) -> usize {
    let Ok(Some(session)) = runtime.service.load_authoritative_session(id).await else {
        return 0;
    };
    session
        .messages()
        .iter()
        .filter(|message| match message {
            Message::BlockAssistant(assistant) => {
                assistant.text_blocks().collect::<String>() == text
            }
            _ => false,
        })
        .count()
}

/// Whether the committed transcript of `id` holds an assistant `text`.
async fn committed_text(runtime: &SessionRuntime, id: &SessionId, text: &str) -> bool {
    committed_text_count(runtime, id, text).await > 0
}

/// Wait until the committed transcript of `id` holds the assistant `text`,
/// then require it exactly once.
async fn committed_exactly_once(runtime: &SessionRuntime, id: &SessionId, text: &str) {
    let deadline = tokio::time::Instant::now() + DEADLINE;
    while committed_text_count(runtime, id, text).await == 0 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the admitted input runs after the held run: {text:?} never committed"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    tokio::time::sleep(GRACE).await;
    assert_eq!(
        committed_text_count(runtime, id, text).await,
        1,
        "the admitted input runs exactly once"
    );
}

/// A read that must answer while the run holds, without waiting for it.
pub(super) async fn mid_run<T>(read: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(MID_RUN_BOUND, read)
        .await
        .expect("the read answers while the run holds, without waiting for the run")
}

/// A session whose second turn holds after one round commit.
pub(super) struct HeldRun {
    /// The realm root: a second runtime over the same realm opens it.
    pub(super) root: tempfile::TempDir,
    pub(super) runtime: Arc<SessionRuntime>,
    model: Arc<ScriptedModel>,
    pub(super) session_id: SessionId,
    run_id: RunId,
    /// The committed message count before the held run started (T0).
    committed_before: usize,
    turn: tokio::task::JoinHandle<Result<RunResult, RpcError>>,
}

impl HeldRun {
    /// A session over the given profile: one completed turn, then a second
    /// turn whose first tool round committed and whose second model call
    /// holds.
    pub(super) async fn start(head_canonical: bool) -> Self {
        let root = tempfile::tempdir().expect("tempdir");
        let runtime = if head_canonical {
            sqlite_runtime(root.path()).await
        } else {
            whole_blob_runtime(root.path())
        };
        Self::start_on(root, runtime).await
    }

    /// [`Self::start`] on a runtime the caller composed over `root`.
    async fn start_on(root: tempfile::TempDir, runtime: Arc<SessionRuntime>) -> Self {
        let model = ScriptedModel::new([Step::Text("first answer"), Step::Tool, Step::Held]);
        let build_config = AgentBuildConfig {
            llm_client_override: Some(model.clone()),
            ..AgentBuildConfig::new(MODEL)
        };
        let session_id = runtime
            .create_session(build_config, None, None, Vec::new())
            .await
            .expect("create the session");
        let first = run_turn(&runtime, &session_id, "first")
            .await
            .expect("the first turn completes");
        assert_eq!(first.text, "first answer");
        let committed_before = committed_message_count(&runtime, &session_id).await;

        let turn = tokio::spawn({
            let runtime = Arc::clone(&runtime);
            let session_id = session_id.clone();
            async move { run_turn(&runtime, &session_id, "second").await }
        });
        model.wait_entered().await;
        let run_id = tail_run(&runtime, &session_id)
            .await
            .expect("the held run's round commit stands as the provisional tail");
        Self {
            root,
            runtime,
            model,
            session_id,
            run_id,
            committed_before,
            turn,
        }
    }

    /// Run `op` across the held run: start it while the run holds, release
    /// the run [`GRACE`] later, and return its outcome and whether it had
    /// already answered when the run was released.
    pub(super) async fn across<T: Send + 'static>(
        &self,
        op: impl std::future::Future<Output = T> + Send + 'static,
    ) -> (T, bool) {
        let task = tokio::spawn(op);
        tokio::time::sleep(GRACE).await;
        let answered_mid_run = task.is_finished();
        self.model.release();
        let outcome = tokio::time::timeout(DEADLINE, task)
            .await
            .expect("the operation answers once the held run is released")
            .expect("operation task");
        (outcome, answered_mid_run)
    }

    /// Release the held model call and return the held turn's result.
    pub(super) async fn release_and_finish(self) -> (Result<RunResult, RpcError>, Self) {
        self.model.release();
        self.finish().await
    }

    /// The held turn's result, once its run has ended.
    pub(super) async fn finish(mut self) -> (Result<RunResult, RpcError>, Self) {
        let result = tokio::time::timeout(DEADLINE, &mut self.turn)
            .await
            .expect("the held turn ends")
            .expect("turn task");
        (result, self)
    }

    /// The held run completes with its answer.
    async fn completes(self) -> Self {
        let (result, held) = self.finish().await;
        assert_eq!(result.expect("the held run completes").text, "held answer");
        held
    }
}

fn service_turn_request(prompt: &str) -> StartTurnRequest {
    StartTurnRequest {
        injected_context: Vec::new(),
        prompt: ContentInput::Text(prompt.to_string()),
        system_prompt: None,
        event_tx: None,
        runtime: StartTurnRuntimeSemantics::runtime_metadata(
            SessionRuntime::runtime_stamped_prompt_turn_metadata_from_overrides(
                None, None, None, None, None,
            ),
        ),
    }
}

// ---------------------------------------------------------------------------
// turn/interrupt
// ---------------------------------------------------------------------------

async fn turn_interrupt_cancels_a_run_held_after_a_round_commit(head_canonical: bool) {
    let held = HeldRun::start(head_canonical).await;
    let outcome = mid_run(held.runtime.interrupt(&held.session_id)).await;
    assert!(
        matches!(
            outcome,
            Ok(meerkat_contracts::wire::WireInterruptOutcome::Interrupted)
        ),
        "turn/interrupt cancels the running run: {outcome:?}"
    );
    let (result, held) = held.finish().await;
    assert!(
        result.is_err(),
        "the interrupted turn does not complete: {result:?}"
    );
    assert!(
        !committed_text(&held.runtime, &held.session_id, "held answer").await,
        "the held model call never answered into the transcript"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn turn_interrupt_cancels_a_run_held_after_a_round_commit_head_canonical() {
    turn_interrupt_cancels_a_run_held_after_a_round_commit(true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn turn_interrupt_cancels_a_run_held_after_a_round_commit_whole_blob() {
    turn_interrupt_cancels_a_run_held_after_a_round_commit(false).await;
}

// ---------------------------------------------------------------------------
// turn/stop_run
// ---------------------------------------------------------------------------

async fn turn_stop_run_stops_a_run_held_after_a_round_commit(head_canonical: bool) {
    let held = HeldRun::start(head_canonical).await;
    let receipt = mid_run(held.runtime.stop_run(
        &held.session_id,
        &held.run_id,
        "committed reads row".to_string(),
    ))
    .await;
    assert!(
        matches!(
            receipt,
            Ok(meerkat_runtime::RunStopReceipt::Stopped { ref run_id, .. })
                if run_id == &held.run_id
        ),
        "turn/stop_run stops the running run: {receipt:?}"
    );
    let (result, _held) = held.finish().await;
    assert!(
        result.is_err(),
        "the stopped turn does not complete: {result:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn turn_stop_run_stops_a_run_held_after_a_round_commit_head_canonical() {
    turn_stop_run_stops_a_run_held_after_a_round_commit(true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn turn_stop_run_stops_a_run_held_after_a_round_commit_whole_blob() {
    turn_stop_run_stops_a_run_held_after_a_round_commit(false).await;
}

// ---------------------------------------------------------------------------
// A turn start through the RPC-hosted mob session service
// ---------------------------------------------------------------------------

/// A turn started on a running session joins the run's admission and runs
/// once after it, answering then; before rounds were committed the start
/// never met the run's tail.
#[cfg(feature = "mob")]
async fn turn_start_on_a_run_held_after_a_round_commit_runs_after_it(head_canonical: bool) {
    let held = HeldRun::start(head_canonical).await;
    held.model.push(Step::Text("next answer"));
    let service = held.runtime.session_service();
    let session_id = held.session_id.clone();
    let (started, answered_mid_run) = held
        .across(async move {
            service
                .start_turn(&session_id, service_turn_request("while running"))
                .await
        })
        .await;
    assert!(
        !answered_mid_run,
        "the turn start waits for the running run: {started:?}"
    );
    assert_eq!(
        started
            .expect("the turn started on a running session runs after it")
            .text,
        "next answer"
    );
    let held = held.completes().await;
    assert_eq!(
        committed_text_count(&held.runtime, &held.session_id, "next answer").await,
        1,
        "the started turn runs exactly once"
    );
}

#[cfg(feature = "mob")]
#[tokio::test(flavor = "multi_thread")]
async fn turn_start_on_a_run_held_after_a_round_commit_runs_after_it_head_canonical() {
    turn_start_on_a_run_held_after_a_round_commit_runs_after_it(true).await;
}

#[cfg(feature = "mob")]
#[tokio::test(flavor = "multi_thread")]
async fn turn_start_on_a_run_held_after_a_round_commit_runs_after_it_whole_blob() {
    turn_start_on_a_run_held_after_a_round_commit_runs_after_it(false).await;
}

// ---------------------------------------------------------------------------
// Runtime input ingress
// ---------------------------------------------------------------------------

/// Runtime input ingress into a running session waits for the run's turn
/// boundary, is accepted, and its input runs exactly once after the run.
async fn runtime_input_ingress_admits_into_a_run_held_after_a_round_commit(head_canonical: bool) {
    let held = HeldRun::start(head_canonical).await;
    held.model.push(Step::Text("queued answer"));
    let runtime = Arc::clone(&held.runtime);
    let session_id = held.session_id.clone();
    let (accepted, answered_mid_run) = held
        .across(async move {
            let adapter = runtime.runtime_adapter();
            runtime
                .accept_runtime_input_with_active_admission(
                    &adapter,
                    &session_id,
                    meerkat_runtime::Input::Prompt(meerkat_runtime::PromptInput::new(
                        "queued", None,
                    )),
                )
                .await
        })
        .await;
    assert!(
        !answered_mid_run,
        "the ingress waits for the running run's turn boundary: {accepted:?}"
    );
    assert!(
        matches!(
            accepted,
            Ok(meerkat_runtime::AcceptOutcome::Accepted { .. })
        ),
        "runtime input ingress admits into the running session: {accepted:?}"
    );
    let held = held.completes().await;
    committed_exactly_once(&held.runtime, &held.session_id, "queued answer").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn runtime_input_ingress_admits_into_a_run_held_after_a_round_commit_head_canonical() {
    runtime_input_ingress_admits_into_a_run_held_after_a_round_commit(true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn runtime_input_ingress_admits_into_a_run_held_after_a_round_commit_whole_blob() {
    runtime_input_ingress_admits_into_a_run_held_after_a_round_commit(false).await;
}

// ---------------------------------------------------------------------------
// session/history
// ---------------------------------------------------------------------------

async fn session_history_mid_run_serves_the_committed_snapshot(head_canonical: bool) {
    let held = HeldRun::start(head_canonical).await;
    let history = mid_run(held.runtime.read_session_history_rich(
        &held.session_id,
        SessionHistoryQuery {
            offset: 0,
            limit: None,
        },
    ))
    .await;
    match history {
        Ok(Some(history)) => assert_eq!(
            history.message_count, held.committed_before,
            "session/history mid-run serves the committed snapshot, nothing of the running run"
        ),
        other => panic!("session/history mid-run reads the committed snapshot: {other:?}"),
    }
    held.model.release();
    held.completes().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn session_history_mid_run_serves_the_committed_snapshot_head_canonical() {
    session_history_mid_run_serves_the_committed_snapshot(true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn session_history_mid_run_serves_the_committed_snapshot_whole_blob() {
    session_history_mid_run_serves_the_committed_snapshot(false).await;
}

// ---------------------------------------------------------------------------
// Durable MCP attachment intents (restore, login reinstatement, hand-off)
// ---------------------------------------------------------------------------

#[cfg(feature = "mcp")]
async fn mcp_durable_intents_mid_run_read_the_committed_snapshot(head_canonical: bool) {
    let held = HeldRun::start(head_canonical).await;
    let intents = mid_run(
        held.runtime
            .durable_mcp_attachment_intents(&held.session_id),
    )
    .await;
    assert_eq!(
        intents,
        Some(Vec::new()),
        "the restore and login reinstatement read the session's durable MCP intents mid-run \
         (None reports every restore unavailable and skips the reinstatement)"
    );
    held.model.release();
    held.completes().await;
}

#[cfg(feature = "mcp")]
#[tokio::test(flavor = "multi_thread")]
async fn mcp_durable_intents_mid_run_read_the_committed_snapshot_head_canonical() {
    mcp_durable_intents_mid_run_read_the_committed_snapshot(true).await;
}

#[cfg(feature = "mcp")]
#[tokio::test(flavor = "multi_thread")]
async fn mcp_durable_intents_mid_run_read_the_committed_snapshot_whole_blob() {
    mcp_durable_intents_mid_run_read_the_committed_snapshot(false).await;
}

// ---------------------------------------------------------------------------
// A graceful shutdown across a run held after a round commit
// ---------------------------------------------------------------------------

/// The user-channel texts of the committed transcript of `id`, in order.
async fn committed_user_texts(runtime: &SessionRuntime, id: &SessionId) -> Vec<String> {
    runtime
        .service
        .load_authoritative_session(id)
        .await
        .expect("read the committed session")
        .expect("the session is committed")
        .messages()
        .iter()
        .filter_map(|message| match message {
            Message::User(user) if !user.transcript_role.is_injected_context() => {
                Some(user.text_content())
            }
            _ => None,
        })
        .collect()
}

/// rkat-rpc's graceful shutdown across a run held after its first round
/// commit, on the HeadCanonical SQLite realm. The running turn's first tool
/// round committed (its provisional tail stands) and its second model call
/// holds. A second turn sent to the session then is admitted into the
/// runtime's queue behind the run: the live actor that continues its own
/// run's provisional tail is not stale, so the turn waits for nothing before
/// its admission. The shutdown suspends the run and keeps the queued input,
/// and both are answered `requeued_across_stop` (`-32003`); the second turn
/// is never refused `runtime_shutting_down` (`-32032`), which only a turn
/// still waiting before its admission gets. A runtime started again on the
/// same realm runs each of them exactly once, the kept run first, ahead of a
/// new turn.
///
/// `completed_turn_first`: whether the session completed a turn before the
/// running one, so the running turn is a later turn rather than the
/// session's first.
async fn a_graceful_shutdown_keeps_a_turn_sent_after_a_round_commit(completed_turn_first: bool) {
    let root = tempfile::tempdir().expect("tempdir");
    let runtime = sqlite_runtime(root.path()).await;
    let mut steps = Vec::new();
    let mut users_before = Vec::new();
    let mut answers_before = Vec::new();
    if completed_turn_first {
        steps.push(Step::Text("completed answer"));
        users_before.push("a completed turn".to_string());
        answers_before.push("completed answer".to_string());
    }
    steps.extend([Step::Tool, Step::Held]);
    let model = ScriptedModel::new(steps);
    let build_config = AgentBuildConfig {
        llm_client_override: Some(model.clone()),
        ..AgentBuildConfig::new(MODEL)
    };
    let session_id = runtime
        .create_session(build_config, None, None, Vec::new())
        .await
        .expect("create the session");
    if completed_turn_first {
        run_turn(&runtime, &session_id, "a completed turn")
            .await
            .expect("the completed turn");
    }
    let requests_before = model.requests.load(std::sync::atomic::Ordering::SeqCst);

    let running = tokio::spawn({
        let runtime = Arc::clone(&runtime);
        let session_id = session_id.clone();
        async move { run_turn(&runtime, &session_id, "the running turn").await }
    });
    model.wait_entered().await;
    assert!(
        tail_run(&runtime, &session_id).await.is_some(),
        "the running turn's first round commit stands as the provisional tail"
    );

    let second = tokio::spawn({
        let runtime = Arc::clone(&runtime);
        let session_id = session_id.clone();
        async move { run_turn(&runtime, &session_id, "the second turn").await }
    });
    let deadline = tokio::time::Instant::now() + MID_RUN_BOUND;
    let admitted = loop {
        let active = runtime
            .runtime_adapter
            .list_active_inputs(&session_id)
            .await
            .expect("list the session's active inputs");
        if active.len() >= 2 {
            break true;
        }
        if tokio::time::Instant::now() >= deadline || second.is_finished() {
            break false;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };

    runtime
        .try_shutdown()
        .await
        .expect("the runtime shuts down");
    let running = tokio::time::timeout(DEADLINE, running)
        .await
        .expect("the running turn is answered by the shutdown")
        .expect("running turn task");
    let running = running.expect_err("the running turn does not complete in this process");
    assert_eq!(running.code, error::SESSION_NOT_RUNNING, "{running:?}");
    assert_eq!(
        running.data.as_ref().map(|data| &data["kind"]),
        Some(&serde_json::json!("requeued_across_stop")),
        "the running turn is kept across the stop: {running:?}"
    );
    let second = tokio::time::timeout(DEADLINE, second)
        .await
        .expect("the second turn is answered by the shutdown")
        .expect("second turn task");
    let second = second.expect_err("the second turn does not run in this process");
    assert_eq!(
        second.data.as_ref().map(|data| &data["kind"]),
        Some(&serde_json::json!("requeued_across_stop")),
        "the second turn is kept across the stop, not refused as work still waiting for \
         admission (admitted into the runtime's queue before the shutdown: {admitted}): \
         {second:?}"
    );
    assert_eq!(second.code, error::SESSION_NOT_RUNNING, "{second:?}");
    assert!(
        admitted,
        "the second turn was admitted into the runtime's queue before the shutdown"
    );
    assert_eq!(
        model.requests.load(std::sync::atomic::Ordering::SeqCst) - requests_before,
        2,
        "the running turn's tool round and its held call ran; nothing ran after the stop"
    );
    drop(runtime);

    let restarted = sqlite_runtime(root.path()).await;
    let after = ScriptedModel::new([
        Step::Text("kept run answer"),
        Step::Text("second turn answer"),
        Step::Text("after the restart answer"),
    ]);
    restarted.set_default_llm_client(Some(after.clone()));
    run_turn(&restarted, &session_id, "after the restart")
        .await
        .expect("a new turn after the restart");
    let mut expected = users_before;
    expected
        .extend(["the running turn", "the second turn", "after the restart"].map(str::to_string));
    assert_eq!(
        committed_user_texts(&restarted, &session_id).await,
        expected,
        "the kept run and the kept second turn each run once at the next start, the run \
         first, ahead of the new turn"
    );
    // The user turns alone read the same whether the kept run resumed, was
    // closed as interrupted, or was replayed. A resumed run keeps its first
    // incarnation's tool round exactly once, gets no interruption notice, and
    // its next model call is the restarted model's first.
    let session = restarted
        .service
        .load_authoritative_session(&session_id)
        .await
        .expect("read the committed session")
        .expect("the session is committed");
    let probe_calls = session
        .messages()
        .iter()
        .filter_map(|message| match message {
            Message::BlockAssistant(assistant) => Some(
                assistant
                    .tool_calls()
                    .filter(|call| call.name == PROBE_TOOL)
                    .map(|call| call.id.to_string())
                    .collect::<Vec<_>>(),
            ),
            _ => None,
        })
        .flatten()
        .collect::<Vec<_>>();
    assert_eq!(
        probe_calls.len(),
        1,
        "the first incarnation's tool call is kept once, not replayed: {probe_calls:?}"
    );
    let probe_answers = session
        .messages()
        .iter()
        .filter_map(|message| match message {
            Message::ToolResults { results, .. } => Some(
                results
                    .iter()
                    .filter(|result| result.tool_use_id == probe_calls[0])
                    .map(|result| result.is_error)
                    .collect::<Vec<_>>(),
            ),
            _ => None,
        })
        .flatten()
        .collect::<Vec<_>>();
    assert_eq!(
        probe_answers,
        [true],
        "the tool call's typed refusal is kept once, not replayed"
    );
    let notices = session
        .messages()
        .iter()
        .filter(|message| matches!(message, Message::SystemNotice(_)))
        .count();
    assert_eq!(
        notices, 0,
        "the kept run resumed: it was not closed with an interruption notice"
    );
    let answers = session
        .messages()
        .iter()
        .filter_map(|message| match message {
            Message::BlockAssistant(assistant) => {
                let text = assistant.text_blocks().collect::<String>();
                (!text.is_empty()).then_some(text)
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    let mut expected_answers = answers_before;
    expected_answers.extend(
        [
            "kept run answer",
            "second turn answer",
            "after the restart answer",
        ]
        .map(str::to_string),
    );
    assert_eq!(
        answers, expected_answers,
        "the kept run's next model call is the restarted model's first, then the kept second \
         turn's, then the new turn's; the held call never answered"
    );
    restarted
        .try_shutdown()
        .await
        .expect("the restarted runtime shuts down");
}

/// The running turn is the session's first.
#[tokio::test(flavor = "multi_thread")]
async fn a_graceful_shutdown_keeps_a_turn_sent_after_the_first_turns_round_commit_head_canonical() {
    a_graceful_shutdown_keeps_a_turn_sent_after_a_round_commit(false).await;
}

/// The running turn follows a completed one.
#[tokio::test(flavor = "multi_thread")]
async fn a_graceful_shutdown_keeps_a_turn_sent_after_a_later_turns_round_commit_head_canonical() {
    a_graceful_shutdown_keeps_a_turn_sent_after_a_round_commit(true).await;
}

// ---------------------------------------------------------------------------
// A run whose save the host store keeps
// ---------------------------------------------------------------------------

/// A host store that keeps a save's batch for as long as it is told to: a
/// commit that arrives meanwhile is counted and answers once the host lets
/// it go, as a slow store answers late. It can also refuse one batch. It
/// keeps nothing, so a row that uses it never reopens its realm.
struct HoldingHost {
    holding: AtomicBool,
    held: AtomicUsize,
    go: Semaphore,
    refusing: AtomicBool,
}

impl HoldingHost {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            holding: AtomicBool::new(false),
            held: AtomicUsize::new(0),
            go: Semaphore::new(0),
            refusing: AtomicBool::new(false),
        })
    }

    /// Refuse the next batch that arrives: it does not land, and the store
    /// call that sent it fails.
    fn refuse_the_next_batch(&self) {
        self.refusing.store(true, Ordering::SeqCst);
    }

    /// Keep every batch that arrives from now on.
    fn hold(&self) {
        self.holding.store(true, Ordering::SeqCst);
    }

    /// Let one kept batch land. The next batch to arrive is kept again.
    fn let_one_go(&self) {
        self.go.add_permits(1);
    }

    /// Let every kept batch land, and every later one.
    fn let_go(&self) {
        self.holding.store(false, Ordering::SeqCst);
        self.go.close();
    }

    /// How many batches the host has kept so far.
    fn held(&self) -> usize {
        self.held.load(Ordering::SeqCst)
    }

    /// Wait until the host has kept more than `seen` batches. `false` when
    /// `turn` ended first: it makes no further save.
    async fn keeps_another<T>(&self, seen: usize, turn: &tokio::task::JoinHandle<T>) -> bool {
        let deadline = tokio::time::Instant::now() + DEADLINE;
        loop {
            if self.held() > seen {
                return true;
            }
            if turn.is_finished() {
                return false;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the turn neither saves nor ends"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

#[async_trait::async_trait]
impl meerkat_core::host_store::HostStore for HoldingHost {
    async fn acquire_fence(
        &self,
        _mode: meerkat_core::host_store::AcquireMode,
    ) -> Result<meerkat_core::host_store::FenceGrant, meerkat_core::host_store::HostStoreError>
    {
        Ok(meerkat_core::host_store::FenceGrant {
            token: meerkat_core::host_store::FenceToken::new(1),
            superseded_lease: Duration::ZERO,
        })
    }

    async fn renew_fence(
        &self,
        _token: meerkat_core::host_store::FenceToken,
    ) -> Result<(), meerkat_core::host_store::HostStoreError> {
        Ok(())
    }

    fn fence_timing(&self) -> meerkat_core::host_store::FenceTiming {
        meerkat_core::host_store::FenceTiming::default()
    }

    async fn load_head(
        &self,
        _scope: &meerkat_core::host_store::ScopeRef,
    ) -> Result<
        Option<meerkat_core::host_store::VersionedHead>,
        meerkat_core::host_store::HostStoreError,
    > {
        Ok(None)
    }

    async fn list_heads(
        &self,
        _kind: meerkat_core::host_store::ScopeKind,
        _after: Option<&meerkat_core::host_store::ScopeName>,
        _limit: usize,
    ) -> Result<meerkat_core::host_store::HeadPage, meerkat_core::host_store::HostStoreError> {
        Ok(meerkat_core::host_store::HeadPage::new(Vec::new(), None))
    }

    async fn read_rows(
        &self,
        _scope: &meerkat_core::host_store::ScopeRef,
        _from: meerkat_core::host_store::RowIndex,
        _limit: usize,
    ) -> Result<Vec<meerkat_core::host_store::Row>, meerkat_core::host_store::HostStoreError> {
        Ok(Vec::new())
    }

    async fn commit(
        &self,
        _batch: &meerkat_core::host_store::CommitBatch,
    ) -> Result<(), meerkat_core::host_store::HostStoreError> {
        if self.refusing.swap(false, Ordering::SeqCst) {
            return Err(meerkat_core::host_store::HostStoreError::Invalid(
                "the row's host refuses this batch".into(),
            ));
        }
        if self.holding.load(Ordering::SeqCst) {
            self.held.fetch_add(1, Ordering::SeqCst);
            // A closed gate lets every batch go.
            if let Ok(permit) = self.go.acquire().await {
                permit.forget();
            }
        }
        Ok(())
    }
}

/// The JSON-RPC surface over a host store realm whose host can keep a batch:
/// the session runtime and its router. The realm is composed as the stock
/// provider composes a host store realm: the session slot reads through the
/// runtime store.
struct HostStoreSurface {
    host: Arc<HoldingHost>,
    runtime: Arc<SessionRuntime>,
    router: crate::router::MethodRouter,
}

impl HostStoreSurface {
    async fn open(root: &std::path::Path) -> Self {
        use meerkat_runtime::store::spi::{
            SpiRealm, SpiRealmConfig, SpiRuntimeStore, SpiSessionStore,
        };

        let host = HoldingHost::new();
        let realm = SpiRealm::open(
            Arc::clone(&host) as Arc<dyn meerkat_core::host_store::HostStore>,
            SpiRealmConfig::default(),
        )
        .await
        .expect("the realm opens");
        let spi = Arc::new(
            SpiRuntimeStore::open(realm)
                .await
                .expect("the runtime store opens"),
        );
        let store: Arc<dyn meerkat::SessionStore> =
            Arc::new(SpiSessionStore::new(Arc::clone(&spi)));
        let runtime_store: Arc<dyn meerkat_runtime::RuntimeStore> = spi;
        let blob_store: Arc<dyn meerkat_core::BlobStore> =
            Arc::new(meerkat_store::MemoryBlobStore::new());
        let runtime = Arc::new(
            SessionRuntime::new(
                AgentFactory::new(root.join("agent-sessions")),
                Config::default(),
                10,
                meerkat::PersistenceBundle::new(store, runtime_store, blob_store)
                    .expect("construct runtime authority"),
                crate::router::NotificationSink::noop(),
            )
            .expect("compose the RPC session runtime"),
        );
        let config_store: Arc<dyn ConfigStore> = Arc::new(meerkat_core::MemoryConfigStore::new(
            Config::default(),
            meerkat_models::canonical(),
        ));
        runtime.set_config_runtime(Arc::new(meerkat_core::ConfigRuntime::new(
            Arc::clone(&config_store),
            root.join("config_state.json"),
        )));
        let router = crate::router::MethodRouter::new(
            Arc::clone(&runtime),
            config_store,
            crate::router::NotificationSink::noop(),
        )
        .expect("compose the router");
        Self {
            host,
            runtime,
            router,
        }
    }
}

/// The methods a client reads one session with, each with its parameters.
fn session_read_requests(id: &SessionId) -> [(&'static str, serde_json::Value); 4] {
    let id = id.to_string();
    [
        ("session/read", serde_json::json!({ "session_id": id })),
        ("session/history", serde_json::json!({ "session_id": id })),
        (
            "session/transcript_revision",
            serde_json::json!({ "session_id": id, "revision": "current" }),
        ),
        (
            "session/instruction_activations",
            serde_json::json!({ "session_id": id }),
        ),
    ]
}

/// What each method of [`session_read_requests`] answers through `router`,
/// as a client receives it: its result, its error, or `None` when it did not
/// answer within [`MID_RUN_BOUND`].
async fn session_reads(
    router: &crate::router::MethodRouter,
    id: &SessionId,
) -> BTreeMap<&'static str, Option<serde_json::Value>> {
    let mut reads = BTreeMap::new();
    for (method, params) in session_read_requests(id) {
        let request = crate::protocol::RpcRequest {
            jsonrpc: "2.0".to_string(),
            id: Some(crate::protocol::RpcId::Num(1)),
            method: method.to_string(),
            params: Some(serde_json::value::to_raw_value(&params).expect("the parameters")),
        };
        let answer = tokio::time::timeout(MID_RUN_BOUND, router.dispatch(request))
            .await
            .ok()
            .map(|response| {
                let response = response.expect("a request with an id is answered");
                match (&response.result, &response.error) {
                    (Some(result), None) => {
                        serde_json::from_str(result.get()).expect("the result is JSON")
                    }
                    (_, error) => serde_json::json!({ "error": format!("{error:?}") }),
                }
            });
        reads.insert(method, answer);
    }
    reads
}

/// The methods of `reads` that did not answer.
fn unanswered(reads: &BTreeMap<&'static str, Option<serde_json::Value>>) -> Vec<&'static str> {
    reads
        .iter()
        .filter(|(_, answer)| answer.is_none())
        .map(|(method, _)| *method)
        .collect()
}

/// How many messages `session/history` answered in `reads`.
fn history_count(reads: &BTreeMap<&'static str, Option<serde_json::Value>>) -> u64 {
    reads["session/history"]
        .as_ref()
        .and_then(|history| history["message_count"].as_u64())
        .unwrap_or_else(|| panic!("session/history answers a message count: {reads:?}"))
}

/// The reads a JSON-RPC client makes of one session, while the host store
/// keeps the batch of a save of that session's run. Over a host store a save
/// changes the adapter's memory first and holds the session until its batch
/// settled; the run here has committed one round, its model answered, and
/// the host keeps its next save. `session/read`, `session/history`, the
/// current transcript revision and the instruction activations each answer
/// while the host still keeps that batch, and answer what they answered
/// before it arrived: the committed state, nothing of the save. Once the
/// host lets go the run completes and the reads show its turn.
#[tokio::test(flavor = "multi_thread")]
async fn a_clients_reads_of_a_session_answer_while_the_host_store_keeps_its_runs_save() {
    let root = tempfile::tempdir().expect("tempdir");
    let surface = HostStoreSurface::open(root.path()).await;

    // One completed turn, then a run whose first round is committed and whose
    // second model call waits for the row.
    let held = HeldRun::start_on(root, Arc::clone(&surface.runtime)).await;
    let before = session_reads(&surface.router, &held.session_id).await;
    assert_eq!(
        unanswered(&before),
        Vec::<&str>::new(),
        "no save is with the host yet"
    );
    assert_eq!(
        history_count(&before),
        held.committed_before as u64,
        "mid-run the history is the committed snapshot: {before:?}"
    );

    // The run's next save stays with the host.
    surface.host.hold();
    held.model.release();
    assert!(
        surface.host.keeps_another(0, &held.turn).await,
        "the run's save reaches the host"
    );
    let during = session_reads(&surface.router, &held.session_id).await;
    assert!(
        !held.turn.is_finished(),
        "the host still keeps the batch of the run's save"
    );
    assert_eq!(
        unanswered(&during),
        Vec::<&str>::new(),
        "these reads of the session waited for its run's save"
    );
    assert_eq!(
        during, before,
        "the reads answer the committed state, nothing of the save the host keeps"
    );

    surface.host.let_go();
    let held = held.completes().await;
    let after = session_reads(&surface.router, &held.session_id).await;
    assert_eq!(unanswered(&after), Vec::<&str>::new());
    assert!(
        history_count(&after) > held.committed_before as u64,
        "the run's turn shows once its saves landed: {after:?}"
    );
    assert_eq!(
        after["session/read"]
            .as_ref()
            .and_then(|info| info["message_count"].as_u64()),
        Some(history_count(&after)),
        "session/read shows the completed turn: {after:?}"
    );
}

/// A client's reads of a session during every save of one of its turns. The
/// host keeps each batch the turn sends, one after the other, from the
/// first its input causes to the last after its final round, and at each
/// the row reads the session as a client does. Every read answers while the
/// host keeps the batch, whichever save it is.
///
/// `session/read` says whether the session runs as `read(id)` gives it,
/// from the session's live actor while that one is the authority: not yet
/// while the turn's first saves are with the host, then running, then idle
/// again. It goes from idle to running and back at most once.
#[tokio::test(flavor = "multi_thread")]
async fn a_clients_reads_of_a_session_answer_during_every_save_of_its_turn() {
    let root = tempfile::tempdir().expect("tempdir");
    let surface = HostStoreSurface::open(root.path()).await;
    let model = ScriptedModel::new([
        Step::Text("first answer"),
        Step::Tool,
        Step::Text("second answer"),
    ]);
    let session_id = surface
        .runtime
        .create_session(
            AgentBuildConfig {
                llm_client_override: Some(model),
                ..AgentBuildConfig::new(MODEL)
            },
            None,
            None,
            Vec::new(),
        )
        .await
        .expect("create the session");
    let first = run_turn(&surface.runtime, &session_id, "first")
        .await
        .expect("the first turn completes");
    assert_eq!(first.text, "first answer");
    let before = session_reads(&surface.router, &session_id).await;
    assert_eq!(unanswered(&before), Vec::<&str>::new());

    surface.host.hold();
    let mut turn = tokio::spawn({
        let runtime = Arc::clone(&surface.runtime);
        let session_id = session_id.clone();
        async move { run_turn(&runtime, &session_id, "second").await }
    });
    let mut saves = 0;
    let mut running = Vec::new();
    while surface.host.keeps_another(saves, &turn).await {
        saves += 1;
        let during = session_reads(&surface.router, &session_id).await;
        assert_eq!(
            unanswered(&during),
            Vec::<&str>::new(),
            "these reads of the session waited for save {saves} of its turn"
        );
        running.push(
            during["session/read"]
                .as_ref()
                .and_then(|info| info["is_active"].as_bool())
                .unwrap_or_else(|| panic!("session/read reports a status: {during:?}")),
        );
        surface.host.let_one_go();
    }
    let result = tokio::time::timeout(DEADLINE, &mut turn)
        .await
        .expect("the turn ends")
        .expect("turn task")
        .expect("the turn completes");
    assert_eq!(result.text, "second answer");
    surface.host.let_go();

    eprintln!(
        "session/read reported the session running at the {saves} saves of its turn: {running:?}"
    );
    assert!(saves >= 3, "a turn makes several saves: {saves}");
    let mut phases = running.clone();
    phases.dedup();
    assert!(
        phases == [false, true] || phases == [false, true, false],
        "the reported status goes from idle to running and back at most once: {running:?}"
    );
    let after = session_reads(&surface.router, &session_id).await;
    assert_eq!(unanswered(&after), Vec::<&str>::new());
    assert!(
        history_count(&after) > history_count(&before),
        "the turn shows once its saves landed: {after:?}"
    );
}

/// A labelled session of `runtime` with one completed turn.
async fn one_turn_session(runtime: &Arc<SessionRuntime>) -> SessionId {
    let model = ScriptedModel::new([Step::Text("an answer")]);
    let session_id = runtime
        .create_session(
            AgentBuildConfig {
                llm_client_override: Some(model),
                ..AgentBuildConfig::new(MODEL)
            },
            Some(BTreeMap::from([(
                "kept".to_string(),
                "in the summary".to_string(),
            )])),
            None,
            Vec::new(),
        )
        .await
        .expect("create the session");
    run_turn(runtime, &session_id, "a question")
        .await
        .expect("the turn completes");
    session_id
}

// ---------------------------------------------------------------------------
// A session beside one whose save the host refused
// ---------------------------------------------------------------------------

/// What a client receives for one request through `router`: its result, or
/// its error as text under `error`.
async fn answer_to(
    router: &crate::router::MethodRouter,
    method: &str,
    params: serde_json::Value,
) -> serde_json::Value {
    let request = crate::protocol::RpcRequest {
        jsonrpc: "2.0".to_string(),
        id: Some(crate::protocol::RpcId::Num(1)),
        method: method.to_string(),
        params: Some(serde_json::value::to_raw_value(&params).expect("the parameters")),
    };
    let response = tokio::time::timeout(DEADLINE, router.dispatch(request))
        .await
        .expect("the request is answered")
        .expect("a request with an id is answered");
    match (&response.result, &response.error) {
        (Some(result), None) => serde_json::from_str(result.get()).expect("the result is JSON"),
        (_, error) => serde_json::json!({ "error": format!("{error:?}") }),
    }
}

/// A session beside one whose save failed. The host refuses one batch of a
/// turn of one session, so that session's scope refuses every call until
/// the realm is reopened. A client still reads another session of the realm:
/// `session/read`, its history, its current revision and its instruction
/// activations answer what they answered before. The refused session's
/// `session/read` answers no result, and `session/list`, which answers for
/// every session of the realm, refuses while one of them does.
#[tokio::test(flavor = "multi_thread")]
async fn a_client_reads_a_session_beside_one_whose_save_the_host_refused() {
    let root = tempfile::tempdir().expect("tempdir");
    let surface = HostStoreSurface::open(root.path()).await;
    let beside = one_turn_session(&surface.runtime).await;
    let refused = one_turn_session(&surface.runtime).await;
    let before = session_reads(&surface.router, &beside).await;
    assert_eq!(unanswered(&before), Vec::<&str>::new());
    assert!(
        before.values().all(|answer| answer
            .as_ref()
            .is_some_and(|answer| answer.get("error").is_none())),
        "every read of the session answers a result: {before:?}"
    );

    surface.host.refuse_the_next_batch();
    let turn = tokio::time::timeout(
        DEADLINE,
        run_turn(
            &surface.runtime,
            &refused,
            "a turn whose save the host refuses",
        ),
    )
    .await
    .expect("the turn ends");
    assert!(turn.is_err(), "the turn's save failed: {turn:?}");
    let refusal = surface
        .runtime
        .service
        .runtime_store()
        .load_runtime_session_catalog_entry(&meerkat_runtime::LogicalRuntimeId::for_session(
            &refused,
        ))
        .await
        .expect_err("the refused session's scope refuses its calls");
    assert!(
        matches!(
            refusal,
            meerkat_runtime::RuntimeStoreError::ScopeRefused { .. }
        ),
        "{refusal:?}"
    );

    let after = session_reads(&surface.router, &beside).await;
    assert_eq!(
        after, before,
        "the reads of a session beside a refused one answer as before"
    );
    let of_the_refused = answer_to(
        &surface.router,
        "session/read",
        serde_json::json!({ "session_id": refused.to_string() }),
    )
    .await;
    assert!(
        of_the_refused.get("error").is_some(),
        "the refused session answers no result: {of_the_refused:?}"
    );
    let listing = answer_to(&surface.router, "session/list", serde_json::json!({})).await;
    assert!(
        listing.get("error").is_some(),
        "the listing answers for every session, and refuses while one does: {listing:?}"
    );
}

// ---------------------------------------------------------------------------
// One session's summary
// ---------------------------------------------------------------------------

/// What the listing answers for the session `id`: its summary there, or
/// `None` when the listing leaves the session out.
async fn listed(runtime: &SessionRuntime, id: &SessionId) -> Option<serde_json::Value> {
    runtime
        .service
        .list(SessionQuery::default())
        .await
        .expect("the listing")
        .into_iter()
        .find(|summary| summary.session_id == *id)
        .map(|summary| serde_json::to_value(summary).expect("a summary is JSON"))
}

/// The summary of one session is the listing's answer for that session, read
/// from the session's own catalog entry and not from a listing of every
/// session. A session held in a run, an idle one, an archived one, one whose
/// runtime retired, one whose runtime was destroyed and an id no session
/// has: for each the summary is what the listing answers for it, field by
/// field (its counts, both times, its labels, `is_active`), and none where
/// the listing leaves the session out. Both read the session's catalog
/// entry, the committed one: the row says that the two agree on a session
/// in a run, not what the entry reports of the run.
async fn a_sessions_summary_is_what_the_listing_answers_for_it(head_canonical: bool) {
    let held = HeldRun::start(head_canonical).await;
    let runtime = Arc::clone(&held.runtime);
    let idle = one_turn_session(&runtime).await;
    let archived = one_turn_session(&runtime).await;
    runtime
        .archive_session(&archived)
        .await
        .expect("archive the session");
    let retired = one_turn_session(&runtime).await;
    meerkat_runtime::SessionServiceRuntimeExt::retire_runtime(
        runtime.runtime_adapter.as_ref(),
        &retired,
    )
    .await
    .expect("retire the session's runtime");
    let destroyed = one_turn_session(&runtime).await;
    meerkat_runtime::RuntimeControlPlane::destroy(
        runtime.runtime_adapter.as_ref(),
        &meerkat_runtime::LogicalRuntimeId::for_session(&destroyed),
    )
    .await
    .expect("destroy the session's runtime");
    let unknown = SessionId::new();

    for (state, id, is_listed) in [
        ("in a run", &held.session_id, true),
        ("idle", &idle, true),
        ("archived", &archived, false),
        ("retired", &retired, false),
        ("destroyed", &destroyed, false),
        ("unknown", &unknown, false),
    ] {
        let listing = listed(&runtime, id).await;
        let summary = runtime
            .service
            .session_summary(id)
            .await
            .expect("the summary")
            .map(|summary| serde_json::to_value(summary).expect("a summary is JSON"));
        assert_eq!(
            summary, listing,
            "{state}: the summary is not the listing's answer for the session"
        );
        assert_eq!(listing.is_some(), is_listed, "{state}: {listing:?}");
    }
    let at_rest = listed(&runtime, &idle)
        .await
        .expect("the idle session is listed");
    assert_eq!(
        at_rest["is_active"], false,
        "an idle session is not active: {at_rest:?}"
    );
    assert!(
        at_rest["message_count"]
            .as_u64()
            .is_some_and(|count| count > 0),
        "the entry counts the session's messages: {at_rest:?}"
    );

    held.model.release();
    held.completes().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sessions_summary_is_what_the_listing_answers_for_it_head_canonical() {
    a_sessions_summary_is_what_the_listing_answers_for_it(true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sessions_summary_is_what_the_listing_answers_for_it_whole_blob() {
    a_sessions_summary_is_what_the_listing_answers_for_it(false).await;
}

/// A store failure of one session's summary is that session's own. Over a
/// host store, a session whose save the host refused answers the store's
/// refusal for its summary, typed and naming that session's scope; the
/// summary of a session beside it still answers; and the listing, which
/// answers for every session, answers the store's refusal of that scope
/// too.
#[tokio::test(flavor = "multi_thread")]
async fn a_refused_sessions_summary_fails_alone_with_the_stores_refusal_of_its_scope() {
    let root = tempfile::tempdir().expect("tempdir");
    let surface = HostStoreSurface::open(root.path()).await;
    let beside = one_turn_session(&surface.runtime).await;
    let refused = one_turn_session(&surface.runtime).await;
    surface.host.refuse_the_next_batch();
    let turn = tokio::time::timeout(
        DEADLINE,
        run_turn(
            &surface.runtime,
            &refused,
            "a turn whose save the host refuses",
        ),
    )
    .await
    .expect("the turn ends");
    assert!(turn.is_err(), "the turn's save failed: {turn:?}");

    let service = &surface.runtime.service;
    // The store's refusal of a poisoned scope, typed, that names the
    // refused session's runtime scope.
    let refuses_the_refused_session = |error: &SessionError| {
        matches!(
            error,
            SessionError::Store(source)
                if source
                    .downcast_ref::<meerkat_runtime::RuntimeStoreError>()
                    .is_some_and(|refusal| {
                        refusal.is_poisoned_scope_refusal()
                            && matches!(
                                refusal,
                                meerkat_runtime::RuntimeStoreError::ScopeRefused { scopes }
                                    if scopes
                                        .iter()
                                        .any(|scope| scope.scope.ends_with(&refused.to_string()))
                            )
                    })
        )
    };
    let failed = service
        .session_summary(&refused)
        .await
        .expect_err("the refused session's summary fails");
    assert!(
        refuses_the_refused_session(&failed),
        "the failure is the store's refusal of the session's scope: {failed:?}"
    );
    assert!(
        service
            .session_summary(&beside)
            .await
            .expect("the summary of the session beside it")
            .is_some(),
        "the session beside the refused one has its summary"
    );
    let listing = service
        .list(SessionQuery::default())
        .await
        .expect_err("the listing refuses while one session does");
    assert!(
        refuses_the_refused_session(&listing),
        "the listing's failure is the store's refusal of the refused session's scope: \
         {listing:?}"
    );
}

// ---------------------------------------------------------------------------
// The list says that a session runs
// ---------------------------------------------------------------------------

/// What `session_summary(id)` answers for the session `id`, as the listing's
/// entries are compared.
async fn summary_of(runtime: &SessionRuntime, id: &SessionId) -> Option<serde_json::Value> {
    runtime
        .service
        .session_summary(id)
        .await
        .expect("the summary")
        .map(|summary| serde_json::to_value(summary).expect("a summary is JSON"))
}

/// Whether the list entry, the entry of `session/list`, the summary and
/// `session/read` say that the session `id` is active, in that order, with
/// what `session/read` answers for the last assistant text beside them.
async fn activity_of(runtime: &SessionRuntime, id: &SessionId) -> ([Option<bool>; 4], bool) {
    let entry = listed(runtime, id).await.expect("the session is listed");
    let wire_entry = runtime
        .list_sessions_rich(SessionQuery::default())
        .await
        .expect("session/list")
        .into_iter()
        .find(|summary| summary.session_id == *id)
        .map(|summary| summary.is_active);
    let summary = summary_of(runtime, id)
        .await
        .expect("the session has a summary");
    let read = mid_run(runtime.read_session_rich(id))
        .await
        .expect("session/read")
        .expect("the session");
    (
        [
            entry["is_active"].as_bool(),
            wire_entry,
            summary["is_active"].as_bool(),
            Some(read.is_active),
        ],
        read.last_assistant_text.is_some(),
    )
}

/// The state `session_state` and the entry of `list_sessions` answer for the
/// session `id`, in that order.
async fn states_of(runtime: &SessionRuntime, id: &SessionId) -> [SessionState; 2] {
    let state = runtime
        .session_state(id)
        .await
        .expect("the session's state")
        .expect("the session")
        .state;
    let listed = runtime
        .list_sessions(SessionQuery::default())
        .await
        .expect("the sessions")
        .into_iter()
        .find(|info| info.session_id == *id)
        .expect("the session is among them")
        .state;
    [state, listed]
}

/// `session/read` of the session `id` beside the session's full read
/// (`read(id)`) as the wire gives it, both as JSON, so that the two are
/// compared whole. The capabilities `session/read` resolved are copied
/// over: the full read carries none.
async fn read_beside_the_full_read(
    runtime: &SessionRuntime,
    id: &SessionId,
) -> (serde_json::Value, serde_json::Value) {
    let read = mid_run(runtime.read_session_rich(id))
        .await
        .expect("session/read")
        .expect("the session");
    let mut full: meerkat_contracts::WireSessionInfo = mid_run(runtime.service.read(id))
        .await
        .expect("the session's full read")
        .state
        .into();
    full.resolved_capabilities = read.resolved_capabilities.clone();
    (
        serde_json::to_value(&read).expect("session/read is JSON"),
        serde_json::to_value(&full).expect("the full read is JSON"),
    )
}

/// A session in a run is active wherever it is asked, on both store
/// profiles: in its list entry, in its summary and in `session/read`. All
/// three take it from the session's live actor, so they agree while the run
/// is held, after it has ended, and when no actor is live: then none says
/// that the session is active. `session/read` is the session's full read
/// throughout: it answers the last assistant text in a run as at rest. The
/// state the runtime answers for the session and for its entry in the list
/// of sessions follows the flag: running in a run, idle otherwise.
async fn the_session_list_says_that_a_session_in_a_run_is_active(head_canonical: bool) {
    let held = HeldRun::start(head_canonical).await;
    assert_eq!(
        activity_of(&held.runtime, &held.session_id).await,
        ([Some(true); 4], true),
        "in a run: the list entry, the entry of session/list, the summary and session/read \
         say that the session is active, and session/read answers the last assistant text"
    );
    assert_eq!(
        states_of(&held.runtime, &held.session_id).await,
        [SessionState::Running; 2],
        "in a run: the session's state and its entry in the list of sessions"
    );
    let (read, full) = read_beside_the_full_read(&held.runtime, &held.session_id).await;
    assert_eq!(
        read, full,
        "in a run: session/read answers the session's full read"
    );
    if head_canonical {
        // A second runtime over the realm holds no live actor of the session.
        let elsewhere = sqlite_runtime(held.root.path()).await;
        let entry = listed(&elsewhere, &held.session_id)
            .await
            .expect("the session is listed there");
        let summary = summary_of(&elsewhere, &held.session_id)
            .await
            .expect("the session has a summary there");
        assert_eq!(
            (entry["is_active"].as_bool(), summary["is_active"].as_bool()),
            (Some(false), Some(false)),
            "a runtime that holds no live actor of the session does not say that it is active"
        );
    }

    held.model.release();
    let held = held.completes().await;
    assert_eq!(
        activity_of(&held.runtime, &held.session_id).await,
        ([Some(false); 4], true),
        "after the run: none says that the session is active"
    );
    assert_eq!(
        states_of(&held.runtime, &held.session_id).await,
        [SessionState::Idle; 2],
        "after the run: the session's state and its entry in the list of sessions"
    );

    held.runtime
        .service
        .discard_live_session(&held.session_id)
        .await
        .expect("stop the session's live actor");
    assert_eq!(
        activity_of(&held.runtime, &held.session_id).await,
        ([Some(false); 4], true),
        "with no live actor: none says that the session is active"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_session_list_says_that_a_session_in_a_run_is_active_head_canonical() {
    the_session_list_says_that_a_session_in_a_run_is_active(true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_session_list_says_that_a_session_in_a_run_is_active_whole_blob() {
    the_session_list_says_that_a_session_in_a_run_is_active(false).await;
}

/// The summary of a session whose run's save the host keeps answers at once
/// and says that the session is active, and so does `session/read`. The
/// flag is the live actor's: it costs no read of the store and waits for no
/// save. The list is not asked here: over a host store a listing waits for
/// the saves in flight.
#[tokio::test(flavor = "multi_thread")]
async fn a_session_whose_runs_save_the_host_keeps_is_active_in_its_summary_and_its_read() {
    let root = tempfile::tempdir().expect("tempdir");
    let surface = HostStoreSurface::open(root.path()).await;
    let held = HeldRun::start_on(root, Arc::clone(&surface.runtime)).await;

    surface.host.hold();
    held.model.release();
    assert!(
        surface.host.keeps_another(0, &held.turn).await,
        "the run's save reaches the host"
    );
    let summary = mid_run(surface.runtime.service.session_summary(&held.session_id))
        .await
        .expect("the summary")
        .expect("the session has a summary");
    let read = mid_run(surface.runtime.read_session_rich(&held.session_id))
        .await
        .expect("session/read")
        .expect("the session");
    assert!(
        !held.turn.is_finished(),
        "the host still keeps the batch of the run's save"
    );
    assert_eq!(
        (summary.is_active, read.is_active),
        (true, true),
        "the session whose run's save the host keeps is active in its summary and in \
         session/read: {summary:?} {read:?}"
    );

    surface.host.let_go();
    held.completes().await;
}
