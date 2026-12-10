//! Rows for the work a model call does over the whole transcript, through
//! the real agent loop.
//!
//! Before a model call the agent projects the transcript for the model,
//! measures that projection for the compaction check and publishes the tool
//! application observations. Each is a pass over every row, so its cost
//! grows with the session's history. These rows count the passes of a run (a
//! count, not a timing) and pin what the passes yield against a
//! recomputation from the rows: the request the model receives, the measures
//! a compaction check reads and the observations a host reads are those of
//! the transcript as it stands, before and after a rewrite, whether a pass
//! ran again or an earlier result of it was taken.
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use crate as meerkat_core;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use meerkat_core::agent::compact::{
    ComposedBoundaryMeasures, estimate_request_bytes, estimate_tokens,
};
use meerkat_core::compact::{
    COMPACTION_SUMMARY_PREFIX, CompactionContext, CompactionCurator, CompactionCuratorError,
    CompactionDiscard, CompactionResult, CompactionRetained, CompactionSummary, CompactionWindow,
    Compactor, CuratedCompactionSummary, SummarizationSource, SummarizationSourceBudget,
};
use meerkat_core::digest_observability::{
    TranscriptPass, TranscriptPassCount, transcript_passes_on_this_thread,
};
use meerkat_core::tool_application::{
    ToolApplicationObservation, ToolApplicationObservationReader,
};
use meerkat_core::turn_execution_authority::TurnExecutionEffect;
use meerkat_core::types::{
    InstructionActivationId, InstructionContentDigest, InstructionKey, InstructionNamespace,
    InstructionRevisionId, InstructionRevisionRef, SystemPromptKey, SystemPromptVersion,
    UserMessage,
};
use meerkat_core::{
    AgentBuilder, AgentError, AgentLlmClient, AgentSessionStore, AgentToolDispatcher,
    AssistantBlock, ForkInstructionPolicy, InstructionActivationExpectation,
    InstructionActivationRequest, LlmStreamResult, Message, Session, StopReason,
    SystemPromptUpdateRequest, ToolCallView, ToolDef, ToolResult, TurnUsage, Usage,
};
use serde_json::value::RawValue;

const COMPACTION_PROMPT: &str = "COMPACT NOW";
/// The host extension whose data the probe tool's results carry.
const HOST_EXTENSION: &str = "example.panel";
const INHERITED_HEADER: &str = "[meerkat-inherited-instruction-v2]";

fn mock_usage() -> Usage {
    TurnUsage::host_declared(
        meerkat_core::Provider::Other,
        "mock-model",
        Usage::default(),
    )
    .into_inner()
}

fn text_response(text: &str) -> LlmStreamResult {
    LlmStreamResult::new(
        vec![AssistantBlock::Text {
            text: text.to_string(),
            meta: None,
        }],
        StopReason::EndTurn,
        mock_usage(),
    )
}

/// What a run showed the agent's collaborators, in order.
#[derive(Debug, Clone)]
enum Seen {
    /// The measures a compaction check handed the compactor.
    Check(Box<CompactionContext>),
    /// The transcript a compaction handed the curator: the session's rows.
    Window(Vec<Message>),
    /// An ordinary model request.
    Request(Vec<Message>),
}

type Log = Arc<Mutex<Vec<Seen>>>;

/// Answers an ordinary request with one call of the probe tool while
/// `tool_calls` lasts, then with text, and keeps every ordinary request.
struct ScriptedClient {
    log: Log,
    tool_calls: AtomicUsize,
    calls: AtomicUsize,
}

impl ScriptedClient {
    fn call_tools(&self, rounds: usize) {
        self.tool_calls.store(rounds, Ordering::SeqCst);
    }
}

#[async_trait]
impl AgentLlmClient for ScriptedClient {
    async fn stream_response(
        &self,
        messages: &[Message],
        _tools: &[Arc<ToolDef>],
        _max_tokens: u32,
        _temperature: Option<f32>,
        _provider_params: Option<&meerkat_core::lifecycle::run_primitive::ProviderParamsOverride>,
    ) -> Result<LlmStreamResult, AgentError> {
        self.log
            .lock()
            .unwrap()
            .push(Seen::Request(messages.to_vec()));
        let call = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        if self.tool_calls.load(Ordering::SeqCst) > 0 {
            self.tool_calls.fetch_sub(1, Ordering::SeqCst);
            return Ok(LlmStreamResult::new(
                vec![AssistantBlock::ToolUse {
                    id: format!("call-{call}"),
                    name: "probe".into(),
                    args: RawValue::from_string("{}".to_string()).unwrap(),
                    meta: None,
                }],
                StopReason::ToolUse,
                mock_usage(),
            ));
        }
        Ok(text_response("done"))
    }

