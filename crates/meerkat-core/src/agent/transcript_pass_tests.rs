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
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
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
use meerkat_core::structured_output::OUTPUT_SCHEMA_INSTRUCTIONS_OPEN;
use meerkat_core::tool_application::{
    ToolApplicationObservation, ToolApplicationObservationReader,
};
use meerkat_core::turn_execution_authority::TurnExecutionEffect;
use meerkat_core::types::{
    ContentBlock, ImageData, InstructionActivationId, InstructionContentDigest, InstructionKey,
    InstructionNamespace, InstructionRevisionId, InstructionRevisionRef, ProviderMeta,
    SystemPromptKey, SystemPromptVersion, UserMessage,
};
use meerkat_core::{
    AgentBuilder, AgentError, AgentLlmClient, AgentSessionStore, AgentToolDispatcher,
    AssistantBlock, BlobId, BlobPayload, BlobRef, BlobStore, BlobStoreError, ForkInstructionPolicy,
    InstructionActivationExpectation, InstructionActivationRequest, InstructionLowering,
    InstructionRevision, InstructionRunStart, InstructionSlot, LlmStreamResult, Message,
    OutputSchema, RunStartInstructionOutcome, Session, SessionInstructionChange,
    SessionInstructionWrite, StopReason, SystemPromptUpdateRequest, ToolCallView, ToolDef,
    ToolResult, TurnUsage, Usage,
};
use serde_json::value::RawValue;

const COMPACTION_PROMPT: &str = "COMPACT NOW";
/// The host extension whose data the probe tool's results carry.
const HOST_EXTENSION: &str = "example.panel";
const INHERITED_HEADER: &str = "[meerkat-inherited-instruction-v2]";

/// The model whose context window [`Rig::declared`] declares.
const DECLARED_MODEL: &str = "primary";
/// The context window, in tokens, [`Rig::declared`] declares for that model:
/// no request of these rows comes near it, so none is refused or cut for it.
const DECLARED_WINDOW: u32 = 1_000_000;

fn text_response(text: &str, usage: Usage) -> LlmStreamResult {
    LlmStreamResult::new(
        vec![AssistantBlock::Text {
            text: text.to_string(),
            meta: None,
        }],
        StopReason::EndTurn,
        usage,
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
/// `tool_calls` lasts, then with its answer, and keeps every ordinary
/// request.
struct ScriptedClient {
    log: Log,
    tool_calls: AtomicUsize,
    calls: AtomicUsize,
    /// The text it answers with once no tool call is left.
    answer: Mutex<String>,
    /// The size no request body may pass, as it declares it; 0 for none.
    request_cap: AtomicU64,
    /// Whether it answers as [`DECLARED_MODEL`].
    declared: bool,
    /// How many of its next calls fail with a provider failure the agent
    /// retries.
    failing_calls: AtomicUsize,
    /// The size no request body may pass from its first failed call on, as
    /// it declares it then; 0 to keep what it declares.
    cap_after_a_failure: AtomicU64,
}

impl ScriptedClient {
    /// Fail the next `calls` calls with a provider failure the agent
    /// retries.
    fn fail_calls(&self, calls: usize) {
        self.failing_calls.store(calls, Ordering::SeqCst);
    }

    /// From its first failed call on, declare that no request body may pass
    /// `bytes`.
    fn cap_requests_after_a_failure(&self, bytes: u64) {
        self.cap_after_a_failure.store(bytes, Ordering::SeqCst);
    }

    fn call_tools(&self, rounds: usize) {
        self.tool_calls.store(rounds, Ordering::SeqCst);
    }

    /// Answer with `text` once no tool call is left.
    fn answer_with(&self, text: &str) {
        *self.answer.lock().unwrap() = text.to_string();
    }

    /// Declare that no request body may pass `bytes`.
    fn cap_requests_at(&self, bytes: u64) {
        self.request_cap.store(bytes, Ordering::SeqCst);
    }

    fn usage(&self) -> Usage {
        TurnUsage::host_declared(self.provider(), self.model(), Usage::default()).into_inner()
    }
}

#[async_trait]
impl AgentLlmClient for ScriptedClient {
    fn request_pressure(
        &self,
        messages: &[Message],
        _tools: &[Arc<ToolDef>],
        _max_tokens: u32,
        _temperature: Option<f32>,
        _provider_params: Option<&meerkat_core::lifecycle::run_primitive::ProviderParamsOverride>,
    ) -> Result<Option<meerkat_core::ProviderRequestPressure>, AgentError> {
        let cap = self.request_cap.load(Ordering::SeqCst);
        if cap == 0 {
            return Ok(None);
        }
        let bytes = serde_json::to_vec(messages).map_or(u64::MAX, |encoded| {
            u64::try_from(encoded.len()).unwrap_or(u64::MAX)
        });
        Ok(Some(meerkat_core::ProviderRequestPressure::new(
            bytes,
            Some(cap),
        )))
    }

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
        if self.failing_calls.load(Ordering::SeqCst) > 0 {
            self.failing_calls.fetch_sub(1, Ordering::SeqCst);
            match self.cap_after_a_failure.load(Ordering::SeqCst) {
                0 => {}
                cap => self.request_cap.store(cap, Ordering::SeqCst),
            }
            return Err(AgentError::llm(
                "mock",
                meerkat_core::error::LlmFailureReason::ProviderError(
                    meerkat_core::error::LlmProviderError::retryable(
                        meerkat_core::error::LlmProviderErrorKind::Unknown,
                        serde_json::json!({ "message": "a failure the agent retries" }),
                    ),
                ),
                "a failure the agent retries",
            ));
        }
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
                self.usage(),
            ));
        }
        Ok(text_response(&self.answer.lock().unwrap(), self.usage()))
    }

    fn provider(&self) -> meerkat_core::Provider {
        if self.declared {
            meerkat_core::Provider::OpenAI
        } else {
            meerkat_core::Provider::Other
        }
    }

    fn model(&self) -> &'static str {
        if self.declared {
            DECLARED_MODEL
        } else {
            "mock-model"
        }
    }
}

