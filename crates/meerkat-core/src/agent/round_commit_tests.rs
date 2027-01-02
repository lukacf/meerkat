//! Per-round commits and resumed runs, through the real agent loop.
//!
//! A run whose agent has a session checkpointer commits each tool round
//! twice: the first commit stages the round's assistant message in the run
//! cursor, the second writes the message and its results into the transcript.
//! A run stopped between two commits (its future dropped, as by a crash)
//! continues from its cursor with `Agent::resume_run`. These tests drive the
//! loop with a scripted model, recording tools and a checkpointer that keeps
//! every checkpoint it writes, as a store keeps a run's provisional tail.
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use crate as meerkat_core;
use crate::session::ToolCallSubmissionVersion;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use meerkat_core::types::{AssistantMessageId, UserMessage};
use meerkat_core::{
    AgentBuilder, AgentError, AgentEvent, AgentLlmClient, AgentSessionStore, AgentToolDispatcher,
    AssistantBlock, BlockAssistantMessage, LlmStreamResult, Message, RunCheckpointReceipt, RunId,
    RunResumePoint, Session, SessionCheckpointer, SessionRunCursor, StopReason, ToolCallDedupeKey,
    ToolCallView, ToolDef, ToolDispatchContext, ToolResult, TurnUsage, Usage,
};
use serde_json::value::RawValue;
use tokio::sync::{Notify, mpsc};

mod appended_block_rows;
mod event_carrier_rows;
mod hook_denial_rows;
mod no_action_rows;
mod provider_tool_content_rows;
mod refused_arguments_rows;
mod tool_result_rows;

fn mock_usage() -> Usage {
    TurnUsage::host_declared(
        meerkat_core::Provider::Other,
        "mock-model",
        Usage::default(),
    )
    .into_inner()
}

fn tool_use(id: &str, name: &str, args: &str) -> AssistantBlock {
    AssistantBlock::ToolUse {
        id: id.to_string(),
        name: name.into(),
        args: RawValue::from_string(args.to_string()).unwrap(),
        meta: None,
    }
}

/// One scripted model response.
enum Step {
    /// Tool calls: `(call id, tool name, JSON arguments)`.
    Tools(Vec<(&'static str, &'static str, &'static str)>),
    /// A final answer.
    Answer(&'static str),
    /// A response given as its blocks and its stop reason, for content the
    /// other steps cannot hold.
    Response(Vec<AssistantBlock>, StopReason),
    /// No answer ever: the run is stopped here, as by a crash.
    Hang,
}

struct ScriptedClient {
    steps: Mutex<VecDeque<Step>>,
    calls: AtomicUsize,
    requests: Mutex<Vec<Vec<Message>>>,
    hung: Notify,
    /// The route this client reports; none unless a row gives it one.
    route: Option<meerkat_core::ReasoningRouteObservation>,
}

impl ScriptedClient {
    fn new(steps: Vec<Step>) -> Arc<Self> {
        Self::on_route(steps, None)
    }

    fn on_route(
        steps: Vec<Step>,
        route: Option<meerkat_core::ReasoningRouteObservation>,
    ) -> Arc<Self> {
        Arc::new(Self {
            steps: Mutex::new(steps.into()),
            calls: AtomicUsize::new(0),
            requests: Mutex::new(Vec::new()),
            hung: Notify::new(),
            route,
        })
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    fn requests(&self) -> Vec<Vec<Message>> {
        self.requests.lock().unwrap().clone()
    }
}

#[async_trait]
impl AgentLlmClient for ScriptedClient {
    fn reasoning_route(&self) -> Option<meerkat_core::ReasoningRouteObservation> {
        self.route.clone()
    }

    async fn stream_response(
        &self,
        messages: &[Message],
        _tools: &[Arc<ToolDef>],
        _max_tokens: u32,
        _temperature: Option<f32>,
        _provider_params: Option<&meerkat_core::lifecycle::run_primitive::ProviderParamsOverride>,
    ) -> Result<LlmStreamResult, AgentError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.requests.lock().unwrap().push(messages.to_vec());
        let step = self
            .steps
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Step::Answer("done"));
        match step {
            Step::Tools(calls) => Ok(LlmStreamResult::new(
                calls
                    .into_iter()
                    .map(|(id, name, args)| tool_use(id, name, args))
                    .collect(),
                StopReason::ToolUse,
                mock_usage(),
            )),
            Step::Answer(text) => Ok(LlmStreamResult::new(
                vec![AssistantBlock::Text {
                    text: text.to_string(),
                    meta: None,
                }],
                StopReason::EndTurn,
                mock_usage(),
            )),
            Step::Response(blocks, stop_reason) => {
                Ok(LlmStreamResult::new(blocks, stop_reason, mock_usage()))
            }
            Step::Hang => {
                self.hung.notify_one();
                std::future::pending().await
            }
        }
    }

    fn provider(&self) -> meerkat_core::Provider {
        meerkat_core::Provider::Other
    }

    fn model(&self) -> &'static str {
        "mock-model"
    }
}

/// Records every dispatch with the dedupe key its context gives the call. A
/// call to the tool named by `hang_on` signals `entered` and never returns,
/// as a crash leaves it.
struct RecordingTools {
    tools: Arc<[Arc<ToolDef>]>,
    dispatched: Mutex<Vec<(String, Option<ToolCallDedupeKey>)>>,
    submission_versions: Mutex<Vec<Option<ToolCallSubmissionVersion>>>,
    hang_on: Option<&'static str>,
    entered: Notify,
    /// Ask the running run to cancel at its next boundary from the first
    /// dispatch.
    boundary_cancel: Mutex<Option<meerkat_core::CancelAfterBoundarySender>>,
    /// Close this checkpointer's self-fence window once the first call
    /// starts.
    fence_on_first_dispatch: Mutex<Option<Arc<RecordingCheckpointer>>>,
    /// Hold the first call (it signals `entered`) until the row releases
    /// it, so the row can act while the round's tools run.
    release_first_call: Mutex<Option<Arc<Notify>>>,
    /// A tool whose execution class is told from its arguments: Detached
    /// under a runner that cannot resume when they say `"background": true`,
    /// Fast otherwise.
    background_tool: Option<&'static str>,
    /// The call ids an execution plan was resolved for.
    plans_resolved: Mutex<Vec<String>>,
}

/// The runner of [`RecordingTools`]'s background tool.
const BACKGROUND_RUNNER: &str = "recording.background";

impl RecordingTools {
    fn new(tools: Vec<ToolDef>, hang_on: Option<&'static str>) -> Arc<Self> {
        Self::build(tools, hang_on, None)
    }

    /// Like [`Self::new`], with the tool `name` as one whose call runs
    /// Detached under a runner that cannot resume when its arguments say
    /// `"background": true`, and Fast otherwise.
    fn with_background_tool(tools: Vec<ToolDef>, name: &'static str) -> Arc<Self> {
        Self::build(tools, None, Some(name))
    }

    fn build(
        tools: Vec<ToolDef>,
        hang_on: Option<&'static str>,
        background_tool: Option<&'static str>,
    ) -> Arc<Self> {
        Arc::new(Self {
            tools: tools.into_iter().map(Arc::new).collect(),
            dispatched: Mutex::new(Vec::new()),
            submission_versions: Mutex::new(Vec::new()),
            hang_on,
            entered: Notify::new(),
            boundary_cancel: Mutex::new(None),
            fence_on_first_dispatch: Mutex::new(None),
            release_first_call: Mutex::new(None),
            background_tool,
            plans_resolved: Mutex::new(Vec::new()),
        })
    }

    /// The call ids an execution plan was resolved for, in order.
    fn plans_resolved(&self) -> Vec<String> {
        self.plans_resolved.lock().unwrap().clone()
    }

    /// What the background tool declares: Fast by default, and Detached
    /// under a runner that cannot resume.
    fn background_contract() -> meerkat_core::ToolExecutionContract {
        let detached = meerkat_core::DetachedToolExecutionPolicy::new(
            meerkat_core::RunnerIdentity::new(BACKGROUND_RUNNER, "v1").unwrap(),
            meerkat_core::RestartClass::NonResumable,
            meerkat_core::IdempotencyScope::InteractionAndArguments,
            std::time::Duration::from_secs(10),
        )
        .unwrap();
        meerkat_core::ToolExecutionContract::new(
            std::collections::BTreeSet::from([
                meerkat_core::ToolExecutionMode::Fast,
                meerkat_core::ToolExecutionMode::Detached,
            ]),
            meerkat_core::ToolExecutionMode::Fast,
            None,
            Some(detached),
        )
        .unwrap()
    }

    /// Hold the first call until the returned signal is notified.
    fn hold_first_call(&self) -> Arc<Notify> {
        let release = Arc::new(Notify::new());
        *self.release_first_call.lock().unwrap() = Some(Arc::clone(&release));
        release
    }

    fn cancel_at_next_boundary(&self, sender: meerkat_core::CancelAfterBoundarySender) {
        *self.boundary_cancel.lock().unwrap() = Some(sender);
    }

    fn close_fence_when_a_call_starts(&self, checkpointer: Arc<RecordingCheckpointer>) {
        *self.fence_on_first_dispatch.lock().unwrap() = Some(checkpointer);
    }

    fn probes() -> Vec<ToolDef> {
        ["probe", "probe2"]
            .into_iter()
            .map(|name| ToolDef::new(name, "returns", serde_json::json!({ "type": "object" })))
            .collect()
    }

    fn dispatched(&self) -> Vec<(String, Option<ToolCallDedupeKey>)> {
        self.dispatched.lock().unwrap().clone()
    }
}

#[async_trait]
impl AgentToolDispatcher for RecordingTools {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        Arc::clone(&self.tools)
    }

    /// The catalog a dispatcher has by default, with the background tool's
    /// contract on its entry.
    fn tool_catalog(&self) -> Arc<[meerkat_core::ToolCatalogEntry]> {
        self.tools
            .iter()
            .map(|tool| {
                let entry = meerkat_core::ToolCatalogEntry::session_inline(Arc::clone(tool), true);
                if self.background_tool == Some(tool.name.as_str()) {
                    entry.with_execution_contract(Self::background_contract())
                } else {
                    entry
                }
            })
            .collect::<Vec<_>>()
            .into()
    }

    /// Resolves as a dispatcher does by default, and records the call. The
    /// background tool's mode is read from its arguments.
    fn resolve_execution_plan(
        &self,
        call: ToolCallView<'_>,
        _dispatch_context: &ToolDispatchContext,
        resolution_context: &meerkat_core::ToolExecutionResolutionContext,
    ) -> Result<meerkat_core::ResolvedToolExecutionPlan, meerkat_core::ToolExecutionResolutionError>
    {
        self.plans_resolved
            .lock()
            .unwrap()
            .push(call.id.to_string());
        let catalog = self.tool_catalog();
        let entry = catalog
            .iter()
            .find(|entry| entry.tool.name == call.name)
            .ok_or_else(|| meerkat_core::ToolExecutionResolutionError::NotFound {
                tool_name: call.name.to_string(),
            })?;
        if let Some(reason) = entry.callability.unavailable_reason() {
            return Err(meerkat_core::ToolExecutionResolutionError::Unavailable {
                tool_name: call.name.to_string(),
                reason,
            });
        }
        let deadlines = resolution_context.deadlines().clone();
        if self.background_tool != Some(call.name) {
            return entry
                .execution
                .resolve_default(deadlines)
                .map_err(meerkat_core::ToolExecutionResolutionError::from);
        }
        let arguments: serde_json::Value =
            serde_json::from_str(call.args.get()).map_err(|error| {
                meerkat_core::ToolExecutionResolutionError::InvalidArguments {
                    tool_name: call.name.to_string(),
                    reason: error.to_string(),
                }
            })?;
        let mode = if arguments["background"] == true {
            meerkat_core::ToolExecutionMode::Detached
        } else {
            meerkat_core::ToolExecutionMode::Fast
        };
        entry
            .execution
            .resolve(mode, deadlines)
            .map_err(meerkat_core::ToolExecutionResolutionError::from)
    }

