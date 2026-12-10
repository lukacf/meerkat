//! Rows for product guidance at a run start, through the real agent loop.
//!
//! A build matches a product guidance to its session and the session's
//! document authority holds where the session stands. Here an agent is built
//! over a session that is owed the text (a build continued it) and the rows
//! read what a run does about it: a fresh content run puts one typed
//! skill-context block at the head of its input, once, and records the
//! guidance as given; a text that does not resolve leaves the run whole and
//! is recorded as unavailable; a run of a pending tail and a compaction
//! inside a run give nothing; and a compaction that folds the block away
//! returns the guidance to deferred, so the next fresh run gives it again.
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use crate as meerkat_core;
use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use meerkat_core::compact::{
    COMPACTION_SUMMARY_PREFIX, CompactionContext, CompactionDiscard, CompactionResult,
    CompactionRetained, CompactionSummary, Compactor, SummarizationSource,
    SummarizationSourceBudget,
};
use meerkat_core::event::AgentEvent;
use meerkat_core::skills::{
    ResolvedSkill, SkillCollection, SkillDescriptor, SkillEngine, SkillError, SkillFilter,
    SkillKey, SkillName, SkillRuntime,
};
use meerkat_core::types::{ContentBlock, InstructionContentDigest, UserMessage};
use meerkat_core::{
    AgentBuilder, AgentError, AgentLlmClient, AgentSessionStore, AgentToolDispatcher,
    AssistantBlock, GuidanceBuildRoad, GuidanceDeferReason, GuidanceRoad,
    GuidanceUnavailableReason, LlmStreamResult, Message, ProductGuidance, Session,
    SessionGuidanceStatus, StopReason, ToolCallView, ToolDef, ToolResult, TurnUsage, Usage,
};
use serde_json::value::RawValue;
use tokio::sync::mpsc;

const NAME: &str = "work-orders";
const DIGEST: &str = "sha256:1111111111111111111111111111111111111111111111111111111111111111";
const GUIDANCE_BODY: &str = "<skill>how to use work orders</skill>";
const COMPACTION_PROMPT: &str = "COMPACT NOW";

pub(super) fn guidance() -> ProductGuidance {
    ProductGuidance::new(
        SkillName::parse(NAME).unwrap(),
        1,
        InstructionContentDigest::new(DIGEST).unwrap(),
    )
    .with_rendered_digest(InstructionContentDigest::for_body(GUIDANCE_BODY))
}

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

/// Answers a compaction summary request with a short summary, and an
/// ordinary request with one tool call while `tool_calls` lasts, then with
/// text. Keeps every ordinary request's messages.
#[derive(Default)]
struct RecordingClient {
    requests: Mutex<Vec<Vec<Message>>>,
    tool_calls: AtomicUsize,
    calls: AtomicUsize,
}

impl RecordingClient {
    fn requests(&self) -> Vec<Vec<Message>> {
        self.requests.lock().unwrap().clone()
    }

    fn call_tool_once(&self) {
        self.tool_calls.store(1, Ordering::SeqCst);
    }
}