    fn provider(&self) -> meerkat_core::Provider {
        meerkat_core::Provider::Other
    }

    fn model(&self) -> &'static str {
        "mock-model"
    }
}

/// A tool whose every result carries host data, so each call is a tool
/// application observation. Once it watches a reader, each dispatch keeps
/// what that reader shows of the run in flight.
struct ProbeTool {
    tools: Arc<[Arc<ToolDef>]>,
    reader: Mutex<Option<ToolApplicationObservationReader>>,
    shown: Mutex<Vec<Option<Vec<ToolApplicationObservation>>>>,
}

impl ProbeTool {
    fn new() -> Self {
        Self {
            tools: Arc::from([Arc::new(ToolDef::new(
                "probe",
                "returns",
                serde_json::json!({ "type": "object" }),
            ))]),
            reader: Mutex::new(None),
            shown: Mutex::new(Vec::new()),
        }
    }

    fn watch(&self, reader: ToolApplicationObservationReader) {
        *self.reader.lock().unwrap() = Some(reader);
    }

    /// What the watched reader showed at each dispatch, in order.
    fn shown(&self) -> Vec<Option<Vec<ToolApplicationObservation>>> {
        self.shown.lock().unwrap().clone()
    }
}

fn probe_result(call_id: &str) -> ToolResult {
    let mut result = ToolResult::new(call_id.to_string(), "probe ok".to_string(), false);
    result.host_metadata.insert(
        HOST_EXTENSION.to_string(),
        serde_json::json!({ "view": call_id }),
    );
    result
}