/// A tool whose every result carries host data, so each call is a tool
/// application observation. Once it watches a reader, each dispatch keeps
/// what that reader shows of the run in flight.
struct ProbeTool {
    tools: Arc<[Arc<ToolDef>]>,
    reader: Mutex<Option<ToolApplicationObservationReader>>,
    shown: Mutex<Vec<Option<Vec<ToolApplicationObservation>>>>,
    /// The size of the text it returns; 0 for its short answer.
    result_bytes: AtomicUsize,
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
            result_bytes: AtomicUsize::new(0),
        }
    }

    fn watch(&self, reader: ToolApplicationObservationReader) {
        *self.reader.lock().unwrap() = Some(reader);
    }

    /// Return a text of `bytes` from now on.
    fn return_bytes(&self, bytes: usize) {
        self.result_bytes.store(bytes, Ordering::SeqCst);
    }

    /// What the watched reader showed at each dispatch, in order.
    fn shown(&self) -> Vec<Option<Vec<ToolApplicationObservation>>> {
        self.shown.lock().unwrap().clone()
    }
}

fn probe_result(call_id: &str) -> ToolResult {
    probe_result_of(call_id, "probe ok".to_string())
}

fn probe_result_of(call_id: &str, text: String) -> ToolResult {
    let mut result = ToolResult::new(call_id.to_string(), text, false);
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
        Ok(match self.result_bytes.load(Ordering::SeqCst) {
            0 => probe_result(call.id),
            bytes => probe_result_of(call.id, "r".repeat(bytes)),
        }
        .into())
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
    /// For a session whose model declares no context window.
    async fn on(session: Session) -> Self {
        Self::assembled(session, false, |builder| builder).await
    }

    /// For a session whose model declares a context window. The agent
    /// classifies every request against that window, so each compaction
    /// check also reads the budget of the request its boundary composed.
    async fn declared(session: Session) -> Self {
        Self::declared_with(session, |builder| builder).await
    }

    /// [`Self::declared`], with what `configure` adds to the agent's builder.
    async fn declared_with(
        mut session: Session,
        configure: impl FnOnce(AgentBuilder) -> AgentBuilder,
    ) -> Self {
        session
            .set_session_metadata(meerkat_core::SessionMetadata {
                model_fallback: None,
                schema_version: meerkat_core::SESSION_METADATA_SCHEMA_VERSION,
                model: DECLARED_MODEL.to_string(),
                max_tokens: 2_048,
                structured_output_retries: 2,
                provider: meerkat_core::Provider::OpenAI,
                self_hosted_server_id: None,
                provider_params: None,
                tooling: meerkat_core::SessionTooling::default(),
                keep_alive: false,
                comms_name: None,
                peer_meta: None,
                realm_id: None,
                instance_id: None,
                backend: None,
                config_generation: None,
                auth_binding: None,
                mob_member_binding: None,
            })
            .expect("test session metadata should serialize");
        let mut config = meerkat_core::Config::default();
        config.models.custom.insert(
            DECLARED_MODEL.to_string(),
            meerkat_core::config::CustomModelConfig {
                provider: meerkat_core::Provider::OpenAI,
                display_name: None,
                context_window: Some(DECLARED_WINDOW),
                max_input_tokens: None,
                max_output_tokens: Some(2_048),
                vision: Some(true),
                web_search: Some(false),
                call_timeout_secs: None,
            },
        );
        let registry = Arc::new(
            meerkat_core::ModelRegistry::from_config(
                &config,
                meerkat_core::ModelCatalog {
                    entries: &[],
                    capabilities: &[],
                    provider_defaults: &[],
                    image_generation_models: &[],
                    providers: &[],
                    default_models: &[],
                    image_generation_defaults: &[],
                    global_default_model: "",
                    provider_priority: &[],
                },
            )
            .expect("a registry that declares the model"),
        );
        Self::assembled(session, true, |builder| {
            configure(
                builder
                    .model(DECLARED_MODEL)
                    .with_effective_model_registry(registry),
            )
        })
        .await
    }

    async fn assembled(
        session: Session,
        declared: bool,
        configure: impl FnOnce(AgentBuilder) -> AgentBuilder,
    ) -> Self {
        let log = Log::default();
        let client = Arc::new(ScriptedClient {
            log: Arc::clone(&log),
            tool_calls: AtomicUsize::new(0),
            calls: AtomicUsize::new(0),
            answer: Mutex::new("done".to_string()),
            request_cap: AtomicU64::new(0),
            declared,
            failing_calls: AtomicUsize::new(0),
            cap_after_a_failure: AtomicU64::new(0),
        });
        let tool = Arc::new(ProbeTool::new());
        let compactor = Arc::new(RecordingCompactor {
            log: Arc::clone(&log),
            countdown: AtomicUsize::new(0),
        });
        let curator: Arc<dyn CompactionCurator> = Arc::new(RecordingCurator {
            log: Arc::clone(&log),
        });
        let builder = AgentBuilder::new()
            .resume_session(session)
            .with_turn_state_handle(Arc::new(
                crate::agent::test_turn_state_handle::TestTurnStateHandle::new(),
            ))
            .compactor(Arc::clone(&compactor) as Arc<dyn Compactor>)
            .compaction_curator(curator);
        let agent = configure(builder)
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
        !rig.agent.compaction_check.pending(),
        "no outstanding grant after the model call"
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

#[tokio::test]
async fn the_parked_grant_belongs_to_one_run_and_one_composition() {
    let mut rig = Rig::on(session_with_history(1)).await;
    let agent = &mut rig.agent;
    let run = meerkat_core::RunId::new();
    let other = meerkat_core::RunId::new();
    let before = agent.compaction_cadence.session_boundary_index;

    agent
        .compaction_check
        .issued(
            &TurnExecutionEffect::RunStarted {
                run_id: run.clone(),
            },
            Some(&run),
            &mut agent.session,
            &mut agent.compaction_cadence,
        )
        .unwrap();
    assert!(agent.compaction_check.take_for(&run).unwrap().is_none());
    assert_eq!(agent.compaction_cadence.session_boundary_index, before);

    let stale = TurnExecutionEffect::CheckCompaction {
        run_id: other.clone(),
    };
    assert!(
        agent
            .compaction_check
            .issued(
                &stale,
                Some(&run),
                &mut agent.session,
                &mut agent.compaction_cadence,
            )
            .is_err()
    );
    assert!(!agent.compaction_check.pending());
    assert_eq!(agent.compaction_cadence.session_boundary_index, before);

    agent
        .compaction_check
        .issued(
            &TurnExecutionEffect::CheckCompaction {
                run_id: run.clone(),
            },
            Some(&run),
            &mut agent.session,
            &mut agent.compaction_cadence,
        )
        .unwrap();
    assert!(agent.compaction_check.take_for(&other).is_err());
    agent.compaction_check.withdraw(&other);
    let grant = agent.compaction_check.take_for(&run).unwrap().unwrap();
    assert_eq!(grant.boundary(), before);
    assert!(agent.compaction_check.take_for(&run).unwrap().is_none());
    assert_eq!(agent.compaction_cadence.session_boundary_index, before + 1);
}

#[tokio::test]
async fn a_new_grant_supersedes_an_unmeasured_boundary_and_the_end_withdraws_it() {
    let mut rig = Rig::on(session_with_history(1)).await;
    let agent = &mut rig.agent;
    let run = meerkat_core::RunId::new();
    let before = agent.compaction_cadence.session_boundary_index;
    for _ in 0..2 {
        agent
            .compaction_check
            .issued(
                &TurnExecutionEffect::CheckCompaction {
                    run_id: run.clone(),
                },
                Some(&run),
                &mut agent.session,
                &mut agent.compaction_cadence,
            )
            .unwrap();
    }
    let grant = agent.compaction_check.take_for(&run).unwrap().unwrap();
    assert_eq!(grant.boundary(), before + 1);
    assert!(agent.compaction_check.take_for(&run).unwrap().is_none());
    agent
        .compaction_check
        .issued(
            &TurnExecutionEffect::CheckCompaction {
                run_id: run.clone(),
            },
            Some(&run),
            &mut agent.session,
            &mut agent.compaction_cadence,
        )
        .unwrap();
    // Even if the handle refuses the terminal report, its check is withdrawn.
    let _ = agent.execute_turn_terminal_effect(&TurnExecutionEffect::RunCompleted { run_id: run });
    assert!(!agent.compaction_check.pending());
}

#[test]
fn request_builders_cannot_fabricate_an_entry_transition() {
    let source = include_str!("state.rs");
    // The sole mention is the terminal-effect match that ignores non-terminal effects.
    assert_eq!(
        source
            .matches("TurnExecutionEffect::CheckCompaction")
            .count(),
        1
    );
    assert_eq!(source.matches("self.compaction_check.take_for(").count(), 2);
    assert_eq!(source.matches("self.compaction_check.issued(").count(), 1);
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
        !rig.agent.compaction_check.pending(),
        "the tool loop left no outstanding grant"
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

// ---------------------------------------------------------------------------
// The assistant rows a request holds
// ---------------------------------------------------------------------------

/// [`session_with_history`], with assistant rows of more than one kind: a
/// tool call that follows reasoning with a provider's continuity data, and
/// text. Their strings hold quotes and line breaks, which a serialized row
/// escapes.
fn session_with_varied_answers(turns: usize) -> Session {
    let mut session = Session::new();
    session
        .set_build_state(meerkat_core::SessionBuildState::default())
        .expect("test session build state should serialize");
    session.append_system_message("You are a careful assistant.");
    for turn in 0..turns {
        let call_id = format!("earlier-call-{turn}");
        session.push(Message::User(UserMessage::text(format!("request {turn}"))));
        session.push(assistant(
            vec![
                AssistantBlock::Reasoning {
                    text: format!("weighing \"request {turn}\"\nbefore the call"),
                    meta: Some(Box::new(ProviderMeta::Anthropic {
                        signature: format!("signature-{turn}"),
                    })),
                },
                AssistantBlock::ToolUse {
                    id: call_id.clone(),
                    name: "probe".into(),
                    args: RawValue::from_string(format!(
                        r#"{{"note":"a \"quoted\" word\n","turn":{turn}}}"#
                    ))
                    .unwrap(),
                    meta: None,
                },
            ],
            StopReason::ToolUse,
        ));
        session.push(Message::tool_results(vec![probe_result(&call_id)]));
        session.push(assistant(
            vec![AssistantBlock::Text {
                text: format!("answer {turn} in \"quotes\"\non two lines"),
                meta: None,
            }],
            StopReason::EndTurn,
        ));
    }
    session
}

/// The assistant rows of `rows`, in order.
fn assistant_rows(rows: &[Message]) -> Vec<&Message> {
    rows.iter()
        .filter(|row| matches!(row, Message::BlockAssistant(_)))
        .collect()
}

/// Each of `requests`, the model calls the session's newest run made, holds
/// exactly the assistant rows the transcript held at that call: each as it
/// is stored, byte for byte, and in the transcript's order. A model call
/// appends one assistant row, so the rows of a call are those before the
/// assistant row its response became.
fn assert_requests_hold_the_transcripts_assistant_rows(
    session: &Session,
    requests: &[Vec<Message>],
) {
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
        let held = assistant_rows(&session.messages()[..*count]);
        let carried = assistant_rows(sent);
        assert_eq!(
            carried, held,
            "request {call} holds the transcript's assistant rows, each as it is stored and in \
             the transcript's order"
        );
        assert_eq!(
            serde_json::to_vec(&carried).unwrap(),
            serde_json::to_vec(&held).unwrap(),
            "request {call} holds the transcript's assistant rows byte for byte"
        );
    }
}

/// What each compaction check among `seen` read is what a full walk
/// measures: of the model's view of the transcript its boundary stood on,
/// the row count, the token estimate and the request size estimate; and,
/// where the rig's model declares a context window, of the request that
/// boundary composed, the input estimate of its budget (the token estimate
/// of the request's rows and one token of framing for each). `seen` is what
/// the rig's newest run showed; a check is judged when its boundary's
/// request follows it, whose rows are those before the assistant row its
/// response became. Answers how many checks it judged.
fn assert_checks_read_the_measures_of_a_full_walk(rig: &Rig, seen: &[Seen]) -> usize {
    let _uncounted = meerkat_core::digest_observability::pause_transcript_pass_counting();
    let session = rig.agent.session();
    let answers = session
        .messages()
        .iter()
        .enumerate()
        .filter(|(_, row)| matches!(row, Message::BlockAssistant(_)))
        .map(|(index, _)| index)
        .collect::<Vec<_>>();
    let requests = seen
        .iter()
        .filter(|entry| matches!(entry, Seen::Request(_)))
        .count();
    let counts = &answers[answers.len() - requests..];
    let mut request = 0;
    let mut judged = 0;
    for (index, entry) in seen.iter().enumerate() {
        let Seen::Request(sent) = entry else {
            continue;
        };
        let count = counts[request];
        request += 1;
        let Some(Seen::Check(ctx)) = index.checked_sub(1).and_then(|before| seen.get(before))
        else {
            continue;
        };
        let view = recomposed_request(session, count);
        match (&ctx.request_context_budget, rig.client.declared) {
            (None, false) => {}
            (Some(budget), true) => {
                // A client that caps its requests may receive one cut for
                // it. The check read the budget of the request as it was
                // composed, which for such a rig is the model's view.
                let composed = if rig.client.request_cap.load(Ordering::SeqCst) == 0 {
                    sent
                } else {
                    &view
                };
                assert_eq!(
                    budget.estimated_input_tokens,
                    estimate_tokens(composed).unwrap() + composed.len() as u64,
                    "the check before request {request} reads the budget of a full walk of the \
                     request its boundary composed"
                );
            }
            (budget, declared) => panic!(
                "the check before request {request} read the budget {budget:?} of a model whose \
                 declared window is {declared}"
            ),
        }
        assert_eq!(
            ctx.message_count,
            view.len(),
            "the check before request {request} counts the rows of the model's view"
        );
        assert_eq!(
            ctx.estimated_history_tokens,
            estimate_tokens(&view).unwrap(),
            "the check before request {request} reads the token estimate of a full walk of \
             the model's view"
        );
        assert_eq!(
            ctx.estimated_request_bytes,
            estimate_request_bytes(&view).unwrap(),
            "the check before request {request} reads the request size estimate of a full \
             walk of the model's view"
        );
        judged += 1;
    }
    judged
}

/// Run the rig's next turn with `rounds` tool rounds, and answer its
/// requests. Each holds the assistant rows of the transcript it was
/// composed from, and each compaction check of the run read what a full
/// walk measures.
async fn requests_of_a_run(rig: &mut Rig, rounds: usize) -> Vec<Vec<Message>> {
    let earlier = rig.seen().len();
    rig.client.call_tools(rounds);
    rig.agent
        .run("next".into())
        .await
        .expect("the run completes");
    let seen = rig.seen().split_off(earlier);
    let requests = seen
        .iter()
        .filter_map(|entry| match entry {
            Seen::Request(messages) => Some(messages.clone()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(requests.len(), rounds + 1, "each tool round and the answer");
    assert_requests_hold_the_transcripts_assistant_rows(rig.agent.session(), &requests);
    assert!(
        assert_checks_read_the_measures_of_a_full_walk(rig, &seen) >= rounds,
        "a check stood before each request that followed a tool round"
    );
    requests
}

/// Every request the model receives holds exactly the assistant rows of the
/// transcript it was composed from, each as it is stored and in the
/// transcript's order. The model's view of a transcript rewrites System
/// rows, tool results and fork notices, and a request is that view with
/// rows left out, placed, appended or cut for it: no step of either drops
/// an assistant row, rewrites one or changes their order. Here: a tool loop
/// on a resumed transcript, for a model that declares no context window and
/// for one that does, and the transcript a compaction rewrote. The rows
/// below take the other steps one by one, each for a model that declares a
/// context window: such a model's call measures its transcript for the
/// compaction check and its request for the budget.
#[tokio::test]
async fn every_request_holds_the_assistant_rows_of_its_transcript() {
    let mut undeclared = Rig::on(session_with_varied_answers(4)).await;
    let mut declared = Rig::declared(session_with_varied_answers(4)).await;
    for rig in [&mut undeclared, &mut declared] {
        let requests = requests_of_a_run(rig, 2).await;
        assert_eq!(
            assistant_rows(&requests[0]).len(),
            8,
            "the first request carries the two assistant rows of each earlier turn"
        );
        assert_eq!(
            assistant_rows(&requests[2]).len(),
            10,
            "the last request carries the run's two tool calls as well"
        );
    }

    let mut rig = Rig::declared(session_with_varied_answers(4)).await;
    rig.compactor.arm(1);
    let requests = requests_of_a_run(&mut rig, 2).await;
    assert!(
        requests
            .iter()
            .all(|request| request.iter().any(is_compaction_summary)),
        "every request follows the rewrite"
    );
    assert_eq!(
        assistant_rows(&requests[2]).len(),
        2,
        "the rewrite folded the earlier assistant rows: the last request carries the run's \
         two tool calls"
    );
}

/// A request over System rows the model's view rewrites: the newest version
/// of a keyed prompt alone where the transcript keeps both, and the
/// activation rows a fork child copied read as inherited headers.
#[tokio::test]
async fn a_request_over_rewritten_system_rows_holds_the_assistant_rows_of_its_transcript() {
    let mut session = session_with_varied_answers(2);
    session
        .update_system_prompt(prompt_update(None, Some(0), "Prompt version one."))
        .expect("the head prompt is adopted in place");
    session
        .update_system_prompt(prompt_update(Some(1), None, "Prompt version two."))
        .expect("a later prompt version commits");
    let versions = |rows: &[Message]| {
        rows.iter()
            .filter(|row| matches!(row, Message::System(system) if system.prompt_version.is_some()))
            .count()
    };
    let mut rig = Rig::declared(session).await;
    let requests = requests_of_a_run(&mut rig, 1).await;
    for (call, request) in requests.iter().enumerate() {
        assert_eq!(
            versions(request),
            1,
            "request {call} carries the newest prompt version only"
        );
    }
    assert_eq!(
        versions(rig.agent.session().messages()),
        2,
        "the transcript keeps the superseded version"
    );

    let mut parent = session_with_varied_answers(1);
    parent
        .activate_instruction(activation(
            "tone",
            "act-1",
            None,
            "TONE-ONE: answer in a formal tone.",
        ))
        .unwrap();
    parent.push(Message::User(UserMessage::text("a later request")));
    parent.push(assistant(
        vec![AssistantBlock::Text {
            text: "a later answer".to_string(),
            meta: None,
        }],
        StopReason::EndTurn,
    ));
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
    let mut rig = Rig::declared(child).await;
    let requests = requests_of_a_run(&mut rig, 1).await;
    for (call, request) in requests.iter().enumerate() {
        assert!(
            request.iter().any(|row| matches!(
                row,
                Message::System(system)
                    if system.instruction_activation.is_some()
                        && system.content.starts_with(INHERITED_HEADER)
            )),
            "request {call} reads the copied activation row as its inherited header"
        );
    }
}

fn instruction_write(key: &str, revision: u64, body: &str) -> SessionInstructionWrite {
    SessionInstructionWrite {
        slot: InstructionSlot {
            namespace: InstructionNamespace::new("app.example").unwrap(),
            key: InstructionKey::new(key).unwrap(),
        },
        revision: InstructionRevision::new(revision).unwrap(),
        change: SessionInstructionChange::Activate {
            body: body.to_string(),
            content_sha256: None,
        },
    }
}

fn is_entry(message: &Message) -> bool {
    matches!(message, Message::System(system) if system.instruction_entry.is_some())
}

/// How many System rows `rows` begins with.
fn leading_system_rows(rows: &[Message]) -> usize {
    rows.iter()
        .position(|row| !matches!(row, Message::System(_)))
        .unwrap_or(rows.len())
}

/// A request on a wire that carries System rows only in its leading prefix
/// places the session's own operator-instruction entry rows there and
/// leaves out the entry rows a fork copied, wherever they stand in the
/// transcript: every conversation row of such a request stands at another
/// index than in the transcript.
#[tokio::test]
async fn a_request_on_a_prefix_only_wire_holds_the_assistant_rows_of_its_transcript() {
    let prefix_only = |builder: AgentBuilder| {
        builder.with_operator_instruction_lowering(InstructionLowering::LeadingPrefixOnly)
    };

    // The session's own entry: after the conversation in the transcript, in
    // the leading System prefix of the request.
    let mut parent = Rig::declared_with(session_with_varied_answers(2), prefix_only).await;
    parent
        .agent
        .session_mut()
        .set_session_instruction(instruction_write("tone", 1, "Answer formally."))
        .unwrap();
    assert!(matches!(
        parent
            .agent
            .apply_run_start_operator_instructions(InstructionRunStart::FreshRun, None)
            .unwrap(),
        RunStartInstructionOutcome::Applied { .. }
    ));
    let requests = requests_of_a_run(&mut parent, 1).await;
    let transcript = parent.agent.session().messages();
    let stored = transcript
        .iter()
        .position(is_entry)
        .expect("the transcript holds the entry row");
    assert!(
        stored > leading_system_rows(transcript),
        "the entry row stands after conversation rows in the transcript"
    );
    for (call, request) in requests.iter().enumerate() {
        let placed = request
            .iter()
            .position(is_entry)
            .expect("the request carries the entry row");
        assert!(
            placed < leading_system_rows(request),
            "request {call} carries the entry row in its leading System prefix"
        );
    }

    // A fork child copies that row and writes one of its own: its request
    // leaves the copied row out and places its own.
    let mut child = parent.agent.session().fork();
    child
        .set_build_state(meerkat_core::SessionBuildState::default())
        .expect("test session build state should serialize");
    let mut child = Rig::declared_with(child, prefix_only).await;
    child
        .agent
        .session_mut()
        .set_session_instruction(instruction_write("tone", 1, "Answer briefly."))
        .unwrap();
    assert!(matches!(
        child
            .agent
            .apply_run_start_operator_instructions(InstructionRunStart::FreshRun, None)
            .unwrap(),
        RunStartInstructionOutcome::Applied { .. }
    ));
    let requests = requests_of_a_run(&mut child, 1).await;
    assert_eq!(
        child
            .agent
            .session()
            .messages()
            .iter()
            .filter(|row| is_entry(row))
            .count(),
        2,
        "the child's transcript holds the copied row and its own"
    );
    for (call, request) in requests.iter().enumerate() {
        let entries = request
            .iter()
            .filter(|row| is_entry(row))
            .collect::<Vec<_>>();
        assert_eq!(
            entries.len(),
            1,
            "request {call} leaves the copied row out: {entries:?}"
        );
        assert!(
            matches!(
                entries[0],
                Message::System(system) if system.content.contains("Answer briefly.")
            ),
            "request {call} carries the child's own entry row"
        );
    }
}

/// An answer that [`verdict_schema`] takes.
const VERDICT: &str = r#"{"verdict":"fine"}"#;

fn verdict_schema() -> OutputSchema {
    OutputSchema::new(serde_json::json!({
        "type": "object",
        "properties": { "verdict": { "type": "string" } },
        "required": ["verdict"],
        "additionalProperties": false
    }))
    .expect("a valid schema")
}

/// A request for structured output carries the schema section in its
/// leading System row; the transcript never holds it.
#[tokio::test]
async fn a_request_with_a_schema_section_holds_the_assistant_rows_of_its_transcript() {
    let mut rig = Rig::declared_with(session_with_varied_answers(2), |builder| {
        builder.output_schema(verdict_schema())
    })
    .await;
    rig.client.answer_with(VERDICT);
    let requests = requests_of_a_run(&mut rig, 1).await;
    let holds_the_section = |rows: &[Message]| {
        matches!(
            rows.first(),
            Some(Message::System(system))
                if system.content.contains(OUTPUT_SCHEMA_INSTRUCTIONS_OPEN)
        )
    };
    for (call, request) in requests.iter().enumerate() {
        assert!(
            holds_the_section(request),
            "request {call} carries the schema section in its leading System row"
        );
    }
    assert!(
        !holds_the_section(rig.agent.session().messages()),
        "the transcript does not hold the section"
    );
}

/// A blob store that holds what it is given.
#[derive(Default)]
struct HeldBlobs {
    blobs: Mutex<HashMap<BlobId, BlobPayload>>,
}

#[async_trait]
impl BlobStore for HeldBlobs {
    async fn put_image(&self, media_type: &str, data: &str) -> Result<BlobRef, BlobStoreError> {
        let blob_id = meerkat_core::content_blob_id(media_type, data);
        self.blobs.lock().unwrap().insert(
            blob_id.clone(),
            BlobPayload {
                blob_id: blob_id.clone(),
                media_type: media_type.to_string(),
                data: data.to_string(),
            },
        );
        Ok(BlobRef {
            blob_id,
            media_type: media_type.to_string(),
        })
    }

    async fn get(&self, blob_id: &BlobId) -> Result<BlobPayload, BlobStoreError> {
        self.blobs
            .lock()
            .unwrap()
            .get(blob_id)
            .cloned()
            .ok_or_else(|| BlobStoreError::NotFound(blob_id.clone()))
    }

    async fn delete(&self, blob_id: &BlobId) -> Result<(), BlobStoreError> {
        self.blobs.lock().unwrap().remove(blob_id);
        Ok(())
    }

    fn is_persistent(&self) -> bool {
        false
    }
}

/// A session with varied answers whose last turn asked about an image the
/// transcript holds by reference to `store`. Answers the session and the
/// image's bytes.
async fn session_with_a_stored_image(store: &HeldBlobs) -> (Session, String) {
    use base64::Engine as _;
    let bytes = base64::engine::general_purpose::STANDARD.encode("PNG photo of a harbour");
    let stored = store
        .put_image("image/png", &bytes)
        .await
        .expect("the store takes the image");
    let mut session = session_with_varied_answers(2);
    session.push(Message::User(UserMessage::with_blocks(vec![
        ContentBlock::Text {
            text: "what does the photo show?".to_string(),
        },
        ContentBlock::Image {
            media_type: "image/png".to_string(),
            data: ImageData::Blob {
                blob_id: stored.blob_id,
            },
        },
    ])));
    session.push(assistant(
        vec![AssistantBlock::Text {
            text: "a harbour at dusk".to_string(),
            meta: None,
        }],
        StopReason::EndTurn,
    ));
    (session, bytes)
}

/// The images the user rows of `rows` hold, in order.
fn user_images(rows: &[Message]) -> Vec<ImageData> {
    rows.iter()
        .filter_map(|row| match row {
            Message::User(user) => Some(user.content.iter()),
            _ => None,
        })
        .flatten()
        .filter_map(|block| match block {
            ContentBlock::Image { data, .. } => Some(data.clone()),
            _ => None,
        })
        .collect()
}

/// A request carries an image the transcript holds by reference with its
/// bytes: the user row is rewritten for the request, between assistant
/// rows that are not.
#[tokio::test]
async fn a_request_whose_image_is_hydrated_holds_the_assistant_rows_of_its_transcript() {
    let store = Arc::new(HeldBlobs::default());
    let (session, bytes) = session_with_a_stored_image(&store).await;
    let mut rig = Rig::declared_with(session, move |builder| {
        builder.with_blob_store(store as Arc<dyn BlobStore>)
    })
    .await;
    let requests = requests_of_a_run(&mut rig, 1).await;
    for (call, request) in requests.iter().enumerate() {
        assert_eq!(
            user_images(request),
            [ImageData::Inline {
                data: bytes.clone()
            }],
            "request {call} carries the image's bytes"
        );
    }
    assert!(
        matches!(
            user_images(rig.agent.session().messages()).as_slice(),
            [ImageData::Blob { .. }]
        ),
        "the transcript keeps the reference"
    );
}

/// The length of the longest tool result text among `rows`.
fn longest_tool_result(rows: &[Message]) -> usize {
    rows.iter()
        .filter_map(|row| match row {
            Message::ToolResults { results, .. } => results
                .iter()
                .map(|result| result.text_content().len())
                .max(),
            _ => None,
        })
        .max()
        .unwrap_or(0)
}

/// A request that would pass the size its client declares carries the open
/// run's own tool result cut for it; the transcript keeps the result whole.
/// The compaction check of that boundary read the measures and the budget
/// of the request as it was composed, before the cut.
#[tokio::test]
async fn a_request_whose_tool_result_is_bounded_holds_the_assistant_rows_of_its_transcript() {
    const RESULT_BYTES: usize = 300_000;
    let mut rig = Rig::declared(session_with_varied_answers(2)).await;
    rig.client.cap_requests_at(100_000);
    rig.tool.return_bytes(RESULT_BYTES);
    let requests = requests_of_a_run(&mut rig, 1).await;
    assert_eq!(
        longest_tool_result(rig.agent.session().messages()),
        RESULT_BYTES,
        "the transcript keeps the result whole"
    );
    let carried = longest_tool_result(&requests[1]);
    assert!(
        (1..RESULT_BYTES).contains(&carried),
        "the request after the call carries the result cut for it: {carried} bytes"
    );
}

// ---------------------------------------------------------------------------
// The pressure estimates of a model call
// ---------------------------------------------------------------------------

/// The budget a compaction check reads of the request its boundary composed
/// is that of a full walk of the request the model then receives: its
/// estimated input is the token estimate of those rows and one token of
/// framing for each. Here a tool loop whose every request carries a schema
/// section and a hydrated image, and a check stands before each of them.
#[tokio::test]
async fn the_budget_a_check_reads_is_that_of_a_full_walk_of_the_request() {
    let store = Arc::new(HeldBlobs::default());
    let (session, bytes) = session_with_a_stored_image(&store).await;
    let mut rig = Rig::declared_with(session, move |builder| {
        builder
            .with_blob_store(store as Arc<dyn BlobStore>)
            .output_schema(verdict_schema())
    })
    .await;
    rig.client.answer_with(VERDICT);
    let requests = requests_of_a_run(&mut rig, 2).await;
    for (call, request) in requests.iter().enumerate() {
        assert_eq!(
            user_images(request),
            [ImageData::Inline {
                data: bytes.clone()
            }],
            "request {call} carries the image's bytes"
        );
    }

    let seen = rig.seen();
    let mut read = 0;
    for pair in seen.windows(2) {
        let [Seen::Check(ctx), Seen::Request(request)] = pair else {
            continue;
        };
        let budget = ctx
            .request_context_budget
            .as_ref()
            .expect("the session's model declares a context window");
        assert_eq!(
            budget.estimated_input_tokens,
            estimate_tokens(request).unwrap() + request.len() as u64,
            "the check before request {read} reads the budget of a full walk of that request"
        );
        read += 1;
    }
    assert_eq!(
        read,
        requests.len(),
        "a check stood before every request of the run"
    );
}

/// A session with varied answers whose last turn holds a tool call no
/// estimate can measure: its arguments nest deeper than the JSON layer
/// reads, so the assistant row that holds them cannot be serialized. A
/// round of the agent refuses such arguments where they enter; a transcript
/// handed to a session can hold them.
fn session_with_an_assistant_row_no_estimate_measures() -> Session {
    let depth = 2 * meerkat_core::MAX_JSON_NESTING;
    let mut session = session_with_varied_answers(2);
    session.push(Message::User(UserMessage::text("a nested request")));
    session.push(assistant(
        vec![AssistantBlock::ToolUse {
            id: "nested-call".to_string(),
            name: "probe".into(),
            args: RawValue::from_string(format!("{}{}", "[".repeat(depth), "]".repeat(depth)))
                .unwrap(),
            meta: None,
        }],
        StopReason::ToolUse,
    ));
    session.push(Message::tool_results(vec![probe_result("nested-call")]));
    session.push(assistant(
        vec![AssistantBlock::Text {
            text: "a nested answer".to_string(),
            meta: None,
        }],
        StopReason::EndTurn,
    ));
    session
}

/// An assistant row that cannot be serialized fails every estimate of a
/// transcript that holds it, and each with the same error: the token
/// estimate and the request size estimate of its rows, the measures a
/// compaction check reads (the row count alone, with no estimate), and the
/// budget of a request, which a session whose model declares a context
/// window cannot classify, so that its run ends on that error before any
/// request is sent.
#[tokio::test]
async fn an_assistant_row_that_cannot_be_serialized_fails_every_estimate_alike() {
    let session = session_with_an_assistant_row_no_estimate_measures();
    let view = recomposed_request(&session, session.messages().len());
    let tokens = estimate_tokens(&view).expect_err("the row cannot be measured in tokens");
    let bytes = estimate_request_bytes(&view).expect_err("the row cannot be measured in bytes");
    assert_eq!(
        tokens.to_string(),
        bytes.to_string(),
        "both estimates fail with one error"
    );

    // No declared window: no request is classified, and each check reads
    // the row count of its transcript and no estimate.
    let mut rig = Rig::on(session.clone()).await;
    rig.client.call_tools(1);
    rig.agent
        .run("next".into())
        .await
        .expect("the run completes");
    let seen = rig.seen();
    let mut read = 0;
    for pair in seen.windows(2) {
        let [Seen::Check(ctx), Seen::Request(request)] = pair else {
            continue;
        };
        assert_eq!(
            (
                ctx.message_count,
                ctx.estimated_history_tokens,
                ctx.estimated_request_bytes
            ),
            (request.len(), 0, 0),
            "the check before request {read} counts the rows and reads no estimate"
        );
        assert!(ctx.request_context_budget.is_none());
        read += 1;
    }
    assert_eq!(read, 2, "a check stood before each request of the run");

    // A declared window: the request cannot be classified.
    let mut rig = Rig::declared(session).await;
    let error = rig
        .agent
        .run("next".into())
        .await
        .expect_err("the run ends where its request is classified");
    assert!(
        error.to_string().contains(&tokens.to_string()),
        "the run ends on the estimate's error: {error}"
    );
    assert!(
        rig.requests().is_empty(),
        "no request was sent: {:?}",
        rig.requests()
    );
    let checks = rig
        .seen()
        .into_iter()
        .filter_map(|entry| match entry {
            Seen::Check(ctx) => Some(*ctx),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(checks.len(), 1, "the boundary's check stood: {checks:?}");
    assert_eq!(
        (
            checks[0].estimated_history_tokens,
            checks[0].estimated_request_bytes
        ),
        (0, 0),
        "the check reads no estimate"
    );
    assert!(
        checks[0].request_context_budget.is_none(),
        "the check reads no budget of a request that could not be measured"
    );
}

/// The assistant rows this thread's pressure estimates serialized so far.
fn assistant_row_serializations() -> u64 {
    transcript_passes_on_this_thread(TranscriptPass::AssistantRowSerialization).rows
}

/// A model call measures its transcript twice where the session's model
/// declares a context window: for the compaction check at its boundary and
/// for the budget of its request. An estimate serializes an assistant row
/// to take its length, and that is the part of it whose cost follows the
/// transcript's bytes. The transcript estimates of a run serialize each
/// assistant row once, at the first call that meets it: a later estimate of
/// the row takes what that one measured.
#[tokio::test]
async fn the_transcript_estimates_of_a_run_serialize_each_assistant_row_once() {
    let mut rig = Rig::declared(session_with_varied_answers(12)).await;
    rig.client.call_tools(2);
    let before = assistant_row_serializations();
    rig.agent
        .run("next".into())
        .await
        .expect("the run completes");
    let serialized = assistant_row_serializations() - before;

    let requests = rig.requests();
    assert_eq!(requests.len(), 3, "two tool rounds and the answer");
    assert_eq!(
        assistant_rows(&requests[2]).len(),
        26,
        "the last request carries the 24 assistant rows of the resumed transcript and the \
         run's two tool calls"
    );
    // Beside its transcript a check estimates, by themselves, the rows
    // appended since the last answered request, to project the next input:
    // the one assistant row each tool round appended, at the check after it.
    assert_eq!(
        serialized,
        26 + 2,
        "the run's estimates serialized each of the 26 assistant rows once for the transcript, \
         and the two rows its tool rounds appended once more for a check's input projection"
    );
}

/// One retry, at once: the policy of a rig whose client fails a call.
fn one_quick_retry() -> meerkat_core::retry::RetryPolicy {
    meerkat_core::retry::RetryPolicy {
        max_retries: 1,
        initial_delay: std::time::Duration::from_millis(1),
        max_delay: std::time::Duration::from_millis(1),
        multiplier: 1.0,
        call_timeout: None,
        stream_inactivity_timeout: None,
    }
}

/// What a run showed, by kind.
fn kinds(seen: &[Seen]) -> Vec<&'static str> {
    seen.iter()
        .map(|entry| match entry {
            Seen::Check(_) => "check",
            Seen::Window(_) => "window",
            Seen::Request(_) => "request",
        })
        .collect()
}

/// A request that is sent again after a provider failure is classified
/// again before it goes out. The budget of the retried request takes the
/// kept sums as the first request's did: the retry serializes no assistant
/// row again.
#[tokio::test]
async fn a_retried_request_serializes_no_assistant_row_again() {
    let mut rig = Rig::declared_with(session_with_varied_answers(12), |builder| {
        builder.retry_policy(one_quick_retry())
    })
    .await;
    rig.client.fail_calls(1);
    let before = assistant_row_serializations();
    rig.agent
        .run("next".into())
        .await
        .expect("the run completes after one retry");
    let serialized = assistant_row_serializations() - before;

    let requests = rig.requests();
    assert_eq!(requests.len(), 2, "the failed call and its retry");
    assert_eq!(
        requests[0], requests[1],
        "the retry sends the request again"
    );
    assert_eq!(assistant_rows(&requests[1]).len(), 24);
    assert_eq!(
        serialized, 24,
        "the run's estimates serialized each of the 24 assistant rows once: the budget of the \
         retried request serialized none again"
    );
}

/// A compaction check that finds no measures of a composition projects for
/// itself. Here it is the check a retried request is put to when it passes
/// the size its client declares by then: the boundary's own check took the
/// composition's measures before the first call. That check's estimate
/// takes the kept sums too, so it serializes no assistant row again, and it
/// reads the measures the boundary's check read.
#[tokio::test]
async fn a_check_that_projects_for_itself_serializes_no_assistant_row_again() {
    let mut rig = Rig::declared_with(session_with_varied_answers(12), |builder| {
        builder.retry_policy(one_quick_retry())
    })
    .await;
    rig.client.fail_calls(1);
    rig.client.cap_requests_after_a_failure(1);
    let before = assistant_row_serializations();
    let error = rig
        .agent
        .run("next".into())
        .await
        .expect_err("the retried request passes the size its client declares by then");
    let serialized = assistant_row_serializations() - before;

    let seen = rig.seen();
    assert_eq!(
        kinds(&seen),
        ["check", "request", "check"],
        "the boundary's check, the failed call, and the check the retried request is put to \
         (the run ended on: {error})"
    );
    let [Seen::Check(at_the_boundary), _, Seen::Check(at_the_retry)] = seen.as_slice() else {
        panic!("three entries of those kinds");
    };
    assert_eq!(
        (
            at_the_retry.message_count,
            at_the_retry.estimated_history_tokens,
            at_the_retry.estimated_request_bytes
        ),
        (
            at_the_boundary.message_count,
            at_the_boundary.estimated_history_tokens,
            at_the_boundary.estimated_request_bytes
        ),
        "the check that projects for itself reads the measures the boundary's check read"
    );
    assert_eq!(
        serialized, 24,
        "the run's estimates serialized each of the 24 assistant rows once: neither the \
         retried request's budget nor the check that projects for itself serialized one again"
    );
}