#[async_trait]
impl AgentLlmClient for RecordingClient {
    async fn stream_response(
        &self,
        messages: &[Message],
        _tools: &[Arc<ToolDef>],
        _max_tokens: u32,
        _temperature: Option<f32>,
        _provider_params: Option<&meerkat_core::lifecycle::run_primitive::ProviderParamsOverride>,
    ) -> Result<LlmStreamResult, AgentError> {
        let summary_request = messages
            .iter()
            .rev()
            .find_map(|message| match message {
                Message::User(user) => Some(user.text_content()),
                _ => None,
            })
            .is_some_and(|text| text == COMPACTION_PROMPT);
        if summary_request {
            return Ok(text_response("summary"));
        }
        self.requests.lock().unwrap().push(messages.to_vec());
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

struct ProbeTool {
    tools: Arc<[Arc<ToolDef>]>,
}

impl ProbeTool {
    fn new() -> Self {
        Self {
            tools: Arc::from([Arc::new(ToolDef::new(
                "probe",
                "returns",
                serde_json::json!({ "type": "object" }),
            ))]),
        }
    }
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
        Ok(ToolResult::new(call.id.to_string(), "probe ok".to_string(), false).into())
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

/// Compacts once, at the `n`-th model boundary after [`Self::arm`]. Its
/// rebuild keeps every System row and a trailing user request, and folds
/// every other row into the summary, which takes the place of the first row
/// it folds.
#[derive(Default)]
struct ArmedCompactor {
    countdown: AtomicUsize,
    rebuilds: AtomicUsize,
}

impl ArmedCompactor {
    fn arm(&self, boundary: usize) {
        self.countdown.store(boundary, Ordering::SeqCst);
    }

    fn rebuilds(&self) -> usize {
        self.rebuilds.load(Ordering::SeqCst)
    }
}

impl Compactor for ArmedCompactor {
    fn should_compact(&self, _ctx: &CompactionContext) -> bool {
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
        self.rebuilds.fetch_add(1, Ordering::SeqCst);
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

/// A skill engine that holds the guidance's text, or does not, and counts
/// how often it was asked for it.
pub(super) struct GuidanceEngine {
    resolves: AtomicBool,
    asked: AtomicUsize,
    rendered: &'static str,
}

impl GuidanceEngine {
    pub(super) fn new(resolves: bool) -> Arc<Self> {
        Self::with_rendering(resolves, GUIDANCE_BODY)
    }

    fn with_rendering(resolves: bool, rendered: &'static str) -> Arc<Self> {
        Arc::new(Self {
            resolves: AtomicBool::new(resolves),
            asked: AtomicUsize::new(0),
            rendered,
        })
    }

    /// How often the engine was asked to resolve a text.
    pub(super) fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }

    pub(super) fn runtime(self: &Arc<Self>) -> Arc<SkillRuntime> {
        let engine: Arc<Self> = Arc::clone(self);
        Arc::new(SkillRuntime::new(engine))
    }
}

// The mock mirrors the `SkillEngine` trait's `-> impl Future + Send` method
// shapes verbatim.
#[allow(clippy::manual_async_fn)]
impl SkillEngine for GuidanceEngine {
    fn inventory_section(&self) -> impl Future<Output = Result<String, SkillError>> + Send {
        async move { Ok(String::new()) }
    }

    fn resolve_and_render(
        &self,
        keys: &[SkillKey],
    ) -> impl Future<Output = Result<Vec<ResolvedSkill>, SkillError>> + Send {
        self.asked.fetch_add(1, Ordering::SeqCst);
        let resolves = self.resolves.load(Ordering::SeqCst);
        let keys = keys.to_vec();
        async move {
            if !resolves {
                return Err(SkillError::NotFound {
                    key: keys
                        .first()
                        .cloned()
                        .unwrap_or_else(|| guidance().skill_key()),
                });
            }
            Ok(keys
                .into_iter()
                .map(|key| ResolvedSkill {
                    name: key.skill_name.as_str().to_string(),
                    key,
                    rendered_body: self.rendered.to_owned(),
                    byte_size: self.rendered.len(),
                })
                .collect())
        }
    }

    fn collections(&self) -> impl Future<Output = Result<Vec<SkillCollection>, SkillError>> + Send {
        async move { Ok(Vec::new()) }
    }

    fn list_skills(
        &self,
        _filter: &SkillFilter,
    ) -> impl Future<Output = Result<Vec<SkillDescriptor>, SkillError>> + Send {
        async move { Ok(Vec::new()) }
    }

    fn quarantined_diagnostics(
        &self,
    ) -> impl Future<
        Output = Result<Vec<meerkat_core::skills::SkillQuarantineDiagnostic>, SkillError>,
    > + Send {
        async move { Ok(Vec::new()) }
    }

    fn health_snapshot(
        &self,
    ) -> impl Future<Output = Result<meerkat_core::skills::SourceHealthSnapshot, SkillError>> + Send
    {
        async move { Ok(meerkat_core::skills::SourceHealthSnapshot::default()) }
    }

    fn list_artifacts(
        &self,
        key: &SkillKey,
    ) -> impl Future<Output = Result<Vec<meerkat_core::skills::SkillArtifact>, SkillError>> + Send
    {
        let missing = key.clone();
        async move { Err(SkillError::NotFound { key: missing }) }
    }

    fn read_artifact(
        &self,
        key: &SkillKey,
        _artifact_path: &str,
    ) -> impl Future<Output = Result<meerkat_core::skills::SkillArtifactContent, SkillError>> + Send
    {
        let missing = key.clone();
        async move { Err(SkillError::NotFound { key: missing }) }
    }

    fn invoke_function(
        &self,
        key: &SkillKey,
        _function_name: &meerkat_core::skills::SkillFunctionName,
        _arguments: meerkat_core::event::ToolCallArguments,
    ) -> impl Future<Output = Result<meerkat_core::skills::SkillFunctionOutput, SkillError>> + Send
    {
        let missing = key.clone();
        async move { Err(SkillError::NotFound { key: missing }) }
    }
}

type TestAgent = meerkat_core::Agent<RecordingClient, ProbeTool, NoopStore>;

/// What a row drives: the agent, and what it reads afterwards.
struct Rig {
    agent: TestAgent,
    client: Arc<RecordingClient>,
    compactor: Arc<ArmedCompactor>,
    events: mpsc::Receiver<AgentEvent>,
}

/// An agent over `session` whose build matched the guidance on an open
/// road, with `engine` as its skill engine when it has one.
async fn rig(session: Session, engine: Option<&Arc<GuidanceEngine>>) -> Rig {
    rig_on(session, engine, GuidanceBuildRoad::Open).await
}

/// An agent over `session` whose build matched the guidance and said `road`
/// of the run-start road, with `engine` as its skill engine when it has
/// one.
async fn rig_on(
    session: Session,
    engine: Option<&Arc<GuidanceEngine>>,
    road: GuidanceBuildRoad,
) -> Rig {
    let client = Arc::new(RecordingClient::default());
    let compactor = Arc::new(ArmedCompactor::default());
    let (tx, events) = mpsc::channel(1024);
    let host_compactor: Arc<dyn Compactor> = compactor.clone();
    let mut builder = AgentBuilder::new()
        .resume_session(session)
        .with_turn_state_handle(Arc::new(
            crate::agent::test_turn_state_handle::TestTurnStateHandle::new(),
        ))
        .compactor(host_compactor)
        .with_default_event_tx(tx)
        .with_product_guidance(vec![guidance()], road);
    if let Some(engine) = engine {
        builder = builder.with_skill_engine(engine.runtime());
    }
    let agent = builder
        .build_standalone(
            Arc::clone(&client),
            Arc::new(ProbeTool::new()),
            Arc::new(NoopStore),
        )
        .await;
    Rig {
        agent,
        client,
        compactor,
        events,
    }
}

/// A session with its prompt and one exchange.
fn conversed_session() -> Session {
    let mut session = Session::new();
    session
        .set_build_state(meerkat_core::SessionBuildState::default())
        .expect("test session build state should serialize");
    session.append_system_message("You are a careful assistant.");
    session.push(Message::User(UserMessage::text("hello")));
    session.push(Message::BlockAssistant(
        meerkat_core::BlockAssistantMessage {
            blocks: vec![AssistantBlock::Text {
                text: "hi".to_string(),
                meta: None,
            }],
            stop_reason: Some(StopReason::EndTurn),
            identity: meerkat_core::types::TranscriptMessageIdentity::default(),
            created_at: meerkat_core::types::message_timestamp_now(),
            assistant_message_id: None,
        },
    ));
    session
}

/// A session a build continued with the guidance's tools: it is owed the
/// text at its next fresh run start.
pub(super) fn owe_guidance(session: &mut Session) {
    let observed = session
        .observe_guidance_at_build(&guidance(), true, false, false, GuidanceBuildRoad::Open)
        .unwrap();
    assert_eq!(observed, Some(AWAITING_RUN_START));
}

fn owed_session() -> Session {
    let mut session = conversed_session();
    owe_guidance(&mut session);
    session
}

pub(super) const AWAITING_RUN_START: SessionGuidanceStatus = SessionGuidanceStatus::Deferred {
    reason: GuidanceDeferReason::AwaitingRunStart,
};
const GIVEN_AT_RUN_START: SessionGuidanceStatus = SessionGuidanceStatus::Given {
    road: GuidanceRoad::RunStart,
};

pub(super) fn status(session: &Session) -> Option<SessionGuidanceStatus> {
    session
        .guidance_state()
        .unwrap()
        .and_then(|state| state.of(NAME).map(|record| record.status))
}

pub(super) fn is_guidance_block(block: &ContentBlock) -> bool {
    matches!(block, ContentBlock::SkillContext { skill_key, .. } if *skill_key == guidance().skill_key())
}

/// For each conversational user message of `messages`, in order, how many
/// guidance blocks it holds.
pub(super) fn guidance_blocks(messages: &[Message]) -> Vec<usize> {
    messages
        .iter()
        .filter_map(|message| match message {
            Message::User(user) if user.transcript_role.is_conversational() => Some(
                user.content
                    .iter()
                    .filter(|block| is_guidance_block(block))
                    .count(),
            ),
            _ => None,
        })
        .collect()
}

/// The skill activations the events announce: for each, its keys and bytes.
fn skill_activations(events: &mut mpsc::Receiver<AgentEvent>) -> Vec<(Vec<SkillKey>, usize)> {
    let mut activations = Vec::new();
    while let Ok(event) = events.try_recv() {
        if let AgentEvent::SkillsResolved {
            skills,
            injection_bytes,
        } = event
        {
            activations.push((skills, injection_bytes));
        }
    }
    activations
}

/// A fresh content run gives a guidance its session is owed: one typed block
/// at the head of the run's input, which the model reads; the authority then
/// holds the guidance as given, the activation is announced once, and the
/// next run carries nothing and asks the engine nothing.
#[tokio::test]
async fn a_fresh_run_gives_an_owed_guidance_once_at_the_head_of_its_input() {
    let engine = GuidanceEngine::new(true);
    let mut rig = rig(owed_session(), Some(&engine)).await;
    assert_eq!(guidance_blocks(rig.agent.session().messages()), vec![0]);

    rig.agent.run("the first run".into()).await.unwrap();
    assert_eq!(guidance_blocks(rig.agent.session().messages()), vec![0, 1]);
    let input = rig
        .agent
        .session()
        .messages()
        .iter()
        .rev()
        .find_map(|message| match message {
            Message::User(user) => Some(user.clone()),
            _ => None,
        })
        .expect("the run's input");
    assert!(
        matches!(
            input.content.first(),
            Some(ContentBlock::SkillContext { text, .. }) if text == GUIDANCE_BODY
        ),
        "the block is the head of the run's input and holds the text: {:?}",
        input.content
    );
    assert_eq!(
        guidance_blocks(&rig.client.requests()[0]),
        vec![0, 1],
        "the run's first model request carries the block"
    );
    assert_eq!(status(rig.agent.session()), Some(GIVEN_AT_RUN_START));
    assert_eq!(
        skill_activations(&mut rig.events),
        vec![(vec![guidance().skill_key()], GUIDANCE_BODY.len())],
        "the activation is announced once, as the typed skill activation it is"
    );
    assert_eq!(engine.asked(), 1);

    rig.agent.run("the second run".into()).await.unwrap();
    assert_eq!(
        guidance_blocks(rig.agent.session().messages()),
        vec![0, 1, 0],
        "the next run carries none"
    );
    assert_eq!(
        engine.asked(),
        1,
        "a guidance that is given is not resolved"
    );
    assert!(skill_activations(&mut rig.events).is_empty());
}

/// A build matched the guidance, and the session is not owed it: it has no
/// record, or it was born with the text. No run resolves or adds anything.
#[tokio::test]
async fn a_guidance_that_is_not_owed_is_never_resolved() {
    let mut born = conversed_session();
    born.observe_guidance_at_build(&guidance(), true, true, true, GuidanceBuildRoad::Open)
        .unwrap();
    for session in [conversed_session(), born] {
        let before = status(&session);
        let engine = GuidanceEngine::new(true);
        let mut rig = rig(session, Some(&engine)).await;
        rig.agent.run("a run".into()).await.unwrap();
        assert_eq!(guidance_blocks(rig.agent.session().messages()), vec![0, 0]);
        assert_eq!(engine.asked(), 0);
        assert_eq!(status(rig.agent.session()), before);
    }
}

/// A host's replacement of the system prompt under the key `primary`: the
/// first one adopts row 0, a later one names the version it replaces.
fn replace_prompt(
    session: &mut Session,
    expected_version: Option<meerkat_core::types::SystemPromptVersion>,
    content: &str,
) {
    session
        .update_system_prompt(meerkat_core::SystemPromptUpdateRequest {
            key: meerkat_core::types::SystemPromptKey::new("primary").unwrap(),
            target_message_index: expected_version.is_none().then_some(0),
            expected_version,
            content: content.to_string(),
            actor: Some("host".to_string()),
            expected_parent_revision: None,
        })
        .unwrap();
}

/// A host replaced the prompt of a session born with the text, and the text
/// went with it: the next fresh run gives the guidance once, as one block at
/// the head of its input, and the run after that carries nothing. A later
/// replacement of the prompt, on the session now given the text at a run
/// start, changes nothing.
#[tokio::test]
async fn a_replaced_birth_prompt_then_a_fresh_run_gives_the_guidance_once() {
    let mut born = conversed_session();
    born.observe_guidance_at_build(&guidance(), true, true, true, GuidanceBuildRoad::Open)
        .unwrap();
    replace_prompt(&mut born, None, "The host's own prompt.");
    assert_eq!(status(&born), Some(AWAITING_RUN_START));

    let engine = GuidanceEngine::new(true);
    let mut rig = rig(born, Some(&engine)).await;
    rig.agent.run("the first run".into()).await.unwrap();
    assert_eq!(guidance_blocks(rig.agent.session().messages()), vec![0, 1]);
    assert_eq!(
        guidance_blocks(&rig.client.requests()[0]),
        vec![0, 1],
        "the run's first model request carries the block"
    );
    assert_eq!(status(rig.agent.session()), Some(GIVEN_AT_RUN_START));
    assert_eq!(engine.asked(), 1);

    replace_prompt(
        rig.agent.session_mut(),
        Some(meerkat_core::types::SystemPromptVersion::INITIAL),
        "The host's second prompt.",
    );
    assert_eq!(status(rig.agent.session()), Some(GIVEN_AT_RUN_START));
    rig.agent.run("the second run".into()).await.unwrap();
    assert_eq!(
        guidance_blocks(rig.agent.session().messages()),
        vec![0, 1, 0],
        "the next run carries none"
    );
    assert_eq!(
        engine.asked(),
        1,
        "a guidance that is given is not resolved"
    );
}

const UNAVAILABLE_GOVERNED_HOST: SessionGuidanceStatus = SessionGuidanceStatus::Unavailable {
    reason: GuidanceUnavailableReason::GovernedHost,
};

/// A session with its prompt and nothing else: one a build just created.
fn new_session() -> Session {
    let mut session = Session::new();
    session
        .set_build_state(meerkat_core::SessionBuildState::default())
        .expect("test session build state should serialize");
    session.append_system_message("You are a careful assistant.");
    session
}

/// A session a governed runtime created without the text in its first
/// prompt: its first fresh run, which is its birth, carries the block once
/// and the model reads it; the run after it carries none.
#[tokio::test]
async fn a_governed_agent_gives_a_created_session_the_text_at_its_first_run_once() {
    let road = GuidanceBuildRoad::GovernedHost;
    let mut created = new_session();
    let observed = created
        .observe_guidance_at_build(&guidance(), true, true, false, road)
        .unwrap();
    assert_eq!(
        observed,
        Some(SessionGuidanceStatus::Deferred {
            reason: GuidanceDeferReason::AwaitingFirstRun
        })
    );

    let engine = GuidanceEngine::new(true);
    let mut rig = rig_on(created, Some(&engine), road).await;
    rig.agent.run("the first run".into()).await.unwrap();
    assert_eq!(guidance_blocks(rig.agent.session().messages()), vec![1]);
    assert_eq!(
        guidance_blocks(&rig.client.requests()[0]),
        vec![1],
        "the first run's model request carries the block"
    );
    assert_eq!(status(rig.agent.session()), Some(GIVEN_AT_RUN_START));
    assert_eq!(engine.asked(), 1);

    rig.agent.run("the second run".into()).await.unwrap();
    assert_eq!(guidance_blocks(rig.agent.session().messages()), vec![1, 0]);
    assert_eq!(engine.asked(), 1, "the text is given once");
}

/// A governed agent gives a session that existed before nothing, however
/// the text came to be due (its tools gained the order tools, a compaction
/// folded the block away, a host replaced the first prompt), and with or
/// without a rebuild of the agent in between: no run carries a block, the
/// engine is never asked, and the session reads unavailable, governed host.
#[tokio::test]
async fn a_governed_agent_gives_a_session_that_existed_before_nothing() {
    let road = GuidanceBuildRoad::GovernedHost;
    let cases: [(&str, fn() -> Session); 3] = [
        ("gained the tools", owed_session),
        ("folded", || {
            // Given at an earlier run start, then folded away.
            let mut session = owed_session();
            session
                .give_guidance_at_run_start(
                    NAME,
                    meerkat_core::InstructionRunStart::FreshRun,
                    Some(&InstructionContentDigest::for_body(GUIDANCE_BODY)),
                    GuidanceBuildRoad::Open,
                )
                .unwrap();
            assert!(session.fold_guidance(NAME).unwrap());
            session
        }),
        ("first prompt replaced", || {
            let mut session = conversed_session();
            session
                .observe_guidance_at_build(&guidance(), true, true, true, GuidanceBuildRoad::Open)
                .unwrap();
            replace_prompt(&mut session, None, "The host's own prompt.");
            session
        }),
    ];
    for rebuild in [false, true] {
        for (case, make) in cases {
            let mut session = make();
            assert!(session.guidance_is_deferred(NAME).unwrap(), "{case}");
            let user_rows_before = guidance_blocks(session.messages()).len();
            if rebuild {
                session
                    .observe_guidance_at_build(&guidance(), true, false, false, road)
                    .unwrap();
                assert_eq!(status(&session), Some(UNAVAILABLE_GOVERNED_HOST), "{case}");
            }
            let engine = GuidanceEngine::new(true);
            let mut rig = rig_on(session, Some(&engine), road).await;
            rig.agent.run("a governed run".into()).await.unwrap();
            assert_eq!(
                guidance_blocks(rig.agent.session().messages()),
                vec![0; user_rows_before + 1],
                "{case}, rebuild {rebuild}: no run carries the text"
            );
            assert_eq!(engine.asked(), 0, "{case}, rebuild {rebuild}");
            assert!(
                skill_activations(&mut rig.events).is_empty(),
                "{case}, rebuild {rebuild}"
            );
            assert_eq!(
                status(rig.agent.session()),
                Some(UNAVAILABLE_GOVERNED_HOST),
                "{case}, rebuild {rebuild}"
            );
        }
    }
}

/// A fork that carried the text (its copied rows hold the block that gave
/// it) is given nothing again: its first fresh run carries no second block
/// and asks the engine nothing. A fork whose rows dropped the block is a
/// session created now: its first fresh run gives the text once. Both hold
/// on an open road and on a governed one.
#[tokio::test]
async fn a_fork_is_given_the_text_at_its_first_run_only_when_its_rows_dropped_it() {
    let engine = GuidanceEngine::new(true);
    let mut source = rig(owed_session(), Some(&engine)).await;
    source.agent.run("the giving run".into()).await.unwrap();
    assert_eq!(
        guidance_blocks(source.agent.session().messages()),
        vec![0, 1]
    );
    let source = source.agent.session().clone();

    for road in [GuidanceBuildRoad::Open, GuidanceBuildRoad::GovernedHost] {
        let kept = source.fork();
        assert_eq!(status(&kept), Some(GIVEN_AT_RUN_START), "{road:?}");
        let engine = GuidanceEngine::new(true);
        let mut rig = rig_on(kept, Some(&engine), road).await;
        rig.agent.run("the fork's first run".into()).await.unwrap();
        assert_eq!(
            guidance_blocks(rig.agent.session().messages()),
            vec![0, 1, 0],
            "{road:?}: a fork that holds the text is given no second one"
        );
        assert_eq!(engine.asked(), 0, "{road:?}");
        assert_eq!(
            status(rig.agent.session()),
            Some(GIVEN_AT_RUN_START),
            "{road:?}"
        );

        // A prefix that ends before the giving run's input.
        let dropped = source.fork_at(3);
        assert_eq!(guidance_blocks(dropped.messages()), vec![0], "{road:?}");
        assert_eq!(
            status(&dropped),
            Some(SessionGuidanceStatus::Deferred {
                reason: GuidanceDeferReason::AwaitingFirstRun
            }),
            "{road:?}"
        );
        let engine = GuidanceEngine::new(true);
        let mut rig = rig_on(dropped, Some(&engine), road).await;
        rig.agent.run("the fork's first run".into()).await.unwrap();
        assert_eq!(
            guidance_blocks(rig.agent.session().messages()),
            vec![0, 1],
            "{road:?}: a fork that dropped the text is given it"
        );
        assert_eq!(
            status(rig.agent.session()),
            Some(GIVEN_AT_RUN_START),
            "{road:?}"
        );
        rig.agent.run("the fork's second run".into()).await.unwrap();
        assert_eq!(
            guidance_blocks(rig.agent.session().messages()),
            vec![0, 1, 0],
            "{road:?}: once"
        );
        assert_eq!(engine.asked(), 1, "{road:?}");
    }
}

/// A text that does not resolve never fails a run: the run goes on without
/// it, the authority holds the guidance as unavailable, and no later run of
/// this build tries again.
#[tokio::test]
async fn a_text_that_does_not_resolve_leaves_the_run_whole_and_reads_unavailable() {
    let unresolved = Some(SessionGuidanceStatus::Unavailable {
        reason: GuidanceUnavailableReason::Unresolved,
    });
    // An engine that does not hold the text, and no engine at all.
    let failing = GuidanceEngine::new(false);
    for engine in [Some(&failing), None] {
        let mut rig = rig(owed_session(), engine).await;
        let result = rig.agent.run("a run".into()).await.unwrap();
        assert_eq!(result.text, "done", "the run completes");
        assert_eq!(guidance_blocks(rig.agent.session().messages()), vec![0, 0]);
        assert_eq!(status(rig.agent.session()), unresolved);
        assert!(skill_activations(&mut rig.events).is_empty());

        rig.agent.run("another run".into()).await.unwrap();
        assert_eq!(
            guidance_blocks(rig.agent.session().messages()),
            vec![0, 0, 0]
        );
        assert_eq!(status(rig.agent.session()), unresolved);
    }
    assert_eq!(
        failing.asked(),
        1,
        "an unavailable text is not asked for again"
    );
}

/// A run whose own caller references the guidance's skill carries one block
/// of it, the caller's, and the guidance is given by it.
#[tokio::test]
async fn a_run_whose_caller_references_the_guidance_carries_one_block() {
    let engine = GuidanceEngine::new(true);
    let mut rig = rig(owed_session(), Some(&engine)).await;
    rig.agent.pending_skill_references = Some(vec![guidance().skill_key()]);
    rig.agent.run("a run".into()).await.unwrap();
    assert_eq!(guidance_blocks(rig.agent.session().messages()), vec![0, 1]);
    assert_eq!(status(rig.agent.session()), Some(GIVEN_AT_RUN_START));
    assert_eq!(
        skill_activations(&mut rig.events),
        vec![(vec![guidance().skill_key()], GUIDANCE_BODY.len())],
        "the caller's activation is the only one announced"
    );
    assert_eq!(
        engine.asked(),
        1,
        "the text is resolved once, for the caller"
    );
}

#[tokio::test]
async fn a_callers_truncated_skill_block_is_not_a_guidance_receipt() {
    let engine = GuidanceEngine::with_rendering(true, "part of the text");
    let mut rig = rig(owed_session(), Some(&engine)).await;
    rig.agent.pending_skill_references = Some(vec![guidance().skill_key()]);
    rig.agent.run("a run".into()).await.unwrap();
    assert_eq!(guidance_blocks(rig.agent.session().messages()), vec![0, 1]);
    assert_eq!(
        status(rig.agent.session()),
        Some(SessionGuidanceStatus::Unavailable {
            reason: GuidanceUnavailableReason::Unresolved,
        })
    );
    assert_eq!(engine.asked(), 1, "the caller's block is not duplicated");
}

/// A run of a pending tail appends no input, so nothing is given by it: the
/// guidance stays owed until the next content run.
#[tokio::test]
async fn a_run_of_a_pending_tail_gives_nothing() {
    let engine = GuidanceEngine::new(true);
    let mut session = owed_session();
    session.push(Message::User(UserMessage::text("a request that waits")));
    let mut rig = rig(session, Some(&engine)).await;
    rig.agent.run_pending().await.unwrap();
    assert_eq!(guidance_blocks(rig.agent.session().messages()), vec![0, 0]);
    assert_eq!(status(rig.agent.session()), Some(AWAITING_RUN_START));
    assert_eq!(engine.asked(), 0);

    rig.agent.run("a content run".into()).await.unwrap();
    assert_eq!(
        guidance_blocks(rig.agent.session().messages()),
        vec![0, 0, 1]
    );
    assert_eq!(status(rig.agent.session()), Some(GIVEN_AT_RUN_START));
}

/// A compaction at the start of the run that gives the guidance keeps the
/// run's input, and the block with it: the guidance stays given.
#[tokio::test]
async fn a_compaction_at_the_giving_run_start_keeps_the_block() {
    let engine = GuidanceEngine::new(true);
    let mut rig = rig(owed_session(), Some(&engine)).await;
    rig.compactor.arm(1);
    rig.agent.run("the giving run".into()).await.unwrap();
    assert_eq!(rig.compactor.rebuilds(), 1, "the compaction ran");
    assert_eq!(
        guidance_blocks(rig.agent.session().messages()),
        vec![1],
        "the rebuilt transcript holds the run's input with its block"
    );
    assert_eq!(status(rig.agent.session()), Some(GIVEN_AT_RUN_START));

    rig.agent.run("the next run".into()).await.unwrap();
    assert_eq!(
        guidance_blocks(rig.agent.session().messages()),
        vec![1, 0],
        "nothing is given twice"
    );
    assert_eq!(engine.asked(), 1);
}

/// A compaction at the start of a later run folds the block away: the
/// authority holds the guidance as deferred by the fold, the run that
/// compacted carries no new block, and the next fresh run gives it again.
#[tokio::test]
async fn a_fold_at_a_later_run_start_defers_the_guidance_and_the_next_fresh_run_gives_it_again() {
    let engine = GuidanceEngine::new(true);
    let mut rig = rig(owed_session(), Some(&engine)).await;
    rig.agent.run("the giving run".into()).await.unwrap();
    assert_eq!(status(rig.agent.session()), Some(GIVEN_AT_RUN_START));

    rig.compactor.arm(1);
    rig.agent.run("the run that compacts".into()).await.unwrap();
    assert_eq!(rig.compactor.rebuilds(), 1, "the compaction ran");
    assert_eq!(
        guidance_blocks(rig.agent.session().messages()),
        vec![0],
        "the block is folded away and the compacting run adds none"
    );
    assert_eq!(
        status(rig.agent.session()),
        Some(SessionGuidanceStatus::Deferred {
            reason: GuidanceDeferReason::Folded,
        })
    );
    assert_eq!(engine.asked(), 1);

    rig.agent.run("the run after".into()).await.unwrap();
    assert_eq!(
        guidance_blocks(rig.agent.session().messages()),
        vec![0, 1],
        "the next fresh run gives it again"
    );
    assert_eq!(status(rig.agent.session()), Some(GIVEN_AT_RUN_START));
    assert_eq!(engine.asked(), 2);
    assert_eq!(skill_activations(&mut rig.events).len(), 2);
}

/// A compaction inside a run folds the block away and gives nothing inside
/// that run: no request of the run after the fold carries a block, and the
/// next fresh run gives it.
#[tokio::test]
async fn a_fold_inside_a_run_gives_nothing_until_the_next_fresh_run() {
    let engine = GuidanceEngine::new(true);
    let mut rig = rig(owed_session(), Some(&engine)).await;
    rig.agent.run("the giving run".into()).await.unwrap();
    let requests_before = rig.client.requests().len();

    rig.client.call_tool_once();
    rig.compactor.arm(2);
    rig.agent
        .run("a run with a tool round".into())
        .await
        .unwrap();
    assert_eq!(
        rig.compactor.rebuilds(),
        1,
        "the compaction ran inside the run"
    );
    let requests = rig.client.requests();
    let after_the_fold = requests.last().expect("the run's last request");
    assert!(
        requests.len() > requests_before + 1,
        "the run had two requests"
    );
    assert!(
        guidance_blocks(after_the_fold)
            .iter()
            .all(|count| *count == 0),
        "no block is added inside the run"
    );
    assert_eq!(
        status(rig.agent.session()),
        Some(SessionGuidanceStatus::Deferred {
            reason: GuidanceDeferReason::Folded,
        })
    );
    assert_eq!(engine.asked(), 1);

    rig.agent.run("the run after".into()).await.unwrap();
    assert_eq!(status(rig.agent.session()), Some(GIVEN_AT_RUN_START));
    assert_eq!(engine.asked(), 2);
    assert_eq!(
        guidance_blocks(rig.agent.session().messages())
            .into_iter()
            .sum::<usize>(),
        1,
        "the transcript holds one block"
    );
}
