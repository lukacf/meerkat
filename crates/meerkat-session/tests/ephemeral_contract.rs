//! Contract tests for EphemeralSessionService.
//!
//! These tests verify the SessionService contract using a mock agent builder.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use async_trait::async_trait;
use futures::StreamExt;
use meerkat_core::compact::{
    COMPACTION_SUMMARY_PREFIX, CompactionContext, CompactionResult, CompactionSummary, Compactor,
};
use meerkat_core::event::AgentEvent;
use meerkat_core::lifecycle::core_executor::CoreApplyTerminal;
use meerkat_core::lifecycle::run_primitive::RunApplyBoundary;
use meerkat_core::service::{
    CreateSessionRequest, DeferredPromptPolicy, InitialTurnPolicy, SessionBuildOptions,
    SessionError, SessionHistoryQuery, SessionQuery, SessionService, SessionServiceHistoryExt,
    StartTurnRequest, TurnToolOverlay,
};
use meerkat_core::types::{AssistantBlock, HandlingMode, RunResult, SessionId, StopReason, Usage};
use meerkat_core::{
    CancelAfterBoundaryCommand, CancelAfterBoundarySender, ContentInput, HookDecision, HookEngine,
    HookInvocation, HookPoint, RunId, Session, SessionDeferredTurnState,
    TransientTurnContextStateHandle,
};
use meerkat_session::ephemeral::SessionSnapshot;
use meerkat_session::{EphemeralSessionService, SessionAgent, SessionAgentBuilder};
use serde_json::json;
use std::sync::Arc;
use std::time::SystemTime;
use tokio::sync::mpsc;

// ---------------------------------------------------------------------------
// Mock agent
// ---------------------------------------------------------------------------

struct MockAgent {
    session_id: SessionId,
    message_count: usize,
    delay_ms: Option<u64>,
    callback_pending: bool,
    fail_overlay_clear: bool,
    reject_system_messages: bool,
    overlay_updates: Arc<std::sync::Mutex<Vec<Option<TurnToolOverlay>>>>,
    durable_identity: Option<meerkat_core::SessionLlmIdentity>,
    transient_turn_context_state: TransientTurnContextStateHandle,
    turn_gate: Option<Arc<TurnGate>>,
}

/// Holds a mock turn open: the agent reports `started` and then waits for
/// `release`, so a test can act while the session's turn is in flight.
#[derive(Default)]
struct TurnGate {
    started: tokio::sync::Notify,
    release: tokio::sync::Notify,
}

fn transient_turn_context_handle_for_test() -> TransientTurnContextStateHandle {
    TransientTurnContextStateHandle::new()
}

#[async_trait]
impl SessionAgent for MockAgent {
    async fn run_with_events(
        &mut self,
        _prompt: meerkat_core::types::ContentInput,
        event_tx: mpsc::Sender<AgentEvent>,
    ) -> Result<RunResult, meerkat_core::error::AgentError> {
        if let Some(delay) = self.delay_ms {
            tokio::time::sleep(tokio::time::Duration::from_millis(delay)).await;
        }
        if let Some(gate) = &self.turn_gate {
            gate.started.notify_one();
            gate.release.notified().await;
        }

        let _ = event_tx
            .send(AgentEvent::RunStarted {
                reasoning_effort: None,
                request_reasoning: None,
                identity: Default::default(),
                session_id: self.session_id.clone(),
                input: meerkat_core::types::RunInput::Content {
                    content: meerkat_core::ContentInput::Text("test".to_string()),
                },
            })
            .await;

        if self.callback_pending {
            return Err(meerkat_core::error::AgentError::CallbackPending {
                tool_use_id: "call-1".to_string(),
                tool_name: "external_mock".into(),
                args: json!({ "value": "browser" }),
                dedupe_key: None,
            });
        }

        self.message_count += 2; // user + assistant

        Ok(RunResult {
            reasoning_effort: None,
            text: "Hello from mock".to_string(),
            session_id: self.session_id.clone(),
            usage: Usage {
                input_tokens: 10,
                output_tokens: 5,
                cache_creation_tokens: None,
                cache_read_tokens: None,
                reasoning_tokens: None,
                provider_accounting: None,
            },
            turns: 1,
            tool_calls: 0,
            terminal_cause_kind: None,
            structured_output: None,
            extraction_error: None,
            schema_warnings: None,
            skill_diagnostics: None,
            run_usage: None,
            request_usage: Vec::new(),
        })
    }

    fn set_skill_references(&mut self, _refs: Option<Vec<meerkat_core::skills::SkillKey>>) {
        // No-op for mock
    }

    fn set_turn_tool_overlay(
        &mut self,
        overlay: Option<TurnToolOverlay>,
    ) -> Result<(), meerkat_core::error::AgentError> {
        if overlay.is_none() && self.fail_overlay_clear {
            return Err(meerkat_core::error::AgentError::InternalError(
                "simulated flow overlay clear failure".to_string(),
            ));
        }
        self.overlay_updates
            .lock()
            .expect("overlay updates lock poisoned")
            .push(overlay);
        Ok(())
    }

    fn cancel(&mut self) {
        // No-op for mock
    }

    fn hot_swap_llm_identity(
        &mut self,
        _client: std::sync::Arc<dyn meerkat_core::AgentLlmClient>,
        _identity: meerkat_core::SessionLlmIdentity,
        _request_policy: meerkat_core::SessionLlmRequestPolicy,
    ) -> Result<(), meerkat_core::error::AgentError> {
        Ok(())
    }

    fn session_id(&self) -> SessionId {
        self.session_id.clone()
    }

    fn snapshot(&self) -> SessionSnapshot {
        SessionSnapshot {
            created_at: SystemTime::now(),
            updated_at: SystemTime::now(),
            message_count: self.message_count,
            total_tokens: 15,
            usage: Usage {
                input_tokens: 10,
                output_tokens: 5,
                cache_creation_tokens: None,
                cache_read_tokens: None,
                reasoning_tokens: None,
                provider_accounting: None,
            },
            last_assistant_text: Some("Hello from mock".to_string()),
        }
    }

    fn session_clone(&self) -> Result<meerkat_core::Session, meerkat_core::AgentError> {
        Ok(meerkat_core::Session::with_id(self.session_id.clone()))
    }

    fn session_transcript_authority(
        &self,
    ) -> Result<
        meerkat_session::ephemeral::SessionTranscriptAuthoritySnapshot,
        meerkat_core::AgentError,
    > {
        let session = self.session_clone()?;
        meerkat_session::ephemeral::SessionTranscriptAuthoritySnapshot::from_session(&session)
    }

    fn durable_llm_identity(&self) -> Option<meerkat_core::SessionLlmIdentity> {
        self.durable_identity.clone()
    }

    fn observed_session_tail(&self) -> meerkat_core::pending_continuation::ObservedSessionTailKind {
        meerkat_core::pending_continuation::observe_session_tail(
            self.session_clone()
                .expect("test session clone should succeed")
                .messages(),
        )
    }

    fn transient_turn_context_state(&self) -> TransientTurnContextStateHandle {
        self.transient_turn_context_state.clone()
    }

    fn append_system_messages(
        &mut self,
        contents: Vec<String>,
    ) -> Result<(), meerkat_core::error::AgentError> {
        if self.reject_system_messages {
            return Err(meerkat_core::error::AgentError::ConfigError(
                "reject System batch before mutation".to_string(),
            ));
        }
        self.message_count += contents.len();
        Ok(())
    }
}

struct MockAgentBuilder {
    delay_ms: Option<u64>,
    build_delay_ms: Option<u64>,
    callback_pending: bool,
    fail_overlay_clear: bool,
    reject_system_messages: bool,
    overlay_updates: Arc<std::sync::Mutex<Vec<Option<TurnToolOverlay>>>>,
    durable_identity: Option<meerkat_core::SessionLlmIdentity>,
    turn_gate: Option<Arc<TurnGate>>,
}

impl MockAgentBuilder {
    fn new() -> Self {
        Self {
            delay_ms: None,
            build_delay_ms: None,
            callback_pending: false,
            fail_overlay_clear: false,
            reject_system_messages: false,
            overlay_updates: Arc::new(std::sync::Mutex::new(Vec::new())),
            durable_identity: Some(test_llm_identity("mock")),
            turn_gate: None,
        }
    }

    fn with_delay(delay_ms: u64) -> Self {
        Self {
            delay_ms: Some(delay_ms),
            build_delay_ms: None,
            callback_pending: false,
            fail_overlay_clear: false,
            reject_system_messages: false,
            overlay_updates: Arc::new(std::sync::Mutex::new(Vec::new())),
            durable_identity: Some(test_llm_identity("mock")),
            turn_gate: None,
        }
    }

    fn with_build_delay(build_delay_ms: u64) -> Self {
        Self {
            delay_ms: None,
            build_delay_ms: Some(build_delay_ms),
            callback_pending: false,
            fail_overlay_clear: false,
            reject_system_messages: false,
            overlay_updates: Arc::new(std::sync::Mutex::new(Vec::new())),
            durable_identity: Some(test_llm_identity("mock")),
            turn_gate: None,
        }
    }

    fn with_callback_pending() -> Self {
        Self {
            delay_ms: None,
            build_delay_ms: None,
            callback_pending: true,
            fail_overlay_clear: false,
            reject_system_messages: false,
            overlay_updates: Arc::new(std::sync::Mutex::new(Vec::new())),
            durable_identity: Some(test_llm_identity("mock")),
            turn_gate: None,
        }
    }

    fn with_overlay_clear_failure() -> Self {
        Self {
            delay_ms: None,
            build_delay_ms: None,
            callback_pending: false,
            fail_overlay_clear: true,
            reject_system_messages: false,
            overlay_updates: Arc::new(std::sync::Mutex::new(Vec::new())),
            durable_identity: Some(test_llm_identity("mock")),
            turn_gate: None,
        }
    }

    fn without_durable_identity() -> Self {
        Self {
            durable_identity: None,
            ..Self::new()
        }
    }

    fn rejecting_system_messages() -> Self {
        Self {
            reject_system_messages: true,
            ..Self::new()
        }
    }

    fn with_turn_gate(gate: Arc<TurnGate>) -> Self {
        Self {
            turn_gate: Some(gate),
            ..Self::new()
        }
    }
}

#[async_trait]
impl SessionAgentBuilder for MockAgentBuilder {
    type Agent = MockAgent;