    async fn dispatch(
        &self,
        call: ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
        match call.name {
            // The declaring tool, answering as the builtin does: its own
            // answer says the turn ends, and the declaration rides typed on
            // the dispatch's outcome.
            meerkat_core::NO_ACTION_TOOL_NAME => {
                let args: serde_json::Value = serde_json::from_str(call.args.get()).unwrap();
                let reason = meerkat_core::KnownNoActionReason::from_word(
                    args["reason"].as_str().expect("a reason"),
                )
                .expect("a reason this build knows");
                Ok(
                    meerkat_core::ToolDispatchOutcome::sync_result(ToolResult::new(
                        call.id.to_string(),
                        serde_json::json!({
                            "declared": "no_action",
                            "reason": reason.as_str(),
                            "turn": "ends"
                        })
                        .to_string(),
                        false,
                    ))
                    .with_no_action_declaration(reason),
                )
            }
            // A call that waits for an external callback: it suspends the
            // turn.
            no_action_rows::ASK => Err(meerkat_core::ToolError::callback_pending(
                call.name,
                serde_json::json!({ "question": "approve?" }),
            )),
            // A tool that appends an assistant message after the round's
            // results.
            no_action_rows::NOTE => Ok(meerkat_core::ToolDispatchOutcome::new(
                ToolResult::new(call.id.to_string(), "noted".to_string(), false),
                Vec::new(),
                vec![meerkat_core::SessionEffect::AppendAssistantBlocks {
                    blocks: vec![AssistantBlock::Text {
                        text: no_action_rows::NOTE_TEXT.to_string(),
                        meta: None,
                    }],
                }],
            )),
            // A tool that a host writes: it answers with structured data
            // built from the raw JSON text its arguments name, as it stands.
            tool_result_rows::RAW_STRUCTURED => {
                let args: serde_json::Value = serde_json::from_str(call.args.get()).unwrap();
                let text = args["json"].as_str().expect("a JSON text").to_string();
                let data = RawValue::from_string(text).expect("the text is taken as raw JSON");
                Ok(ToolResult::with_blocks(
                    call.id.to_string(),
                    vec![meerkat_core::types::ContentBlock::Structured { data }],
                    false,
                )
                .into())
            }
            _ => {
                Ok(ToolResult::new(call.id.to_string(), format!("{} ok", call.name), false).into())
            }
        }
    }

    async fn dispatch_with_context(
        &self,
        call: ToolCallView<'_>,
        context: &ToolDispatchContext,
    ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
        self.dispatched
            .lock()
            .unwrap()
            .push((call.id.to_string(), context.tool_call_dedupe_key(call)));
        self.submission_versions
            .lock()
            .unwrap()
            .push(context.tool_call_submission_version());
        let fence = self.fence_on_first_dispatch.lock().unwrap().take();
        if let Some(checkpointer) = fence {
            checkpointer.fenced.store(true, Ordering::SeqCst);
        }
        let boundary_cancel = self.boundary_cancel.lock().unwrap().take();
        if let (Some(sender), Some(run_id)) = (boundary_cancel, context.run_id()) {
            sender
                .send(meerkat_core::CancelAfterBoundaryCommand::for_run(
                    run_id.clone(),
                ))
                .expect("the agent holds the receiver");
        }
        let held = self.release_first_call.lock().unwrap().take();
        if let Some(release) = held {
            self.entered.notify_one();
            release.notified().await;
        }
        if self.hang_on == Some(call.name) {
            self.entered.notify_one();
            std::future::pending::<()>().await;
        }
        self.dispatch(call).await
    }
}

/// Issues the run's next contiguous provisional receipt for every checkpoint
/// and keeps the checkpointed session with it. Without receipts it answers
/// as a store with no committed boundary to chain from.
struct RecordingCheckpointer {
    receipts: bool,
    commits: Mutex<Vec<(Session, RunCheckpointReceipt)>>,
    calls: AtomicUsize,
    /// The writer's self-fence window has closed: dispatch is refused.
    fenced: std::sync::atomic::AtomicBool,
    /// Close the window as soon as a round's first commit lands.
    fence_after_first_commit: bool,
}

impl RecordingCheckpointer {
    fn with(receipts: bool, fenced: bool, fence_after_first_commit: bool) -> Arc<Self> {
        Arc::new(Self {
            receipts,
            commits: Mutex::new(Vec::new()),
            calls: AtomicUsize::new(0),
            fenced: std::sync::atomic::AtomicBool::new(fenced),
            fence_after_first_commit,
        })
    }

    fn new() -> Arc<Self> {
        Self::with(true, false, false)
    }

    fn without_receipts() -> Arc<Self> {
        Self::with(false, false, false)
    }

    fn commits(&self) -> Vec<(Session, RunCheckpointReceipt)> {
        self.commits.lock().unwrap().clone()
    }

    /// The latest checkpoint: the provisional tail a restart adopts.
    fn tail(&self) -> (Session, RunCheckpointReceipt) {
        self.commits().pop().expect("the run checkpointed")
    }
}

fn receipt(session: &Session, run_id: &RunId, sequence: u64) -> RunCheckpointReceipt {
    let authority = meerkat_core::HeadCanonicalProvisionalTailAuthority::issued(
        session.id().clone(),
        1,
        "committed-head".to_string(),
        1 + sequence,
        format!("provisional-head-{sequence}"),
        run_id.clone(),
        sequence,
    )
    .expect("a contiguous provisional authority");
    RunCheckpointReceipt::issued(
        meerkat_core::RunCheckpointAuthority::HeadCanonical(authority),
        format!("digest-{sequence}"),
        session.messages().len() as u64,
    )
    .expect("a valid receipt")
}

#[async_trait]
impl SessionCheckpointer for RecordingCheckpointer {
    async fn checkpoint_run(
        &self,
        session: &mut Session,
        run_id: &RunId,
        previous: Option<&RunCheckpointReceipt>,
    ) -> Result<Option<RunCheckpointReceipt>, AgentError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if !self.receipts {
            return Ok(None);
        }
        let sequence = previous.map_or(1, |previous| previous.candidate_sequence() + 1);
        let next = receipt(session, run_id, sequence);
        if self.fence_after_first_commit
            && cursor_of(session)
                .is_some_and(|cursor| cursor.resume_point.staged_message().is_some())
        {
            self.fenced.store(true, Ordering::SeqCst);
        }
        self.commits
            .lock()
            .unwrap()
            .push((session.clone(), next.clone()));
        Ok(Some(next))
    }

    fn dispatch_fence_check(&self) -> Result<(), AgentError> {
        if self.fenced.load(Ordering::SeqCst) {
            return Err(AgentError::session_durable_projection_authority_unknown(
                "the writer's self-fence window closed",
            ));
        }
        Ok(())
    }
}

struct NoopStore;

#[async_trait]
impl AgentSessionStore for NoopStore {
    async fn save(&self, _session: &Session) -> Result<(), AgentError> {
        Ok(())
    }

    async fn load(&self, _id: &str) -> Result<Option<Session>, AgentError> {
        Ok(None)
    }
}

type TestAgent = meerkat_core::Agent<ScriptedClient, RecordingTools, NoopStore>;

/// An agent over `session`. `content_turn` stamps the runtime execution kind
/// of an ordinary content turn, as the runtime does before `run`; a resume
/// is not a content turn.
async fn build_agent(
    session: Session,
    client: &Arc<ScriptedClient>,
    tools: &Arc<RecordingTools>,
    checkpointer: Option<Arc<RecordingCheckpointer>>,
    content_turn: bool,
    max_turns: Option<u32>,
) -> TestAgent {
    let mut builder = AgentBuilder::new()
        .resume_session(session)
        .with_turn_state_handle(Arc::new(
            crate::agent::test_turn_state_handle::TestTurnStateHandle::new(),
        ));
    if content_turn {
        builder = builder.with_runtime_execution_kind_for_test(
            meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn,
        );
    }
    if let Some(turns) = max_turns {
        builder = builder.max_turns(turns);
    }
    if let Some(checkpointer) = checkpointer {
        builder = builder.with_checkpointer(checkpointer);
    }
    builder
        .build_standalone(Arc::clone(client), Arc::clone(tools), Arc::new(NoopStore))
        .await
}

fn fresh_session() -> Session {
    let mut session = Session::new();
    session
        .set_build_state(meerkat_core::SessionBuildState::default())
        .expect("test session build state should serialize");
    session
}

/// Drive `run` until `stop` is signalled, then drop it: the run ends as a
/// crash would end it, with no exit path of its own.
async fn run_until_stopped<F: std::future::Future>(run: F, stop: &Notify) {
    tokio::select! {
        () = stop.notified() => {}
        _ = run => panic!("the run ended before it reached the point it is stopped at"),
    }
}

fn cursor_of(session: &Session) -> Option<SessionRunCursor> {
    session.try_run_cursor().expect("the cursor decodes")
}

fn assistant_rows(session: &Session) -> Vec<&BlockAssistantMessage> {
    session
        .messages()
        .iter()
        .filter_map(|message| match message {
            Message::BlockAssistant(assistant) => Some(assistant),
            _ => None,
        })
        .collect()
}

fn tool_results(session: &Session) -> Vec<ToolResult> {
    session
        .messages()
        .iter()
        .filter_map(|message| match message {
            Message::ToolResults { results, .. } => Some(results.clone()),
            _ => None,
        })
        .flatten()
        .collect()
}

fn drain(rx: &mut mpsc::Receiver<AgentEvent>) -> Vec<AgentEvent> {
    let mut events = Vec::new();
    while let Ok(event) = rx.try_recv() {
        events.push(event);
    }
    events
}

/// A run stopped inside its first tool round, after the round's first
/// commit, and the tail that commit left.
struct StoppedRun {
    tail: Session,
    receipt: RunCheckpointReceipt,
    cursor: SessionRunCursor,
    first_keys: Vec<(String, Option<ToolCallDedupeKey>)>,
}

/// Run until the tool `hang_on` is entered in the first round, then drop the
/// run. The round's first commit is the run's latest checkpoint.
async fn stop_inside_first_round(
    calls: Vec<(&'static str, &'static str, &'static str)>,
    tools: Vec<ToolDef>,
    hang_on: &'static str,
) -> StoppedRun {
    let client = ScriptedClient::new(vec![Step::Tools(calls)]);
    let tools = RecordingTools::new(tools, Some(hang_on));
    let checkpointer = RecordingCheckpointer::new();
    let mut agent = build_agent(
        fresh_session(),
        &client,
        &tools,
        Some(Arc::clone(&checkpointer)),
        true,
        None,
    )
    .await;
    run_until_stopped(agent.run("start".into()), &tools.entered).await;
    let (tail, receipt) = checkpointer.tail();
    let cursor = cursor_of(&tail).expect("the round's first commit wrote a cursor");
    StoppedRun {
        tail,
        receipt,
        cursor,
        first_keys: tools.dispatched(),
    }
}

/// The first commit of a round stages its assistant message in the cursor
/// and writes no transcript row; the second writes the message and its
/// results together. The run's end saves without a cursor. The first round
/// takes a first commit too.
#[tokio::test]
async fn each_tool_round_commits_twice_and_the_end_clears_the_cursor() {
    let client = ScriptedClient::new(vec![
        Step::Tools(vec![("call-1", "probe", "{}")]),
        Step::Answer("done"),
    ]);
    let tools = RecordingTools::new(RecordingTools::probes(), None);
    let checkpointer = RecordingCheckpointer::new();
    let mut agent = build_agent(
        fresh_session(),
        &client,
        &tools,
        Some(Arc::clone(&checkpointer)),
        true,
        None,
    )
    .await;

    let result = agent.run("start".into()).await.expect("the run completes");
    assert_eq!(result.text, "done");

    let commits = checkpointer.commits();
    assert_eq!(
        commits.len(),
        3,
        "first commit, second commit, end-of-run save"
    );

    let (first, _) = &commits[0];
    let cursor = cursor_of(first).expect("the first commit carries a cursor");
    assert_eq!(cursor.round, 0);
    let RunResumePoint::ToolsPending { assistant_message } = &cursor.resume_point else {
        panic!(
            "the first commit stages the round: {:?}",
            cursor.resume_point
        );
    };
    assert_eq!(
        assistant_message
            .tool_calls()
            .map(|call| call.id.to_string())
            .collect::<Vec<_>>(),
        vec!["call-1".to_string()]
    );
    assert_eq!(
        assistant_message.identity.run_id.as_ref(),
        Some(&cursor.run_id),
        "the staged message is stamped with the run"
    );
    assert!(
        assistant_rows(first).is_empty(),
        "the first commit writes no assistant row: the transcript never ends in a tool call \
         without its result"
    );

    let (second, _) = &commits[1];
    let cursor = cursor_of(second).expect("the second commit carries a cursor");
    assert_eq!(cursor.round, 0);
    assert!(matches!(cursor.resume_point, RunResumePoint::AwaitingModel));
    assert_eq!(cursor.loop_state.tool_call_count, 1);
    assert_eq!(cursor.loop_state.turn_count, 1);
    assert!(matches!(
        second.messages().last(),
        Some(Message::ToolResults { .. })
    ));

    let (end, _) = &commits[2];
    assert!(
        cursor_of(end).is_none(),
        "the end-of-run save removes the cursor"
    );
    assert!(cursor_of(agent.session()).is_none());
}

/// A run stopped after its round's first commit resumes there: the staged
/// message is the round's model response, so the model is not asked for the
/// round again, and its call is dispatched again under the same call id and
/// the same dedupe key. Nothing is published again for the staged message;
/// `RunResumed` announces the run in place of `RunStarted`.
#[tokio::test]
async fn a_run_resumed_at_its_first_commit_dispatches_the_staged_calls_again() {
    let stopped = stop_inside_first_round(
        vec![("call-1", "probe", r#"{"q":1}"#)],
        RecordingTools::probes(),
        "probe",
    )
    .await;
    assert!(matches!(
        stopped.cursor.resume_point,
        RunResumePoint::ToolsPending { .. }
    ));
    let RunResumePoint::ToolsPending { assistant_message } = stopped.cursor.resume_point.clone()
    else {
        unreachable!()
    };

    let client = ScriptedClient::new(vec![Step::Answer("done")]);
    let tools = RecordingTools::new(RecordingTools::probes(), None);
    let checkpointer = RecordingCheckpointer::new();
    let mut agent = build_agent(
        stopped.tail.clone(),
        &client,
        &tools,
        Some(Arc::clone(&checkpointer)),
        false,
        None,
    )
    .await;
    let (tx, mut rx) = mpsc::channel(1024);
    let result = agent
        .resume_run(
            stopped.cursor.clone(),
            stopped.receipt.clone(),
            Some(tx),
            None,
            Vec::new(),
        )
        .await
        .expect("the resumed run completes");
    assert_eq!(result.text, "done");
    assert_eq!(result.tool_calls, 1);

    assert_eq!(
        client.calls(),
        1,
        "only the call after the resumed round asks the model"
    );
    let dispatched = tools.dispatched();
    assert_eq!(dispatched.len(), 1);
    assert_eq!(dispatched[0].0, "call-1");
    let key = dispatched[0]
        .1
        .clone()
        .expect("the resumed call carries a key");
    assert_eq!(key.run_id, stopped.cursor.run_id);
    assert_eq!(key.round, 0);
    assert_eq!(key.call_id, "call-1");
    assert_eq!(
        Some(key),
        stopped.first_keys[0].1.clone(),
        "the call has the same dedupe key fresh and after the resume"
    );

    let events = drain(&mut rx);
    assert!(
        matches!(
            events.first(),
            Some(AgentEvent::RunResumed {
                run_id,
                round: 0,
                resume_point: meerkat_core::RunResumePointKind::ToolsPending,
                ..
            }) if *run_id == stopped.cursor.run_id
        ),
        "the resumed run opens with RunResumed: {events:?}"
    );
    assert!(
        !events.iter().any(|event| matches!(
            event,
            AgentEvent::RunStarted { .. } | AgentEvent::ToolCallRequested { .. }
        )),
        "a resumed run publishes no RunStarted and no request for the staged calls: {events:?}"
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, AgentEvent::TurnCompleted { .. }))
            .count(),
        1,
        "only the model call after the resumed round completes a turn: {events:?}"
    );
    assert!(
        events
            .iter()
            .any(|event| matches!(event, AgentEvent::RunCompleted { .. }))
    );

    // The staged message enters the transcript with its own identity, once,
    // followed by its results and the final answer.
    let session = agent.session();
    let assistants = assistant_rows(session);
    assert_eq!(assistants.len(), 2);
    assert_eq!(
        assistants[0].assistant_message_id, assistant_message.assistant_message_id,
        "the staged message keeps its assistant message id"
    );
    let results = tool_results(session);
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].tool_use_id, "call-1");
    assert!(!results[0].is_error);
    assert!(cursor_of(session).is_none());

    // The resumed run's checkpoints chain from the adopted tail's receipt.
    let commits = checkpointer.commits();
    let (second, second_receipt) = &commits[0];
    assert_eq!(
        second_receipt.candidate_sequence(),
        stopped.receipt.candidate_sequence() + 1
    );
    let cursor = cursor_of(second).expect("the resumed round's second commit");
    assert_eq!(cursor.round, 0);
    assert!(matches!(cursor.resume_point, RunResumePoint::AwaitingModel));
}