#[async_trait]
impl AgentToolDispatcher for ProbeTool {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        Arc::clone(&self.tools)
    }

    async fn dispatch(
        &self,
        call: ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
        if let Some(reader) = self.reader.lock().unwrap().as_ref() {
            self.shown
                .lock()
                .unwrap()
                .push(reader.snapshot().map(|(_, observations)| observations));
        }
        Ok(probe_result(call.id).into())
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

/// Keeps the measures of every compaction check, and compacts once, at the
/// `n`-th check after [`Self::arm`]. Its rebuild keeps every System row and
/// a trailing user request, and folds every other row into the summary,
/// which takes the place of the first row it folds.
struct RecordingCompactor {
    log: Log,
    countdown: AtomicUsize,
}

impl RecordingCompactor {
    fn arm(&self, check: usize) {
        self.countdown.store(check, Ordering::SeqCst);
    }
}

impl Compactor for RecordingCompactor {
    fn should_compact(&self, ctx: &CompactionContext) -> bool {
        self.log
            .lock()
            .unwrap()
            .push(Seen::Check(Box::new(ctx.clone())));
        match self.countdown.load(Ordering::SeqCst) {
            0 => false,
            1 => {
                self.countdown.store(0, Ordering::SeqCst);
                true
            }
            remaining => {
                self.countdown.store(remaining - 1, Ordering::SeqCst);
                false
            }
        }
    }

    fn compaction_prompt(&self) -> &str {
        COMPACTION_PROMPT
    }

    fn max_summary_tokens(&self) -> u32 {
        32
    }

    fn prepare_for_summarization(
        &self,
        messages: &[Message],
        _budget: Option<SummarizationSourceBudget>,
    ) -> SummarizationSource {
        SummarizationSource::whole(
            meerkat_core::types::materialize_latest_system_prompt_versions(messages),
        )
    }

    fn rebuild_history(&self, messages: &[Message], summary: &str) -> CompactionResult {
        let last = messages.len().saturating_sub(1);
        let keep = |offset: usize, message: &Message| {
            matches!(message, Message::System(_))
                || (offset == last
                    && matches!(
                        message,
                        Message::User(user) if user.transcript_role.is_conversational()
                    ))
        };
        let summary_message = Message::User(UserMessage::compaction_summary(format!(
            "{COMPACTION_SUMMARY_PREFIX}{summary}"
        )));
        let mut rebuilt = Vec::new();
        let mut retained = Vec::new();
        let mut discarded = Vec::new();
        let mut summary_mapping = None;
        for (offset, message) in messages.iter().enumerate() {
            let source_offset = u64::try_from(offset).unwrap_or(u64::MAX);
            if keep(offset, message) {
                retained.push(CompactionRetained::new(
                    source_offset,
                    u64::try_from(rebuilt.len()).unwrap_or(u64::MAX),
                    message.clone(),
                ));
                rebuilt.push(message.clone());
                continue;
            }
            if summary_mapping.is_none() {
                summary_mapping = Some(CompactionSummary::new(
                    u64::try_from(rebuilt.len()).unwrap_or(u64::MAX),
                    summary_message.clone(),
                ));
                rebuilt.push(summary_message.clone());
            }
            discarded.push(CompactionDiscard::new(source_offset, message.clone()));
        }
        let summary = match summary_mapping {
            Some(mapping) => mapping,
            None => {
                let mapping = CompactionSummary::new(
                    u64::try_from(rebuilt.len()).unwrap_or(u64::MAX),
                    summary_message.clone(),
                );
                rebuilt.push(summary_message);
                mapping
            }
        };
        CompactionResult {
            messages: rebuilt,
            summary,
            retained,
            discarded,
        }
    }
}

/// A host curator that writes every summary itself and keeps the window
/// each compaction handed it.
struct RecordingCurator {
    log: Log,
}

#[async_trait]
impl CompactionCurator for RecordingCurator {
    async fn curate_summary(
        &self,
        window: CompactionWindow<'_>,
    ) -> Result<CuratedCompactionSummary, CompactionCuratorError> {
        self.log
            .lock()
            .unwrap()
            .push(Seen::Window(window.messages.to_vec()));
        CuratedCompactionSummary::new("curated summary")
    }
}

type TestAgent = meerkat_core::Agent<ScriptedClient, ProbeTool, NoopStore>;

/// An agent on `session` with its collaborators, which all write to `log`.
struct Rig {
    agent: TestAgent,
    client: Arc<ScriptedClient>,
    tool: Arc<ProbeTool>,
    compactor: Arc<RecordingCompactor>,
    log: Log,
}

impl Rig {
    async fn on(session: Session) -> Self {
        let log = Log::default();
        let client = Arc::new(ScriptedClient {
            log: Arc::clone(&log),
            tool_calls: AtomicUsize::new(0),
            calls: AtomicUsize::new(0),
        });
        let tool = Arc::new(ProbeTool::new());
        let compactor = Arc::new(RecordingCompactor {
            log: Arc::clone(&log),
            countdown: AtomicUsize::new(0),
        });
        let curator: Arc<dyn CompactionCurator> = Arc::new(RecordingCurator {
            log: Arc::clone(&log),
        });
        let agent = AgentBuilder::new()
            .resume_session(session)
            .with_turn_state_handle(Arc::new(
                crate::agent::test_turn_state_handle::TestTurnStateHandle::new(),
            ))
            .compactor(Arc::clone(&compactor) as Arc<dyn Compactor>)
            .compaction_curator(curator)
            .build_standalone(Arc::clone(&client), Arc::clone(&tool), Arc::new(NoopStore))
            .await;
        Self {
            agent,
            client,
            tool,
            compactor,
            log,
        }
    }

    fn seen(&self) -> Vec<Seen> {
        self.log.lock().unwrap().clone()
    }

    fn requests(&self) -> Vec<Vec<Message>> {
        self.seen()
            .into_iter()
            .filter_map(|seen| match seen {
                Seen::Request(messages) => Some(messages),
                _ => None,
            })
            .collect()
    }
}

fn assistant(blocks: Vec<AssistantBlock>, stop_reason: StopReason) -> Message {
    Message::BlockAssistant(meerkat_core::BlockAssistantMessage {
        blocks,
        stop_reason: Some(stop_reason),
        identity: meerkat_core::types::TranscriptMessageIdentity::default(),
        created_at: meerkat_core::types::message_timestamp_now(),
        assistant_message_id: None,
    })
}

/// A session whose transcript is its leading System prompt and `turns`
/// earlier turns, each a request, one round of the probe tool and an answer.
fn session_with_history(turns: usize) -> Session {
    let mut session = Session::new();
    session
        .set_build_state(meerkat_core::SessionBuildState::default())
        .expect("test session build state should serialize");
    session.append_system_message("You are a careful assistant.");
    for turn in 0..turns {
        let call_id = format!("earlier-call-{turn}");
        session.push(Message::User(UserMessage::text(format!("request {turn}"))));
        session.push(assistant(
            vec![AssistantBlock::ToolUse {
                id: call_id.clone(),
                name: "probe".into(),
                args: RawValue::from_string("{}".to_string()).unwrap(),
                meta: None,
            }],
            StopReason::ToolUse,
        ));
        session.push(Message::tool_results(vec![probe_result(&call_id)]));
        session.push(assistant(
            vec![AssistantBlock::Text {
                text: format!("answer {turn}"),
                meta: None,
            }],
            StopReason::EndTurn,
        ));
    }
    session
}

/// The whole-transcript passes of this thread so far, by kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Passes {
    projections: TranscriptPassCount,
    copies: TranscriptPassCount,
    estimates: TranscriptPassCount,
    walks: TranscriptPassCount,
}