    fn session_comms_identity_root(&self) -> meerkat_core::SessionCommsIdentityRoot {
        meerkat_core::SessionCommsIdentityRoot::NotKept
    }

    async fn build_agent(
        &self,
        req: &CreateSessionRequest,
        _event_tx: mpsc::Sender<AgentEvent>,
    ) -> Result<MockAgent, SessionError> {
        if let Some(delay) = self.build_delay_ms {
            tokio::time::sleep(tokio::time::Duration::from_millis(delay)).await;
        }
        Ok(MockAgent {
            session_id: req
                .build
                .as_ref()
                .and_then(|build| build.resume_session.as_ref())
                .map(|session| session.id().clone())
                .unwrap_or_default(),
            message_count: 0,
            delay_ms: self.delay_ms,
            callback_pending: self.callback_pending,
            fail_overlay_clear: self.fail_overlay_clear,
            reject_system_messages: self.reject_system_messages,
            overlay_updates: self.overlay_updates.clone(),
            durable_identity: self.durable_identity.clone(),
            transient_turn_context_state: transient_turn_context_handle_for_test(),
            turn_gate: self.turn_gate.clone(),
        })
    }
}

// ---------------------------------------------------------------------------
// Real agent fixtures (runtime boundary assertions)
// ---------------------------------------------------------------------------

fn session_for_request(req: &CreateSessionRequest) -> Session {
    let mut session = req
        .build
        .as_ref()
        .and_then(|build| build.resume_session.clone())
        .unwrap_or_default();
    if let Some(system_prompt) = req.system_prompt.as_set_prompt() {
        session.append_system_message(system_prompt.to_string());
    }
    session
}

fn test_llm_identity(model: &str) -> meerkat_core::SessionLlmIdentity {
    meerkat_core::SessionLlmIdentity {
        model: model.to_string(),
        provider: meerkat_core::Provider::Other,
        self_hosted_server_id: None,
        provider_params: None,
        auth_binding: None,
    }
}

fn session_snapshot(session: &Session) -> SessionSnapshot {
    SessionSnapshot {
        created_at: session.created_at(),
        updated_at: session.updated_at(),
        message_count: session.messages().len(),
        total_tokens: session.total_tokens(),
        usage: session.total_usage(),
        last_assistant_text: session.last_assistant_text(),
    }
}

fn successful_run_result(session: &Session, text: impl Into<String>) -> RunResult {
    RunResult {
        reasoning_effort: None,
        text: text.into(),
        session_id: session.id().clone(),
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
    }
}

fn filtered_tool_names(overlay: &Option<TurnToolOverlay>) -> Vec<String> {
    let mut names = vec!["alpha".to_string(), "beta".to_string()];
    if let Some(overlay) = overlay {
        if let Some(allowed) = &overlay.allowed_tools {
            names.retain(|name| allowed.iter().any(|allowed| allowed == name));
        }
        if let Some(blocked) = &overlay.blocked_tools {
            names.retain(|name| !blocked.iter().any(|blocked| blocked == name));
        }
    }
    names
}

fn rendered_system_prompts(session: &Session) -> Vec<String> {
    session
        .messages_for_model_boundary()
        .unwrap()
        .iter()
        .filter_map(|message| match message {
            meerkat_core::types::Message::System(system) => Some(system.content.clone()),
            _ => None,
        })
        .collect()
}

struct RealSessionAgent {
    session: Session,
    provider_visible_tools: Arc<std::sync::Mutex<Vec<Vec<String>>>>,
    provider_visible_system_prompts: Arc<std::sync::Mutex<Vec<Vec<String>>>>,
    delay_ms: Option<u64>,
    hook_engine: Option<Arc<dyn HookEngine>>,
    turn_tool_overlay: Option<TurnToolOverlay>,
    transient_turn_context_state: TransientTurnContextStateHandle,
    cancel_after_boundary_tx: CancelAfterBoundarySender,
}

#[async_trait]
impl SessionAgent for RealSessionAgent {
    async fn run_with_events(
        &mut self,
        prompt: meerkat_core::types::ContentInput,
        _event_tx: mpsc::Sender<AgentEvent>,
    ) -> Result<RunResult, meerkat_core::error::AgentError> {
        self.session.append_external_user_content(prompt.clone());

        if let Some(hook_engine) = &self.hook_engine {
            let report = hook_engine
                .execute(
                    HookInvocation::new(HookPoint::PreLlmRequest, self.session.id().clone()),
                    None,
                )
                .await
                .map_err(
                    |error| meerkat_core::error::AgentError::HookExecutionFailed {
                        hook_id: meerkat_core::HookId::new("test-pre-llm"),
                        reason: error.to_string(),
                    },
                )?;
            if let Some(HookDecision::Deny {
                hook_id,
                reason_code,
                message,
                payload,
            }) = report.decision
            {
                return Err(meerkat_core::error::AgentError::HookDenied {
                    hook_id,
                    point: HookPoint::PreLlmRequest,
                    reason_code,
                    message,
                    payload,
                });
            }
        }

        self.provider_visible_tools
            .lock()
            .expect("provider_visible_tools lock poisoned")
            .push(filtered_tool_names(&self.turn_tool_overlay));
        self.provider_visible_system_prompts
            .lock()
            .expect("provider_visible_system_prompts lock poisoned")
            .push(rendered_system_prompts(&self.session));

        if let Some(delay_ms) = self.delay_ms {
            tokio::time::sleep(tokio::time::Duration::from_millis(delay_ms)).await;
        }

        self.session.append_external_assistant_blocks(
            vec![AssistantBlock::Text {
                text: "ok".to_string(),
                meta: None,
            }],
            StopReason::EndTurn,
            meerkat_core::TurnUsage::host_declared(
                meerkat_core::Provider::Other,
                "ephemeral-contract-test",
                Usage::default(),
            ),
        );

        Ok(successful_run_result(&self.session, "ok"))
    }

    fn set_skill_references(&mut self, _refs: Option<Vec<meerkat_core::skills::SkillKey>>) {
        // The session-service contract tests only need to verify that the call
        // is admitted and does not alter provider-visible tool/system context.
    }

    fn set_turn_tool_overlay(
        &mut self,
        overlay: Option<TurnToolOverlay>,
    ) -> Result<(), meerkat_core::error::AgentError> {
        self.turn_tool_overlay = overlay;
        Ok(())
    }

    fn cancel(&mut self) {
        let _ = self
            .cancel_after_boundary_tx
            .send(CancelAfterBoundaryCommand::for_run(RunId::new()));
    }

    fn cancel_after_boundary_handle(&self) -> Option<CancelAfterBoundarySender> {
        Some(self.cancel_after_boundary_tx.clone())
    }

    fn hot_swap_llm_identity(
        &mut self,
        _client: std::sync::Arc<dyn meerkat_core::AgentLlmClient>,
        _identity: meerkat_core::SessionLlmIdentity,
        _request_policy: meerkat_core::SessionLlmRequestPolicy,
    ) -> Result<(), meerkat_core::error::AgentError> {
        Ok(())
    }

    fn session_id(&self) -> SessionId {
        self.session.id().clone()
    }

    fn snapshot(&self) -> SessionSnapshot {
        session_snapshot(&self.session)
    }

    fn session_clone(&self) -> Result<meerkat_core::Session, meerkat_core::AgentError> {
        Ok(self.session.clone())
    }

    fn session_transcript_authority(
        &self,
    ) -> Result<
        meerkat_session::ephemeral::SessionTranscriptAuthoritySnapshot,
        meerkat_core::AgentError,
    > {
        meerkat_session::ephemeral::SessionTranscriptAuthoritySnapshot::from_session(&self.session)
    }

    fn durable_llm_identity(&self) -> Option<meerkat_core::SessionLlmIdentity> {
        Some(test_llm_identity("mock"))
    }

    fn observed_session_tail(&self) -> meerkat_core::pending_continuation::ObservedSessionTailKind {
        meerkat_core::pending_continuation::observe_session_tail(self.session.messages())
    }

    fn transient_turn_context_state(&self) -> TransientTurnContextStateHandle {
        self.transient_turn_context_state.clone()
    }

    fn append_system_messages(
        &mut self,
        contents: Vec<String>,
    ) -> Result<(), meerkat_core::error::AgentError> {
        for content in contents {
            self.session.append_system_message(content);
        }
        Ok(())
    }

    fn append_external_assistant_output(
        &mut self,
        blocks: Vec<AssistantBlock>,
        stop_reason: StopReason,
        usage: Usage,
    ) -> Result<Option<meerkat_core::AssistantMessageId>, meerkat_core::error::AgentError> {
        let usage = meerkat_core::TurnUsage::try_from_usage(usage)
            .map_err(|error| meerkat_core::error::AgentError::ConfigError(error.to_string()))?;
        Ok(self
            .session
            .append_external_assistant_blocks(blocks, stop_reason, usage))
    }
}

struct CompactionSessionAgent {
    session: Session,
    seen_last_user_messages: Arc<std::sync::Mutex<Vec<String>>>,
    compactor: Arc<TrackingCompactor>,
    boundary_index: u64,
    transient_turn_context_state: TransientTurnContextStateHandle,
    cancel_after_boundary_tx: CancelAfterBoundarySender,
}

#[async_trait]
impl SessionAgent for CompactionSessionAgent {
    async fn run_with_events(
        &mut self,
        prompt: meerkat_core::types::ContentInput,
        _event_tx: mpsc::Sender<AgentEvent>,
    ) -> Result<RunResult, meerkat_core::error::AgentError> {
        let context = CompactionContext {
            last_input_tokens: 0,
            message_count: self.session.messages().len(),
            estimated_history_tokens: 0,
            estimated_request_bytes: 0,
            request_context_budget: None,
            provider_request_pressure: None,
            last_compaction_boundary_index: None,
            session_boundary_index: self.boundary_index,
            last_rewrite_history_tokens: None,
            projected_input_tokens: None,
            last_context_refusal_boundary_index: None,
        };
        if self.compactor.should_compact(&context) {
            self.seen_last_user_messages
                .lock()
                .expect("seen_last_user_messages lock poisoned")
                .push(self.compactor.compaction_prompt().to_string());
        }
        self.boundary_index += 1;

        let prompt_text = prompt.text_content();
        self.seen_last_user_messages
            .lock()
            .expect("seen_last_user_messages lock poisoned")
            .push(prompt_text);
        self.session.append_external_user_content(prompt);
        self.session.append_external_assistant_blocks(
            vec![AssistantBlock::Text {
                text: "ok".to_string(),
                meta: None,
            }],
            StopReason::EndTurn,
            meerkat_core::TurnUsage::host_declared(
                meerkat_core::Provider::Other,
                "ephemeral-contract-test",
                Usage::default(),
            ),
        );

        Ok(successful_run_result(&self.session, "ok"))
    }