/// An image in round zero can prevent staging before a detached job is
/// submitted. Regenerating the turn from inputs leaves no cursor or process
/// record to distinguish the earlier key contract.
#[tokio::test]
async fn tool_call_submission_version_distinguishes_empty_input_restart_from_fresh() {
    use crate::session::ToolCallSubmissionVersion::{RoundV1, Unversioned};

    for (restart, version) in [(Some(&[][..]), Unversioned), (None, RoundV1)] {
        let client =
            ScriptedClient::new(vec![Step::Tools(vec![("fc_0", "probe", "{}")]), Step::Hang]);
        let tools = RecordingTools::new(RecordingTools::probes(), None);
        let checkpointer = RecordingCheckpointer::new();
        let mut agent = build_agent(
            fresh_session(),
            &client,
            &tools,
            Some(Arc::clone(&checkpointer)),
            true,
            None,
        )
        .await;
        agent.set_run_start_interrupted_calls(restart);
        run_until_stopped(agent.run("start".into()), &client.hung).await;
        assert_eq!(*tools.submission_versions.lock().unwrap(), [Some(version)]);
        let commits = checkpointer.commits();
        assert_eq!(commits.len(), 2);
        for (tail, _) in commits {
            let cursor = cursor_of(&tail).expect("stage and result both have cursors");
            assert_eq!(cursor.loop_state.tool_call_submission_version, version);
        }
    }
}

/// An older cursor may be the stage of a tool call or the commit before
/// an unstaged model response. Either can repeat a submission. A newer
/// cursor proves the round key contract in both cases.
#[tokio::test]
async fn tool_call_submission_version_survives_both_resume_points() {
    let client = ScriptedClient::new(vec![Step::Tools(vec![("fc_0", "probe", "{}")]), Step::Hang]);
    let tools = RecordingTools::new(RecordingTools::probes(), None);
    let checkpointer = RecordingCheckpointer::new();
    let mut agent = build_agent(
        fresh_session(),
        &client,
        &tools,
        Some(Arc::clone(&checkpointer)),
        true,
        None,
    )
    .await;
    run_until_stopped(agent.run("start".into()), &client.hung).await;
    assert_eq!(
        *tools.submission_versions.lock().unwrap(),
        [Some(ToolCallSubmissionVersion::RoundV1)]
    );
    let commits = checkpointer.commits();
    assert_eq!(commits.len(), 2);
    for (tail, receipt) in commits {
        for version in [
            ToolCallSubmissionVersion::Unversioned,
            ToolCallSubmissionVersion::RoundV1,
        ] {
            let mut tail = tail.clone();
            let mut wire = serde_json::to_value(cursor_of(&tail).expect("cursor")).unwrap();
            if version == ToolCallSubmissionVersion::Unversioned {
                wire["loop_state"]
                    .as_object_mut()
                    .unwrap()
                    .remove("tool_call_submission_version");
            }
            let cursor: SessionRunCursor = serde_json::from_value(wire).unwrap();
            tail.set_run_cursor(&cursor).unwrap();
            // An unversioned run may have submitted jobs beyond the
            // first recovered round, even when the new host checkpoints it.
            let mut script = vec![
                Step::Tools(vec![("fc_0", "probe", "{}")]),
                Step::Answer("done"),
            ];
            if matches!(cursor.resume_point, RunResumePoint::AwaitingModel) {
                script.insert(0, Step::Tools(vec![("fc_0", "probe", "{}")]));
            }
            let client = ScriptedClient::new(script);
            let tools = RecordingTools::new(RecordingTools::probes(), None);
            let resumed = RecordingCheckpointer::new();
            let mut agent = build_agent(
                tail,
                &client,
                &tools,
                Some(Arc::clone(&resumed)),
                false,
                None,
            )
            .await;
            agent
                .resume_run(cursor, receipt.clone(), None, None, Vec::new())
                .await
                .unwrap();
            assert_eq!(
                *tools.submission_versions.lock().unwrap(),
                [Some(version), Some(version)]
            );
            for (commit, _) in resumed.commits() {
                if let Some(cursor) = cursor_of(&commit) {
                    assert_eq!(cursor.loop_state.tool_call_submission_version, version);
                }
            }
        }
    }
}

/// The image prevents round 1's first commit. The model answers again from
/// round 0's AwaitingModel cursor, possibly with the very same call key.
/// Also stop after the regenerated response stages and recover a second time.
#[tokio::test]
async fn regenerated_image_round_matches_process_custody_by_full_key() {
    use crate::tool_process::{
        InterruptedToolCall, InterruptedToolSettlement, ToolProcessCessation, ToolProcessRound,
        ToolProcessSpawner,
    };
    let image = AssistantBlock::Image {
        image_id: crate::AssistantImageId::new(uuid::Uuid::new_v4()),
        blob_ref: crate::BlobRef {
            blob_id: crate::BlobId::new("unstaged-image"),
            media_type: "image/png".to_string(),
        },
        media_type: crate::MediaType::new("image/png"),
        width: 8,
        height: 8,
        revised_prompt: crate::RevisedPromptDisposition::NotRequested,
        meta: crate::ProviderImageMetadata::NotEmitted,
    };
    let client = ScriptedClient::new(vec![
        Step::Tools(vec![("seed", "probe", "{}")]),
        Step::Response(
            vec![image, tool_use("fc_0", "probe2", "{}")],
            StopReason::ToolUse,
        ),
    ]);
    let tools = RecordingTools::new(RecordingTools::probes(), Some("probe2"));
    let checkpointer = RecordingCheckpointer::new();
    let mut agent = build_agent(
        fresh_session(),
        &client,
        &tools,
        Some(Arc::clone(&checkpointer)),
        true,
        None,
    )
    .await;
    run_until_stopped(agent.run("start".into()), &tools.entered).await;
    let (tail, receipt) = checkpointer.tail();
    let cursor = cursor_of(&tail).unwrap();
    assert!(matches!(cursor.resume_point, RunResumePoint::AwaitingModel));
    assert_eq!(cursor.round, 0);
    let key = tools.dispatched().pop().unwrap().1.unwrap();
    assert_eq!(key.round, 1);
    let origin = ToolProcessRound::new(&key, Some(AssistantMessageId::mint()));
    let earlier = ToolProcessRound {
        round: 0,
        ..origin.clone()
    };
    let malformed = |call_digest| {
        Some(ToolProcessRound {
            call_digest,
            ..origin.clone()
        })
    };
    for (case, scope, args, blocked) in [
        ("exact", Some(origin.clone()), "{}", true),
        ("empty digest", malformed(String::new()), "{}", true),
        ("truncated digest", malformed("a".repeat(63)), "{}", true),
        ("uppercase digest", malformed("A".repeat(64)), "{}", true),
        ("nonhex digest", malformed("g".repeat(64)), "{}", true),
        (
            "different digest",
            Some(origin),
            r#"{"changed":true}"#,
            false,
        ),
        ("earlier round", Some(earlier), "{}", false),
        ("legacy", None, "{}", true),
    ] {
        let evidence = |cessation| InterruptedToolCall {
            entry_id: uuid::Uuid::new_v4(),
            run_id: key.run_id.clone(),
            tool_call_id: Some(key.call_id.clone()),
            tool_round: scope.clone(),
            spawner: ToolProcessSpawner::ShellCall,
            cessation,
            settlement: InterruptedToolSettlement::Pending,
        };
        let custody = vec![
            evidence(ToolProcessCessation::AlreadyExited),
            evidence(ToolProcessCessation::NeverStarted),
        ];
        let mut restart = (tail.clone(), receipt.clone());
        for staged in [false, true] {
            let (session, previous) = restart;
            let cursor = cursor_of(&session).unwrap();
            assert_eq!(cursor.resume_point.staged_message().is_some(), staged);
            let mut script = vec![
                Step::Tools(vec![("fc_0", "probe2", "{}")]),
                Step::Answer("done"),
            ];
            if !staged {
                script.insert(0, Step::Tools(vec![("fc_0", "probe2", args)]));
            }
            let client = ScriptedClient::new(script);
            let tools = RecordingTools::new(RecordingTools::probes(), None);
            let resumed = RecordingCheckpointer::new();
            let mut agent = build_agent(
                session,
                &client,
                &tools,
                Some(Arc::clone(&resumed)),
                false,
                None,
            )
            .await;
            agent
                .resume_run(cursor, previous, None, None, custody.clone())
                .await
                .unwrap();
            let rounds: Vec<_> = tools
                .dispatched()
                .into_iter()
                .map(|(_, key)| key.unwrap().round)
                .collect();
            assert_eq!(
                rounds,
                if scope.is_none() {
                    vec![]
                } else if blocked {
                    vec![2]
                } else {
                    vec![1, 2]
                },
                "{case}, staged={staged}"
            );
            let results: Vec<_> = tool_results(agent.session())
                .into_iter()
                .filter(|result| result.tool_use_id == "fc_0")
                .collect();
            assert_eq!(results.len(), 2);
            assert_eq!(
                results[0].text_content().contains("outcome_uncertain"),
                blocked,
                "{case}, staged={staged}"
            );
            assert_eq!(results[1].is_error, scope.is_none());
            assert_eq!(
                results[1].text_content().contains("outcome_uncertain"),
                scope.is_none(),
                "only a scoped witness expires as the round advances"
            );
            restart = resumed.commits().remove(0);
        }
    }
}