impl Passes {
    fn now() -> Self {
        Self {
            projections: transcript_passes_on_this_thread(TranscriptPass::BoundaryProjection),
            copies: transcript_passes_on_this_thread(TranscriptPass::BoundaryCopy),
            estimates: transcript_passes_on_this_thread(TranscriptPass::PressureEstimate),
            walks: transcript_passes_on_this_thread(TranscriptPass::ObservationWalk),
        }
    }

    fn since(earlier: Self) -> Self {
        let now = Self::now();
        Self {
            projections: now.projections.since(earlier.projections),
            copies: now.copies.since(earlier.copies),
            estimates: now.estimates.since(earlier.estimates),
            walks: now.walks.since(earlier.walks),
        }
    }
}

/// One pass over the transcript of each of `requests`: a request of a plain
/// session has a row for every row of the transcript it was composed from.
fn one_pass_per_request(requests: &[Vec<Message>]) -> TranscriptPassCount {
    TranscriptPassCount {
        passes: requests.len() as u64,
        rows: requests.iter().map(|request| request.len() as u64).sum(),
    }
}

/// The observations a walk of `rows` yields.
fn walk(rows: &[Message]) -> Vec<ToolApplicationObservation> {
    ToolApplicationObservation::from_messages(rows)
}

/// A model call that calls no tool, with a compaction check at its
/// boundary, projects the transcript once and copies each row once: the
/// check reads the measures of the projection the request was composed
/// from. The observations are walked once, at the run's start: the
/// publication before the call finds the rows that walk read.
#[tokio::test]
async fn a_model_call_projects_and_copies_its_transcript_once() {
    let mut rig = Rig::on(session_with_history(12)).await;

    let before = Passes::now();
    rig.agent
        .run("next".into())
        .await
        .expect("the run completes");
    let passes = Passes::since(before);

    let requests = rig.requests();
    assert_eq!(requests.len(), 1, "the run makes one model call");
    assert_eq!(
        rig.seen()
            .iter()
            .filter(|seen| matches!(seen, Seen::Check(_)))
            .count(),
        1,
        "the call's boundary is checked for compaction"
    );
    let once = one_pass_per_request(&requests);
    assert_eq!(
        passes.projections, once,
        "one model call projects its transcript once; all passes: {passes:?}"
    );
    assert_eq!(
        passes.copies, once,
        "one projection copies each row once; all passes: {passes:?}"
    );
    assert!(
        passes.estimates.rows <= 2 * once.rows,
        "one model call measures its transcript at most twice; all passes: {passes:?}"
    );
    assert_eq!(
        passes.walks.passes, 1,
        "the observations are walked once, at the run's start; all passes: {passes:?}"
    );
    assert!(
        rig.agent.composed_boundary_measures.is_none(),
        "the check took the measures the composition left for it"
    );
}

/// The measures a composition took serve a check only while the session
/// still projects the boundary they were taken from: the session itself or
/// a clone of it. After a row was appended or rewritten, for another
/// session over the same rows, or under another fork seed, the check gets
/// nothing and projects for itself.
#[test]
fn composed_measures_serve_only_the_boundary_they_were_taken_from() {
    let session = session_with_history(2);
    let composed = || {
        ComposedBoundaryMeasures::of(
            &session,
            &session
                .messages_for_model_boundary()
                .expect("the session projects"),
        )
    };
    let taken = composed().for_session(&session);
    assert!(taken.is_some(), "the session they were taken from");
    assert_eq!(
        composed().for_session(&session.clone()),
        taken,
        "a clone holds the same rows"
    );

    let mut appended = session.clone();
    appended.push(Message::User(UserMessage::text("one more row")));
    assert_eq!(composed().for_session(&appended), None, "an appended row");

    let mut rewritten = session.clone();
    rewritten
        .update_system_prompt(prompt_update(None, Some(0), "Another prompt."))
        .expect("the head prompt is adopted in place");
    assert_eq!(
        rewritten.messages().len(),
        session.messages().len(),
        "the rewrite keeps the row count"
    );
    assert_eq!(composed().for_session(&rewritten), None, "a rewritten row");

    let forked = session.fork();
    assert_eq!(forked.messages(), session.messages());
    assert_eq!(
        composed().for_session(&forked),
        None,
        "another session over the same rows"
    );

    let mut seeded = session.clone();
    seeded
        .try_set_metadata(
            meerkat_core::fork_notice::SESSION_FORK_SEED_KEY,
            serde_json::json!({ "skills_carried": [] }),
        )
        .expect("the fork seed key is not reserved");
    assert_eq!(seeded.messages(), session.messages());
    assert_eq!(composed().for_session(&seeded), None, "another fork seed");
}