    fn set_skill_references(&mut self, _refs: Option<Vec<meerkat_core::skills::SkillKey>>) {
        // No-op for the compaction-focused test agent.
    }

    fn set_turn_tool_overlay(
        &mut self,
        _overlay: Option<TurnToolOverlay>,
    ) -> Result<(), meerkat_core::error::AgentError> {
        Ok(())
    }

    fn cancel(&mut self) {
        let _ = self
            .cancel_after_boundary_tx
            .send(CancelAfterBoundaryCommand::for_run(RunId::new()));
    }

    fn cancel_after_boundary_handle(&self) -> Option<CancelAfterBoundarySender> {
        Some(self.cancel_after_boundary_tx.clone())
    }

    fn hot_swap_llm_identity(
        &mut self,
        _client: std::sync::Arc<dyn meerkat_core::AgentLlmClient>,
        _identity: meerkat_core::SessionLlmIdentity,
        _request_policy: meerkat_core::SessionLlmRequestPolicy,
    ) -> Result<(), meerkat_core::error::AgentError> {
        Ok(())
    }

    fn session_id(&self) -> SessionId {
        self.session.id().clone()
    }

    fn snapshot(&self) -> SessionSnapshot {
        session_snapshot(&self.session)
    }

    fn session_clone(&self) -> Result<meerkat_core::Session, meerkat_core::AgentError> {
        Ok(self.session.clone())
    }

    fn session_transcript_authority(
        &self,
    ) -> Result<
        meerkat_session::ephemeral::SessionTranscriptAuthoritySnapshot,
        meerkat_core::AgentError,
    > {
        meerkat_session::ephemeral::SessionTranscriptAuthoritySnapshot::from_session(&self.session)
    }

    fn durable_llm_identity(&self) -> Option<meerkat_core::SessionLlmIdentity> {
        Some(test_llm_identity("mock"))
    }

    fn observed_session_tail(&self) -> meerkat_core::pending_continuation::ObservedSessionTailKind {
        meerkat_core::pending_continuation::observe_session_tail(self.session.messages())
    }

    fn transient_turn_context_state(&self) -> TransientTurnContextStateHandle {
        self.transient_turn_context_state.clone()
    }
}

struct RealAgentBuilder {
    provider_visible_tools: Arc<std::sync::Mutex<Vec<Vec<String>>>>,
    provider_visible_system_prompts: Arc<std::sync::Mutex<Vec<Vec<String>>>>,
    llm_delay_ms: Option<u64>,
    hook_engine: Option<Arc<dyn HookEngine>>,
}

struct TrackingCompactor {
    compact_on_boundary: Option<u64>,
    seen_contexts: Arc<std::sync::Mutex<Vec<CompactionContext>>>,
}

impl TrackingCompactor {
    fn new(compact_on_boundary: Option<u64>) -> Self {
        Self {
            compact_on_boundary,
            seen_contexts: Arc::new(std::sync::Mutex::new(Vec::new())),
        }
    }

    fn seen_boundaries(&self) -> Vec<u64> {
        self.seen_contexts
            .lock()
            .expect("seen_contexts lock poisoned")
            .iter()
            .map(|ctx| ctx.session_boundary_index)
            .collect()
    }
}

impl Compactor for TrackingCompactor {
    fn should_compact(&self, ctx: &CompactionContext) -> bool {
        self.seen_contexts
            .lock()
            .expect("seen_contexts lock poisoned")
            .push(ctx.clone());
        self.compact_on_boundary == Some(ctx.session_boundary_index)
    }

    fn compaction_prompt(&self) -> &'static str {
        "COMPACT NOW"
    }

    fn max_summary_tokens(&self) -> u32 {
        32
    }

    fn prepare_for_summarization(
        &self,
        messages: &[meerkat_core::types::Message],
        _budget: Option<meerkat_core::compact::SummarizationSourceBudget>,
    ) -> meerkat_core::compact::SummarizationSource {
        meerkat_core::compact::SummarizationSource::whole(
            meerkat_core::types::materialize_latest_system_prompt_versions(messages),
        )
    }

    fn rebuild_history(
        &self,
        messages: &[meerkat_core::types::Message],
        summary: &str,
    ) -> CompactionResult {
        let summary_message = meerkat_core::types::Message::User(
            meerkat_core::types::UserMessage::compaction_summary(format!(
                "{COMPACTION_SUMMARY_PREFIX}{summary}"
            )),
        );
        CompactionResult {
            messages: messages.to_vec(),
            summary: CompactionSummary::new(0, summary_message),
            retained: messages
                .iter()
                .cloned()
                .enumerate()
                .map(|(offset, message)| {
                    let offset = u64::try_from(offset).unwrap_or(u64::MAX);
                    meerkat_core::compact::CompactionRetained::new(offset, offset, message)
                })
                .collect(),
            discarded: Vec::new(),
        }
    }
}

struct CompactionAgentBuilder {
    seen_last_user_messages: Arc<std::sync::Mutex<Vec<String>>>,
    compactor: Arc<TrackingCompactor>,
}

#[async_trait]
impl SessionAgentBuilder for CompactionAgentBuilder {
    type Agent = CompactionSessionAgent;

    fn session_comms_identity_root(&self) -> meerkat_core::SessionCommsIdentityRoot {
        meerkat_core::SessionCommsIdentityRoot::NotKept
    }

    async fn build_agent(
        &self,
        req: &CreateSessionRequest,
        _event_tx: mpsc::Sender<AgentEvent>,
    ) -> Result<CompactionSessionAgent, SessionError> {
        let (cancel_after_boundary_tx, _cancel_after_boundary_rx) =
            tokio::sync::mpsc::unbounded_channel();
        Ok(CompactionSessionAgent {
            session: session_for_request(req),
            seen_last_user_messages: Arc::clone(&self.seen_last_user_messages),
            compactor: Arc::clone(&self.compactor),
            boundary_index: 0,
            transient_turn_context_state: transient_turn_context_handle_for_test(),
            cancel_after_boundary_tx,
        })
    }
}

#[async_trait]
impl SessionAgentBuilder for RealAgentBuilder {
    type Agent = RealSessionAgent;

    fn session_comms_identity_root(&self) -> meerkat_core::SessionCommsIdentityRoot {
        meerkat_core::SessionCommsIdentityRoot::NotKept
    }

    async fn build_agent(
        &self,
        req: &CreateSessionRequest,
        _event_tx: mpsc::Sender<AgentEvent>,
    ) -> Result<RealSessionAgent, SessionError> {
        let (cancel_after_boundary_tx, _cancel_after_boundary_rx) =
            tokio::sync::mpsc::unbounded_channel();
        Ok(RealSessionAgent {
            session: session_for_request(req),
            provider_visible_tools: Arc::clone(&self.provider_visible_tools),
            provider_visible_system_prompts: Arc::clone(&self.provider_visible_system_prompts),
            delay_ms: self.llm_delay_ms,
            hook_engine: self.hook_engine.as_ref().map(Arc::clone),
            turn_tool_overlay: None,
            transient_turn_context_state: transient_turn_context_handle_for_test(),
            cancel_after_boundary_tx,
        })
    }
}

fn make_service(builder: MockAgentBuilder) -> Arc<EphemeralSessionService<MockAgentBuilder>> {
    Arc::new(EphemeralSessionService::new(builder, 10))
}

fn create_req(prompt: &str) -> CreateSessionRequest {
    CreateSessionRequest {
        injected_context: Vec::new(),
        model: "mock".to_string(),
        prompt: prompt.to_string().into(),
        system_prompt: meerkat_core::SystemPromptOverride::Inherit,
        max_tokens: None,
        event_tx: None,

        initial_turn: InitialTurnPolicy::RunImmediately,
        deferred_prompt_policy: DeferredPromptPolicy::Discard,
        build: None,
        labels: None,
    }
}

fn create_req_deferred(prompt: &str) -> CreateSessionRequest {
    CreateSessionRequest {
        injected_context: Vec::new(),
        initial_turn: InitialTurnPolicy::Defer,
        deferred_prompt_policy: DeferredPromptPolicy::Stage,
        ..create_req(prompt)
    }
}

fn turn_req(prompt: &str) -> StartTurnRequest {
    StartTurnRequest {
        injected_context: Vec::new(),
        prompt: prompt.to_string().into(),
        system_prompt: None,
        event_tx: None,
        runtime: meerkat_core::service::StartTurnRuntimeSemantics::default(),
    }
}

fn runtime_content_turn_req(prompt: &str) -> StartTurnRequest {
    let mut req = turn_req(prompt);
    req.runtime.turn_metadata = Some(
        meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
            execution_kind: Some(meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn),
            ..Default::default()
        },
    );
    req
}

// ---------------------------------------------------------------------------
// Contract tests
// ---------------------------------------------------------------------------