/// A WholeBlob checkpointer that cannot rebase stops taking round commits
/// after the first compaction. Recovery may need to reach a later round
/// before it encounters the call whose process the previous host started.
async fn compacted_whole_blob_tail() -> (Session, RunCheckpointReceipt, ToolCallDedupeKey) {
    use super::compaction_retention_tests::{EveryBoundaryCompactor, ToolLoopClient};

    let tools = RecordingTools::new(RecordingTools::probes(), None);
    let checkpointer = RecordingCheckpointer::new();
    let mut agent = AgentBuilder::new()
        .resume_session(fresh_session())
        .with_turn_state_handle(Arc::new(
            crate::agent::test_turn_state_handle::TestTurnStateHandle::new(),
        ))
        .with_runtime_execution_kind_for_test(
            meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn,
        )
        .with_checkpointer(checkpointer.clone())
        .compactor(Arc::new(EveryBoundaryCompactor))
        .build_standalone(
            Arc::new(ToolLoopClient::default()),
            Arc::clone(&tools),
            Arc::new(NoopStore),
        )
        .await;
    agent.run("start".into()).await.unwrap();

    // Replay the last cursor before the closing save, as if the host
    // stopped during call-4. Neither round 2 nor round 3 has a checkpoint.
    let (tail, receipt) = checkpointer
        .commits()
        .into_iter()
        .rev()
        .find(|(session, _)| cursor_of(session).is_some())
        .unwrap();
    let cursor = cursor_of(&tail).unwrap();
    assert!(matches!(cursor.resume_point, RunResumePoint::AwaitingModel));
    assert_eq!(cursor.round, 1);
    let key = tools.dispatched()[3].1.clone().unwrap();
    assert_eq!(key.round, 3);
    assert_eq!(key.call_id, "call-4");
    (tail, receipt, key)
}

#[tokio::test]
async fn custody_survives_intervening_rounds_after_whole_blob_compaction() {
    use crate::tool_process::{
        InterruptedToolCall, InterruptedToolSettlement, ToolProcessCessation, ToolProcessRound,
        ToolProcessSpawner,
    };

    let (tail, receipt, key) = compacted_whole_blob_tail().await;
    let cursor = cursor_of(&tail).unwrap();
    let evidence = InterruptedToolCall {
        entry_id: uuid::Uuid::new_v4(),
        run_id: key.run_id.clone(),
        tool_call_id: Some(key.call_id.clone()),
        tool_round: Some(ToolProcessRound::new(&key, None)),
        spawner: ToolProcessSpawner::ShellCall,
        cessation: ToolProcessCessation::AlreadyExited,
        settlement: InterruptedToolSettlement::Pending,
    };

    // The model gives the same id, name and arguments in all three
    // rounds. Only round 3 matches the process the earlier host recorded.
    let client = ScriptedClient::new(vec![
        Step::Tools(vec![("call-4", "probe", "{}")]),
        Step::Tools(vec![("call-4", "probe", "{}")]),
        Step::Tools(vec![("call-4", "probe", "{}")]),
        Step::Answer("done"),
    ]);
    let tools = RecordingTools::new(RecordingTools::probes(), None);
    let mut agent = build_agent(
        tail,
        &client,
        &tools,
        Some(RecordingCheckpointer::new()),
        false,
        None,
    )
    .await;
    agent
        .resume_run(cursor, receipt, None, None, vec![evidence])
        .await
        .unwrap();
    let dispatched: Vec<_> = tools
        .dispatched()
        .into_iter()
        .map(|(_, key)| key.unwrap().round)
        .collect();
    assert_eq!(dispatched, [2, 4]);
    let results: Vec<_> = tool_results(agent.session())
        .into_iter()
        .filter(|result| result.tool_use_id == "call-4")
        .collect();
    assert_eq!(results.len(), 3);
    assert!(!results[0].is_error);
    assert!(results[1].text_content().contains("outcome_uncertain"));
    assert!(!results[2].is_error);
}

/// A released process record never named a round. An unrelated round's
/// result cannot retire it, including when that result becomes the next
/// restart point. A new run has its own evidence.
#[tokio::test]
async fn unscoped_custody_survives_compaction_and_an_intervening_restart() {
    let (tail, receipt, key) = compacted_whole_blob_tail().await;
    let old: crate::tool_process::InterruptedToolCall = serde_json::from_value(serde_json::json!({
        "entry_id": uuid::Uuid::new_v4(),
        "run_id": key.run_id,
        "tool_call_id": key.call_id,
        "spawner": { "kind": "shell_call" },
        "cessation": { "kind": "already_exited" },
        "settlement": { "settlement": "pending" }
    }))
    .unwrap();
    let mut restart = (tail, receipt);
    for previous_round in [1, 2] {
        let (session, previous) = restart;
        let cursor = cursor_of(&session).unwrap();
        assert_eq!(cursor.round, previous_round);
        assert!(matches!(cursor.resume_point, RunResumePoint::AwaitingModel));
        let mut script = vec![
            Step::Tools(vec![("call-4", "probe", "{}")]),
            Step::Tools(vec![("call-4", "probe2", "{}")]),
            Step::Answer("done"),
            Step::Tools(vec![("call-4", "probe", "{}")]),
            Step::Answer("new run"),
        ];
        if previous_round == 1 {
            script.insert(0, Step::Tools(vec![("other", "probe", "{}")]));
        }
        let client = ScriptedClient::new(script);
        let tools = RecordingTools::new(RecordingTools::probes(), None);
        let resumed = RecordingCheckpointer::new();
        let mut agent = build_agent(
            session,
            &client,
            &tools,
            Some(Arc::clone(&resumed)),
            false,
            None,
        )
        .await;
        agent
            .resume_run(cursor, previous, None, None, vec![old.clone()])
            .await
            .unwrap();
        let dispatched = tools.dispatched();
        assert_eq!(dispatched.len(), usize::from(previous_round == 1));
        assert!(dispatched.iter().all(|(id, _)| id == "other"));
        let results: Vec<_> = tool_results(agent.session())
            .into_iter()
            .filter(|result| result.tool_use_id == "call-4")
            .collect();
        assert_eq!(results.len(), 2);
        assert!(
            results
                .iter()
                .all(|result| result.text_content().contains("outcome_uncertain"))
        );

        // The second checkpoint records the intervening round's results.
        restart = resumed.commits().remove(1);
        agent.run("again".into()).await.unwrap();
        let last = tools.dispatched().pop().unwrap();
        assert_eq!(last.0, "call-4");
        assert_ne!(last.1.unwrap().run_id, key.run_id);
    }
}

/// A run stopped after its round's second commit resumes with its next model
/// call, from the transcript that commit wrote: no tool runs again.
#[tokio::test]
async fn a_run_resumed_after_its_second_commit_asks_the_model_next() {
    let client = ScriptedClient::new(vec![
        Step::Tools(vec![("call-1", "probe", "{}")]),
        Step::Hang,
    ]);
    let tools = RecordingTools::new(RecordingTools::probes(), None);
    let checkpointer = RecordingCheckpointer::new();
    let mut agent = build_agent(
        fresh_session(),
        &client,
        &tools,
        Some(Arc::clone(&checkpointer)),
        true,
        None,
    )
    .await;
    run_until_stopped(agent.run("start".into()), &client.hung).await;
    let (tail, receipt) = checkpointer.tail();
    let cursor = cursor_of(&tail).expect("the second commit wrote a cursor");
    assert!(matches!(cursor.resume_point, RunResumePoint::AwaitingModel));
    assert_eq!(cursor.round, 0);

    let client = ScriptedClient::new(vec![Step::Answer("done")]);
    let tools = RecordingTools::new(RecordingTools::probes(), None);
    let mut agent = build_agent(
        tail,
        &client,
        &tools,
        Some(RecordingCheckpointer::new()),
        false,
        None,
    )
    .await;
    let (tx, mut rx) = mpsc::channel(1024);
    let result = agent
        .resume_run_counted(cursor.clone(), receipt, Some(tx), None, Vec::new())
        .await
        .expect("the resumed run completes");
    assert_eq!(
        result.model_request_count, None,
        "transport entry before the crash has no durable witness"
    );
    assert_eq!(result.result.text, "done");
    assert!(tools.dispatched().is_empty(), "no tool runs again");
    assert_eq!(client.calls(), 1);
    let request = &client.requests()[0];
    assert!(
        request.iter().any(|message| matches!(
            message,
            Message::ToolResults { results, .. }
                if results.iter().any(|result| result.tool_use_id == "call-1")
        )),
        "the model sees the committed round's results"
    );
    let events = drain(&mut rx);
    assert!(
        matches!(
            events.first(),
            Some(AgentEvent::RunResumed {
                round: 0,
                resume_point: meerkat_core::RunResumePointKind::AwaitingModel,
                ..
            })
        ),
        "{events:?}"
    );
}

/// A run resumed from its durable run cursor resolves the session's
/// `reasoning_effort` level for the session's route as it is at the resume
/// and announces it on `run_resumed`. Its report counts the requests it
/// sends from the resume on: what the run sent before the restart is not
/// carried in the cursor.
#[tokio::test]
async fn a_resumed_run_reports_its_reasoning_effort_from_the_resume_on() {
    use meerkat_core::lifecycle::run_primitive::ProviderParamsOverride;
    use meerkat_core::model_profile::capabilities::EffortLevel;
    use meerkat_core::provider_matrix::SelfHostedBackendKind;

    let route = meerkat_core::ReasoningRouteObservation {
        backend: meerkat_core::ReasoningBackend::SelfHosted(SelfHostedBackendKind::SelfHosted),
        api: meerkat_core::ModelApi::ChatCompletions,
        account: meerkat_core::AccountLevelStatement::NotApplicable,
        operator_levels: Some(vec![EffortLevel::High]),
    };
    let build = |session: Session,
                 client: &Arc<ScriptedClient>,
                 tools: &Arc<RecordingTools>,
                 checkpointer: Arc<RecordingCheckpointer>,
                 content_turn: bool| {
        let mut builder = AgentBuilder::new()
            .resume_session(session)
            .with_turn_state_handle(Arc::new(
                crate::agent::test_turn_state_handle::TestTurnStateHandle::new(),
            ))
            .provider_params(ProviderParamsOverride {
                reasoning_effort: Some(EffortLevel::High),
                ..Default::default()
            })
            .with_checkpointer(checkpointer);
        if content_turn {
            builder = builder.with_runtime_execution_kind_for_test(
                meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn,
            );
        }
        builder.build_standalone(Arc::clone(client), Arc::clone(tools), Arc::new(NoopStore))
    };

    // Two requests before the stop: the first settles, the second hangs.
    let client = ScriptedClient::on_route(
        vec![Step::Tools(vec![("call-1", "probe", "{}")]), Step::Hang],
        Some(route.clone()),
    );
    let tools = RecordingTools::new(RecordingTools::probes(), None);
    let checkpointer = RecordingCheckpointer::new();
    let mut agent = build(
        fresh_session(),
        &client,
        &tools,
        Arc::clone(&checkpointer),
        true,
    )
    .await;
    run_until_stopped(agent.run("start".into()), &client.hung).await;
    let (tail, receipt) = checkpointer.tail();
    let cursor = cursor_of(&tail).expect("the second commit wrote a cursor");

    let client = ScriptedClient::on_route(vec![Step::Answer("done")], Some(route.clone()));
    let tools = RecordingTools::new(RecordingTools::probes(), None);
    let mut agent = build(tail, &client, &tools, RecordingCheckpointer::new(), false).await;
    let (tx, mut rx) = mpsc::channel(1024);
    let result = agent
        .resume_run(cursor, receipt, Some(tx), None, Vec::new())
        .await
        .expect("the resumed run completes");
    assert_eq!(client.calls(), 1);

    let events = drain(&mut rx);
    let Some(AgentEvent::RunResumed {
        reasoning_effort: Some(resumed_with),
        ..
    }) = events.first()
    else {
        panic!("the resumed run opens with RunResumed and its resolution: {events:?}")
    };
    assert_eq!(resumed_with.requested, EffortLevel::High);
    assert_eq!(resumed_with.level, EffortLevel::High);
    assert_eq!(resumed_with.route, route.route());
    assert_eq!(
        resumed_with.decided_by,
        meerkat_core::ReasoningEffortDecidedBy::Request
    );

    let report = result
        .reasoning_effort
        .expect("the resumed run reports its level");
    assert_eq!(report.requested, EffortLevel::High);
    assert_eq!(report.sent.len(), 1);
    assert_eq!(
        report.sent[0].requests, 1,
        "the report counts the requests sent from the resume on"
    );
}