/// A run's terminal effect clears the measures no check took, with the
/// check parked for it. A run whose future is dropped and then suspended
/// has no terminal effect and leaves both.
#[tokio::test]
async fn a_runs_end_clears_the_measures_no_check_took() {
    let mut rig = Rig::on(session_with_history(1)).await;
    let projection = rig
        .agent
        .session()
        .messages_for_model_boundary()
        .expect("the session projects");
    rig.agent.composed_boundary_measures = Some(Box::new(ComposedBoundaryMeasures::of(
        rig.agent.session(),
        &projection,
    )));

    // No run is open, so the turn state refuses the effect; what a run
    // parked for its check is cleared before it is asked.
    let _ = rig
        .agent
        .execute_turn_terminal_effect(&TurnExecutionEffect::RunCompleted {
            run_id: meerkat_core::RunId::new(),
        });
    assert!(rig.agent.composed_boundary_measures.is_none());
}

/// Every model call of a tool loop projects the transcript once and copies
/// each row once. The observations are walked once at the run's start and
/// once after each tool round's results, which is once per model call.
#[tokio::test]
async fn each_model_call_of_a_tool_loop_projects_its_transcript_once() {
    let mut rig = Rig::on(session_with_history(12)).await;
    rig.client.call_tools(3);

    let before = Passes::now();
    rig.agent
        .run("next".into())
        .await
        .expect("the run completes");
    let passes = Passes::since(before);

    let requests = rig.requests();
    assert_eq!(requests.len(), 4, "three tool rounds and the answer");
    let once = one_pass_per_request(&requests);
    assert_eq!(
        passes.projections, once,
        "each model call projects its transcript once; all passes: {passes:?}"
    );
    assert_eq!(
        passes.copies, once,
        "each projection copies each row once; all passes: {passes:?}"
    );
    assert!(
        passes.estimates.rows <= 2 * once.rows,
        "each model call measures its transcript at most twice; all passes: {passes:?}"
    );
    assert_eq!(
        passes.walks.passes,
        requests.len() as u64,
        "the observations are walked once at the run's start and once after each tool \
         round's results; all passes: {passes:?}"
    );
    assert!(
        rig.agent.composed_boundary_measures.is_none(),
        "each check took the measures the composition left for it"
    );
}

/// The model's view of plain rows (no keyed prompt, instruction row or fork
/// row among them): the rows without their tool results' host data.
fn plain_projection(rows: &[Message]) -> Vec<Message> {
    let mut projected = meerkat_core::types::materialize_latest_system_prompt_versions(rows);
    meerkat_core::types::strip_tool_result_host_metadata(&mut projected);
    projected
}

/// The measures a compaction check reads are those of the model's view of
/// the transcript as it stands at that check: before a rewrite, at the
/// check that rewrites, and on the rewritten transcript after it.
///
/// A check that does not compact is followed by the request composed at its
/// boundary, which is that view. A check that compacts the whole transcript
/// hands the curator the session's rows, whose view is recomputed here.
#[tokio::test]
async fn a_compaction_check_reads_the_measures_of_the_transcript_it_stands_on() {
    let mut rig = Rig::on(session_with_history(6)).await;

    // Two tool rounds on the transcript as it was resumed.
    rig.client.call_tools(2);
    rig.agent
        .run("first".into())
        .await
        .expect("the run completes");
    // The next run's first check folds the whole transcript; one more tool
    // round and the answer then stand on the rewritten transcript.
    rig.compactor.arm(1);
    rig.client.call_tools(1);
    rig.agent
        .run("second".into())
        .await
        .expect("the run completes");

    let seen = rig.seen();
    let mut checked = 0;
    let mut rewrites = 0;
    let mut checked_after_a_rewrite = 0;
    for (index, entry) in seen.iter().enumerate() {
        let Seen::Check(ctx) = entry else {
            continue;
        };
        let view = match seen.get(index + 1) {
            Some(Seen::Request(messages)) => {
                if rewrites > 0 {
                    checked_after_a_rewrite += 1;
                }
                messages.clone()
            }
            Some(Seen::Window(rows)) => {
                rewrites += 1;
                plain_projection(rows)
            }
            other => panic!("check {index} is followed by {other:?}"),
        };
        checked += 1;
        assert_eq!(
            ctx.message_count,
            view.len(),
            "check {index} counts the rows of the model's view"
        );
        assert_eq!(
            ctx.estimated_history_tokens,
            estimate_tokens(&view).unwrap(),
            "check {index} reads the token estimate of the model's view"
        );
        assert_eq!(
            ctx.estimated_request_bytes,
            estimate_request_bytes(&view).unwrap(),
            "check {index} reads the request size estimate of the model's view"
        );
    }
    assert_eq!(
        checked, 5,
        "three checks in the first run, two in the second"
    );
    assert_eq!(
        rewrites, 1,
        "the second run's first check rewrote the transcript"
    );
    assert_eq!(
        checked_after_a_rewrite, 1,
        "one check stood on the rewritten transcript"
    );
    assert!(
        rig.agent
            .session()
            .messages()
            .iter()
            .any(is_compaction_summary),
        "the transcript holds the rewrite's summary"
    );
}