/// A command parked on a session whose turn is in flight (the actor serves no
/// commands until the turn ends) must not hold the service-wide session map:
/// creating another session and reading a third must complete while the
/// first session's turn is still running. Regression for the spawn stall,
/// where a child's `create_session` waited out the parent's whole turn.
///
/// The paused clock makes the check deterministic: the runtime advances time
/// only when every task is idle, so a create blocked behind the parent's turn
/// trips the deadline at once instead of hanging the test.
/// The spawner restrictions an ephemeral session's build resolved are read
/// from the built agent's own session, never from the request's fresh
/// overrides. A built session without a recorded launch policy and
/// visibility record (as these test agents build) is fail closed: never
/// "unrestricted", even when the request named no restriction. The answer
/// never waits for the session's running turn and survives archive.
#[tokio::test(start_paused = true)]
async fn predecessor_restrictions_fail_closed_without_a_record_and_never_wait_on_a_turn() {
    let gate = Arc::new(TurnGate::default());
    let service = make_service(MockAgentBuilder::with_turn_gate(Arc::clone(&gate)));
    let worker = service
        .create_session(create_req_deferred("worker"))
        .await
        .expect("create worker")
        .session_id;

    let turn = tokio::spawn({
        let service = Arc::clone(&service);
        let worker = worker.clone();
        async move { service.start_turn(&worker, turn_req("busy")).await }
    });
    gate.started.notified().await;

    let unrecorded = tokio::time::timeout(
        std::time::Duration::from_hours(1),
        service.predecessor_tool_restrictions(&worker),
    )
    .await
    .expect("reading restrictions never waits for the running turn");
    assert!(
        matches!(
            unrecorded,
            Err(meerkat_core::service::SessionError::Unsupported(_))
        ),
        "no record is never unrestricted: {unrecorded:?}"
    );
    assert!(!turn.is_finished(), "the turn is still in flight");

    gate.release.notify_one();
    turn.await.expect("turn task").expect("turn");
    service.archive(&worker).await.expect("archive worker");
    assert!(
        matches!(
            service.predecessor_tool_restrictions(&worker).await,
            Err(meerkat_core::service::SessionError::Unsupported(_))
        ),
        "the archived session keeps its owner verdict"
    );
    assert!(matches!(
        service
            .predecessor_tool_restrictions(&meerkat_core::types::SessionId::new())
            .await,
        Err(meerkat_core::service::SessionError::NotFound { .. })
    ));
}

#[tokio::test(start_paused = true)]
async fn session_map_is_not_held_across_a_command_parked_on_a_busy_turn() {
    let gate = Arc::new(TurnGate::default());
    let service = make_service(MockAgentBuilder::with_turn_gate(Arc::clone(&gate)));

    let bystander = service
        .create_session(create_req_deferred("bystander"))
        .await
        .expect("create bystander")
        .session_id;
    let parent = service
        .create_session(create_req_deferred("parent"))
        .await
        .expect("create parent")
        .session_id;

    let parent_turn = tokio::spawn({
        let service = Arc::clone(&service);
        let parent = parent.clone();
        async move { service.start_turn(&parent, turn_req("spawn workers")).await }
    });
    gate.started.notified().await;

    // Parks on the parent's actor until its turn ends.
    let parked = tokio::spawn({
        let service = Arc::clone(&service);
        let parent = parent.clone();
        async move {
            service
                .update_session_mob_authority_context(&parent, None)
                .await
        }
    });
    tokio::task::yield_now().await;
    assert!(
        !parked.is_finished(),
        "the parent's actor is busy with its turn"
    );

    let child = tokio::time::timeout(
        std::time::Duration::from_hours(1),
        service.create_session(create_req_deferred("child")),
    )
    .await
    .expect("creating a child must not wait for the parent's turn to end")
    .expect("create child");
    tokio::time::timeout(std::time::Duration::from_hours(1), service.read(&bystander))
        .await
        .expect("reading another session must not wait for the parent's turn to end")
        .expect("read bystander");
    assert!(
        !parent_turn.is_finished(),
        "the parent's turn is still in flight"
    );
    assert_ne!(child.session_id, parent);

    gate.release.notify_one();
    parent_turn
        .await
        .expect("parent turn task")
        .expect("parent turn");
    // The actor answers the parked command once the turn ends (this mock
    // agent refuses authority updates); it is never dropped.
    let parked = parked.await.expect("parked command task");
    assert!(
        !matches!(
            parked,
            Err(SessionError::Agent(
                meerkat_core::error::AgentError::InternalError(_)
            ))
        ),
        "the parked command must reach the actor: {parked:?}"
    );
}

/// The session task publishes its transcript authority between commands and
/// turns, so an observation-only reader never waits for a running turn: the
/// published observation answers while the turn is held, and the ordered one
/// (a command to the task) answers once the turn ends.
#[tokio::test(start_paused = true)]
async fn published_transcript_authority_answers_while_the_turn_is_held() {
    let gate = Arc::new(TurnGate::default());
    let service = make_service(MockAgentBuilder::with_turn_gate(Arc::clone(&gate)));
    let session = service
        .create_session(create_req_deferred("held"))
        .await
        .expect("create session")
        .session_id;
    let idle = service
        .observe_published_session_transcript_authority(&session)
        .await
        .expect("published authority of an idle session");

    let turn = tokio::spawn({
        let service = Arc::clone(&service);
        let session = session.clone();
        async move { service.start_turn(&session, turn_req("hold")).await }
    });
    gate.started.notified().await;

    let ordered = tokio::spawn({
        let service = Arc::clone(&service);
        let session = session.clone();
        async move { service.observe_session_transcript_authority(&session).await }
    });
    tokio::task::yield_now().await;
    assert!(
        !ordered.is_finished(),
        "the ordered observation waits for the turn"
    );

    let published = tokio::time::timeout(
        std::time::Duration::from_hours(1),
        service.observe_published_session_transcript_authority(&session),
    )
    .await
    .expect("the published observation must not wait for the turn")
    .expect("published authority while the turn is held");
    assert_eq!(published.session_id(), idle.session_id());
    assert_eq!(published.transcript_revision(), idle.transcript_revision());
    assert_eq!(published.message_count(), idle.message_count());
    assert_eq!(published.mutation_generation(), idle.mutation_generation());
    assert!(!turn.is_finished(), "the turn is still held");

    gate.release.notify_one();
    turn.await.expect("turn task").expect("turn");
    ordered
        .await
        .expect("ordered observation task")
        .expect("ordered authority once the turn ends");
}

#[tokio::test]
async fn test_create_and_run_turn() {
    let service = make_service(MockAgentBuilder::new());
    let result = service.create_session(create_req("Hello")).await.unwrap();
    assert!(result.text.contains("Hello from mock"));
}

#[tokio::test]
async fn test_create_session_can_defer_initial_turn() {
    let service = make_service(MockAgentBuilder::new());
    let result = service
        .create_session(create_req_deferred("defer first turn"))
        .await
        .expect("create_session should register deferred session");

    assert_eq!(result.text, "");
    assert_eq!(result.turns, 0);
    assert_eq!(result.tool_calls, 0);

    let sessions = service
        .list(SessionQuery::default())
        .await
        .expect("list sessions");
    assert_eq!(sessions.len(), 1);
    let session_id = sessions[0].session_id.clone();

    let view = service
        .read(&session_id)
        .await
        .expect("read deferred session");
    assert_eq!(view.state.message_count, 0);
    assert!(!view.state.is_active);

    let started = service
        .start_turn(&session_id, turn_req("now run"))
        .await
        .expect("start_turn should run after deferred create");
    assert!(started.text.contains("Hello from mock"));
}

#[tokio::test]
async fn test_create_session_rejects_without_durable_llm_identity() {
    let service = make_service(MockAgentBuilder::without_durable_identity());
    let result = service
        .create_session(create_req_deferred("missing identity"))
        .await;

    let message = match result {
        Err(SessionError::Agent(meerkat_core::error::AgentError::ConfigError(message))) => {
            Some(message)
        }
        _ => None,
    };
    assert!(
        message
            .as_deref()
            .is_some_and(|message| message.contains("durable LLM identity"))
    );
}

#[tokio::test]
async fn test_recovered_session_accepts_system_message_after_consumed_first_turn() {
    let service = make_service(MockAgentBuilder::new());
    let mut recovered = Session::new();
    let mut deferred = SessionDeferredTurnState::default();
    deferred.mark_initial_turn_pending();
    assert!(
        deferred.mark_initial_turn_started(),
        "pending deferred phase should transition to consumed"
    );
    recovered
        .set_deferred_turn_state(deferred)
        .expect("consumed deferred turn state");

    let mut request = create_req("recovered session");
    request.initial_turn = InitialTurnPolicy::Defer;
    request.deferred_prompt_policy = DeferredPromptPolicy::Discard;
    request.build = Some(SessionBuildOptions {
        resume_session: Some(recovered),
        ..Default::default()
    });

    let created = service
        .create_session(request)
        .await
        .expect("materialize recovered session");

    let result = service
        .start_turn(
            &created.session_id,
            StartTurnRequest {
                injected_context: Vec::new(),
                system_prompt: Some("late override".to_string()),
                ..turn_req("resume turn")
            },
        )
        .await
        .expect("System messages are valid on every admitted turn");

    assert_eq!(result.text, "Hello from mock");
    let view = service
        .read(&created.session_id)
        .await
        .expect("read session");
    assert_eq!(
        view.state.message_count, 3,
        "one System plus the turn's user and assistant messages must commit"
    );
}

#[tokio::test]
async fn test_template_resume_session_still_arms_deferred_first_turn_override_window() {
    let service = make_service(MockAgentBuilder::new());
    let template = Session::new();

    let mut request = create_req("template-backed deferred session");
    request.initial_turn = InitialTurnPolicy::Defer;
    request.deferred_prompt_policy = DeferredPromptPolicy::Discard;
    request.build = Some(SessionBuildOptions {
        resume_session: Some(template),
        ..Default::default()
    });

    let created = service
        .create_session(request)
        .await
        .expect("create deferred session from template");

    let deferred_state = service
        .deferred_turn_state(&created.session_id)
        .await
        .expect("template-backed deferred session should expose deferred state");
    let allows_override = deferred_state
        .lock()
        .expect("deferred-turn state lock poisoned")
        .allows_initial_turn_overrides();
    assert!(
        allows_override,
        "template-backed deferred session should still arm the first-turn override window"
    );

    let started = service
        .start_turn(&created.session_id, turn_req("resume turn"))
        .await
        .expect("template-backed deferred session should still run its first turn");
    assert!(started.text.contains("Hello from mock"));
}

#[tokio::test]
async fn test_subscribe_session_events_available_before_first_turn() {
    let service = make_service(MockAgentBuilder::new());
    let created = service
        .create_session(create_req_deferred("defer stream"))
        .await
        .expect("create deferred session");
    let sid = created.session_id;

    let mut stream = service
        .subscribe_session_events(&sid)
        .await
        .expect("session stream should attach immediately after registration");

    service
        .start_turn(&sid, turn_req("trigger"))
        .await
        .expect("start turn");

    let first = tokio::time::timeout(std::time::Duration::from_secs(1), stream.next())
        .await
        .expect("timed out waiting for session event")
        .expect("stream closed unexpectedly");
    assert_eq!(first.source_session_id(), Some(&sid));
    assert!(
        matches!(
            first.payload,
            AgentEvent::RunStarted { .. } | AgentEvent::RunCompleted { .. }
        ),
        "expected run lifecycle event, got: {first:?}"
    );
}