/// A staged call whose process custody shows that its process may have run
/// before the restart is not dispatched again: it gets an outcome-uncertain
/// result. A call whose process never started runs again.
#[tokio::test]
async fn a_resumed_round_answers_a_call_whose_process_may_have_run_as_interrupted() {
    let stopped = stop_inside_first_round(
        vec![("call-1", "probe", "{}"), ("call-2", "probe2", "{}")],
        RecordingTools::probes(),
        "probe",
    )
    .await;
    let evidence = |call: &str, cessation| crate::tool_process::InterruptedToolCall {
        entry_id: uuid::Uuid::new_v4(),
        run_id: stopped.cursor.run_id.clone(),
        tool_call_id: Some(call.to_string()),
        tool_round: None,
        spawner: crate::tool_process::ToolProcessSpawner::ShellCall,
        cessation,
        settlement: crate::tool_process::InterruptedToolSettlement::Pending,
    };
    let interrupted = vec![
        evidence(
            "call-1",
            crate::tool_process::ToolProcessCessation::KilledByRecovery { members: 1 },
        ),
        // A later reservation of the same unscoped id cannot disprove
        // the earlier process that recovery actually stopped.
        evidence(
            "call-1",
            crate::tool_process::ToolProcessCessation::NeverStarted,
        ),
        evidence(
            "call-2",
            crate::tool_process::ToolProcessCessation::NeverStarted,
        ),
    ];

    let client = ScriptedClient::new(vec![Step::Answer("done")]);
    let tools = RecordingTools::new(RecordingTools::probes(), None);
    let mut agent = build_agent(
        stopped.tail.clone(),
        &client,
        &tools,
        Some(RecordingCheckpointer::new()),
        false,
        None,
    )
    .await;
    agent
        .resume_run(
            stopped.cursor.clone(),
            stopped.receipt.clone(),
            None,
            None,
            interrupted,
        )
        .await
        .expect("the resumed run completes");

    let dispatched = tools.dispatched();
    assert_eq!(
        dispatched
            .iter()
            .map(|(id, _)| id.as_str())
            .collect::<Vec<_>>(),
        vec!["call-2"],
        "only the call whose process never started runs again"
    );
    let results = tool_results(agent.session());
    let interrupted = results
        .iter()
        .find(|result| result.tool_use_id == "call-1")
        .expect("the interrupted call has a result");
    assert!(interrupted.is_error);
    assert!(
        interrupted.text_content().contains("outcome_uncertain"),
        "{}",
        interrupted.text_content()
    );
    assert!(
        results
            .iter()
            .any(|result| result.tool_use_id == "call-2" && !result.is_error)
    );
}