/// The request a model call of `session` receives over its first `count`
/// rows, composed again from those rows: each step of the model's view is
/// taken by its by-reference materializer, which copies what it reads.
fn recomposed_request(session: &Session, count: usize) -> Vec<Message> {
    let rows = &session.messages()[..count];
    let copied = meerkat_core::fork_notice::CopiedForkRows::of(
        session.messages(),
        session.id(),
        session
            .metadata()
            .get(meerkat_core::fork_notice::SESSION_FORK_SEED_KEY),
    );
    let forked = meerkat_core::fork_notice::project_fork_rows(session.id(), rows, copied.as_ref());
    let rows = forked.as_deref().unwrap_or(rows);
    let prompts = meerkat_core::types::materialize_latest_system_prompt_versions(rows);
    let activations =
        meerkat_core::session::materialize_instruction_activation_messages(session.id(), &prompts)
            .expect("each activation row holds the bytes its identity names");
    let mut request = meerkat_core::session::materialize_operator_instruction_messages(
        session.id(),
        &activations,
    )
    .expect("each entry row holds the bytes its identity names");
    meerkat_core::types::strip_tool_result_host_metadata(&mut request);
    request
}

/// Each of `requests`, the model calls the session's newest run made, is
/// byte-equal to the request composed again from the rows the session held
/// at that call. A model call appends one assistant row, so the rows of a
/// call are those before the assistant row its response became.
fn assert_requests_are_recomposed(session: &Session, requests: &[Vec<Message>]) {
    let answers = session
        .messages()
        .iter()
        .enumerate()
        .filter(|(_, row)| matches!(row, Message::BlockAssistant(_)))
        .map(|(index, _)| index)
        .collect::<Vec<_>>();
    assert!(
        answers.len() >= requests.len(),
        "each model call left its assistant row"
    );
    let counts = &answers[answers.len() - requests.len()..];
    for (call, (sent, count)) in requests.iter().zip(counts).enumerate() {
        let recomposed = recomposed_request(session, *count);
        assert_eq!(
            sent, &recomposed,
            "request {call} holds the rows composed again from the transcript"
        );
        assert_eq!(
            serde_json::to_vec(sent).unwrap(),
            serde_json::to_vec(&recomposed).unwrap(),
            "request {call} is byte-equal to the request composed again from the transcript"
        );
    }
}

fn is_compaction_summary(message: &Message) -> bool {
    matches!(
        message,
        Message::User(user) if user.transcript_role.is_compaction_summary()
    )
}

/// After a compaction folded rows, every request of the run is the request
/// composed again from the rewritten transcript: the rewrite's summary in
/// place of the rows it folded, then the run's own rows.
#[tokio::test]
async fn a_request_after_a_compaction_is_composed_from_the_rewritten_rows() {
    let mut rig = Rig::on(session_with_history(6)).await;
    rig.compactor.arm(1);
    rig.client.call_tools(2);
    rig.agent
        .run("next".into())
        .await
        .expect("the run completes");

    let requests = rig.requests();
    assert_eq!(requests.len(), 3, "two tool rounds and the answer");
    for (call, request) in requests.iter().enumerate() {
        assert!(
            request.iter().any(is_compaction_summary),
            "request {call} carries the summary of the rows the run's first check folded"
        );
        assert!(
            !request.iter().any(|message| matches!(
                message,
                Message::User(user) if user.text_content().starts_with("request ")
            )),
            "request {call} carries no folded row"
        );
    }
    assert_requests_are_recomposed(rig.agent.session(), &requests);
}

