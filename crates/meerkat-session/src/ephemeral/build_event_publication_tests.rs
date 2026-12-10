//! What a session's build queues on the session's event channel is
//! published when the build ends, and the skills it left out can be read
//! for the answers of the first turn after it.
//!
//! A build that leaves a preloaded skill out says so with one
//! `skill_resolution_failed` event on the channel the session hands it.
//! The event used to wait on that channel for whatever read the channel
//! next: the first turn, which also gave it to its own sink, or a
//! reconciliation between turns, which did not. A session that ran no turn
//! could never show it, and a caller that reads only a turn's answer never
//! saw it at all.

#![allow(clippy::expect_used, clippy::panic)]

use std::sync::Arc;
use std::time::Duration;

use super::{
    AgentError, AgentEvent, ContentInput, CreateSessionRequest, EphemeralSessionService, InputId,
    ObservedSessionTailKind, RunApplyBoundary, RunResult, SessionAgent, SessionAgentBuilder,
    SessionError, SessionId, SessionSnapshot, SessionTranscriptAuthoritySnapshot, SystemTime,
    TurnToolOverlay, Usage, mpsc,
};
use async_trait::async_trait;
use futures::StreamExt as _;
use meerkat_core::comms::SessionEventCursor;
use meerkat_core::event::agent_event_type;
use meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata;
use meerkat_core::lifecycle::{RunId, RuntimeExecutionKind};
use meerkat_core::service::{
    DeferredPromptPolicy, InitialTurnPolicy, SessionBuildOptions, SessionService, StartTurnRequest,
    StartTurnRuntimeSemantics,
};
use meerkat_core::skills::{SkillKey, SkillName};
use meerkat_core::{
    EventEnvelope, SessionLlmIdentity, SkillResolutionFailure, SkillResolutionFailureReason,
};

/// How long a stream must stay quiet before what it delivered counts as
/// everything it delivered.
const QUIET: Duration = Duration::from_millis(500);

fn llm_identity(model: &str) -> SessionLlmIdentity {
    SessionLlmIdentity {
        model: model.to_string(),
        provider: meerkat_core::Provider::OpenAI,
        self_hosted_server_id: None,
        provider_params: None,
        auth_binding: None,
    }
}

fn builtin(name: &str) -> SkillKey {
    SkillKey::builtin(SkillName::parse(name).expect("a skill name"))
}

/// What a build reports for a preloaded skill it left out.
fn left_out(key: &SkillKey) -> SkillResolutionFailure {
    SkillResolutionFailure::new(
        Some(key.clone()),
        SkillResolutionFailureReason::NotFound { key: key.clone() },
    )
}

/// Builds an agent and, as the factory does for each preloaded skill it
/// leaves out, sends one `skill_resolution_failed` on the channel the session
/// hands the build.
struct LeavesSkillsOutBuilder {
    left_out: Vec<SkillKey>,
    /// How many of the agent's first runs end in an error.
    failing_runs: usize,
    /// The channel the session handed the build, kept so that a row can
    /// queue an event on it between turns, as a part of an agent that
    /// outlives a run does.
    channel: Arc<std::sync::Mutex<Option<mpsc::Sender<AgentEvent>>>>,
}

impl LeavesSkillsOutBuilder {
    fn leaving_out(names: &[&str]) -> Self {
        Self {
            left_out: names.iter().map(|name| builtin(name)).collect(),
            failing_runs: 0,
            channel: Arc::default(),
        }
    }

    /// The agent's first run ends in an error, as a run the model refuses
    /// does; the runs after it complete.
    fn whose_first_run_fails(mut self) -> Self {
        self.failing_runs = 1;
        self
    }
}