/// A staged call to one of Core's comms tools that sends to another agent is
/// not sent again after a restart: whether it was delivered is unknown.
#[tokio::test]
async fn a_resumed_round_does_not_send_a_comms_message_again() {
    let comms = ToolDef::new(
        "send",
        "sends to a peer",
        serde_json::json!({ "type": "object" }),
    )
    .with_provenance(crate::ToolProvenance::new(
        crate::ToolSourceKind::Comms,
        "comms",
    ));
    let mut tool_defs = RecordingTools::probes();
    tool_defs.push(comms);
    let stopped = stop_inside_first_round(
        vec![("call-1", "send", r#"{"to":"peer"}"#)],
        tool_defs.clone(),
        "send",
    )
    .await;

    let client = ScriptedClient::new(vec![Step::Answer("done")]);
    let tools = RecordingTools::new(tool_defs, None);
    let mut agent = build_agent(
        stopped.tail.clone(),
        &client,
        &tools,
        Some(RecordingCheckpointer::new()),
        false,
        None,
    )
    .await;
    agent
        .resume_run(
            stopped.cursor.clone(),
            stopped.receipt.clone(),
            None,
            None,
            Vec::new(),
        )
        .await
        .expect("the resumed run completes");

    assert!(
        tools.dispatched().is_empty(),
        "the message is not sent again"
    );
    let results = tool_results(agent.session());
    assert_eq!(results.len(), 1);
    assert!(results[0].is_error);
    assert!(results[0].text_content().contains("outcome_uncertain"));
}

/// A resumed call that admission refuses now (here its tool is gone after
/// the restart) may have taken effect before it: its result says the
/// outcome is unknown and carries the refusal, instead of reading as a call
/// that never ran.
#[tokio::test]
async fn a_resumed_call_refused_at_admission_answers_outcome_unknown() {
    let stopped = stop_inside_first_round(
        vec![("call-1", "probe", "{}")],
        RecordingTools::probes(),
        "probe",
    )
    .await;

    let client = ScriptedClient::new(vec![Step::Answer("done")]);
    let without_probe = vec![ToolDef::new(
        "probe2",
        "returns",
        serde_json::json!({ "type": "object" }),
    )];
    let tools = RecordingTools::new(without_probe, None);
    let mut agent = build_agent(
        stopped.tail.clone(),
        &client,
        &tools,
        Some(RecordingCheckpointer::new()),
        false,
        None,
    )
    .await;
    agent
        .resume_run(
            stopped.cursor.clone(),
            stopped.receipt.clone(),
            None,
            None,
            Vec::new(),
        )
        .await
        .expect("the resumed run completes");

    assert!(tools.dispatched().is_empty());
    let results = tool_results(agent.session());
    assert_eq!(results.len(), 1);
    assert!(results[0].is_error);
    let text = results[0].text_content();
    assert!(text.contains("outcome_uncertain"), "{text}");
    assert!(text.contains("refused"), "{text}");
}

/// A first commit the checkpointer does not make durable (no receipt) fails
/// the round before any of its tools runs.
#[tokio::test]
async fn a_first_commit_without_a_receipt_runs_no_tool() {
    let client = ScriptedClient::new(vec![Step::Tools(vec![("call-1", "probe", "{}")])]);
    let tools = RecordingTools::new(RecordingTools::probes(), None);
    let checkpointer = RecordingCheckpointer::without_receipts();
    let mut agent = build_agent(
        fresh_session(),
        &client,
        &tools,
        Some(Arc::clone(&checkpointer)),
        true,
        None,
    )
    .await;

    let error = agent
        .run("start".into())
        .await
        .expect_err("the round fails at its first commit");
    assert!(
        error.to_string().contains("made nothing durable"),
        "{error}"
    );
    assert!(tools.dispatched().is_empty(), "no tool of the round runs");
    assert_eq!(checkpointer.calls.load(Ordering::SeqCst), 1);
}

/// A writer past its self-fence window dispatches nothing: no model call
/// when the window closed before the run, and no tool when it closed right
/// after a round's first commit. The run stops with the teardown-required
/// failure and writes nothing more.
#[tokio::test]
async fn a_writer_past_its_fence_window_dispatches_nothing() {
    let client = ScriptedClient::new(vec![Step::Answer("done")]);
    let tools = RecordingTools::new(RecordingTools::probes(), None);
    let checkpointer = RecordingCheckpointer::with(true, true, false);
    let mut agent = build_agent(
        fresh_session(),
        &client,
        &tools,
        Some(Arc::clone(&checkpointer)),
        true,
        None,
    )
    .await;
    let error = agent
        .run("start".into())
        .await
        .expect_err("a fenced writer calls no model");
    assert!(error.requires_session_teardown(), "{error}");
    assert_eq!(client.calls(), 0);

    let client = ScriptedClient::new(vec![Step::Tools(vec![("call-1", "probe", "{}")])]);
    let tools = RecordingTools::new(RecordingTools::probes(), None);
    let checkpointer = RecordingCheckpointer::with(true, false, true);
    let mut agent = build_agent(
        fresh_session(),
        &client,
        &tools,
        Some(Arc::clone(&checkpointer)),
        true,
        None,
    )
    .await;
    let error = agent
        .run("start".into())
        .await
        .expect_err("a writer fenced after the first commit runs no tool");
    assert!(error.requires_session_teardown(), "{error}");
    assert!(tools.dispatched().is_empty(), "no tool of the round runs");
    assert_eq!(
        checkpointer.commits().len(),
        1,
        "only the round's first commit was written; the fenced run writes nothing more"
    );
}

/// A writer whose self-fence window closes while a round's calls run starts
/// no further call. With one call at a time, the round's second call asks
/// the fence after the first started, is refused, and never runs. The round
/// fails before its second commit with the teardown-required failure, the
/// run writes nothing more, and its first commit, cursor included, stays the
/// resume point.
#[tokio::test]
async fn a_call_after_the_fence_closes_never_starts() {
    let client = ScriptedClient::new(vec![Step::Tools(vec![
        ("call-1", "probe", "{}"),
        ("call-2", "probe2", "{}"),
    ])]);
    let tools = RecordingTools::new(RecordingTools::probes(), None);
    let checkpointer = RecordingCheckpointer::new();
    tools.close_fence_when_a_call_starts(Arc::clone(&checkpointer));
    let mut agent = AgentBuilder::new()
        .resume_session(fresh_session())
        .with_turn_state_handle(Arc::new(
            crate::agent::test_turn_state_handle::TestTurnStateHandle::new(),
        ))
        .with_runtime_execution_kind_for_test(
            meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn,
        )
        // The builder takes the trait object; the row keeps the concrete
        // handle for its own assertions.
        .with_checkpointer(Arc::clone(&checkpointer) as Arc<dyn SessionCheckpointer>)
        .with_tools_config(meerkat_core::ToolsConfig {
            max_concurrent: 1,
            ..meerkat_core::ToolsConfig::default()
        })
        .build_standalone(Arc::clone(&client), Arc::clone(&tools), Arc::new(NoopStore))
        .await;

    let error = agent
        .run("start".into())
        .await
        .expect_err("the fence refusal fails the round");
    assert!(error.requires_session_teardown(), "{error}");
    let dispatched = tools.dispatched();
    assert_eq!(
        dispatched
            .iter()
            .map(|(id, _)| id.as_str())
            .collect::<Vec<_>>(),
        vec!["call-1"],
        "the first call started before the window closed; the second never ran"
    );
    let commits = checkpointer.commits();
    assert_eq!(
        commits.len(),
        1,
        "only the round's first commit: no second commit and no closing write"
    );
    let cursor = cursor_of(&commits[0].0).expect("the first commit keeps its cursor");
    assert!(matches!(
        cursor.resume_point,
        RunResumePoint::ToolsPending { .. }
    ));
    assert!(
        tool_results(agent.session()).is_empty(),
        "no result of the round reached the transcript"
    );
    assert!(cursor_of(agent.session()).is_none(), "no cursor stays live");
    assert_eq!(
        agent.tool_dispatch_context.round(),
        None,
        "the failed round no longer names its round for the next dispatch"
    );
}

/// A checkpointer whose writer's fence reads closed at once and is restored
/// by the wait, as a host store writer that a timed-out renew stopped and
/// whose re-acquire then succeeds: its check without a wait refuses, and its
/// waiting check yields once and allows. It counts the waits.
struct RestoredFenceCheckpointer {
    inner: Arc<RecordingCheckpointer>,
    waits: AtomicUsize,
}

#[async_trait]
impl SessionCheckpointer for RestoredFenceCheckpointer {
    async fn checkpoint_run(
        &self,
        session: &mut Session,
        run_id: &RunId,
        previous: Option<&RunCheckpointReceipt>,
    ) -> Result<Option<RunCheckpointReceipt>, AgentError> {
        self.inner.checkpoint_run(session, run_id, previous).await
    }

    fn dispatch_fence_check(&self) -> Result<(), AgentError> {
        Err(AgentError::session_durable_projection_authority_unknown(
            "the writer stopped; only its re-acquire restores the fence",
        ))
    }

    async fn dispatch_fence_ready(
        &self,
        _suspendable_run: Option<&RunId>,
    ) -> Result<(), AgentError> {
        self.waits.fetch_add(1, Ordering::SeqCst);
        tokio::task::yield_now().await;
        Ok(())
    }
}

/// Every dispatch of a run awaits the checkpointer's waiting fence, never
/// its check without a wait: a fence that reads closed at once but is
/// restored by the wait lets the run make both model calls and start both
/// calls of its round, one at a time, and the run completes. The run asks
/// the fence before each model call (2), once after the round's first
/// commit (1), and before each call starts (2).
#[tokio::test]
async fn every_dispatch_awaits_the_waiting_fence() {
    let client = ScriptedClient::new(vec![
        Step::Tools(vec![("call-1", "probe", "{}"), ("call-2", "probe2", "{}")]),
        Step::Answer("done"),
    ]);
    let tools = RecordingTools::new(RecordingTools::probes(), None);
    let checkpointer = Arc::new(RestoredFenceCheckpointer {
        inner: RecordingCheckpointer::new(),
        waits: AtomicUsize::new(0),
    });
    let mut agent = AgentBuilder::new()
        .resume_session(fresh_session())
        .with_turn_state_handle(Arc::new(
            crate::agent::test_turn_state_handle::TestTurnStateHandle::new(),
        ))
        .with_runtime_execution_kind_for_test(
            meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn,
        )
        .with_checkpointer(Arc::clone(&checkpointer) as Arc<dyn SessionCheckpointer>)
        .with_tools_config(meerkat_core::ToolsConfig {
            max_concurrent: 1,
            ..meerkat_core::ToolsConfig::default()
        })
        .build_standalone(Arc::clone(&client), Arc::clone(&tools), Arc::new(NoopStore))
        .await;

    agent
        .run("start".into())
        .await
        .expect("the restored fence admits every dispatch");
    assert_eq!(client.calls(), 2, "both model calls were made");
    assert_eq!(
        tools
            .dispatched()
            .iter()
            .map(|(id, _)| id.as_str())
            .collect::<Vec<_>>(),
        vec!["call-1", "call-2"],
        "both calls of the round started"
    );
    assert_eq!(
        checkpointer.waits.load(Ordering::SeqCst),
        5,
        "the fence was awaited before each model call, after the round's first commit and before each call"
    );
}

/// A checkpointer whose fence lets the run's model call and its round's
/// post-commit check through, then answers the round's two per-call checks
/// out of order: the first refuses after a short wait, the second allows
/// after a longer one, so both are waiting when the refusal comes in. It
/// counts the waits.
struct SplitFenceCheckpointer {
    inner: Arc<RecordingCheckpointer>,
    waits: AtomicUsize,
}

#[async_trait]
impl SessionCheckpointer for SplitFenceCheckpointer {
    async fn checkpoint_run(
        &self,
        session: &mut Session,
        run_id: &RunId,
        previous: Option<&RunCheckpointReceipt>,
    ) -> Result<Option<RunCheckpointReceipt>, AgentError> {
        self.inner.checkpoint_run(session, run_id, previous).await
    }

    async fn dispatch_fence_ready(
        &self,
        _suspendable_run: Option<&RunId>,
    ) -> Result<(), AgentError> {
        match self.waits.fetch_add(1, Ordering::SeqCst) {
            // The model call and the round's post-commit check.
            0 | 1 => Ok(()),
            // The first call's check refuses after a short wait.
            2 => {
                for _ in 0..2 {
                    tokio::task::yield_now().await;
                }
                Err(AgentError::session_durable_projection_authority_unknown(
                    "the writer's fence window closed",
                ))
            }
            // The other call's check allows, but only after that refusal.
            _ => {
                for _ in 0..20 {
                    tokio::task::yield_now().await;
                }
                Ok(())
            }
        }
    }
}

/// A refusal that comes in while another call of the round waits at the
/// fence stops that call too, although its own wait then allows: each call
/// checks the round's refusal again after its wait. With two calls at once,
/// the first call's check refuses while the second's still waits; the second
/// call never starts, and the round fails with the refusal.
#[tokio::test]
async fn a_refusal_while_another_call_waits_stops_that_call_too() {
    let client = ScriptedClient::new(vec![Step::Tools(vec![
        ("call-1", "probe", "{}"),
        ("call-2", "probe2", "{}"),
    ])]);
    let tools = RecordingTools::new(RecordingTools::probes(), None);
    let checkpointer = Arc::new(SplitFenceCheckpointer {
        inner: RecordingCheckpointer::new(),
        waits: AtomicUsize::new(0),
    });
    let mut agent = AgentBuilder::new()
        .resume_session(fresh_session())
        .with_turn_state_handle(Arc::new(
            crate::agent::test_turn_state_handle::TestTurnStateHandle::new(),
        ))
        .with_runtime_execution_kind_for_test(
            meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn,
        )
        .with_checkpointer(Arc::clone(&checkpointer) as Arc<dyn SessionCheckpointer>)
        .with_tools_config(meerkat_core::ToolsConfig {
            max_concurrent: 2,
            ..meerkat_core::ToolsConfig::default()
        })
        .build_standalone(Arc::clone(&client), Arc::clone(&tools), Arc::new(NoopStore))
        .await;

    let error = agent
        .run("start".into())
        .await
        .expect_err("the refusal fails the round");
    assert!(error.requires_session_teardown(), "{error}");
    assert!(
        tools.dispatched().is_empty(),
        "neither call started: the refused one, nor the one whose wait allowed after the refusal"
    );
    assert_eq!(
        checkpointer.waits.load(Ordering::SeqCst),
        4,
        "both calls waited at the fence: the model call, the post-commit check and two calls"
    );
}

/// No round outlives its run. A run whose round fails (here its first
/// commit returns no receipt) leaves no round bound, and a call the host
/// dispatches next carries no dedupe key, even under the failed round's call
/// id and arguments: tool call ids repeat across turns, and a host that
/// deduplicates on the key must never answer a new call with an old result.
/// Dropping a run's future closes its dispatch context, round included, and
/// a host call carries no key even while a round is bound.
#[tokio::test]
async fn a_host_call_after_a_failed_round_carries_no_key() {
    let client = ScriptedClient::new(vec![Step::Tools(vec![("call-1", "probe", "{}")])]);
    let tools = RecordingTools::new(RecordingTools::probes(), None);
    let mut agent = build_agent(
        fresh_session(),
        &client,
        &tools,
        Some(RecordingCheckpointer::without_receipts()),
        true,
        None,
    )
    .await;
    agent
        .run("start".into())
        .await
        .expect_err("the round fails at its first commit");
    assert!(tools.dispatched().is_empty(), "no tool of the round ran");
    assert_eq!(
        agent.tool_dispatch_context.round(),
        None,
        "the failed round is not bound after the run"
    );
    agent
        .dispatch_external_tool_call(meerkat_core::ToolCall::new(
            "call-1".into(),
            "probe".into(),
            serde_json::json!({}),
        ))
        .await
        .expect("the host call dispatches");
    assert_eq!(
        tools.dispatched(),
        vec![("call-1".to_string(), None)],
        "the host call carries no key"
    );

    let client = ScriptedClient::new(vec![Step::Tools(vec![("call-1", "probe", "{}")])]);
    let tools = RecordingTools::new(RecordingTools::probes(), Some("probe"));
    let mut agent = build_agent(
        fresh_session(),
        &client,
        &tools,
        Some(RecordingCheckpointer::new()),
        true,
        None,
    )
    .await;
    run_until_stopped(agent.run("start".into()), &tools.entered).await;
    let round_key = tools.dispatched()[0]
        .1
        .clone()
        .expect("the round's own call carries its key");
    assert_eq!(round_key.round, 0);
    assert_eq!(
        agent.tool_dispatch_context.round(),
        None,
        "dropping the run future closed its dispatch context"
    );
    // The host call path drops the round itself: bind the dropped run's
    // identity and round as its loop had them, so the call could carry a key.
    agent
        .tool_dispatch_context
        .bind_run_id(round_key.run_id.clone());
    agent
        .tool_dispatch_context
        .bind_round(0, ToolCallSubmissionVersion::RoundV1, None);
    agent
        .dispatch_external_tool_call(meerkat_core::ToolCall::new(
            "call-1".into(),
            "probe2".into(),
            serde_json::json!({}),
        ))
        .await
        .expect("the host call dispatches");
    assert_eq!(
        tools.dispatched()[1],
        ("call-1".to_string(), None),
        "a host call carries no key while a round is bound"
    );
    let _ = agent.cancel_dropped_run();
    assert_eq!(agent.tool_dispatch_context.round(), None);
}

/// A run that ends without an end-of-run save (here at its turn cap, right
/// after a round's second commit) closes its cursor with one more
/// checkpoint, so its boundary never commits a cursor.
#[tokio::test]
async fn a_run_capped_after_a_round_closes_its_cursor() {
    let client = ScriptedClient::new(vec![Step::Tools(vec![("call-1", "probe", "{}")])]);
    let tools = RecordingTools::new(RecordingTools::probes(), None);
    let checkpointer = RecordingCheckpointer::new();
    let mut agent = build_agent(
        fresh_session(),
        &client,
        &tools,
        Some(Arc::clone(&checkpointer)),
        true,
        Some(1),
    )
    .await;

    let _ = agent.run("start".into()).await;
    let commits = checkpointer.commits();
    assert_eq!(
        commits.len(),
        3,
        "two round commits, then the closing write"
    );
    let (closing, _) = commits.last().unwrap();
    assert!(
        cursor_of(closing).is_none(),
        "the closing write has no cursor"
    );
    assert!(matches!(
        closing.messages().last(),
        Some(Message::ToolResults { .. })
    ));
}

/// A run interrupted between the first and second commits of its first
/// round keeps the first commit as its latest checkpoint, cursor included,
/// for recovery; its live session keeps no cursor, so no later save of it
/// commits one, and the dispatch context no longer names the round.
#[tokio::test]
async fn an_interrupted_run_keeps_its_commit_and_leaves_no_live_cursor() {
    let client = ScriptedClient::new(vec![Step::Tools(vec![("call-1", "probe", "{}")])]);
    let tools = RecordingTools::new(RecordingTools::probes(), Some("probe"));
    let checkpointer = RecordingCheckpointer::new();
    let mut agent = build_agent(
        fresh_session(),
        &client,
        &tools,
        Some(Arc::clone(&checkpointer)),
        true,
        None,
    )
    .await;
    run_until_stopped(agent.run("start".into()), &tools.entered).await;
    assert!(
        cursor_of(agent.session()).is_some(),
        "the dropped run left its cursor live"
    );

    let _ = agent.cancel_dropped_run();

    let commits = checkpointer.commits();
    assert_eq!(commits.len(), 1, "only the round's first commit");
    let cursor = cursor_of(&commits[0].0).expect("the durable commit keeps its cursor");
    assert!(matches!(
        cursor.resume_point,
        RunResumePoint::ToolsPending { .. }
    ));
    assert!(cursor_of(agent.session()).is_none(), "no cursor stays live");
}

/// A run cancelled at a boundary ends for good: its exit writes the closing
/// checkpoint without the cursor, so no committed boundary claims an open
/// round.
#[tokio::test]
async fn a_run_cancelled_at_a_boundary_closes_its_cursor() {
    let client = ScriptedClient::new(vec![
        Step::Tools(vec![("call-1", "probe", "{}")]),
        Step::Answer("never asked"),
    ]);
    let tools = RecordingTools::new(RecordingTools::probes(), None);
    let checkpointer = RecordingCheckpointer::new();
    let mut agent = build_agent(
        fresh_session(),
        &client,
        &tools,
        Some(Arc::clone(&checkpointer)),
        true,
        None,
    )
    .await;
    tools.cancel_at_next_boundary(agent.cancel_after_boundary_handle());

    let error = agent
        .run("start".into())
        .await
        .expect_err("the run stops at its next boundary");
    assert!(
        matches!(error.primary_error(), AgentError::Cancelled),
        "{error}"
    );
    assert_eq!(client.calls(), 1, "no model call after the cancel");
    let commits = checkpointer.commits();
    assert_eq!(
        commits.len(),
        3,
        "both round commits, then the closing write"
    );
    let (last, _) = commits.last().unwrap();
    assert!(
        cursor_of(last).is_none(),
        "a cancelled run claims no open round"
    );
    assert!(cursor_of(agent.session()).is_none());
}

/// A run the host suspends (it drains and requeues its work) is dropped at
/// its next await point and realizes nothing: no terminal, no write. Its
/// last round commit, cursor included, stays its resume point; the live
/// session keeps no cursor; and the suspended run comes back as resumable,
/// with its id, for the session layer's typed outcome.
#[tokio::test]
async fn a_suspended_run_keeps_its_last_round_commit_and_realizes_nothing() {
    let client = ScriptedClient::new(vec![Step::Tools(vec![("call-1", "probe", "{}")])]);
    let tools = RecordingTools::new(RecordingTools::probes(), Some("probe"));
    let checkpointer = RecordingCheckpointer::new();
    let mut agent = build_agent(
        fresh_session(),
        &client,
        &tools,
        Some(Arc::clone(&checkpointer)),
        true,
        None,
    )
    .await;
    run_until_stopped(agent.run("start".into()), &tools.entered).await;

    let suspension = agent
        .suspend_dropped_run()
        .expect("the suspended run had started");
    let meerkat_core::DroppedRunSuspension::Resumable { run_id: suspended } = suspension else {
        panic!("a run stopped inside a round resumes there: {suspension:?}");
    };

    let commits = checkpointer.commits();
    assert_eq!(
        commits.len(),
        1,
        "nothing written after the round's first commit"
    );
    let cursor = cursor_of(&commits[0].0).expect("the resume point keeps its cursor");
    assert_eq!(cursor.run_id, suspended);
    assert!(matches!(
        cursor.resume_point,
        RunResumePoint::ToolsPending { .. }
    ));
    assert!(cursor_of(agent.session()).is_none(), "no cursor stays live");
    assert!(
        agent.suspend_dropped_run().is_none(),
        "the agent holds no run after the suspension"
    );
}

/// A run whose future the host drops after its end-of-run save landed has
/// nothing left to resume: its latest checkpoint holds its answer and no
/// cursor. The agent reports it past its final save, so the stop runs none
/// of its inputs again, and leaves it to the caller's cancellation, which
/// gives the session's stream the run's terminal it was still owed.
#[tokio::test]
async fn a_run_suspended_after_its_final_save_reports_it() {
    let client = ScriptedClient::new(vec![
        Step::Tools(vec![("call-1", "probe", "{}")]),
        Step::Answer("done"),
    ]);
    let tools = RecordingTools::new(RecordingTools::probes(), None);
    let checkpointer = RecordingCheckpointer::new();
    let mut agent = build_agent(
        fresh_session(),
        &client,
        &tools,
        Some(Arc::clone(&checkpointer)),
        true,
        None,
    )
    .await;
    let final_save_landed = || {
        checkpointer
            .commits()
            .last()
            .is_some_and(|(session, _)| cursor_of(session).is_none())
    };
    // A one-event channel, drained one event at a time: each poll of the
    // run publishes one event and then waits at its next, so the run is
    // dropped at the first event it publishes after its final save (its
    // `RunCompleted`).
    let (tx, mut rx) = mpsc::channel(1);
    {
        let run = agent.run_with_events("start".into(), tx);
        tokio::pin!(run);
        loop {
            tokio::select! {
                biased;
                _ = &mut run => panic!("the run ended before it was dropped"),
                event = rx.recv() => {
                    assert!(event.is_some(), "the run holds the sender");
                    if final_save_landed() {
                        break;
                    }
                }
            }
        }
    }

    let suspension = agent
        .suspend_dropped_run()
        .expect("the suspended run had started");
    let meerkat_core::DroppedRunSuspension::PastFinalSave { run_id } = suspension else {
        panic!("the run's final save had landed: {suspension:?}");
    };
    let commits = checkpointer.commits();
    assert_eq!(
        commits.len(),
        3,
        "two round commits, then the end-of-run save"
    );
    let (tail, _) = commits.last().unwrap();
    assert!(cursor_of(tail).is_none(), "the final save has no cursor");
    assert!(
        assistant_rows(tail).iter().any(|assistant| assistant
            .blocks
            .iter()
            .any(|block| matches!(block, AssistantBlock::Text { text, .. } if text == "done"))),
        "the final save holds the run's answer"
    );
    let (first, _) = &commits[0];
    assert_eq!(
        cursor_of(first)
            .expect("a round commit carries the cursor")
            .run_id,
        run_id
    );
    assert!(cursor_of(agent.session()).is_none());

    let owed = agent.cancel_dropped_run();
    assert!(
        matches!(owed, Some(AgentEvent::RunFailed { .. })),
        "the stream is still owed the run's terminal: {owed:?}"
    );
    assert!(
        agent.suspend_dropped_run().is_none(),
        "the cancellation ended the run"
    );
}

/// A run that takes no round commits has no resume point, so a stop that
/// keeps the session's work cannot suspend it: the agent reports it not
/// resumable and leaves its state for the caller's cancellation. That holds
/// for an agent without a session checkpointer and for a live bridge run,
/// which commits nothing although its session is durable.
#[tokio::test]
async fn a_run_without_round_commits_is_not_resumable() {
    for live_bridge in [false, true] {
        let client = ScriptedClient::new(vec![Step::Tools(vec![("call-1", "probe", "{}")])]);
        let tools = RecordingTools::new(RecordingTools::probes(), Some("probe"));
        let checkpointer = RecordingCheckpointer::new();
        let mut agent = build_agent(
            fresh_session(),
            &client,
            &tools,
            live_bridge.then(|| Arc::clone(&checkpointer)),
            true,
            None,
        )
        .await;
        if live_bridge {
            // As the live bridge operation installs it: a run that commits
            // nothing, over the bridge's frozen tool surface.
            agent.noncommitting_live_bridge_run = true;
            agent.live_bridge_tool_defs = Some(tools.tools());
        }
        run_until_stopped(agent.run("start".into()), &tools.entered).await;

        let suspension = agent
            .suspend_dropped_run()
            .expect("the dropped run had started");
        let meerkat_core::DroppedRunSuspension::NotResumable { run_id } = suspension else {
            panic!("a run without round commits has no resume point: {suspension:?}");
        };
        let key = tools.dispatched()[0]
            .1
            .clone()
            .expect("the round's call carries its key");
        assert_eq!(key.run_id, run_id, "live bridge: {live_bridge}");
        assert!(
            checkpointer.commits().is_empty(),
            "nothing durable names the run's progress"
        );
        assert_eq!(
            agent.tool_dispatch_context.round(),
            None,
            "dropping the run future closed its dispatch context"
        );
        let again = agent.suspend_dropped_run();
        assert!(
            matches!(
                &again,
                Some(meerkat_core::DroppedRunSuspension::NotResumable { run_id: kept })
                    if *kept == run_id
            ),
            "the run's state is left for the caller's cancellation: {again:?}"
        );

        let _ = agent.cancel_dropped_run();
        assert_eq!(agent.tool_dispatch_context.round(), None);
        assert!(
            agent.suspend_dropped_run().is_none(),
            "the cancellation ended the run"
        );
    }
}

/// A run that re-based before its restart still says so after it: the
/// resumed run restores the flag from its cursor, and every later commit's
/// cursor carries it, although the run does not re-base again. A restart
/// therefore never forgets that the run's inputs are in the committed
/// history.
#[tokio::test]
async fn a_resumed_run_keeps_the_rebased_flag_its_cursor_carried() {
    let mut stopped = stop_inside_first_round(
        vec![("call-1", "probe", "{}")],
        RecordingTools::probes(),
        "probe",
    )
    .await;
    assert!(!stopped.cursor.rebased, "the run had not re-based");
    stopped.cursor.rebased = true;
    stopped
        .tail
        .set_run_cursor(&stopped.cursor)
        .expect("the cursor records");

    let client = ScriptedClient::new(vec![Step::Answer("done")]);
    let tools = RecordingTools::new(RecordingTools::probes(), None);
    let checkpointer = RecordingCheckpointer::new();
    let mut agent = build_agent(
        stopped.tail.clone(),
        &client,
        &tools,
        Some(Arc::clone(&checkpointer)),
        false,
        None,
    )
    .await;
    agent
        .resume_run(
            stopped.cursor.clone(),
            stopped.receipt.clone(),
            None,
            None,
            Vec::new(),
        )
        .await
        .expect("the resumed run completes");

    let commits = checkpointer.commits();
    assert_eq!(
        commits.len(),
        2,
        "the resumed round's second commit, then the end-of-run save"
    );
    let cursor = cursor_of(&commits[0].0).expect("a round commit carries the cursor");
    assert!(matches!(cursor.resume_point, RunResumePoint::AwaitingModel));
    assert!(cursor.rebased, "the restored flag rides every later cursor");
    assert!(
        cursor_of(&commits[1].0).is_none(),
        "the end-of-run save has no cursor"
    );
}

/// The cursor lists the inputs the session layer staged for the run; a run
/// nobody staged inputs for (a direct run) lists none.
#[tokio::test]
async fn the_cursor_binds_the_runs_start_inputs() {
    for staged in [
        vec![
            meerkat_core::lifecycle::InputId::new(),
            meerkat_core::lifecycle::InputId::new(),
        ],
        Vec::new(),
    ] {
        let client = ScriptedClient::new(vec![
            Step::Tools(vec![("call-1", "probe", "{}")]),
            Step::Answer("done"),
        ]);
        let tools = RecordingTools::new(RecordingTools::probes(), None);
        let checkpointer = RecordingCheckpointer::new();
        let mut agent = build_agent(
            fresh_session(),
            &client,
            &tools,
            Some(Arc::clone(&checkpointer)),
            true,
            None,
        )
        .await;
        agent.set_run_start_input_ids(staged.clone());
        agent.run("start".into()).await.expect("the run completes");
        let (first, _) = &checkpointer.commits()[0];
        assert_eq!(
            cursor_of(first).expect("first commit").bound_input_ids,
            staged
        );
    }
}

/// One input's durable boundary delivery: a single notice row.
fn joined_delivery(
    detail: &str,
) -> (
    meerkat_core::lifecycle::InputId,
    meerkat_core::lifecycle::DurableTurnBoundaryAppends,
) {
    let input_id = meerkat_core::lifecycle::InputId::new();
    let appends = meerkat_core::lifecycle::DurableTurnBoundaryAppends::try_new(
        input_id.clone(),
        vec![meerkat_core::lifecycle::ConversationAppend {
            runtime_source: None,
            role: meerkat_core::lifecycle::ConversationAppendRole::SystemNotice,
            content: meerkat_core::lifecycle::CoreRenderable::SystemNotice {
                kind: meerkat_core::types::SystemNoticeKind::Generic,
                body: Some(detail.to_string()),
                blocks: Vec::new(),
            },
            identity: None,
        }],
        None,
    )
    .expect("an eligible durable notice");
    (input_id, appends)
}

/// The cursor also lists every input a boundary joined to the run. Two
/// durable deliveries are published at the run's post-tool boundary, one
/// claim carrying both. The round commits made before that boundary list the
/// start inputs only; the next round commit, and every later one, lists the
/// start inputs and then the two joined inputs, in the order the runner
/// applied them. A resumable run's cursor is what recovery reads to keep an
/// input bound to the run, so a joined input missing from it would be
/// delivered again after a restart.
#[tokio::test]
async fn the_cursor_binds_the_inputs_a_boundary_joined_after_the_start_inputs() {
    let staged = vec![
        meerkat_core::lifecycle::InputId::new(),
        meerkat_core::lifecycle::InputId::new(),
    ];
    let client = ScriptedClient::new(vec![
        Step::Tools(vec![("call-1", "probe", "{}")]),
        Step::Tools(vec![("call-2", "probe", "{}")]),
        Step::Answer("done"),
    ]);
    let tools = RecordingTools::new(RecordingTools::probes(), None);
    let release = tools.hold_first_call();
    let checkpointer = RecordingCheckpointer::new();
    let mut agent = build_agent(
        fresh_session(),
        &client,
        &tools,
        Some(Arc::clone(&checkpointer)),
        true,
        None,
    )
    .await;
    agent.set_run_start_input_ids(staged.clone());
    let state = agent.transient_turn_context_state();
    let run = tokio::spawn(async move { agent.run("start".into()).await });

    // The first round's tool runs: its post-tool boundary is open.
    tokio::time::timeout(std::time::Duration::from_secs(5), tools.entered.notified())
        .await
        .expect("the first round's tool starts");
    let run_id = state.active_run_for_test().expect("the run owns the actor");
    let (first_id, first) = joined_delivery("joined first");
    let (second_id, second) = joined_delivery("joined second");
    let prepare_state = state.clone();
    let prepare = tokio::spawn(async move {
        prepare_state
            .prepare_active_turn_boundary(
                &run_id,
                meerkat_core::lifecycle::TurnBoundaryDelivery::DurableAppends(first),
            )
            .await
    });
    for _ in 0..2_000 {
        if state.has_registered_durable_for_test() {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert!(state.has_registered_durable_for_test());
    release.notify_one();

    // The runner is parked at the post-tool boundary: one claim publishes
    // both deliveries.
    let mut stage = tokio::time::timeout(std::time::Duration::from_secs(5), prepare)
        .await
        .expect("the runner parks at the post-tool boundary")
        .expect("prepare task")
        .expect("durable preparation")
        .into_stage_output(None);
    stage
        .attach_durable_delivery(second)
        .expect("attach the second input's delivery");
    stage.commit().expect("publish the claim");
    tokio::time::timeout(std::time::Duration::from_secs(5), run)
        .await
        .expect("the run finishes")
        .expect("run task")
        .expect("the run completes");

    let cursors = checkpointer
        .commits()
        .iter()
        .filter_map(|(session, _)| cursor_of(session))
        .collect::<Vec<_>>();
    assert_eq!(
        cursors.len(),
        4,
        "two rounds, two commits each; the end-of-run save has no cursor"
    );
    for (index, cursor) in cursors[..2].iter().enumerate() {
        assert_eq!(
            cursor.bound_input_ids, staged,
            "commit {index} is made before the boundary: the start inputs only"
        );
    }
    let mut bound = staged.clone();
    bound.extend([first_id, second_id]);
    for (index, cursor) in cursors[2..].iter().enumerate() {
        assert_eq!(
            cursor.bound_input_ids,
            bound,
            "commit {} after the boundary lists the start inputs, then the two joined inputs in apply order",
            index + 2
        );
    }
}

/// A staged round built by hand: the run's input and a ToolsPending cursor
/// whose run-stamped message calls `probe`.
fn staged_tail(
    run_id: &RunId,
    bound: Vec<meerkat_core::lifecycle::InputId>,
) -> (Session, SessionRunCursor) {
    let mut session = fresh_session();
    session.push(Message::User(UserMessage::text("start")));
    let mut assistant =
        BlockAssistantMessage::new(vec![tool_use("call-1", "probe", "{}")], StopReason::ToolUse);
    assistant.identity.run_id = Some(run_id.clone());
    assistant.assistant_message_id = Some(AssistantMessageId::mint());
    let cursor = SessionRunCursor::new(
        run_id.clone(),
        bound,
        0,
        RunResumePoint::ToolsPending {
            assistant_message: assistant,
        },
    );
    session.set_run_cursor(&cursor).expect("the cursor encodes");
    (session, cursor)
}

#[tokio::test]
async fn ambiguous_tool_ids_fail_before_any_dispatch_or_round_checkpoint() {
    for calls in [
        vec![
            ("private-id", "probe", "{}"),
            ("private-id", "probe2", "{}"),
        ],
        vec![("private-id", "probe", "{}"), ("private-id", "probe", "{}")],
        vec![(" ", "probe", "{}")],
    ] {
        let client = ScriptedClient::new(vec![Step::Tools(calls)]);
        let tools = RecordingTools::new(RecordingTools::probes(), None);
        let commits = RecordingCheckpointer::new();
        let mut agent = build_agent(
            fresh_session(),
            &client,
            &tools,
            Some(Arc::clone(&commits)),
            true,
            None,
        )
        .await;
        let error = agent
            .run("start".into())
            .await
            .expect_err("malformed batch");
        assert!(
            matches!(
                error,
                AgentError::TerminalFailure {
                    outcome: crate::TurnTerminalOutcome::Failed,
                    cause_kind: crate::TurnTerminalCauseKind::LlmFailure,
                    ..
                }
            ),
            "{error:?}"
        );
        assert!(!error.to_string().contains("private-id"));
        assert!(tools.dispatched().is_empty());
        assert_eq!(client.calls(), 1);
        assert!(
            commits
                .commits()
                .iter()
                .all(|(session, _)| cursor_of(session).is_none())
        );
        assert!(tool_results(agent.session()).is_empty());
    }
}

#[tokio::test]
async fn a_staged_duplicate_call_id_never_reenters_dispatch() {
    let run_id = RunId::new();
    let (mut tail, mut cursor) = staged_tail(&run_id, Vec::new());
    let RunResumePoint::ToolsPending { assistant_message } = &mut cursor.resume_point else {
        panic!("fixture has a staged assistant");
    };
    assistant_message
        .blocks
        .push(tool_use("call-1", "probe2", "{}"));
    tail.set_run_cursor(&cursor).unwrap();
    let client = ScriptedClient::new(vec![Step::Answer("done")]);
    let tools = RecordingTools::new(RecordingTools::probes(), None);
    let mut agent = build_agent(
        tail.clone(),
        &client,
        &tools,
        Some(RecordingCheckpointer::new()),
        false,
        None,
    )
    .await;
    let error = agent
        .resume_run(cursor, receipt(&tail, &run_id, 1), None, None, Vec::new())
        .await
        .expect_err("invalid staged batch");
    assert!(error.to_string().contains("duplicate ids"), "{error}");
    assert!(tools.dispatched().is_empty());
    assert_eq!(client.calls(), 0);
}

#[test]
fn argument_refusals_must_be_a_unique_subset_of_the_batch() {
    use super::{ToolBatchIdentityError, validate_tool_batch_identity};
    let blocks = [tool_use("one", "probe", "{}")];
    let refusal = |id| crate::RefusedToolArguments::not_json(id, &serde_json::Value::Null);
    assert_eq!(
        validate_tool_batch_identity(&blocks, &[refusal("other")]),
        Err(ToolBatchIdentityError::UnmatchedRefusal)
    );
    assert_eq!(
        validate_tool_batch_identity(&blocks, &[refusal("one"), refusal("one")]),
        Err(ToolBatchIdentityError::DuplicateRefusal)
    );
    assert_eq!(
        validate_tool_batch_identity(&blocks, &[refusal("one")]),
        Ok(())
    );
}

/// A resumed run's dispatched inputs must be the inputs its cursor binds,
/// and the receipt it continues from must be its own run's.
#[tokio::test]
async fn resume_refuses_a_foreign_receipt_or_other_inputs() {
    let run_id = RunId::new();
    let bound = meerkat_core::lifecycle::InputId::new();

    let (tail, cursor) = staged_tail(&run_id, vec![bound.clone()]);
    let client = ScriptedClient::new(vec![Step::Answer("done")]);
    let tools = RecordingTools::new(RecordingTools::probes(), None);
    let mut agent = build_agent(
        tail.clone(),
        &client,
        &tools,
        Some(RecordingCheckpointer::new()),
        false,
        None,
    )
    .await;
    agent.set_run_start_input_ids(vec![meerkat_core::lifecycle::InputId::new()]);
    let error = agent
        .resume_run(
            cursor.clone(),
            receipt(&tail, &run_id, 1),
            None,
            None,
            Vec::new(),
        )
        .await
        .expect_err("other dispatched inputs are refused");
    assert!(error.to_string().contains("dispatched inputs"), "{error}");

    let mut agent = build_agent(
        tail.clone(),
        &client,
        &tools,
        Some(RecordingCheckpointer::new()),
        false,
        None,
    )
    .await;
    let error = agent
        .resume_run_counted(
            cursor,
            receipt(&tail, &RunId::new(), 1),
            None,
            None,
            Vec::new(),
        )
        .await
        .expect_err("another run's receipt is refused");
    assert!(
        error.error.to_string().contains("checkpoint receipt"),
        "{error}"
    );
    assert_eq!(
        error.model_request_count, None,
        "pre-crash sends remain unknown even on a preflight error"
    );
    assert!(error.model_requests.is_empty(), "no post-restart send");

    assert_eq!(client.calls(), 0);
    assert!(tools.dispatched().is_empty());
}

/// Asynchronous operations a run was waiting for when its second commit
/// landed ended with the restart: the resumed run does not wait for them,
/// and the model is told their results will not arrive.
#[tokio::test]
async fn a_run_resumed_before_its_barrier_settled_tells_the_model_the_work_is_lost() {
    let run_id = RunId::new();
    let mut tail = fresh_session();
    tail.push(Message::User(UserMessage::text("start")));
    let mut assistant =
        BlockAssistantMessage::new(vec![tool_use("call-1", "probe", "{}")], StopReason::ToolUse);
    assistant.identity.run_id = Some(run_id.clone());
    tail.push(Message::BlockAssistant(assistant));
    tail.push(Message::tool_results(vec![ToolResult::new(
        "call-1".to_string(),
        "started".to_string(),
        false,
    )]));
    let mut cursor =
        SessionRunCursor::new(run_id.clone(), Vec::new(), 0, RunResumePoint::AwaitingModel);
    cursor.loop_state.turn_count = 1;
    cursor.loop_state.tool_call_count = 1;
    cursor.loop_state.pending_ops = vec![crate::session::RoundPendingOperation {
        call_id: "call-1".to_string(),
        operation: crate::ops::AsyncOpRef {
            operation_id: crate::ops::OperationId::new(),
            wait_policy: crate::ops::WaitPolicy::Barrier,
        },
    }];
    tail.set_run_cursor(&cursor).expect("the cursor encodes");

    let client = ScriptedClient::new(vec![Step::Answer("done")]);
    let tools = RecordingTools::new(RecordingTools::probes(), None);
    let mut agent = build_agent(
        tail.clone(),
        &client,
        &tools,
        Some(RecordingCheckpointer::new()),
        false,
        None,
    )
    .await;
    let result = agent
        .resume_run(cursor, receipt(&tail, &run_id, 2), None, None, Vec::new())
        .await
        .expect("the resumed run completes");
    assert_eq!(result.text, "done");
    assert_eq!(result.tool_calls, 1, "the counters carry over");
    let request = &client.requests()[0];
    assert!(
        request.iter().any(|message| matches!(
            message,
            Message::SystemNotice(notice)
                if notice.body.as_deref().is_some_and(|body| body.contains("call-1"))
        )),
        "the model is told the operation's results will not arrive"
    );
}

/// An agent without a checkpointer (an ephemeral session) commits nothing
/// and never carries a cursor, but its calls still carry a dedupe key.
#[tokio::test]
async fn an_ephemeral_run_commits_nothing_and_still_keys_its_calls() {
    let client = ScriptedClient::new(vec![
        Step::Tools(vec![("call-1", "probe", "{}")]),
        Step::Tools(vec![("call-2", "probe", "{}")]),
        Step::Answer("done"),
    ]);
    let tools = RecordingTools::new(RecordingTools::probes(), None);
    let mut agent = build_agent(fresh_session(), &client, &tools, None, true, None).await;
    agent.run("start".into()).await.expect("the run completes");

    assert!(cursor_of(agent.session()).is_none());
    let rounds = tools
        .dispatched()
        .into_iter()
        .map(|(_, key)| key.expect("every call is keyed").round)
        .collect::<Vec<_>>();
    assert_eq!(rounds, vec![0, 1], "each tool round has its own index");
}

/// The dedupe key binds the call's name and arguments: a provider that
/// reuses a call id for another call gets another key, and a call outside an
/// agent-loop round has none.
#[test]
fn the_dedupe_key_tells_a_reused_call_id_apart() {
    fn view(args: &RawValue) -> ToolCallView<'_> {
        ToolCallView {
            id: "fc_0",
            name: "search",
            args,
        }
    }
    let args = |json: &str| RawValue::from_string(json.to_string()).unwrap();
    let first_args = args(r#"{"b":1,"a":"x"}"#);
    let same_args = args(r#"{"a":"x","b":1}"#);
    let other_args = args(r#"{"a":"y"}"#);

    let mut context = ToolDispatchContext::default();
    assert!(context.tool_call_dedupe_key(view(&first_args)).is_none());
    context.bind_run_id(RunId::new());
    assert!(
        context.tool_call_dedupe_key(view(&first_args)).is_none(),
        "no key before the loop binds a round"
    );
    context.bind_round(3, ToolCallSubmissionVersion::RoundV1, None);
    let first = context.tool_call_dedupe_key(view(&first_args)).unwrap();
    assert_eq!(first.round, 3);
    assert_eq!(
        Some(first.clone()),
        context.tool_call_dedupe_key(view(&same_args)),
        "the same call in another key order has the same key"
    );
    assert_ne!(
        Some(first),
        context.tool_call_dedupe_key(view(&other_args)),
        "a reused call id with other arguments has another key"
    );
    context.clear_round();
    assert_eq!(context.tool_call_submission_version(), None);
    assert!(
        context.tool_call_dedupe_key(view(&first_args)).is_none(),
        "a call dispatched between rounds carries no key"
    );
}

/// A resumed run is given no product guidance: the session its build
/// continues is owed the text, the resumed run's requests carry no block of
/// it and the engine is not asked, and the guidance stays owed until the
/// session's next fresh content run, which gives it.
#[tokio::test]
async fn a_resumed_run_is_given_no_owed_guidance() {
    use crate::agent::guidance_run_start_tests::{
        AWAITING_RUN_START, GuidanceEngine, guidance, guidance_blocks, owe_guidance, status,
    };

    let client = ScriptedClient::new(vec![
        Step::Tools(vec![("call-1", "probe", "{}")]),
        Step::Hang,
    ]);
    let tools = RecordingTools::new(RecordingTools::probes(), None);
    let checkpointer = RecordingCheckpointer::new();
    let mut agent = build_agent(
        fresh_session(),
        &client,
        &tools,
        Some(Arc::clone(&checkpointer)),
        true,
        None,
    )
    .await;
    run_until_stopped(agent.run("start".into()), &client.hung).await;
    let (mut tail, receipt) = checkpointer.tail();
    let cursor = cursor_of(&tail).expect("the second commit wrote a cursor");

    // The build that continues the session after the restart matches the
    // guidance: the session is owed it.
    owe_guidance(&mut tail);
    let engine = GuidanceEngine::new(true);
    let client = ScriptedClient::new(vec![Step::Answer("done"), Step::Answer("next")]);
    let tools = RecordingTools::new(RecordingTools::probes(), None);
    let mut agent: TestAgent = AgentBuilder::new()
        .resume_session(tail)
        .with_turn_state_handle(Arc::new(
            crate::agent::test_turn_state_handle::TestTurnStateHandle::new(),
        ))
        .with_checkpointer(RecordingCheckpointer::new())
        .with_skill_engine(engine.runtime())
        .with_product_guidance(vec![guidance()], meerkat_core::GuidanceBuildRoad::Open)
        .build_standalone(Arc::clone(&client), Arc::clone(&tools), Arc::new(NoopStore))
        .await;
    let result = agent
        .resume_run(cursor, receipt, None, None, Vec::new())
        .await
        .expect("the resumed run completes");
    assert_eq!(result.text, "done");
    assert!(
        guidance_blocks(&client.requests()[0])
            .iter()
            .all(|count| *count == 0),
        "the resumed run's request carries no guidance block"
    );
    assert!(
        guidance_blocks(agent.session().messages())
            .iter()
            .all(|count| *count == 0),
        "the resumed run adds no guidance block to the transcript"
    );
    assert_eq!(engine.asked(), 0, "the resumed run resolves nothing");
    assert_eq!(status(agent.session()), Some(AWAITING_RUN_START));

    agent.run("a content run".into()).await.unwrap();
    assert_eq!(
        guidance_blocks(agent.session().messages())
            .into_iter()
            .sum::<usize>(),
        1,
        "the next fresh content run gives it"
    );
    assert_eq!(engine.asked(), 1);
}