fn prompt_update(
    expected_version: Option<u64>,
    target: Option<usize>,
    content: &str,
) -> SystemPromptUpdateRequest {
    SystemPromptUpdateRequest {
        key: SystemPromptKey::new("primary").unwrap(),
        expected_version: expected_version
            .map(|version| SystemPromptVersion::new(version).unwrap()),
        target_message_index: target,
        content: content.to_string(),
        actor: Some("host-test".to_string()),
        expected_parent_revision: None,
    }
}

/// A session whose keyed system prompt was updated keeps the superseded
/// version as a row. Every request carries the newest version only, and is
/// the request composed again from the transcript.
#[tokio::test]
async fn a_request_over_a_superseded_prompt_version_is_composed_from_the_rows() {
    let mut session = session_with_history(2);
    session
        .update_system_prompt(prompt_update(None, Some(0), "Prompt version one."))
        .expect("the head prompt is adopted in place");
    session
        .update_system_prompt(prompt_update(Some(1), None, "Prompt version two."))
        .expect("a later prompt version commits");
    let versions = |rows: &[Message]| {
        rows.iter()
            .filter_map(|row| match row {
                Message::System(system) if system.prompt_version.is_some() => {
                    Some(system.content.clone())
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        versions(session.messages()),
        ["Prompt version one.", "Prompt version two."],
        "the transcript keeps the superseded version"
    );

    let mut rig = Rig::on(session).await;
    rig.client.call_tools(1);
    rig.agent
        .run("next".into())
        .await
        .expect("the run completes");

    let requests = rig.requests();
    assert_eq!(requests.len(), 2, "one tool round and the answer");
    for (call, request) in requests.iter().enumerate() {
        assert_eq!(
            versions(request),
            ["Prompt version two."],
            "request {call} carries the newest prompt version only"
        );
    }
    assert_requests_are_recomposed(rig.agent.session(), &requests);
}

fn activation(
    key: &str,
    activation: &str,
    supersedes: Option<&str>,
    body: &str,
) -> InstructionActivationRequest {
    InstructionActivationRequest {
        revision: InstructionRevisionRef {
            namespace: InstructionNamespace::new("app.example").unwrap(),
            key: InstructionKey::new(key).unwrap(),
            revision_id: InstructionRevisionId::new(format!("rev-{activation}")).unwrap(),
            content_sha256: InstructionContentDigest::for_body(body),
        },
        activation_id: InstructionActivationId::new(activation).unwrap(),
        expectation: supersedes.map_or(InstructionActivationExpectation::Absent, |previous| {
            InstructionActivationExpectation::Effective(
                InstructionActivationId::new(previous).unwrap(),
            )
        }),
        supersedes: supersedes.map(|previous| InstructionActivationId::new(previous).unwrap()),
        body: body.to_string(),
    }
}

/// A fork child reads each instruction activation row it copied as an
/// inherited header without the body, and its own activation rows as they
/// are stored. Every request of the child is the request composed again
/// from its transcript.
#[tokio::test]
async fn a_request_of_a_fork_child_over_copied_activation_rows_is_composed_from_the_rows() {
    const TONE_ONE: &str = "TONE-ONE: answer in a formal tone.";
    const TONE_TWO: &str = "TONE-TWO: answer in a plain tone.";
    let mut parent = session_with_history(1);
    parent
        .activate_instruction(activation("tone", "act-1", None, TONE_ONE))
        .unwrap();
    parent.push(Message::User(UserMessage::text("a later request")));
    parent.push(assistant(
        vec![AssistantBlock::Text {
            text: "a later answer".to_string(),
            meta: None,
        }],
        StopReason::EndTurn,
    ));
    parent
        .activate_instruction(activation("tone", "act-2", Some("act-1"), TONE_TWO))
        .unwrap();
    let mut child = parent.fork();
    child
        .set_build_state(meerkat_core::SessionBuildState::default())
        .expect("test session build state should serialize");
    assert_eq!(
        child
            .apply_fork_instruction_policy(parent.id(), ForkInstructionPolicy::ReactivateInherited),
        Ok(1),
        "the child activates the key it inherited as its own"
    );

    let mut rig = Rig::on(child).await;
    rig.client.call_tools(1);
    rig.agent
        .run("next".into())
        .await
        .expect("the run completes");

    let requests = rig.requests();
    assert_eq!(requests.len(), 2, "one tool round and the answer");
    for (call, request) in requests.iter().enumerate() {
        let activations = request
            .iter()
            .filter_map(|row| match row {
                Message::System(system) if system.instruction_activation.is_some() => {
                    Some(system.content.as_str())
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            activations.len(),
            3,
            "request {call} carries both copied rows and the child's own"
        );
        assert!(
            activations[..2]
                .iter()
                .all(|content| content.starts_with(INHERITED_HEADER)
                    && !content.contains(TONE_ONE)
                    && !content.contains(TONE_TWO)),
            "request {call} reads each copied row as its inherited header: {activations:?}"
        );
        assert!(
            activations[2].contains(TONE_TWO),
            "request {call} reads the child's own activation with its body: {activations:?}"
        );
    }
    assert_requests_are_recomposed(rig.agent.session(), &requests);
}

/// What a host reads of the tool application observations is what a walk of
/// the transcript yields: between runs, inside a run at every tool round,
/// after a host took the session mutably, after a rewrite folded tool
/// rounds away, and after another session took the place of the agent's.
/// Publishing an unchanged transcript again walks nothing.
#[tokio::test]
async fn published_observations_are_those_of_a_walk_of_the_transcript() {
    let mut rig = Rig::on(session_with_history(3)).await;
    let reader = rig.agent.tool_application_observation_reader();
    rig.tool.watch(reader.clone());

    // Between runs, before any run.
    rig.agent.publish_idle_tool_application_observations();
    let resumed = walk(rig.agent.session().messages());
    assert_eq!(resumed.len(), 3, "each earlier tool round is observed");
    assert_eq!(reader.idle_snapshot(), Some(resumed));

    // Inside a run: each dispatch reads the rounds that came before it.
    rig.client.call_tools(2);
    rig.agent
        .run("next".into())
        .await
        .expect("the run completes");
    let rows = rig.agent.session().messages().to_vec();
    let result_rows = rows
        .iter()
        .enumerate()
        .filter(|(_, row)| matches!(row, Message::ToolResults { .. }))
        .map(|(index, _)| index)
        .skip(3)
        .collect::<Vec<_>>();
    let shown = rig.tool.shown();
    assert_eq!(shown.len(), 2, "one dispatch per tool round");
    assert_eq!(result_rows.len(), 2, "one results row per tool round");
    for (round, (shown, results_row)) in shown.iter().zip(&result_rows).enumerate() {
        assert_eq!(
            shown.as_ref(),
            Some(&walk(&rows[..*results_row])),
            "round {round} reads the observations of the rows before its results"
        );
    }
    assert!(reader.snapshot().is_none(), "the run is over");

    // Between runs again, and once more with nothing changed.
    rig.agent.publish_idle_tool_application_observations();
    let after_the_run = walk(&rows);
    assert_eq!(after_the_run.len(), 5);
    assert_eq!(reader.idle_snapshot(), Some(after_the_run.clone()));
    let before = Passes::now();
    rig.agent.publish_idle_tool_application_observations();
    assert_eq!(
        Passes::since(before).walks.passes,
        0,
        "publishing an unchanged transcript again walks nothing"
    );
    assert_eq!(reader.idle_snapshot(), Some(after_the_run.clone()));

    // A host that takes the session mutably drops what was published.
    rig.agent
        .session_mut()
        .push(Message::User(UserMessage::text("a note from the host")));
    assert!(reader.idle_snapshot().is_none());
    rig.agent.publish_idle_tool_application_observations();
    assert_eq!(
        reader.idle_snapshot(),
        Some(walk(rig.agent.session().messages()))
    );

    // A rewrite: the next run's first check folds every earlier round away.
    rig.compactor.arm(1);
    rig.agent
        .run("again".into())
        .await
        .expect("the run completes");
    rig.agent.publish_idle_tool_application_observations();
    let rewritten = walk(rig.agent.session().messages());
    assert!(
        rewritten.len() < after_the_run.len(),
        "the rewrite folded tool rounds away: {} observations left of {}",
        rewritten.len(),
        after_the_run.len()
    );
    assert_eq!(reader.idle_snapshot(), Some(rewritten));

    // Another session in the place of the agent's: its observations are
    // published, not those of the session it replaced.
    rig.agent.session = session_with_history(2);
    rig.agent.publish_idle_tool_application_observations();
    let replaced = walk(rig.agent.session().messages());
    assert_eq!(
        replaced.len(),
        2,
        "each tool round of the session is observed"
    );
    assert_eq!(reader.idle_snapshot(), Some(replaced));
}