/// A live channel's display-text drain commits its row through
/// `append_external_assistant_output`. Core mints the row's
/// `assistant_message_id`, and the `text_complete` / `turn_completed` the
/// session publishes for that commit carry the same id, so a console pairs
/// them with the history row by id alone. A drain that commits no row names
/// none.
#[tokio::test]
async fn test_external_assistant_output_events_carry_the_committed_row_id() {
    let service = Arc::new(EphemeralSessionService::new(
        RealAgentBuilder {
            provider_visible_tools: Arc::new(std::sync::Mutex::new(Vec::new())),
            provider_visible_system_prompts: Arc::new(std::sync::Mutex::new(Vec::new())),
            llm_delay_ms: None,
            hook_engine: None,
        },
        10,
    ));
    let created = service
        .create_session(create_req_deferred("live display text"))
        .await
        .expect("create deferred session");
    let sid = created.session_id;
    let mut stream = service
        .subscribe_session_events(&sid)
        .await
        .expect("session stream attaches");
    let usage = || {
        meerkat_core::TurnUsage::host_declared(
            meerkat_core::Provider::Other,
            "ephemeral-contract-test",
            Usage::default(),
        )
        .into_inner()
    };
    for blocks in [
        vec![AssistantBlock::Text {
            text: "same".to_string(),
            meta: None,
        }],
        vec![AssistantBlock::Text {
            text: "same".to_string(),
            meta: None,
        }],
        Vec::new(),
    ] {
        service
            .append_external_assistant_output(&sid, blocks, StopReason::EndTurn, usage())
            .await
            .expect("external assistant output appends");
    }

    let mut text_complete = Vec::new();
    let mut turn_completed = Vec::new();
    while turn_completed.len() < 3 {
        let event = tokio::time::timeout(std::time::Duration::from_secs(1), stream.next())
            .await
            .expect("timed out waiting for session event")
            .expect("stream closed unexpectedly");
        match event.payload {
            AgentEvent::TextComplete {
                assistant_message_id,
                ..
            } => text_complete.push(assistant_message_id),
            AgentEvent::TurnCompleted {
                assistant_message_id,
                ..
            } => turn_completed.push(assistant_message_id),
            _ => {}
        }
    }

    let history = service
        .read_history(
            &sid,
            SessionHistoryQuery {
                offset: 0,
                limit: None,
            },
        )
        .await
        .expect("history reads");
    let row_ids = history
        .messages
        .iter()
        .filter_map(|message| match message {
            meerkat_core::types::Message::BlockAssistant(assistant) => {
                Some(assistant.assistant_message_id)
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(row_ids.len(), 2, "the empty drain commits no row");
    let first = row_ids[0].expect("the drained row carries a core-minted id");
    let second = row_ids[1].expect("the drained row carries a core-minted id");
    assert_ne!(first, second, "identical text never shares an id");
    assert_eq!(text_complete, vec![Some(first), Some(second)]);
    assert_eq!(turn_completed, vec![Some(first), Some(second), None]);
}

#[tokio::test]
async fn test_start_turn_on_existing_session() {
    let service = make_service(MockAgentBuilder::new());
    let result = service.create_session(create_req("Hello")).await.unwrap();
    assert!(result.text.contains("Hello from mock"));

    // List sessions to find the ID
    let sessions = service.list(SessionQuery::default()).await.unwrap();
    assert_eq!(sessions.len(), 1);
    let session_id = sessions[0].session_id.clone();

    // Start another turn
    let result2 = service
        .start_turn(&session_id, turn_req("Follow up"))
        .await
        .unwrap();
    assert!(result2.text.contains("Hello from mock"));
}

#[tokio::test]
async fn test_follow_up_start_turn_can_compact_before_first_llm_call() {
    let seen_last_user_messages = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let compactor = Arc::new(TrackingCompactor::new(Some(1)));
    let service = Arc::new(EphemeralSessionService::new(
        CompactionAgentBuilder {
            seen_last_user_messages: Arc::clone(&seen_last_user_messages),
            compactor: Arc::clone(&compactor),
        },
        10,
    ));

    let created = service
        .create_session(create_req("first"))
        .await
        .expect("initial session run should succeed");

    service
        .start_turn(&created.session_id, turn_req("follow up"))
        .await
        .expect("follow-up start_turn should succeed");

    assert_eq!(compactor.seen_boundaries(), vec![0, 1]);
    assert_eq!(
        seen_last_user_messages
            .lock()
            .expect("seen_last_user_messages lock poisoned")
            .clone(),
        vec![
            "first".to_string(),
            "COMPACT NOW".to_string(),
            "follow up".to_string()
        ]
    );
}

#[tokio::test]
async fn test_read_active_session() {
    let service = make_service(MockAgentBuilder::new());
    let _ = service
        .create_session(create_req_deferred("Hello"))
        .await
        .unwrap();

    let sessions = service.list(SessionQuery::default()).await.unwrap();
    let session_id = sessions[0].session_id.clone();

    let view = service.read(&session_id).await.unwrap();
    assert_eq!(view.state.session_id, session_id);
    assert!(!view.state.is_active); // Should be idle after turn completes
}

#[tokio::test]
async fn test_list_sessions() {
    let service = make_service(MockAgentBuilder::new());
    let _ = service.create_session(create_req("A")).await.unwrap();
    let _ = service.create_session(create_req("B")).await.unwrap();

    let sessions = service.list(SessionQuery::default()).await.unwrap();
    assert_eq!(sessions.len(), 2);
}

#[tokio::test]
async fn test_create_session_capacity_is_atomic() {
    let service = Arc::new(EphemeralSessionService::new(
        MockAgentBuilder::with_build_delay(100),
        1,
    ));

    let s1 = service.clone();
    let t1 = tokio::spawn(async move { s1.create_session(create_req("A")).await });
    let s2 = service.clone();
    let t2 = tokio::spawn(async move { s2.create_session(create_req("B")).await });

    let r1 = t1.await.unwrap();
    let r2 = t2.await.unwrap();

    let mut ok_count = 0;
    let mut err_count = 0;
    for result in [r1, r2] {
        match result {
            Ok(_) => ok_count += 1,
            Err(err) => {
                assert_eq!(err.code(), "AGENT_ERROR");
                err_count += 1;
            }
        }
    }

    assert_eq!(ok_count, 1);
    assert_eq!(err_count, 1);

    let sessions = service.list(SessionQuery::default()).await.unwrap();
    assert_eq!(sessions.len(), 1);
}

#[tokio::test]
async fn test_archive_session() {
    let service = make_service(MockAgentBuilder::new());
    let _ = service
        .create_session(create_req_deferred("Hello"))
        .await
        .unwrap();

    let sessions = service.list(SessionQuery::default()).await.unwrap();
    let session_id = sessions[0].session_id.clone();

    // Archive it
    service.archive(&session_id).await.unwrap();

    // Should be gone
    let sessions = service.list(SessionQuery::default()).await.unwrap();
    assert!(sessions.is_empty());
}

#[tokio::test]
async fn test_turn_on_archived_session_returns_not_found() {
    let service = make_service(MockAgentBuilder::new());
    let _ = service.create_session(create_req("Hello")).await.unwrap();

    let sessions = service.list(SessionQuery::default()).await.unwrap();
    let session_id = sessions[0].session_id.clone();

    service.archive(&session_id).await.unwrap();

    let result = service
        .start_turn(&session_id, turn_req("After archive"))
        .await;

    assert!(result.is_err());
    let err = result.unwrap_err();
    assert_eq!(err.code(), "SESSION_NOT_FOUND");
}

#[tokio::test]
async fn test_read_history_on_archived_session_returns_persistence_disabled() {
    let service = make_service(MockAgentBuilder::new());
    let _ = service.create_session(create_req("Hello")).await.unwrap();

    let sessions = service.list(SessionQuery::default()).await.unwrap();
    let session_id = sessions[0].session_id.clone();

    service.archive(&session_id).await.unwrap();

    let err = service
        .read_history(
            &session_id,
            SessionHistoryQuery {
                offset: 0,
                limit: None,
            },
        )
        .await
        .expect_err("ephemeral archived history should be unavailable");
    assert_eq!(err.code(), "SESSION_PERSISTENCE_DISABLED");
}

#[tokio::test]
async fn test_concurrent_turns_return_busy() {
    let service = Arc::new(EphemeralSessionService::new(
        MockAgentBuilder::with_delay(200),
        10,
    ));

    let _ = service.create_session(create_req("Hello")).await.unwrap();

    let sessions = service.list(SessionQuery::default()).await.unwrap();
    let session_id = sessions[0].session_id.clone();

    // Start a slow turn in the background
    let service_clone = service.clone();
    let sid_clone = session_id.clone();
    let handle =
        tokio::spawn(async move { service_clone.start_turn(&sid_clone, turn_req("Slow")).await });

    // Wait for generated turn-admission authority to publish the claim. This
    // is the exact Busy decision boundary; wall-clock sleeps are not evidence
    // that the spawned task was scheduled under a loaded nextest runner.
    tokio::time::timeout(tokio::time::Duration::from_secs(1), async {
        loop {
            if service
                .read(&session_id)
                .await
                .expect("read session admission projection")
                .state
                .is_active
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("slow turn should claim admission");

    // Try to start another turn
    let result = service.start_turn(&session_id, turn_req("Fast")).await;

    assert!(result.is_err());
    let err = result.unwrap_err();
    assert_eq!(err.code(), "SESSION_BUSY");
    handle
        .await
        .expect("slow turn task should not panic")
        .expect("slow turn should complete");
}

#[tokio::test]
async fn test_interrupt_cancels_inflight_turn() {
    let service = Arc::new(EphemeralSessionService::new(
        MockAgentBuilder::with_delay(500),
        10,
    ));

    let _ = service.create_session(create_req("Hello")).await.unwrap();

    let sessions = service.list(SessionQuery::default()).await.unwrap();
    let session_id = sessions[0].session_id.clone();

    // Start a slow turn
    let service_clone = service.clone();
    let sid_clone = session_id.clone();
    let _handle =
        tokio::spawn(async move { service_clone.start_turn(&sid_clone, turn_req("Slow")).await });

    // Give the turn time to start
    tokio::time::sleep(tokio::time::Duration::from_millis(50)).await;

    // Interrupt should succeed
    let result = service.interrupt(&session_id).await;
    assert!(result.is_ok());
}

#[tokio::test]
async fn test_cancel_after_boundary_is_unsupported_without_exact_turn_state() {
    let service = Arc::new(EphemeralSessionService::new(
        RealAgentBuilder {
            provider_visible_tools: Arc::new(std::sync::Mutex::new(Vec::new())),
            provider_visible_system_prompts: Arc::new(std::sync::Mutex::new(Vec::new())),
            llm_delay_ms: Some(200),
            hook_engine: None,
        },
        10,
    ));

    let _ = service.create_session(create_req("Hello")).await.unwrap();

    let session_id = service.list(SessionQuery::default()).await.unwrap()[0]
        .session_id
        .clone();

    let service_clone = Arc::clone(&service);
    let sid_clone = session_id.clone();
    let turn =
        tokio::spawn(async move { service_clone.start_turn(&sid_clone, turn_req("Slow")).await });

    tokio::time::sleep(tokio::time::Duration::from_millis(50)).await;
    let error = service
        .cancel_after_boundary(&session_id)
        .await
        .expect_err("a busy standalone fixture must not synthesize exact run authority");
    assert!(matches!(
        error,
        SessionError::Unsupported(operation)
            if operation == "cancel_after_boundary_exact_run_authority"
    ));

    let result = turn.await.expect("turn join should succeed");
    assert!(
        result.is_ok(),
        "simple single-turn runs may still complete when no later cancellable boundary exists"
    );
}

#[tokio::test]
async fn test_turn_tool_overlay_is_cleared_after_canceled_turn() {
    let overlay_updates = Arc::new(std::sync::Mutex::new(Vec::new()));
    let service = Arc::new(EphemeralSessionService::new(
        MockAgentBuilder {
            delay_ms: Some(500),
            build_delay_ms: None,
            callback_pending: false,
            fail_overlay_clear: false,
            reject_system_messages: false,
            overlay_updates: overlay_updates.clone(),
            durable_identity: Some(test_llm_identity("mock")),
            turn_gate: None,
        },
        10,
    ));

    let _ = service.create_session(create_req("Hello")).await.unwrap();
    let session_id = service.list(SessionQuery::default()).await.unwrap()[0]
        .session_id
        .clone();
    overlay_updates
        .lock()
        .expect("overlay updates lock poisoned")
        .clear();

    let service_clone = service.clone();
    let sid_clone = session_id.clone();
    let overlay = TurnToolOverlay {
        tool_choice_plan: Vec::new(),
        allowed_tools: Some(vec!["alpha".into()]),
        blocked_tools: Some(vec!["beta".into()]),
        dispatch_context: Default::default(),
    };
    let turn = tokio::spawn(async move {
        service_clone
            .start_turn(
                &sid_clone,
                StartTurnRequest {
                    injected_context: Vec::new(),
                    runtime: meerkat_core::service::StartTurnRuntimeSemantics::new(
                        HandlingMode::Queue,
                        Some(overlay),
                        None,
                    ),
                    ..turn_req("Slow with overlay")
                },
            )
            .await
    });

    tokio::time::sleep(tokio::time::Duration::from_millis(50)).await;
    service.interrupt(&session_id).await.expect("interrupt");
    let result = turn.await.unwrap();
    assert!(result.is_err(), "interrupted turn should return an error");

    let updates = overlay_updates
        .lock()
        .expect("overlay updates lock poisoned")
        .clone();
    assert!(updates.contains(&Some(TurnToolOverlay {
        tool_choice_plan: Vec::new(),
        allowed_tools: Some(vec!["alpha".into()]),
        blocked_tools: Some(vec!["beta".into()]),
        dispatch_context: Default::default(),
    })));
    assert_eq!(updates.last().cloned(), Some(None));
}

#[tokio::test]
async fn test_turn_tool_overlay_enforced_by_runtime_and_resets_next_turn() {
    let provider_visible_tools = Arc::new(std::sync::Mutex::new(Vec::<Vec<String>>::new()));
    let service = Arc::new(EphemeralSessionService::new(
        RealAgentBuilder {
            provider_visible_tools: Arc::clone(&provider_visible_tools),
            provider_visible_system_prompts: Arc::new(std::sync::Mutex::new(Vec::new())),
            llm_delay_ms: None,
            hook_engine: None,
        },
        10,
    ));

    let _ = service
        .create_session(create_req_deferred("runtime tool scope"))
        .await
        .expect("create deferred session");
    let session_id = service
        .list(SessionQuery::default())
        .await
        .expect("list sessions")[0]
        .session_id
        .clone();

    service
        .start_turn(
            &session_id,
            StartTurnRequest {
                injected_context: Vec::new(),
                runtime: meerkat_core::service::StartTurnRuntimeSemantics::new(
                    HandlingMode::Queue,
                    Some(TurnToolOverlay {
                        tool_choice_plan: Vec::new(),
                        allowed_tools: Some(vec!["alpha".into(), "beta".into()]),
                        blocked_tools: Some(vec!["beta".into()]),
                        dispatch_context: Default::default(),
                    }),
                    None,
                ),
                ..turn_req("overlayed turn")
            },
        )
        .await
        .expect("turn with overlay should run");

    service
        .start_turn(&session_id, turn_req("baseline turn"))
        .await
        .expect("turn without overlay should run");

    let calls = provider_visible_tools
        .lock()
        .expect("provider_visible_tools lock poisoned")
        .clone();
    assert_eq!(calls.len(), 2, "expected one provider call per turn");
    assert_eq!(
        calls[0],
        vec!["alpha".to_string()],
        "overlayed turn must include allowed alpha and exclude blocked beta"
    );
    assert_eq!(
        calls[1],
        vec!["alpha".to_string(), "beta".to_string()],
        "next turn without overlay must restore baseline visibility"
    );
}

/// Metadata a runtime stamped for a prompt holds an overlay with nothing
/// but the runtime's statement about the turn. A request's flat overlay
/// beside such metadata still decides the turn's tools.
#[tokio::test]
async fn test_flat_turn_tool_overlay_decides_the_tools_beside_metadata_of_turn_statements() {
    let provider_visible_tools = Arc::new(std::sync::Mutex::new(Vec::<Vec<String>>::new()));
    let service = Arc::new(EphemeralSessionService::new(
        RealAgentBuilder {
            provider_visible_tools: Arc::clone(&provider_visible_tools),
            provider_visible_system_prompts: Arc::new(std::sync::Mutex::new(Vec::new())),
            llm_delay_ms: None,
            hook_engine: None,
        },
        10,
    ));

    let _ = service
        .create_session(create_req_deferred("flat overlay beside turn statements"))
        .await
        .expect("create deferred session");
    let session_id = service
        .list(SessionQuery::default())
        .await
        .expect("list sessions")[0]
        .session_id
        .clone();

    let statements = TurnToolOverlay {
        dispatch_context: std::collections::BTreeMap::from([(
            meerkat_core::service::TURN_ANSWERS_OPERATOR_PROMPT_CONTEXT_KEY.to_string(),
            json!(true),
        )]),
        ..Default::default()
    };
    assert!(statements.holds_only_turn_statements());

    service
        .start_turn(
            &session_id,
            StartTurnRequest {
                injected_context: Vec::new(),
                runtime: meerkat_core::service::StartTurnRuntimeSemantics::new(
                    HandlingMode::Queue,
                    Some(TurnToolOverlay {
                        blocked_tools: Some(vec!["beta".into()]),
                        ..Default::default()
                    }),
                    Some(
                        meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
                            turn_tool_overlay: Some(statements),
                            ..Default::default()
                        },
                    ),
                ),
                ..turn_req("turn with a flat overlay")
            },
        )
        .await
        .expect("turn with a flat overlay should run");

    let calls = provider_visible_tools
        .lock()
        .expect("provider_visible_tools lock poisoned")
        .clone();
    assert_eq!(calls.len(), 1, "expected one provider call");
    assert_eq!(
        calls[0],
        vec!["alpha".to_string()],
        "the flat overlay's block list must hold beside metadata of turn statements"
    );
}

#[tokio::test]
async fn test_start_turn_returns_error_when_overlay_clear_fails() {
    let overlay_updates = Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut builder = MockAgentBuilder::with_overlay_clear_failure();
    builder.overlay_updates = overlay_updates.clone();
    let service = Arc::new(EphemeralSessionService::new(builder, 10));

    let _ = service
        .create_session(create_req_deferred("Hello"))
        .await
        .unwrap();
    let session_id = service.list(SessionQuery::default()).await.unwrap()[0]
        .session_id
        .clone();
    overlay_updates
        .lock()
        .expect("overlay updates lock poisoned")
        .clear();

    let result = service
        .start_turn(
            &session_id,
            StartTurnRequest {
                injected_context: Vec::new(),
                runtime: meerkat_core::service::StartTurnRuntimeSemantics::new(
                    HandlingMode::Queue,
                    Some(TurnToolOverlay {
                        tool_choice_plan: Vec::new(),
                        allowed_tools: Some(vec!["alpha".into()]),
                        blocked_tools: None,
                        dispatch_context: Default::default(),
                    }),
                    None,
                ),
                ..turn_req("overlay clear fails")
            },
        )
        .await;

    assert!(result.is_err(), "clear failure must fail closed");
    let err = result.expect_err("expected overlay clear failure");
    assert_eq!(err.code(), "AGENT_ERROR");

    let updates = overlay_updates
        .lock()
        .expect("overlay updates lock poisoned")
        .clone();
    assert_eq!(
        updates,
        vec![Some(TurnToolOverlay {
            tool_choice_plan: Vec::new(),
            allowed_tools: Some(vec!["alpha".into()]),
            blocked_tools: None,
            dispatch_context: Default::default(),
        })]
    );
}

#[tokio::test]
async fn test_apply_runtime_turn_returns_callback_pending_terminal() -> Result<(), String> {
    let service = make_service(MockAgentBuilder::with_callback_pending());
    let _ = service
        .create_session(create_req_deferred("Hello"))
        .await
        .expect("create deferred session");
    let session_id = service
        .list(SessionQuery::default())
        .await
        .expect("list sessions")[0]
        .session_id
        .clone();
    let run_id = meerkat_core::lifecycle::RunId::new();
    let contributing_input_ids = vec![meerkat_core::lifecycle::InputId::new()];

    let output = service
        .apply_runtime_turn(
            &session_id,
            run_id.clone(),
            runtime_content_turn_req("needs callback"),
            RunApplyBoundary::RunStart,
            contributing_input_ids.clone(),
        )
        .await
        .expect("runtime apply should surface callback pending as terminal");

    assert_eq!(output.receipt.run_id, run_id);
    assert_eq!(output.receipt.boundary, RunApplyBoundary::RunStart);
    assert_eq!(
        output.receipt.contributing_input_ids,
        contributing_input_ids
    );
    assert!(
        output
            .whole_blob_bytes()
            .expect("callback-pending snapshot should encode")
            .is_some()
    );
    let Some(CoreApplyTerminal::CallbackPending {
        tool_use_id,
        tool_name,
        args,
        ..
    }) = output.terminal
    else {
        return Err("expected callback pending terminal".to_string());
    };
    assert_eq!(tool_use_id, "call-1");
    assert_eq!(tool_name, "external_mock");
    assert_eq!(args, json!({ "value": "browser" }));
    Ok(())
}

#[tokio::test]
async fn test_apply_runtime_turn_rejects_missing_execution_kind_before_no_pending_terminal()
-> Result<(), String> {
    let service = make_service(MockAgentBuilder::new());
    let mut create = create_req_deferred("Hello");
    create.deferred_prompt_policy = DeferredPromptPolicy::Discard;
    let _ = service
        .create_session(create)
        .await
        .expect("create deferred session");
    let session_id = service
        .list(SessionQuery::default())
        .await
        .expect("list sessions")[0]
        .session_id
        .clone();

    let error = service
        .apply_runtime_turn(
            &session_id,
            meerkat_core::lifecycle::RunId::new(),
            turn_req(""),
            RunApplyBoundary::RunStart,
            vec![meerkat_core::lifecycle::InputId::new()],
        )
        .await
        .expect_err("runtime apply must reject missing execution kind before no-pending commit");

    if !error.to_string().contains("runtime_execution_kind not set") {
        return Err(format!("unexpected error: {error}"));
    }
    Ok(())
}

#[tokio::test]
async fn test_apply_runtime_turn_resume_pending_no_boundary_is_typed_terminal() -> Result<(), String>
{
    let service = make_service(MockAgentBuilder::new());
    let _ = service
        .create_session(create_req_deferred("Hello"))
        .await
        .expect("create deferred session");
    let session_id = service
        .list(SessionQuery::default())
        .await
        .expect("list sessions")[0]
        .session_id
        .clone();
    let run_id = meerkat_core::lifecycle::RunId::new();
    let contributing_input_ids = vec![meerkat_core::lifecycle::InputId::new()];
    let mut req = turn_req("");
    req.runtime.turn_metadata = Some(
        meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
            execution_kind: Some(meerkat_core::lifecycle::RuntimeExecutionKind::ResumePending),
            ..Default::default()
        },
    );

    let output = service
        .apply_runtime_turn(
            &session_id,
            run_id.clone(),
            req,
            RunApplyBoundary::RunStart,
            contributing_input_ids.clone(),
        )
        .await
        .expect("runtime apply should surface no-pending as terminal");

    assert_eq!(output.receipt.run_id, run_id);
    assert_eq!(
        output.receipt.contributing_input_ids,
        contributing_input_ids
    );
    assert!(
        output
            .whole_blob_bytes()
            .expect("no-pending snapshot should encode")
            .is_some()
    );
    assert!(matches!(
        output.terminal,
        Some(CoreApplyTerminal::NoPendingBoundary)
    ));
    Ok(())
}

#[tokio::test]
async fn test_runtime_and_request_system_messages_append_once_in_order() {
    let provider_visible_system_prompts =
        Arc::new(std::sync::Mutex::new(Vec::<Vec<String>>::new()));
    let service = Arc::new(EphemeralSessionService::new(
        RealAgentBuilder {
            provider_visible_tools: Arc::new(std::sync::Mutex::new(Vec::new())),
            provider_visible_system_prompts: Arc::clone(&provider_visible_system_prompts),
            llm_delay_ms: None,
            hook_engine: None,
        },
        10,
    ));

    let created = service
        .create_session(create_req_deferred("ordered System messages"))
        .await
        .expect("create deferred session");
    let mut request = turn_req("run");
    request.runtime.turn_metadata = Some(
        meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
            system_prompts: vec!["runtime one".to_string(), "runtime two".to_string()],
            ..Default::default()
        },
    );
    request.system_prompt = Some("request System".to_string());

    service
        .start_turn(&created.session_id, request)
        .await
        .expect("ordered System messages should be admitted");

    assert_eq!(
        provider_visible_system_prompts
            .lock()
            .expect("provider prompt capture lock poisoned")
            .as_slice(),
        &[vec![
            "runtime one".to_string(),
            "runtime two".to_string(),
            "request System".to_string(),
        ]],
        "runtime metadata precedes the request field and no message is duplicated"
    );
}

#[tokio::test]
async fn test_rejected_system_batch_leaves_turn_boundary_unchanged() {
    let service = make_service(MockAgentBuilder::rejecting_system_messages());
    let created = service
        .create_session(create_req_deferred("atomic System batch"))
        .await
        .expect("create deferred session");
    let mut request = turn_req("must not append");
    request.injected_context = vec![ContentInput::Text("must not inject".to_string())];
    request.runtime.turn_metadata = Some(
        meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
            system_prompts: vec!["first".to_string(), "second".to_string()],
            ..Default::default()
        },
    );

    service
        .start_turn(&created.session_id, request)
        .await
        .expect_err("agent should reject the complete System batch");

    let view = service
        .read(&created.session_id)
        .await
        .expect("read rejected turn");
    assert_eq!(
        view.state.message_count, 0,
        "batch rejection must precede all System, injected-context, user, and assistant appends"
    );
}

#[tokio::test]
async fn test_eager_initial_turn_appends_runtime_system_messages_once_in_order() {
    let provider_visible_system_prompts =
        Arc::new(std::sync::Mutex::new(Vec::<Vec<String>>::new()));
    let service = EphemeralSessionService::new(
        RealAgentBuilder {
            provider_visible_tools: Arc::new(std::sync::Mutex::new(Vec::new())),
            provider_visible_system_prompts: Arc::clone(&provider_visible_system_prompts),
            llm_delay_ms: None,
            hook_engine: None,
        },
        10,
    );
    let mut request = create_req("eager turn");
    request.build = Some(SessionBuildOptions {
        initial_turn_metadata: Some(
            meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
                system_prompts: vec!["eager one".to_string(), "eager two".to_string()],
                ..Default::default()
            },
        ),
        ..Default::default()
    });

    service
        .create_session(request)
        .await
        .expect("eager turn with ordered System messages");

    assert_eq!(
        provider_visible_system_prompts
            .lock()
            .expect("provider prompt capture lock poisoned")
            .as_slice(),
        &[vec!["eager one".to_string(), "eager two".to_string()]],
        "the eager create path must apply initial metadata Systems exactly once"
    );
}

#[tokio::test]
async fn test_interrupt_when_idle_returns_not_running() {
    let service = make_service(MockAgentBuilder::new());
    let _ = service.create_session(create_req("Hello")).await.unwrap();

    let sessions = service.list(SessionQuery::default()).await.unwrap();
    let session_id = sessions[0].session_id.clone();

    let result = service.interrupt(&session_id).await;
    assert!(result.is_err());
    let err = result.unwrap_err();
    assert_eq!(err.code(), "SESSION_NOT_RUNNING");
}

#[tokio::test]
async fn test_cancel_after_boundary_when_idle_is_unsupported_without_exact_turn_state() {
    let service = Arc::new(EphemeralSessionService::new(
        RealAgentBuilder {
            provider_visible_tools: Arc::new(std::sync::Mutex::new(Vec::new())),
            provider_visible_system_prompts: Arc::new(std::sync::Mutex::new(Vec::new())),
            llm_delay_ms: None,
            hook_engine: None,
        },
        10,
    ));
    let _ = service.create_session(create_req("Hello")).await.unwrap();

    let sessions = service.list(SessionQuery::default()).await.unwrap();
    let session_id = sessions[0].session_id.clone();

    let result = service.cancel_after_boundary(&session_id).await;
    assert!(result.is_err());
    let err = result.unwrap_err();
    assert!(matches!(
        err,
        SessionError::Unsupported(operation)
            if operation == "cancel_after_boundary_exact_run_authority"
    ));
}

// ---------------------------------------------------------------------------
// Session labels tests
// ---------------------------------------------------------------------------

fn create_req_with_labels(
    prompt: &str,
    labels: std::collections::BTreeMap<String, String>,
) -> CreateSessionRequest {
    CreateSessionRequest {
        injected_context: Vec::new(),
        labels: Some(labels),
        ..create_req(prompt)
    }
}

#[tokio::test]
async fn test_session_labels_set_at_creation_appear_in_read() {
    let service = make_service(MockAgentBuilder::new());
    let mut labels = std::collections::BTreeMap::new();
    labels.insert("env".to_string(), "staging".to_string());
    labels.insert("team".to_string(), "infra".to_string());

    let result = service
        .create_session(create_req_with_labels("Hello", labels.clone()))
        .await
        .unwrap();

    let view = service.read(&result.session_id).await.unwrap();
    assert_eq!(view.state.labels, labels);
}

#[tokio::test]
async fn test_session_labels_appear_in_list() {
    let service = make_service(MockAgentBuilder::new());
    let mut labels = std::collections::BTreeMap::new();
    labels.insert("env".to_string(), "prod".to_string());

    let _ = service
        .create_session(create_req_with_labels("Hello", labels.clone()))
        .await
        .unwrap();

    let sessions = service.list(SessionQuery::default()).await.unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].labels, labels);
}