/// Runs complete at once, after the first `failing_runs` of them, which end
/// in an error.
struct ProbeAgent {
    session: meerkat_core::Session,
    identity: SessionLlmIdentity,
    transient_turn_context_state: meerkat_core::TransientTurnContextStateHandle,
    failing_runs: usize,
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl SessionAgentBuilder for LeavesSkillsOutBuilder {
    type Agent = ProbeAgent;

    fn session_comms_identity_root(&self) -> meerkat_core::SessionCommsIdentityRoot {
        meerkat_core::SessionCommsIdentityRoot::NotKept
    }

    async fn build_agent(
        &self,
        req: &CreateSessionRequest,
        event_tx: mpsc::Sender<AgentEvent>,
    ) -> Result<Self::Agent, SessionError> {
        for key in &self.left_out {
            let _ = event_tx
                .send(AgentEvent::SkillResolutionFailed {
                    skill_key: Some(key.clone()),
                    reason: SkillResolutionFailureReason::NotFound { key: key.clone() },
                })
                .await;
        }
        *self
            .channel
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(event_tx.clone());
        Ok(ProbeAgent {
            session: meerkat_core::Session::new(),
            identity: llm_identity(&req.model),
            transient_turn_context_state: meerkat_core::TransientTurnContextStateHandle::new(),
            failing_runs: self.failing_runs,
        })
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl SessionAgent for ProbeAgent {
    async fn run_with_events(
        &mut self,
        prompt: ContentInput,
        event_tx: mpsc::Sender<AgentEvent>,
    ) -> Result<RunResult, AgentError> {
        if self.failing_runs > 0 {
            self.failing_runs -= 1;
            return Err(AgentError::InternalError(
                "the model refused the request".to_string(),
            ));
        }
        let session_id = self.session.id().clone();
        let _ = event_tx
            .send(AgentEvent::RunStarted {
                reasoning_effort: None,
                request_reasoning: None,
                identity: meerkat_core::types::TranscriptMessageIdentity::default(),
                session_id: session_id.clone(),
                input: meerkat_core::types::RunInput::Content { content: prompt },
            })
            .await;
        let result = RunResult {
            reasoning_effort: None,
            text: "ran".to_string(),
            session_id: session_id.clone(),
            usage: Usage::default(),
            turns: 1,
            tool_calls: 0,
            terminal_cause_kind: None,
            structured_output: None,
            extraction_error: None,
            schema_warnings: None,
            skill_diagnostics: None,
            run_usage: None,
            request_usage: Vec::new(),
        };
        let _ = event_tx
            .send(AgentEvent::RunCompleted {
                identity: meerkat_core::types::TranscriptMessageIdentity::default(),
                session_id,
                result: result.text.clone(),
                structured_output: None,
                extraction_required: false,
                usage: result.usage.clone().into(),
                terminal_cause_kind: None,
                assistant_message_id: None,
            })
            .await;
        Ok(result)
    }

    fn set_skill_references(&mut self, _refs: Option<Vec<SkillKey>>) {}

    fn set_turn_tool_overlay(
        &mut self,
        _overlay: Option<TurnToolOverlay>,
    ) -> Result<(), AgentError> {
        Ok(())
    }

    fn hot_swap_llm_identity(
        &mut self,
        _client: Arc<dyn meerkat_core::AgentLlmClient>,
        _identity: SessionLlmIdentity,
        _request_policy: meerkat_core::SessionLlmRequestPolicy,
    ) -> Result<(), AgentError> {
        Ok(())
    }

    fn cancel(&mut self) {}

    fn session_id(&self) -> SessionId {
        self.session.id().clone()
    }

    fn snapshot(&self) -> SessionSnapshot {
        SessionSnapshot {
            created_at: SystemTime::now(),
            updated_at: SystemTime::now(),
            message_count: self.session.messages().len(),
            total_tokens: 0,
            usage: Usage::default(),
            last_assistant_text: None,
        }
    }

    fn session_clone(&self) -> Result<meerkat_core::Session, AgentError> {
        Ok(self.session.clone())
    }

    fn session_transcript_authority(
        &self,
    ) -> Result<SessionTranscriptAuthoritySnapshot, AgentError> {
        SessionTranscriptAuthoritySnapshot::from_session(&self.session)
    }

    fn observed_session_tail(&self) -> ObservedSessionTailKind {
        ObservedSessionTailKind::Empty
    }

    fn durable_llm_identity(&self) -> Option<SessionLlmIdentity> {
        Some(self.identity.clone())
    }

    fn transient_turn_context_state(&self) -> meerkat_core::TransientTurnContextStateHandle {
        self.transient_turn_context_state.clone()
    }
}

fn create_request(
    initial_turn: InitialTurnPolicy,
    event_tx: Option<mpsc::Sender<EventEnvelope<AgentEvent>>>,
) -> CreateSessionRequest {
    CreateSessionRequest {
        injected_context: Vec::new(),
        model: "probe-model".to_string(),
        prompt: ContentInput::Text(match initial_turn {
            InitialTurnPolicy::Defer => String::new(),
            _ => "go".to_string(),
        }),
        system_prompt: meerkat_core::SystemPromptOverride::Inherit,
        max_tokens: None,
        event_tx,
        initial_turn,
        deferred_prompt_policy: DeferredPromptPolicy::Discard,
        build: Some(SessionBuildOptions::default()),
        labels: None,
    }
}

fn turn_request(event_tx: Option<mpsc::Sender<EventEnvelope<AgentEvent>>>) -> StartTurnRequest {
    StartTurnRequest {
        injected_context: Vec::new(),
        prompt: ContentInput::Text("go".to_string()),
        system_prompt: None,
        event_tx,
        runtime: StartTurnRuntimeSemantics::default(),
    }
}

/// A turn as the runtime dispatches one: stamped as a content turn.
fn runtime_turn_request() -> StartTurnRequest {
    let mut request = turn_request(None);
    request.runtime.turn_metadata = Some(RuntimeTurnMetadata {
        execution_kind: Some(RuntimeExecutionKind::ContentTurn),
        ..Default::default()
    });
    request
}

/// Every event `stream` delivers until it stays quiet.
async fn delivered(stream: &mut meerkat_core::comms::EventStream) -> Vec<AgentEvent> {
    let mut events = Vec::new();
    while let Ok(Some(envelope)) = tokio::time::timeout(QUIET, stream.next()).await {
        events.push(envelope.payload);
    }
    events
}

/// Every event a turn's own sink received.
fn received(sink: &mut mpsc::Receiver<EventEnvelope<AgentEvent>>) -> Vec<AgentEvent> {
    let mut events = Vec::new();
    while let Ok(envelope) = sink.try_recv() {
        events.push(envelope.payload);
    }
    events
}

fn types(events: &[AgentEvent]) -> Vec<&'static str> {
    events.iter().map(agent_event_type).collect()
}

/// The skills `events` report as left out, in order.
fn reported(events: &[AgentEvent]) -> Vec<SkillResolutionFailure> {
    events
        .iter()
        .filter_map(SkillResolutionFailure::of_event)
        .collect()
}

async fn from_the_first_event(
    service: &EphemeralSessionService<LeavesSkillsOutBuilder>,
    session_id: &SessionId,
) -> meerkat_core::comms::EventStream {
    service
        .subscribe_session_events_from(session_id, SessionEventCursor::Earliest)
        .await
        .expect("subscribe to the session's events from the first one")
        .stream
}

/// A session that is created and never runs a turn shows the skill its build
/// left out on its event stream: the event is published when the build ends.
#[tokio::test]
async fn a_skill_the_build_left_out_is_on_the_sessions_stream_before_any_turn() {
    let service =
        EphemeralSessionService::new(LeavesSkillsOutBuilder::leaving_out(&["field-notes"]), 4);
    let session_id = service
        .create_session(create_request(InitialTurnPolicy::Defer, None))
        .await
        .expect("create the deferred session")
        .session_id;

    let mut stream = from_the_first_event(&service, &session_id).await;
    let before_any_turn = delivered(&mut stream).await;
    assert_eq!(
        reported(&before_any_turn),
        vec![left_out(&builtin("field-notes"))],
        "the build's report is on the stream with no turn run: {:?}",
        types(&before_any_turn)
    );
    assert_eq!(
        types(&before_any_turn),
        vec!["skill_resolution_failed"],
        "nothing else is published before a turn"
    );
}

/// The first turn's own sink receives the build's report once, ahead of the
/// run's own events, and the session's stream holds it once. A later turn
/// brings no second copy to either.
#[tokio::test]
async fn the_first_turns_own_sink_receives_the_builds_report_once_and_first() {
    let service =
        EphemeralSessionService::new(LeavesSkillsOutBuilder::leaving_out(&["field-notes"]), 4);
    let session_id = service
        .create_session(create_request(InitialTurnPolicy::Defer, None))
        .await
        .expect("create the deferred session")
        .session_id;
    let mut stream = from_the_first_event(&service, &session_id).await;

    let (turn_tx, mut turn_rx) = mpsc::channel(64);
    service
        .start_turn(&session_id, turn_request(Some(turn_tx)))
        .await
        .expect("the first turn runs");
    let first_sink = received(&mut turn_rx);
    assert_eq!(
        types(&first_sink).first().copied(),
        Some("skill_resolution_failed"),
        "the build's report leads the first turn's own events: {:?}",
        types(&first_sink)
    );
    assert_eq!(
        reported(&first_sink),
        vec![left_out(&builtin("field-notes"))],
        "the first turn's sink has the report once: {:?}",
        types(&first_sink)
    );
    assert!(
        types(&first_sink).contains(&"run_completed"),
        "setup: the first run completed: {:?}",
        types(&first_sink)
    );

    let (turn_tx, mut turn_rx) = mpsc::channel(64);
    service
        .start_turn(&session_id, turn_request(Some(turn_tx)))
        .await
        .expect("the second turn runs");
    let second_sink = received(&mut turn_rx);
    assert!(
        reported(&second_sink).is_empty(),
        "a later turn's sink has no second copy: {:?}",
        types(&second_sink)
    );

    let on_the_stream = delivered(&mut stream).await;
    assert_eq!(
        reported(&on_the_stream),
        vec![left_out(&builtin("field-notes"))],
        "the session's stream holds the report once over both turns: {:?}",
        types(&on_the_stream)
    );
    let first_run_started = types(&on_the_stream)
        .iter()
        .position(|kind| *kind == "run_started")
        .unwrap_or_else(|| panic!("setup: a run started: {:?}", types(&on_the_stream)));
    assert_eq!(
        types(&on_the_stream)[..first_run_started],
        ["skill_resolution_failed"],
        "the report precedes the first run on the stream"
    );
}

/// A runtime reconciles a session's compaction projections between turns,
/// and that reconciliation forwards whatever the agent's channel holds to
/// the session's stream. For a session a runtime loop serves it runs
/// between the build and the first turn. The first turn's own sink still
/// receives the build's report, once and ahead of the run's own events,
/// and the stream holds it once.
#[tokio::test]
async fn the_first_turns_sink_receives_the_builds_report_after_a_reconciliation_ran_first() {
    let service =
        EphemeralSessionService::new(LeavesSkillsOutBuilder::leaving_out(&["field-notes"]), 4);
    let session_id = service
        .create_session(create_request(InitialTurnPolicy::Defer, None))
        .await
        .expect("create the deferred session")
        .session_id;
    let mut stream = from_the_first_event(&service, &session_id).await;

    service
        .reconcile_runtime_compaction_projections(&session_id, Vec::new())
        .await
        .expect("a reconciliation with nothing to finalize");

    let (turn_tx, mut turn_rx) = mpsc::channel(64);
    service
        .start_turn(&session_id, turn_request(Some(turn_tx)))
        .await
        .expect("the first turn runs");
    let sink = received(&mut turn_rx);
    assert_eq!(
        types(&sink).first().copied(),
        Some("skill_resolution_failed"),
        "the build's report leads the first turn's own events: {:?}",
        types(&sink)
    );
    assert_eq!(
        reported(&sink),
        vec![left_out(&builtin("field-notes"))],
        "the first turn's sink has the report once: {:?}",
        types(&sink)
    );

    let on_the_stream = delivered(&mut stream).await;
    assert_eq!(
        reported(&on_the_stream),
        vec![left_out(&builtin("field-notes"))],
        "the session's stream holds the report once: {:?}",
        types(&on_the_stream)
    );
}

/// A create that runs its first turn at once gives that turn's sink the
/// report before the run's events, once, and the stream holds it once.
#[tokio::test]
async fn an_eager_creates_own_sink_receives_the_builds_report_once_and_first() {
    let service =
        EphemeralSessionService::new(LeavesSkillsOutBuilder::leaving_out(&["field-notes"]), 4);
    let (create_tx, mut create_rx) = mpsc::channel(64);
    let session_id = service
        .create_session(create_request(
            InitialTurnPolicy::RunImmediately,
            Some(create_tx),
        ))
        .await
        .expect("create the session and run its first turn")
        .session_id;

    let sink = received(&mut create_rx);
    assert_eq!(
        types(&sink).first().copied(),
        Some("skill_resolution_failed"),
        "the build's report leads the first turn's own events: {:?}",
        types(&sink)
    );
    assert_eq!(reported(&sink), vec![left_out(&builtin("field-notes"))]);

    let mut stream = from_the_first_event(&service, &session_id).await;
    let on_the_stream = delivered(&mut stream).await;
    assert_eq!(
        reported(&on_the_stream),
        vec![left_out(&builtin("field-notes"))],
        "the session's stream holds the report once: {:?}",
        types(&on_the_stream)
    );
}

/// The skills a build left out can be read from the build until a later turn
/// starts: before any turn, and by every reader of the first turn's answer.
/// Once a second turn has started they are no longer read.
#[tokio::test]
async fn the_skills_a_build_left_out_are_read_until_a_later_turn_starts() {
    let service = EphemeralSessionService::new(
        LeavesSkillsOutBuilder::leaving_out(&["field-notes", "style-guide"]),
        4,
    );
    let session_id = service
        .create_session(create_request(InitialTurnPolicy::Defer, None))
        .await
        .expect("create the deferred session")
        .session_id;
    let both = vec![
        left_out(&builtin("field-notes")),
        left_out(&builtin("style-guide")),
    ];

    assert_eq!(
        service.build_skill_resolution_failures(&session_id).await,
        both,
        "the build's report is read before any turn"
    );

    service
        .start_turn(&session_id, turn_request(None))
        .await
        .expect("the first turn runs");
    assert_eq!(
        service.build_skill_resolution_failures(&session_id).await,
        both,
        "the first turn's answer reads the report"
    );
    assert_eq!(
        service.build_skill_resolution_failures(&session_id).await,
        both,
        "a second reader of the first turn's answer reads it too"
    );

    service
        .start_turn(&session_id, turn_request(None))
        .await
        .expect("the second turn runs");
    assert!(
        service
            .build_skill_resolution_failures(&session_id)
            .await
            .is_empty(),
        "a later turn's answer reads no report of the build"
    );
}

/// A request that entered as a runtime input reads the build's report by
/// its own input. Every input the first turn after the build applied reads
/// it, whenever it reads, and an input a later turn applied reads none:
/// the later turn may have started before the first turn's answer was
/// written, and the answers do not change with that.
#[tokio::test]
async fn each_input_of_the_first_turn_reads_the_builds_report_and_no_later_input_does() {
    let service =
        EphemeralSessionService::new(LeavesSkillsOutBuilder::leaving_out(&["field-notes"]), 4);
    let session_id = service
        .create_session(create_request(InitialTurnPolicy::Defer, None))
        .await
        .expect("create the deferred session")
        .session_id;
    let report = vec![left_out(&builtin("field-notes"))];
    let (first_a, first_b, later) = (InputId::new(), InputId::new(), InputId::new());

    assert!(
        service
            .build_skill_resolution_failures_for_input(&session_id, &first_a)
            .await
            .is_empty(),
        "no turn has applied the input yet"
    );

    service
        .apply_runtime_turn(
            &session_id,
            RunId::new(),
            runtime_turn_request(),
            RunApplyBoundary::RunStart,
            vec![first_a.clone(), first_b.clone()],
        )
        .await
        .expect("the first turn applies two inputs");
    service
        .apply_runtime_turn(
            &session_id,
            RunId::new(),
            runtime_turn_request(),
            RunApplyBoundary::RunStart,
            vec![later.clone()],
        )
        .await
        .expect("a later turn applies a third input");

    for (input, which) in [(&first_a, "first"), (&first_b, "second")] {
        assert_eq!(
            service
                .build_skill_resolution_failures_for_input(&session_id, input)
                .await,
            report,
            "the {which} input of the first turn reads the report after a later turn ran"
        );
    }
    assert!(
        service
            .build_skill_resolution_failures_for_input(&session_id, &later)
            .await
            .is_empty(),
        "an input a later turn applied reads no report of the build"
    );
    assert!(
        service
            .build_skill_resolution_failures_for_input(&session_id, &InputId::new())
            .await
            .is_empty(),
        "an input no turn applied reads none"
    );
    assert!(
        service
            .build_skill_resolution_failures_for_input(&SessionId::new(), &first_a)
            .await
            .is_empty(),
        "a session that is not live reports nothing"
    );
}

/// A turn that ends without a run result does not use the build's report
/// up. Its answer is an error and has no place for the list, so the list
/// stays owed: the first turn that ends with a result answers for the
/// build, and no later one does. Without this a caller that reads answers
/// and no events would never learn of a skill left out when its first turn
/// failed.
#[tokio::test]
async fn a_turn_that_ends_without_a_result_leaves_the_builds_report_to_the_next_one() {
    let service = EphemeralSessionService::new(
        LeavesSkillsOutBuilder::leaving_out(&["field-notes"]).whose_first_run_fails(),
        4,
    );
    let session_id = service
        .create_session(create_request(InitialTurnPolicy::Defer, None))
        .await
        .expect("create the deferred session")
        .session_id;
    let report = vec![left_out(&builtin("field-notes"))];
    let (failed, answering, later) = (InputId::new(), InputId::new(), InputId::new());

    let (turn_tx, mut turn_rx) = mpsc::channel(64);
    let mut failing_turn = runtime_turn_request();
    failing_turn.event_tx = Some(turn_tx);
    service
        .apply_runtime_turn(
            &session_id,
            RunId::new(),
            failing_turn,
            RunApplyBoundary::RunStart,
            vec![failed.clone()],
        )
        .await
        .expect_err("the first turn ends in an error");
    assert_eq!(
        service.build_skill_resolution_failures(&session_id).await,
        report,
        "a turn that ended without a result did not use the report up"
    );
    assert!(
        service
            .build_skill_resolution_failures_for_input(&session_id, &failed)
            .await
            .is_empty(),
        "the failed turn's request has no run result to carry the list"
    );
    assert_eq!(
        reported(&received(&mut turn_rx)),
        report,
        "the failed turn's own sink still received the build's report"
    );

    let (turn_tx, mut turn_rx) = mpsc::channel(64);
    let mut answering_turn = runtime_turn_request();
    answering_turn.event_tx = Some(turn_tx);
    service
        .apply_runtime_turn(
            &session_id,
            RunId::new(),
            answering_turn,
            RunApplyBoundary::RunStart,
            vec![answering.clone()],
        )
        .await
        .expect("the second turn ends with a result");
    assert!(
        reported(&received(&mut turn_rx)).is_empty(),
        "the events were given once, to the first turn that started"
    );
    assert_eq!(
        service
            .build_skill_resolution_failures_for_input(&session_id, &answering)
            .await,
        report,
        "the first turn that ends with a result answers for the build"
    );
    assert_eq!(
        service.build_skill_resolution_failures(&session_id).await,
        report,
        "and a read that names no input answers the list until a later turn starts"
    );

    service
        .apply_runtime_turn(
            &session_id,
            RunId::new(),
            runtime_turn_request(),
            RunApplyBoundary::RunStart,
            vec![later.clone()],
        )
        .await
        .expect("a later turn runs");
    assert_eq!(
        service
            .build_skill_resolution_failures_for_input(&session_id, &answering)
            .await,
        report,
        "the answering turn's request reads the list whenever it reads"
    );
    for (input, which) in [(&failed, "failed"), (&later, "later")] {
        assert!(
            service
                .build_skill_resolution_failures_for_input(&session_id, input)
                .await
                .is_empty(),
            "the {which} turn's request reads no report of the build"
        );
    }
    assert!(
        service
            .build_skill_resolution_failures(&session_id)
            .await
            .is_empty(),
        "a later turn's answer reads no report of the build"
    );
}

/// An answer written for the build itself settles what the build owes. A
/// create that answers when its session is built, while its first turn
/// runs on, names the skills in that answer. Its first turn then ends in an
/// error here, and the turn after it ends with a result: that turn's
/// request reads nothing, where it would have read the list had no answer
/// named it.
#[tokio::test]
async fn an_answer_written_for_the_build_settles_what_the_build_owes() {
    let service = EphemeralSessionService::new(
        LeavesSkillsOutBuilder::leaving_out(&["field-notes"]).whose_first_run_fails(),
        4,
    );
    let session_id = service
        .create_session(create_request(InitialTurnPolicy::Defer, None))
        .await
        .expect("create the deferred session")
        .session_id;
    let report = vec![left_out(&builtin("field-notes"))];

    assert_eq!(
        service
            .settle_build_skill_resolution_failures(&session_id)
            .await,
        report,
        "the answer written for the build names the skill"
    );
    assert_eq!(
        service.build_skill_resolution_failures(&session_id).await,
        report,
        "a second answer written before any turn ends still reads it"
    );

    let (failed, next) = (InputId::new(), InputId::new());
    let (turn_tx, mut turn_rx) = mpsc::channel(64);
    let mut failing_turn = runtime_turn_request();
    failing_turn.event_tx = Some(turn_tx);
    service
        .apply_runtime_turn(
            &session_id,
            RunId::new(),
            failing_turn,
            RunApplyBoundary::RunStart,
            vec![failed],
        )
        .await
        .expect_err("the first turn ends in an error");
    assert_eq!(
        reported(&received(&mut turn_rx)),
        report,
        "the first turn's own sink still received the build's report"
    );

    service
        .apply_runtime_turn(
            &session_id,
            RunId::new(),
            runtime_turn_request(),
            RunApplyBoundary::RunStart,
            vec![next.clone()],
        )
        .await
        .expect("the next turn ends with a result");
    assert!(
        service
            .build_skill_resolution_failures_for_input(&session_id, &next)
            .await
            .is_empty(),
        "the build's debt was settled: the next turn's request reads nothing"
    );
    assert!(
        service
            .build_skill_resolution_failures(&session_id)
            .await
            .is_empty(),
        "and neither does a read that names no input"
    );
    assert!(
        service
            .settle_build_skill_resolution_failures(&SessionId::new())
            .await
            .is_empty(),
        "a session that is not live has nothing to settle"
    );
}

/// A build that left nothing out publishes nothing before its first turn and
/// reports nothing, and a session that is not live reports nothing.
#[tokio::test]
async fn a_build_that_left_nothing_out_publishes_and_reports_nothing() {
    let service = EphemeralSessionService::new(LeavesSkillsOutBuilder::leaving_out(&[]), 4);
    let session_id = service
        .create_session(create_request(InitialTurnPolicy::Defer, None))
        .await
        .expect("create the deferred session")
        .session_id;

    let mut stream = from_the_first_event(&service, &session_id).await;
    let before_any_turn = delivered(&mut stream).await;
    assert!(
        before_any_turn.is_empty(),
        "nothing is published before a turn: {:?}",
        types(&before_any_turn)
    );
    assert!(
        service
            .build_skill_resolution_failures(&session_id)
            .await
            .is_empty()
    );
    assert!(
        service
            .build_skill_resolution_failures(&SessionId::new())
            .await
            .is_empty(),
        "a session that is not live reports nothing"
    );

    let (turn_tx, mut turn_rx) = mpsc::channel(64);
    service
        .start_turn(&session_id, turn_request(Some(turn_tx)))
        .await
        .expect("the first turn runs");
    assert_eq!(
        types(&received(&mut turn_rx)),
        vec!["run_started", "run_completed"],
        "the first turn's sink holds the run's own events and nothing else"
    );
}

/// The publication a service asks for after its create is the build's only
/// until the session's first turn starts. Asked for after a first turn ran
/// (a create that runs its first turn at once is asked then), it publishes
/// nothing: what a part of the agent queues between turns stays for the
/// next turn, which forwards it to the stream and to its own sink.
#[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
#[tokio::test]
async fn a_publication_asked_for_after_the_first_turn_leaves_the_channel_to_the_turns() {
    let builder = LeavesSkillsOutBuilder::leaving_out(&[]);
    let channel = Arc::clone(&builder.channel);
    let service = EphemeralSessionService::new(builder, 4);
    let session_id = service
        .create_session(create_request(InitialTurnPolicy::Defer, None))
        .await
        .expect("create the deferred session")
        .session_id;
    service
        .start_turn(&session_id, turn_request(None))
        .await
        .expect("the first turn runs");

    // Any event will do; this one has a reader at hand.
    let queued = builtin("late-notes");
    let sender = channel
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
        .expect("the build was handed the session's channel");
    sender
        .send(AgentEvent::SkillResolutionFailed {
            skill_key: Some(queued.clone()),
            reason: SkillResolutionFailureReason::NotFound {
                key: queued.clone(),
            },
        })
        .await
        .expect("the session holds its channel open");
    service.publish_build_events(&session_id).await;

    let (turn_tx, mut turn_rx) = mpsc::channel(64);
    service
        .start_turn(&session_id, turn_request(Some(turn_tx)))
        .await
        .expect("the second turn runs");
    let second_sink = received(&mut turn_rx);
    assert_eq!(
        reported(&second_sink),
        vec![left_out(&queued)],
        "the next turn forwards what was queued between turns to its own sink: {:?}",
        types(&second_sink)
    );
    let mut stream = from_the_first_event(&service, &session_id).await;
    let on_the_stream = delivered(&mut stream).await;
    assert_eq!(
        reported(&on_the_stream),
        vec![left_out(&queued)],
        "the session's stream holds it once: {:?}",
        types(&on_the_stream)
    );
    assert!(
        service
            .build_skill_resolution_failures(&session_id)
            .await
            .is_empty(),
        "an event queued after the first turn is no report of the build"
    );
}