#[tokio::test]
async fn test_session_list_label_filter() {
    let service = make_service(MockAgentBuilder::new());

    let mut labels_a = std::collections::BTreeMap::new();
    labels_a.insert("env".to_string(), "prod".to_string());
    labels_a.insert("team".to_string(), "frontend".to_string());

    let mut labels_b = std::collections::BTreeMap::new();
    labels_b.insert("env".to_string(), "staging".to_string());
    labels_b.insert("team".to_string(), "backend".to_string());

    let _ = service
        .create_session(create_req_with_labels("A", labels_a.clone()))
        .await
        .unwrap();
    let _ = service
        .create_session(create_req_with_labels("B", labels_b.clone()))
        .await
        .unwrap();

    // Filter by env=prod — should match only A
    let mut filter = std::collections::BTreeMap::new();
    filter.insert("env".to_string(), "prod".to_string());
    let sessions = service
        .list(SessionQuery {
            labels: Some(filter),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(
        sessions[0].labels.get("team").map(String::as_str),
        Some("frontend")
    );

    // Filter by team=backend — should match only B
    let mut filter = std::collections::BTreeMap::new();
    filter.insert("team".to_string(), "backend".to_string());
    let sessions = service
        .list(SessionQuery {
            labels: Some(filter),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(
        sessions[0].labels.get("env").map(String::as_str),
        Some("staging")
    );

    // Filter by env=prod AND team=backend — should match neither
    let mut filter = std::collections::BTreeMap::new();
    filter.insert("env".to_string(), "prod".to_string());
    filter.insert("team".to_string(), "backend".to_string());
    let sessions = service
        .list(SessionQuery {
            labels: Some(filter),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(sessions.is_empty());

    // No filter — should return both
    let sessions = service.list(SessionQuery::default()).await.unwrap();
    assert_eq!(sessions.len(), 2);
}

#[tokio::test]
async fn test_session_labels_empty_default() {
    let service = make_service(MockAgentBuilder::new());
    let result = service.create_session(create_req("Hello")).await.unwrap();

    let view = service.read(&result.session_id).await.unwrap();
    assert!(view.state.labels.is_empty());

    let sessions = service.list(SessionQuery::default()).await.unwrap();
    assert_eq!(sessions.len(), 1);
    assert!(sessions[0].labels.is_empty());
}

/// Records the initial metadata entries of each build it is asked for:
/// `None` for a request that carries no build options.
struct EntryRecordingBuilder {
    inner: MockAgentBuilder,
    builds: Arc<std::sync::Mutex<Vec<Option<serde_json::Value>>>>,
}

#[async_trait]
impl SessionAgentBuilder for EntryRecordingBuilder {
    type Agent = MockAgent;

    fn session_comms_identity_root(&self) -> meerkat_core::SessionCommsIdentityRoot {
        self.inner.session_comms_identity_root()
    }

    async fn build_agent(
        &self,
        req: &CreateSessionRequest,
        event_tx: mpsc::Sender<AgentEvent>,
    ) -> Result<MockAgent, SessionError> {
        self.builds.lock().unwrap().push(
            req.build
                .as_ref()
                .map(|build| json!(build.initial_metadata_entries)),
        );
        self.inner.build_agent(req, event_tx).await
    }
}

/// The labels a create names are the session's own: the service hands them
/// to the build as the session's metadata entry under the labels key, so the
/// session's document holds them before its task starts. A create that names
/// none, or an empty set, changes nothing of its build.
#[tokio::test]
async fn test_session_labels_are_handed_to_the_build_as_the_sessions_own_entry() {
    let builds = Arc::new(std::sync::Mutex::new(Vec::new()));
    let service = Arc::new(EphemeralSessionService::new(
        EntryRecordingBuilder {
            inner: MockAgentBuilder::new(),
            builds: Arc::clone(&builds),
        },
        10,
    ));
    let mut labels = std::collections::BTreeMap::new();
    labels.insert("env".to_string(), "staging".to_string());
    labels.insert("team".to_string(), "infra".to_string());

    service
        .create_session(create_req_with_labels("Hello", labels))
        .await
        .unwrap();
    service.create_session(create_req("Hello")).await.unwrap();
    service
        .create_session(create_req_with_labels(
            "Hello",
            std::collections::BTreeMap::new(),
        ))
        .await
        .unwrap();

    let builds = builds.lock().unwrap();
    assert_eq!(
        builds.as_slice(),
        [
            Some(json!({
                (meerkat_session::SESSION_LABELS_KEY): {"env": "staging", "team": "infra"}
            })),
            None,
            None,
        ],
        "a create that names labels hands them to its build under the session's labels key; \
         one that names none, or an empty set, leaves its build as it was"
    );
}

/// A session built from a stored document whose create names no labels
/// answers the document's labels, in its read and in the list.
#[tokio::test]
async fn test_session_labels_of_a_stored_document_are_answered_when_the_create_names_none() {
    let service = make_service(MockAgentBuilder::new());
    let mut labels = std::collections::BTreeMap::new();
    labels.insert("env".to_string(), "staging".to_string());
    labels.insert("team".to_string(), "infra".to_string());
    let mut stored = Session::new();
    stored.set_metadata(
        meerkat_session::SESSION_LABELS_KEY,
        json!({"env": "staging", "team": "infra"}),
    );
    let id = stored.id().clone();

    let result = service
        .create_session(CreateSessionRequest {
            build: Some(SessionBuildOptions {
                resume_session: Some(stored),
                ..Default::default()
            }),
            ..create_req("Hello")
        })
        .await
        .unwrap();
    assert_eq!(result.session_id, id);

    let view = service.read(&id).await.unwrap();
    assert_eq!(view.state.labels, labels);

    let mut filter = std::collections::BTreeMap::new();
    filter.insert("team".to_string(), "infra".to_string());
    let sessions = service
        .list(SessionQuery {
            labels: Some(filter),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].labels, labels);
}

/// Labels a create names win over the labels of the stored document it
/// builds from: they are the session's whole set, so a label the document
/// held and the create does not name is gone, from the entry the build is
/// handed and from the session's read.
#[tokio::test]
async fn test_session_labels_a_create_names_win_over_a_stored_documents() {
    let builds = Arc::new(std::sync::Mutex::new(Vec::new()));
    let service = Arc::new(EphemeralSessionService::new(
        EntryRecordingBuilder {
            inner: MockAgentBuilder::new(),
            builds: Arc::clone(&builds),
        },
        10,
    ));
    let mut stored = Session::new();
    stored.set_metadata(
        meerkat_session::SESSION_LABELS_KEY,
        json!({"env": "staging", "team": "infra"}),
    );
    let id = stored.id().clone();
    let mut named = std::collections::BTreeMap::new();
    named.insert("env".to_string(), "prod".to_string());

    service
        .create_session(CreateSessionRequest {
            build: Some(SessionBuildOptions {
                resume_session: Some(stored),
                ..Default::default()
            }),
            labels: Some(named.clone()),
            ..create_req("Hello")
        })
        .await
        .unwrap();

    assert_eq!(
        builds.lock().unwrap().as_slice(),
        [Some(
            json!({(meerkat_session::SESSION_LABELS_KEY): {"env": "prod"}})
        )],
        "the build is handed the labels the create names and no label of the stored document"
    );
    let view = service.read(&id).await.unwrap();
    assert_eq!(
        view.state.labels, named,
        "the read answers the labels the create names and no label of the stored document"
    );
}

/// A build may carry an entry of its own under the labels key. The labels a
/// create names take its place in the build. Under a create that names none
/// the build's entry stands, and the session's read and the list answer it,
/// also over a stored document that holds other labels.
#[tokio::test]
async fn test_session_labels_and_an_entry_a_build_carries_under_the_labels_key() {
    let builds = Arc::new(std::sync::Mutex::new(Vec::new()));
    let service = Arc::new(EphemeralSessionService::new(
        EntryRecordingBuilder {
            inner: MockAgentBuilder::new(),
            builds: Arc::clone(&builds),
        },
        10,
    ));
    let build_with_an_entry = || SessionBuildOptions {
        initial_metadata_entries: [(
            meerkat_session::SESSION_LABELS_KEY.to_string(),
            json!({"env": "staging", "team": "infra"}),
        )]
        .into_iter()
        .collect(),
        ..Default::default()
    };
    let mut of_the_entry = std::collections::BTreeMap::new();
    of_the_entry.insert("env".to_string(), "staging".to_string());
    of_the_entry.insert("team".to_string(), "infra".to_string());
    let mut named = std::collections::BTreeMap::new();
    named.insert("env".to_string(), "prod".to_string());

    let under_named_labels = service
        .create_session(CreateSessionRequest {
            build: Some(build_with_an_entry()),
            labels: Some(named.clone()),
            ..create_req("Hello")
        })
        .await
        .unwrap()
        .session_id;
    let under_the_entry = service
        .create_session(CreateSessionRequest {
            build: Some(build_with_an_entry()),
            ..create_req("Hello")
        })
        .await
        .unwrap()
        .session_id;
    let mut stored = Session::new();
    stored.set_metadata(meerkat_session::SESSION_LABELS_KEY, json!({"env": "dev"}));
    let over_a_stored_document = stored.id().clone();
    service
        .create_session(CreateSessionRequest {
            build: Some(SessionBuildOptions {
                resume_session: Some(stored),
                ..build_with_an_entry()
            }),
            ..create_req("Hello")
        })
        .await
        .unwrap();

    assert_eq!(
        builds.lock().unwrap().as_slice(),
        [
            Some(json!({(meerkat_session::SESSION_LABELS_KEY): {"env": "prod"}})),
            Some(json!({
                (meerkat_session::SESSION_LABELS_KEY): {"env": "staging", "team": "infra"}
            })),
            Some(json!({
                (meerkat_session::SESSION_LABELS_KEY): {"env": "staging", "team": "infra"}
            })),
        ],
        "the labels a create names take the place of the build's own entry, and a create that \
         names none leaves the entry as the build carries it"
    );
    for (id, expected, what) in [
        (&under_named_labels, &named, "the labels its create names"),
        (&under_the_entry, &of_the_entry, "the build's own entry"),
        (
            &over_a_stored_document,
            &of_the_entry,
            "the build's own entry, over a stored document that holds other labels",
        ),
    ] {
        let view = service.read(id).await.unwrap();
        assert_eq!(&view.state.labels, expected, "the read answers {what}");
    }

    let mut filter = std::collections::BTreeMap::new();
    filter.insert("team".to_string(), "infra".to_string());
    let listed: Vec<_> = service
        .list(SessionQuery {
            labels: Some(filter),
            ..Default::default()
        })
        .await
        .unwrap()
        .into_iter()
        .map(|summary| summary.session_id)
        .collect();
    assert_eq!(listed.len(), 2, "a filter on the entry's label: {listed:?}");
    assert!(
        listed.contains(&under_the_entry) && listed.contains(&over_a_stored_document),
        "a filter on the entry's label returns the two sessions that carry it: {listed:?}"
    );
}
