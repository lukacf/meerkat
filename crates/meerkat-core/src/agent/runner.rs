//! Agent runner interface.

use crate::budget::Budget;
use crate::error::{AgentError, ToolError};
use crate::event::AgentEvent;
use crate::hooks::{HookInvocation, HookPoint};
use crate::lifecycle::run_primitive::{ConversationAppend, ConversationAppendRole, CoreRenderable};
use crate::ops::{ToolDispatchOutcome, ToolDispatchTimeoutPolicy};
use crate::pending_continuation::{observe_session_tail, resolve_pending_continuation};
use crate::retry::RetryPolicy;
use crate::service::TurnToolOverlay;
use crate::session::Session;
use crate::session_document::{
    ObservedSessionTailKind, PendingContinuationDisposition, PendingContinuationPublicTerminal,
};
use crate::state::LoopState;
#[cfg(target_arch = "wasm32")]
use crate::tokio;
use crate::tool_scope::{
    EXTERNAL_TOOL_FILTER_METADATA_KEY, ExternalToolSurfaceBaseState,
    ExternalToolSurfaceDeltaOperation, ExternalToolSurfaceDeltaPhase,
    ExternalToolSurfaceEntrySnapshot, ExternalToolSurfaceSnapshot, ToolFilter, ToolScopeApplyError,
    ToolScopeRevision, ToolScopeStageError,
};
use crate::turn_execution_authority::{
    TurnPrimitiveKind, TurnTerminalCauseKind, TurnTerminalOutcome,
};
#[cfg(test)]
use crate::types::ToolCallView;
use crate::types::{
    BlockAssistantMessage, ContentInput, Message, RunInput, RunResult, ToolNameSet,
    TranscriptMessageIdentity, UserMessage,
};
use async_trait::async_trait;
#[cfg(test)]
use serde_json::value::to_raw_value;
use std::collections::HashSet;
use std::sync::Arc;
use tokio::sync::mpsc;

use super::{Agent, AgentBuilder, AgentLlmClient, AgentSessionStore, AgentToolDispatcher};

/// The agent borrow and its per-work context have the same lifetime. Dropping
/// a polled run future also drops this scope, including at an async suspension.
struct WorkAuthorizationRunScope<'a, C, T, S>
where
    C: AgentLlmClient + ?Sized,
    T: AgentToolDispatcher + ?Sized,
    S: AgentSessionStore + ?Sized,
{
    agent: &'a mut Agent<C, T, S>,
}

impl<'a, C, T, S> WorkAuthorizationRunScope<'a, C, T, S>
where
    C: AgentLlmClient + ?Sized,
    T: AgentToolDispatcher + ?Sized,
    S: AgentSessionStore + ?Sized,
{
    fn new(
        agent: &'a mut Agent<C, T, S>,
        context: Option<crate::WorkAuthorizationContext>,
    ) -> Self {
        agent.tool_dispatch_context =
            crate::ToolDispatchContext::default().with_work_authorization(context);
        agent.run_consent_attempts = Default::default();
        Self { agent }
    }

    fn start_counting(
        &mut self,
        entry: crate::lifecycle::RuntimeExecutionKind,
    ) -> crate::ModelRequestCounter {
        let warm = self
            .agent
            .run_usage_suspended_run
            .as_ref()
            .filter(|run| run.callback_results_applied);
        let counter = if let Some(warm) = warm {
            warm.model_request_counter
                .clone()
                .unwrap_or_else(crate::ModelRequestCounter::unobserved)
        } else {
            let session = &self.agent.session;
            if let Some(Message::ToolResults { results, .. }) =
                crate::pending_continuation::last_non_entry_message(session.messages())
                // A prompt after ordinary tool history is a new run. A pending
                // tool round or applied callback without a warm account is not.
                && (entry == crate::lifecycle::RuntimeExecutionKind::ResumePending
                    || session.tail_contains_applied_callback(results).unwrap_or(true))
            {
                crate::ModelRequestCounter::unobserved()
            } else {
                crate::ModelRequestCounter::default()
            }
        };
        self.agent.run_model_request_counter = Some(counter.clone());
        counter
    }
}

impl<C, T, S> Drop for WorkAuthorizationRunScope<'_, C, T, S>
where
    C: AgentLlmClient + ?Sized,
    T: AgentToolDispatcher + ?Sized,
    S: AgentSessionStore + ?Sized,
{
    fn drop(&mut self) {
        self.agent.run_model_request_counter = None;
        let closed = std::mem::take(&mut self.agent.tool_dispatch_context);
        self.agent.run_consent_attempts = Default::default();
        // The admitting run closed (returned, failed or was dropped): its
        // unspent human consent is parked for a resumed run of its work or
        // withdrawn now, without waiting for the approval owner. Nothing it
        // admitted can be spent by this run afterwards.
        if let (Some(review), Some(work)) = (
            self.agent.operation_review.as_ref(),
            closed.work_authorization(),
        ) {
            review.close_consent_for_work(work);
        }
    }
}

/// Owned operation-local future prepared for one noncommitting live bridge
/// execution. Native executors retain the cross-thread `Send` guarantee;
/// wasm32 uses the repository's single-threaded local-future convention.
#[cfg(not(target_arch = "wasm32"))]
pub type LiveBridgePreparedOperation = std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<RunResult, AgentError>> + Send + 'static>,
>;

/// wasm32 counterpart of [`LiveBridgePreparedOperation`].
#[cfg(target_arch = "wasm32")]
pub type LiveBridgePreparedOperation =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<RunResult, AgentError>> + 'static>>;

pub(crate) struct StagedAuthLeaseRotation {
    handle: Option<crate::handles::GeneratedAuthLeaseHandle>,
    snapshots: Vec<crate::handles::AuthLeaseRestoreSnapshot>,
}

impl StagedAuthLeaseRotation {
    pub(crate) fn rollback(self) -> Result<(), AgentError> {
        let Some(handle) = self.handle else {
            return Ok(());
        };
        let mut failures = Vec::new();
        for snapshot in self.snapshots.into_iter().rev() {
            if let Err(error) = handle.restore_auth_lifecycle_snapshot(&snapshot) {
                failures.push(format!("{}: {error}", snapshot.lease_key()));
            }
        }
        if failures.is_empty() {
            Ok(())
        } else {
            Err(AgentError::ConfigError(format!(
                "failed to restore staged auth lease rotation: {}",
                failures.join("; ")
            )))
        }
    }
}

pub(crate) fn user_message_from_operator_renderable(
    content: CoreRenderable,
) -> Result<crate::types::UserMessage, AgentError> {
    match content {
        CoreRenderable::Text { text } => Ok(crate::types::UserMessage::text(text)),
        CoreRenderable::Blocks { blocks } => Ok(crate::types::UserMessage::with_blocks(blocks)),
        CoreRenderable::SystemNotice { .. }
        | CoreRenderable::Json { .. }
        | CoreRenderable::Reference { .. } => Err(AgentError::ConfigError(
            "role=user transcript append only accepts operator text or content blocks".to_string(),
        )),
    }
}

pub(crate) fn injected_context_message_from_operator_renderable(
    content: CoreRenderable,
) -> Result<crate::types::UserMessage, AgentError> {
    match content {
        CoreRenderable::Text { text } => Ok(crate::types::UserMessage::injected_context(text)),
        CoreRenderable::Blocks { blocks } => Ok(
            crate::types::UserMessage::injected_context_with_blocks(blocks),
        ),
        CoreRenderable::SystemNotice { .. }
        | CoreRenderable::Json { .. }
        | CoreRenderable::Reference { .. } => Err(AgentError::ConfigError(
            "role=injected_context transcript append only accepts operator text or content blocks"
                .to_string(),
        )),
    }
}

fn lower_skill_context_into_turn_appends(
    appends: &mut Vec<ConversationAppend>,
    mut skill_blocks: Vec<crate::types::ContentBlock>,
) -> Result<(), AgentError> {
    if skill_blocks.is_empty() {
        return Ok(());
    }
    // Runtime owns the admitted messages; core owns the derived activation.
    // Enrich only the first conversational user row, never a text projection
    // of the batch (which can include peer, system, and injected context).
    if let Some(append) = appends
        .iter_mut()
        .find(|append| append.role == ConversationAppendRole::User)
    {
        match &mut append.content {
            CoreRenderable::Text { text } => {
                if !text.is_empty() {
                    skill_blocks.push(crate::types::ContentBlock::Text {
                        text: std::mem::take(text),
                    });
                }
            }
            CoreRenderable::Blocks { blocks } => skill_blocks.append(blocks),
            _ => {
                return Err(AgentError::ConfigError(
                    "role=user transcript append only accepts operator text or content blocks"
                        .to_string(),
                ));
            }
        }
        append.content = CoreRenderable::Blocks {
            blocks: skill_blocks,
        };
    } else {
        // Peer/system-only turns have no operator row to enrich. Keep their
        // authored sequence intact and add only the derived user context.
        // In particular, do not turn activation into a nonleading System.
        appends.push(ConversationAppend {
            runtime_source: None,
            role: ConversationAppendRole::User,
            content: CoreRenderable::Blocks {
                blocks: skill_blocks,
            },
            identity: None,
        });
    }
    Ok(())
}

fn project_turn_request_context(
    messages: &mut Vec<Message>,
    contexts: &[crate::lifecycle::run_primitive::TurnRequestContext],
    include: bool,
) {
    if !include || contexts.is_empty() {
        return;
    }
    // The transient-boundary coordinator has already bound these contexts to
    // the exact actor incarnation, run, and request boundary. Project them at
    // the request tail, where a live steer chronologically arrives. Do not
    // reconstruct that authority from transcript identity: heterogeneous
    // fan-in legitimately has no singular identity, and peer-only turns have
    // no conversational User row to use as an anchor.
    messages.extend(contexts.iter().map(|context| {
        Message::User(crate::types::UserMessage::injected_context(
            context.as_str().to_owned(),
        ))
    }));
}

fn run_input_from_admitted_pending_tail(
    messages: &[Message],
    admitted_tail: ObservedSessionTailKind,
) -> Result<RunInput, AgentError> {
    match (
        admitted_tail,
        crate::pending_continuation::last_non_entry_message(messages),
    ) {
        (ObservedSessionTailKind::User, Some(Message::User(user)))
            if user.has_non_text_content() =>
        {
            Ok(RunInput::Content {
                content: ContentInput::Blocks(user.content.clone()),
            })
        }
        (ObservedSessionTailKind::User, Some(Message::User(user))) => Ok(RunInput::Content {
            content: ContentInput::Text(user.text_content()),
        }),
        (ObservedSessionTailKind::ToolResults, Some(Message::ToolResults { .. })) => {
            // The pending tail is staged tool results: that fact travels as
            // its own typed variant — never as a fabricated empty prompt.
            Ok(RunInput::PendingToolResults)
        }
        _ => Err(AgentError::InternalError(format!(
            "generated pending-continuation authority admitted tail {admitted_tail:?}, but transcript tail no longer matches"
        ))),
    }
}

fn dispatcher_knows_tool<T>(dispatcher: &T, name: &str) -> bool
where
    T: AgentToolDispatcher + ?Sized,
{
    if dispatcher.tool_catalog_capabilities().exact_catalog {
        dispatcher
            .tool_catalog()
            .iter()
            .any(|entry| entry.tool.name == name)
    } else {
        dispatcher.tools().iter().any(|tool| tool.name == name)
    }
}

fn precheck_visible_tool_call<T>(
    dispatcher: &T,
    visible_names: &ToolNameSet,
    name: &str,
) -> Result<(), ToolError>
where
    T: AgentToolDispatcher + ?Sized,
{
    if visible_names.contains(name) {
        return Ok(());
    }
    if dispatcher_knows_tool(dispatcher, name) {
        return Err(ToolError::access_denied(name));
    }
    Err(ToolError::not_found(name))
}

/// Typed failure projecting a runtime turn-state handle into an
/// [`crate::AgentExecutionSnapshot`].
///
/// The handle stores wide (`u64`) counters; the snapshot exposes them as
/// `u32`. A counter that does not fit is a genuine projection fault, never a
/// reason to fabricate a missing snapshot (`None`) or a default running state.
#[derive(Debug, Clone, thiserror::Error, PartialEq, Eq)]
pub enum SnapshotProjectionError {
    /// A wide turn-state counter overflowed the snapshot's `u32` field.
    #[error("turn-state counter `{field}` ({value}) does not fit the snapshot u32 projection")]
    CounterOverflow {
        /// Name of the snapshot field whose source counter overflowed.
        field: &'static str,
        /// The source counter value that failed to project.
        value: u64,
    },
}

fn project_counter(field: &'static str, value: u64) -> Result<u32, SnapshotProjectionError> {
    u32::try_from(value).map_err(|_| SnapshotProjectionError::CounterOverflow { field, value })
}

/// Typed failure coordinating request-only boundary context or exporting
/// durable agent control projections.
#[derive(Debug, thiserror::Error)]
pub enum AgentControlStateError {
    /// The exact actor/run/boundary coordination failed.
    #[error("transient turn-context boundary coordination failed: {0}")]
    Boundary(#[source] crate::lifecycle::CoreBoundaryStageError),
    /// Reading the generated-authority tool visibility projection failed.
    #[error("failed to authorize tool visibility state for session export: {0}")]
    ToolVisibilityAuthorization(#[source] ToolScopeApplyError),
    /// Serializing the authorized tool-visibility state into session metadata failed.
    #[error("failed to serialize tool visibility state into session: {0}")]
    ToolVisibility(#[source] serde_json::Error),
}

fn runtime_execution_snapshot(
    handle: &dyn crate::TurnStateHandle,
    applied_cursor: crate::completion_feed::CompletionSeq,
) -> Result<crate::AgentExecutionSnapshot, SnapshotProjectionError> {
    let snapshot = handle.snapshot();
    let turn_phase = snapshot.turn_phase;
    // Typed handle contract: primitive_kind / terminal_outcome are
    // `Option<TurnPrimitiveKind>` / `Option<TurnTerminalOutcome>`. `None`
    // on the handle means "no primitive / no terminal outcome recorded
    // yet"; collapse to the typed `None` variant for downstream
    // consumers.
    let primitive_kind = snapshot.primitive_kind.unwrap_or(TurnPrimitiveKind::None);
    let terminal_outcome = snapshot
        .terminal_outcome
        .unwrap_or(TurnTerminalOutcome::None);
    let pending_operation_ids = if snapshot.pending_op_refs.is_empty() {
        None
    } else {
        Some(
            snapshot
                .pending_op_refs
                .iter()
                .map(|op_ref| op_ref.operation_id.clone())
                .collect(),
        )
    };
    let barrier_operation_ids = snapshot.barrier_operation_ids.iter().cloned().collect();

    Ok(crate::AgentExecutionSnapshot {
        loop_state: snapshot.loop_state,
        turn_phase,
        turn_terminal: snapshot.turn_terminal,
        active_run_id: snapshot.active_run_id,
        terminal_run_id: snapshot.terminal_run_id,
        primitive_kind,
        admitted_content_shape: snapshot.admitted_content_shape,
        vision_enabled: snapshot.vision_enabled,
        image_tool_results_enabled: snapshot.image_tool_results_enabled,
        tool_calls_pending: project_counter("tool_calls_pending", snapshot.tool_calls_pending)?,
        pending_operation_ids,
        barrier_operation_ids,
        has_barrier_ops: snapshot.has_barrier_ops,
        barrier_satisfied: snapshot.barrier_satisfied,
        boundary_count: project_counter("boundary_count", snapshot.boundary_count)?,
        cancel_after_boundary: snapshot.cancel_after_boundary,
        terminal_outcome,
        terminal_cause_kind: snapshot.terminal_cause_kind,
        extraction_attempts: project_counter("extraction_attempts", snapshot.extraction_attempts)?,
        max_extraction_retries: project_counter(
            "max_extraction_retries",
            snapshot.max_extraction_retries,
        )?,
        applied_cursor,
    })
}

/// Only the session runtime can take evidence of a runtime-dispatched turn;
/// a standalone caller gets the same projection for its own calls.
pub(super) struct RunTerminalFailureWitness {
    runtime_dispatched: bool,
    result: Result<crate::TurnErrorMetadata, AgentError>,
}

fn validate_runtime_terminal_run_id(
    started_run_id: &crate::lifecycle::RunId,
    terminal_run_id: Option<&crate::lifecycle::RunId>,
) -> Result<(), AgentError> {
    if terminal_run_id == Some(started_run_id) {
        return Ok(());
    }
    Err(AgentError::InternalError(format!(
        "generated runtime terminal belonged to the wrong run: started={started_run_id}, terminal={terminal_run_id:?}"
    )))
}

fn runtime_external_tool_surface_snapshot(
    handle: &dyn crate::ExternalToolSurfaceHandle,
) -> Option<ExternalToolSurfaceSnapshot> {
    let snapshot = handle.diagnostic_snapshot();
    let phase = snapshot.surface_phase;
    let visible_surfaces = snapshot.visible_surfaces;
    let snapshot_epoch = snapshot.snapshot_epoch;
    let snapshot_aligned_epoch = snapshot.snapshot_aligned_epoch;
    let mut entries = Vec::with_capacity(snapshot.entries.len());
    for entry in snapshot.entries {
        entries.push(ExternalToolSurfaceEntrySnapshot {
            visible: visible_surfaces.contains(&entry.surface_id),
            surface_id: entry.surface_id,
            // Typed handle contract: DSL projects a typed enum. `None`
            // means the DSL never recorded a value for this surface, so
            // the projection defaults to `Absent` / `None` per the
            // contract invariants (no state is equivalent to the zero
            // variant).
            base_state: entry
                .base_state
                .unwrap_or(ExternalToolSurfaceBaseState::Absent),
            has_removal_timing: entry.removal_draining_since_ms.is_some()
                || entry.removal_timeout_at_ms.is_some()
                || entry.removal_applied_at_turn.is_some(),
            pending_op: entry.pending_op,
            staged_op: entry.staged_op,
            staged_intent_sequence: entry.staged_intent_sequence.unwrap_or(0),
            pending_task_sequence: entry.pending_task_sequence.unwrap_or(0),
            pending_lineage_sequence: entry.pending_lineage_sequence.unwrap_or(0),
            inflight_call_count: entry.inflight_calls,
            last_delta_operation: entry
                .last_delta_operation
                .unwrap_or(ExternalToolSurfaceDeltaOperation::None),
            last_delta_phase: entry
                .last_delta_phase
                .unwrap_or(ExternalToolSurfaceDeltaPhase::None),
        });
    }
    Some(ExternalToolSurfaceSnapshot {
        phase,
        snapshot_epoch,
        snapshot_aligned_epoch,
        entries,
    })
}

/// Minimal runner interface for an Agent.
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait AgentRunner: Send {
    async fn run(&mut self, prompt: ContentInput) -> Result<RunResult, AgentError>;

    async fn run_with_events(
        &mut self,
        prompt: ContentInput,
        tx: mpsc::Sender<AgentEvent>,
    ) -> Result<RunResult, AgentError>;
}

impl<C, T, S> Agent<C, T, S>
where
    C: AgentLlmClient + ?Sized,
    T: AgentToolDispatcher + ?Sized + 'static,
    S: AgentSessionStore + ?Sized,
{
    /// Whether a call of `name` passes the visibility precheck to the dispatch
    /// gate: the name is grant-gated, or stands on the grant of a gated tool
    /// it is never wider than, and only a closed grant gate hides it. The
    /// dispatch gate then adjudicates the grants, so every refusal of a
    /// gated name has one site.
    pub(crate) fn call_reaches_tool_grant_gate(&self, name: &str) -> bool {
        let Some(gate) = self.tool_grant_gate.as_ref() else {
            return false;
        };
        // The call's provenance, from the dispatcher that serves it: a tool of
        // a gated MCP server is gated by it from the moment it appears.
        let tools = self.tools.tools();
        let gated = std::iter::once(name)
            .chain(crate::tool_scope::tool_never_wider_than(name))
            .any(|candidate| {
                let provenance = tools
                    .iter()
                    .find(|tool| tool.name == candidate)
                    .and_then(|tool| tool.provenance.clone());
                gate.is_gated(candidate, provenance.as_ref())
            });
        gated
            && self
                .tool_scope
                .hidden_only_by_closed_grant_gate(name)
                .unwrap_or(false)
    }

    /// Stage an external tool visibility filter update for subsequent turns.
    pub fn stage_external_tool_filter(
        &mut self,
        filter: ToolFilter,
    ) -> Result<ToolScopeRevision, ToolScopeStageError> {
        // Durable visibility intent is machine-owned (or owned by the local
        // fallback owner for standalone builds). ToolScope only routes the
        // staging request and rebuilds the visible-tool projection.
        let handle = self.tool_scope.handle();
        let revision = handle.stage_external_filter(filter)?;
        let _ = handle.staged_revision();
        if self.tool_scope.owns_durable_visibility_projection() {
            let visibility_state =
                self.tool_scope
                    .authorized_visibility_state()
                    .map_err(|err| ToolScopeStageError::Owner {
                        message: err.to_string(),
                    })?;
            self.session
                .set_tool_visibility_state(visibility_state)
                .map_err(|err| ToolScopeStageError::DurableProjectionPersist {
                    message: err.to_string(),
                })?;
            // Only remove the legacy fallback AFTER the canonical write
            // committed — a failed canonical persist must never destroy the
            // legacy recovery source (which would leave both sources gone).
            self.session
                .remove_metadata(EXTERNAL_TOOL_FILTER_METADATA_KEY);
        }
        Ok(revision)
    }

    /// Set or clear a per-turn tool overlay.
    pub fn set_turn_tool_overlay(
        &mut self,
        overlay: Option<TurnToolOverlay>,
    ) -> Result<(), ToolScopeStageError> {
        let handle = self.tool_scope.handle();
        if let Some(overlay) = overlay {
            let mut dispatch_context = overlay.dispatch_context;
            let deferred_authorities = dispatch_context
                .remove(crate::service::TURN_DEFERRED_TOOL_AUTHORITIES_CONTEXT_KEY)
                .map(serde_json::from_value::<Vec<crate::DeferredToolLoadAuthority>>)
                .transpose()
                .map_err(|error| ToolScopeStageError::Owner {
                    message: format!("invalid turn-scoped deferred tool authorities: {error}"),
                })?
                .unwrap_or_default();
            let output_form_required = dispatch_context
                .remove(crate::service::TURN_OUTPUT_FORM_REQUIRED_CONTEXT_KEY)
                .map(serde_json::from_value::<bool>)
                .transpose()
                .map_err(|error| ToolScopeStageError::Owner {
                    message: format!("invalid turn-scoped output form requirement: {error}"),
                })?
                .unwrap_or(false);
            let answers_operator_prompt = dispatch_context
                .remove(crate::service::TURN_ANSWERS_OPERATOR_PROMPT_CONTEXT_KEY)
                .map(serde_json::from_value::<bool>)
                .transpose()
                .map_err(|error| ToolScopeStageError::Owner {
                    message: format!("invalid turn-scoped operator prompt entry: {error}"),
                })?
                .unwrap_or(false);
            let allow = overlay
                .allowed_tools
                .map(|tools| tools.into_iter().collect::<HashSet<_>>());
            let deny = overlay
                .blocked_tools
                .unwrap_or_default()
                .into_iter()
                .collect::<HashSet<_>>();
            handle.set_turn_overlay_with_deferred_authorities(
                allow,
                deny,
                &deferred_authorities,
            )?;
            self.turn_tool_dispatch_metadata = dispatch_context;
            self.turn_tool_choice_plan = overlay.tool_choice_plan;
            self.turn_output_form_required = output_form_required;
            self.turn_answers_operator_prompt = answers_operator_prompt;
        } else {
            self.turn_tool_dispatch_metadata.clear();
            self.turn_tool_choice_plan.clear();
            self.turn_output_form_required = false;
            self.turn_answers_operator_prompt = false;
            handle.clear_turn_overlay()?;
        }
        Ok(())
    }

    /// Install this member's live MCP attachment surface (its
    /// construction's own router). Only its construction calls this.
    pub fn set_live_mcp_attachment(
        &mut self,
        surface: Arc<dyn crate::mcp_attachment::LiveMcpAttachmentSurface>,
    ) {
        self.live_mcp_attachment = Some(surface);
    }

    /// This member's live MCP attachment surface, if it has one.
    pub fn live_mcp_attachment(
        &self,
    ) -> Option<&Arc<dyn crate::mcp_attachment::LiveMcpAttachmentSurface>> {
        self.live_mcp_attachment.as_ref()
    }

    /// Retire a reviewed live attachment through this actor's own router
    /// and the gate its construction installed. Never accepts a caller's
    /// substitute for the member's grant subjects.
    pub async fn retire_mcp_server(
        &mut self,
        attempt: &crate::mcp_attachment::McpAttachmentAttempt,
    ) -> Result<(), crate::mcp_attachment::LiveMcpAttachError> {
        use crate::mcp_attachment::{LiveMcpAttachError, McpAttachmentRefusal};
        let surface = self
            .live_mcp_attachment
            .clone()
            .ok_or(LiveMcpAttachError::Unsupported)?;
        let gate = self
            .tool_grant_gate
            .clone()
            .ok_or(LiveMcpAttachError::Unsupported)?;
        if !gate.install().gates_server(attempt.server()) {
            return Err(LiveMcpAttachError::Refused(McpAttachmentRefusal::Mismatch));
        }
        surface.retire(attempt, &gate).await
    }

    pub fn set_runtime_execution_kind(
        &mut self,
        execution_kind: Option<crate::lifecycle::RuntimeExecutionKind>,
    ) {
        self.runtime_execution_kind = execution_kind;
    }

    /// Stage the inputs that bind to the next run when it starts: the
    /// runtime batch's contributing inputs.
    ///
    /// A durable session's run cursor lists them, with every steer or peer
    /// input the run later writes into its transcript at a boundary, so
    /// recovery knows which inputs a resumed run already carries. Cleared with
    /// the runtime execution kind; a direct (non-runtime) run binds none.
    pub fn set_run_start_input_ids(&mut self, input_ids: Vec<crate::lifecycle::InputId>) {
        self.run_start_input_ids = input_ids;
    }

    /// Stage a restart from bound inputs, including an empty snapshot if
    /// there are no interrupted processes. None clears any pending restart.
    pub fn set_run_start_interrupted_calls(
        &mut self,
        calls: Option<&[crate::tool_process::InterruptedToolCall]>,
    ) {
        self.run_start_interrupted_calls = calls.map(<[_]>::to_vec);
    }

    pub fn set_active_transcript_identity(
        &mut self,
        transcript_identity: Option<TranscriptMessageIdentity>,
    ) {
        self.active_transcript_identity = transcript_identity;
    }

    pub fn set_active_turn_request_contexts(
        &mut self,
        contexts: Vec<crate::lifecycle::run_primitive::TurnRequestContext>,
    ) {
        self.active_turn_request_contexts = contexts;
    }

    /// Stage the runtime batch's resolved reasoning preference for the next
    /// run; `None` clears it.
    pub fn set_active_turn_request_reasoning(
        &mut self,
        disposition: Option<crate::lifecycle::run_primitive::ReasoningBatchDisposition>,
    ) {
        self.active_turn_request_reasoning = disposition;
    }

    /// Clear invocation-local authorization after the session owner has
    /// dropped the run future. This is infallible mechanical cleanup only.
    pub fn clear_work_authorization(&mut self) {
        self.tool_dispatch_context.work_authorization = None;
        self.tool_dispatch_context.prepared_authorization = None;
    }

    fn clear_runtime_execution_kind(&mut self) {
        self.runtime_execution_kind = None;
        self.active_transcript_identity = None;
        self.active_turn_request_contexts.clear();
        self.active_turn_request_reasoning = None;
        self.compaction_check.clear();
        self.runtime_started_run_id = None;
        self.run_start_input_ids.clear();
        self.run_start_interrupted_calls = None;
        self.pending_resumed_round = None;
        self.pending_resumed_no_action = None;
        self.round_commits = Default::default();
    }

    fn reset_runtime_terminal_failure_witness(&mut self) {
        self.compaction_check.clear();
        self.runtime_started_run_id = None;
        self.runtime_terminal_failure_witness = None;
    }

    /// Whether the runtime turn authority ended the current run as a
    /// hard-failure terminal: the exit the session layer commits from the
    /// run's latest checkpoint as a machine terminal failure, by the same
    /// classification as [`Self::record_terminal_failure_witness`].
    /// False outside a runtime-backed run and when the authority cannot be
    /// read.
    pub(super) fn runtime_turn_ended_in_hard_failure(&self) -> bool {
        use crate::generated::terminal_surface_mapping::{SurfaceResultClass, classify_terminal};

        let Some(started_run_id) = self.runtime_started_run_id.as_ref() else {
            return false;
        };
        if self.runtime_execution_kind.is_none() {
            return false;
        }
        let Some(turn_state_handle) = self.turn_state_handle.as_deref() else {
            return false;
        };
        runtime_execution_snapshot(turn_state_handle, self.applied_cursor).is_ok_and(|snapshot| {
            snapshot.turn_terminal
                && matches!(
                    classify_terminal(&snapshot.terminal_outcome, snapshot.terminal_cause_kind),
                    SurfaceResultClass::HardFailure
                )
                && validate_runtime_terminal_run_id(
                    started_run_id,
                    snapshot.terminal_run_id.as_ref(),
                )
                .is_ok()
                && snapshot
                    .terminal_cause_kind
                    .is_some_and(|cause| cause.is_specific_failure_cause())
        })
    }

    fn record_terminal_failure_witness(&mut self, error: AgentError) -> AgentError {
        use crate::error::LlmProviderErrorCause::EmptyProviderResponse;

        let witness = self.project_terminal_failure_witness(&error).transpose();
        // Only the final attempt of this admitted run may refine the returned
        // terminal. A missing or rejected witness leaves the original error alone.
        let completed_empty = matches!(
            (&witness, error.primary_error()),
            (Some(Ok(metadata)), AgentError::TerminalFailure { outcome, cause_kind, .. })
                if *cause_kind == crate::TurnTerminalCauseKind::RetryExhausted
                    && metadata.kind == *cause_kind
                    && metadata.outcome == Some(*outcome)
                    && metadata.provider_error_cause() == Some(EmptyProviderResponse)
        );
        self.runtime_terminal_failure_witness = witness.map(|result| RunTerminalFailureWitness {
            runtime_dispatched: self.runtime_execution_kind.is_some(),
            result,
        });
        if completed_empty {
            AgentError::EmptyProviderResponse {
                error: Box::new(error),
            }
        } else {
            error
        }
    }

    fn project_terminal_failure_witness(
        &self,
        error: &AgentError,
    ) -> Result<Option<crate::TurnErrorMetadata>, AgentError> {
        use crate::generated::terminal_surface_mapping::{SurfaceResultClass, classify_terminal};

        let Some(started_run_id) = self.runtime_started_run_id.as_ref() else {
            return Ok(None);
        };
        let Some(handle) = self.turn_state_handle.as_deref() else {
            return Ok(None);
        };
        let snapshot =
            runtime_execution_snapshot(handle, self.applied_cursor).map_err(|error| {
                AgentError::InternalError(format!(
                    "failed to project the exact runtime turn terminal witness: {error}"
                ))
            })?;
        if !snapshot.turn_terminal
            || !matches!(
                classify_terminal(&snapshot.terminal_outcome, snapshot.terminal_cause_kind),
                SurfaceResultClass::HardFailure
            )
        {
            return Ok(None);
        }
        validate_runtime_terminal_run_id(started_run_id, snapshot.terminal_run_id.as_ref())?;
        let cause_kind = snapshot
            .terminal_cause_kind
            .filter(|cause| cause.is_specific_failure_cause())
            .ok_or_else(|| {
                AgentError::InternalError(
                    "generated hard-failure terminal omitted a specific terminal cause".to_string(),
                )
            })?;
        let mut metadata = self
            .terminal_error_metadata
            .clone()
            .or_else(|| crate::TurnErrorMetadata::from_agent_error(error))
            .unwrap_or_else(|| {
                crate::TurnErrorMetadata::terminal(
                    cause_kind,
                    snapshot.terminal_outcome,
                    error.to_string(),
                )
            });
        if metadata.kind != cause_kind || metadata.outcome != Some(snapshot.terminal_outcome) {
            return Err(AgentError::InternalError(format!(
                "runtime terminal error disagreed with generated terminal truth: supplied=({:?}, {:?}), generated=({:?}, {cause_kind:?})",
                metadata.outcome, metadata.kind, snapshot.terminal_outcome
            )));
        }
        // Preserve concrete diagnostic fidelity (provider/model/retryability)
        // while pinning every authority field and the durable RunFailed detail
        // to the exact generated/current terminal.
        metadata.kind = cause_kind;
        metadata.terminal = true;
        metadata.outcome = Some(snapshot.terminal_outcome);
        metadata.detail = Some(error.to_string());
        // A turn that failed for a refused reasoning effort level keeps the
        // typed refusal: the session runtime hands this witness to the
        // surface as the failed turn's error, and a surface reads the
        // refusal from its reason to answer the turn as it answers a
        // refused build.
        if metadata.reason.is_none()
            && matches!(error.primary_error(), AgentError::ReasoningEffortRefused(_))
        {
            metadata.reason = crate::event::AgentErrorReason::from_agent_error(error);
        }
        Ok(Some(metadata))
    }

    /// Take the exact failed-but-applied runtime-turn witness produced by the
    /// most recent run call. This also retains the provider's attempt details
    /// when the returned error identifies a completed empty response. The
    /// session runtime consumes this sidecar immediately after the call.
    pub fn take_runtime_terminal_failure_witness(
        &mut self,
    ) -> Result<Option<crate::TurnErrorMetadata>, AgentError> {
        self.runtime_terminal_failure_witness
            .take_if(|witness| witness.runtime_dispatched)
            .map(|witness| witness.result)
            .transpose()
    }

    /// Take the last standalone run's hard-failure metadata, including the
    /// final provider attempt's [`cause`](crate::TurnErrorMetadata::provider_error_cause).
    /// The turn authority's terminal must match the run that actually started.
    /// A projection mismatch is an error, not evidence for another run.
    ///
    /// Read this after the run returns and before the next run. A success,
    /// failure before run admission, or a second read yields `Ok(None)`.
    /// This never consumes a runtime-dispatched turn's commit witness.
    pub fn take_standalone_terminal_failure_witness(
        &mut self,
    ) -> Result<Option<crate::TurnErrorMetadata>, AgentError> {
        self.runtime_terminal_failure_witness
            .take_if(|witness| !witness.runtime_dispatched)
            .map(|witness| witness.result)
            .transpose()
    }

    fn require_runtime_execution_kind(
        &self,
        expected: crate::lifecycle::RuntimeExecutionKind,
    ) -> Result<(), AgentError> {
        if self.runtime_execution_kind_required {
            match self.runtime_execution_kind {
                Some(actual) if actual == expected => {}
                Some(actual) => {
                    return Err(AgentError::InternalError(format!(
                        "runtime_execution_kind mismatch: expected {expected:?}, got {actual:?}"
                    )));
                }
                None => {
                    return Err(AgentError::InternalError(format!(
                        "runtime_execution_kind not set: expected {expected:?} because a turn-state \
                         handle is attached but the runtime did not stamp \
                         RuntimeTurnMetadata.execution_kind"
                    )));
                }
            }
        }
        Ok(())
    }

    /// Apply accumulated session effects from tool dispatch.
    ///
    /// Called by the agent loop after each parallel tool batch completes.
    /// State-mutating effects are applied before `Message::ToolResults`; effects
    /// that append assistant transcript blocks are applied after tool results so
    /// provider tool-call adjacency remains intact.
    ///
    /// Mob authority effects must carry the generated authority seal. The
    /// session `build_state` is a durable projection; the shared
    /// `mob_authority_handle` (if present) is updated from the validated
    /// in-memory effect after the projection write succeeds.
    ///
    /// Every assistant message an `AppendAssistantBlocks` effect commits gets
    /// its own freshly minted occurrence id (it is a separate message from the
    /// provider turn that requested the tool). The images those messages carry
    /// are returned paired with that id, in commit order, for the caller to
    /// publish.
    pub(crate) fn apply_session_effects(
        &mut self,
        effects: &[crate::ops::SessionEffect],
        run_id: Option<&crate::lifecycle::RunId>,
    ) -> Result<
        Vec<(
            crate::types::AssistantMessageId,
            crate::event::AssistantImageEvent,
        )>,
        crate::error::AgentError,
    > {
        use crate::error::AgentError;

        if self.noncommitting_live_bridge_run
            && effects.iter().any(|effect| {
                !matches!(
                    effect,
                    crate::ops::SessionEffect::AppendAssistantBlocks { .. }
                )
            })
        {
            return Err(AgentError::ConfigError(
                "live bridge tools may append output to the disposable operation transcript but may not mutate deferred-tool or mob authority state"
                    .to_string(),
            ));
        }

        let mut build_state = self.session.build_state().ok_or_else(|| {
            AgentError::InternalError(format!(
                "session {} is missing session build state",
                self.session.id()
            ))
        })?;
        let mut build_state_changed = false;
        let mut visibility_changed = false;
        let mut latest_mob_authority_context = None;
        let mut appended_images = Vec::new();

        for effect in effects {
            match effect {
                crate::ops::SessionEffect::ReplaceMobToolAuthorityContext { authority_context } => {
                    if !authority_context.is_generated_authority_context() {
                        return Err(AgentError::InternalError(
                            "refusing to apply mob authority context not minted by generated authority"
                                .to_string(),
                        ));
                    }
                    build_state.mob_tool_authority_context = Some(authority_context.clone());
                    latest_mob_authority_context = Some(authority_context.clone());
                    build_state_changed = true;
                }
                crate::ops::SessionEffect::RequestDeferredTools { authorities } => {
                    self.tool_scope
                        .add_requested_deferred_authorities(authorities)
                        .map_err(|err| {
                            AgentError::InternalError(format!(
                                "failed to record requested deferred tool authorities: {err}"
                            ))
                        })?;
                    visibility_changed = true;
                }
                crate::ops::SessionEffect::AppendAssistantBlocks { blocks } => {
                    let assistant_message_id = crate::types::AssistantMessageId::mint();
                    let message = crate::types::BlockAssistantMessage::new(
                        blocks.clone(),
                        crate::types::StopReason::EndTurn,
                    )
                    .with_assistant_message_id(assistant_message_id);
                    appended_images.extend(
                        blocks
                            .iter()
                            .filter_map(crate::event::AssistantImageEvent::from_assistant_block)
                            .map(|image| (assistant_message_id, image)),
                    );
                    let message = if let Some(run_id) = run_id {
                        let mut message = message;
                        message.identity = self
                            .active_transcript_identity
                            .clone()
                            .unwrap_or_default()
                            .with_run_id(run_id.clone());
                        message
                    } else {
                        message
                    };
                    self.session
                        .push(crate::types::Message::BlockAssistant(message));
                }
            }
        }

        if build_state_changed {
            self.session.set_build_state(build_state).map_err(|e| {
                AgentError::InternalError(format!(
                    "failed to persist session effects into build state: {e}"
                ))
            })?;
        }

        if visibility_changed && let Err(err) = self.publish_committed_visible_set() {
            return Err(AgentError::InternalError(format!(
                "failed to persist session effects into tool visibility state: {err}"
            )));
        }

        // Update the shared effective-authority handle so mob tools in
        // subsequent batches see the widened scope. Serialization drops the
        // generated authority seal, so the handle is updated only from the
        // already-validated in-memory effect.
        if build_state_changed
            && let Some(ref handle) = self.mob_authority_handle
            && let Some(authority) = latest_mob_authority_context
        {
            *handle
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = authority;
        }

        Ok(appended_images)
    }

    /// Complete a durably staged callback batch.
    ///
    /// Returns `Ok(false)` when there is no staged callback state. A staged
    /// batch publishes all caller results plus any completed siblings
    /// as one exact adjacent `ToolResults` set, followed by staged assistant
    /// blocks, and then replaces the durable staging record with an
    /// idempotency receipt.
    ///
    /// A callback's result is a tool result entering the session. One the
    /// session cannot keep (structured data or host data that uses a
    /// reserved JSON key, nests deeper than a value is kept, or cannot be
    /// written) is replaced by the tool error that answers its call, as in
    /// a round, and the batch is completed with that.
    pub fn apply_pending_callback_tool_results(
        &mut self,
        results: Vec<crate::types::ToolResult>,
    ) -> Result<bool, AgentError> {
        let results: Vec<crate::types::ToolResult> = results
            .into_iter()
            .map(crate::reserved_json_key::UnkeptToolResult::kept_or_tool_error)
            .collect();
        let resolution = self
            .session
            .resolve_pending_callback_tool_results(results)
            .map_err(|error| {
                AgentError::ConfigError(format!(
                    "pending callback tool results were rejected: {error}"
                ))
            })?;
        let (batch, ordered_results) = match resolution {
            crate::session::ResolvedPendingCallbackToolResults::NoState => return Ok(false),
            crate::session::ResolvedPendingCallbackToolResults::AlreadyApplied { async_ops } => {
                if !async_ops.is_empty() {
                    self.pending_callback_async_ops = Some(async_ops);
                }
                return Ok(true);
            }
            crate::session::ResolvedPendingCallbackToolResults::Pending {
                batch,
                ordered_results,
            } => (batch, ordered_results),
        };
        if let Some(suspended) = self.run_usage_suspended_run.as_mut()
            && suspended.run_id == batch.run_id
        {
            suspended.callback_results_applied = true;
        }
        let (post_tool_effects, pre_tool_effects): (Vec<_>, Vec<_>) =
            batch.session_effects.iter().cloned().partition(|effect| {
                matches!(
                    effect,
                    crate::ops::SessionEffect::AppendAssistantBlocks { .. }
                )
            });

        if !pre_tool_effects.is_empty() {
            self.apply_session_effects(&pre_tool_effects, Some(&batch.run_id))?;
        }

        let post_tool_messages = post_tool_effects
            .into_iter()
            .filter_map(|effect| match effect {
                crate::ops::SessionEffect::AppendAssistantBlocks { blocks } => {
                    // Minted once, here: the messages are persisted in the
                    // applied receipt before they are pushed, so a replay or
                    // an already-applied redelivery reuses these exact ids.
                    let mut message = crate::types::BlockAssistantMessage::new(
                        blocks,
                        crate::types::StopReason::EndTurn,
                    )
                    .with_assistant_message_id(crate::types::AssistantMessageId::mint());
                    message.identity = self
                        .active_transcript_identity
                        .clone()
                        .unwrap_or_default()
                        .with_run_id(batch.run_id.clone());
                    Some(crate::types::Message::BlockAssistant(message))
                }
                _ => None,
            })
            .collect();
        self.session
            .commit_pending_callback_tool_results(&batch, ordered_results, post_tool_messages)
            .map_err(|error| {
                AgentError::InternalError(format!(
                    "failed to commit pending callback tool batch: {error}"
                ))
            })?;
        if !batch.async_ops.is_empty() {
            self.pending_callback_async_ops = Some(batch.async_ops.clone());
        }
        Ok(true)
    }

    /// Set the shared mob authority handle for session-effect application.
    ///
    /// The agent updates this handle after merging `SessionEffect`s from tool
    /// dispatch. Mob tools read from it for authorization checks.
    pub fn set_mob_authority_handle(
        &mut self,
        handle: Arc<std::sync::RwLock<crate::service::MobToolAuthorityContext>>,
    ) {
        self.mob_authority_handle = Some(handle);
    }

    /// Replace the LLM client for subsequent turns with another client for
    /// the session's current model, such as one with a fresh transport or
    /// credentials. The new client takes effect on the next `run()` /
    /// `run_with_events()` call.
    ///
    /// A client whose provider or model differs from the session's durable
    /// identity is refused with `AgentError::ClientModelChangeRequiresHotSwap`:
    /// the durable identity is what the active model profile, and with it the
    /// context and compaction budgets, describe. Change the model with
    /// `hot_swap_llm_identity`, which publishes the client, the durable
    /// identity and the active model profile together. A session without a
    /// durable identity has no model to keep and admits any client.
    pub fn replace_client(&mut self, client: Arc<C>) -> Result<(), AgentError> {
        self.refuse_client_model_change(client.provider(), client.model())?;
        self.client = client;
        Ok(())
    }

    /// Refuse a provider or model other than the session's durable identity.
    fn refuse_client_model_change(
        &self,
        provider: crate::Provider,
        model: &str,
    ) -> Result<(), AgentError> {
        let Some(metadata) = self.session.try_session_metadata().map_err(|error| {
            AgentError::ConfigError(format!(
                "failed to read the session's durable LLM identity before replacing its client: {error}"
            ))
        })?
        else {
            return Ok(());
        };
        if metadata.provider == provider && metadata.model == model {
            return Ok(());
        }
        Err(AgentError::ClientModelChangeRequiresHotSwap {
            durable_provider: metadata.provider,
            durable_model: metadata.model,
            requested_provider: provider,
            requested_model: model.to_string(),
        })
    }

    /// Apply the live LLM request policy paired with an identity hot-swap.
    pub fn apply_llm_request_policy(&mut self, policy: crate::SessionLlmRequestPolicy) {
        self.auth_credential_identity = policy.credential_identity;
        self.config.model = policy.model;
        self.config.provider_native_tools = self
            .config
            .provider_native_tools
            .narrow(policy.provider_native_tools);
        self.config.provider_params = crate::lifecycle::run_primitive::ProviderParamsCarrier {
            params: policy.provider_params.unwrap_or_default(),
            tool_defaults: policy.provider_tool_defaults,
        };
    }

    /// Replace the LLM client and its next-turn request policy together.
    ///
    /// Like `replace_client`, this keeps the session's model: a client or a
    /// policy model other than the durable identity is refused with
    /// `AgentError::ClientModelChangeRequiresHotSwap`, before anything changes.
    pub fn replace_client_with_request_policy(
        &mut self,
        client: Arc<C>,
        policy: crate::SessionLlmRequestPolicy,
    ) -> Result<(), AgentError> {
        self.refuse_client_model_change(client.provider(), &policy.model)?;
        self.replace_client(client)?;
        self.apply_llm_request_policy(policy);
        Ok(())
    }

    /// Atomically apply an explicit live LLM identity hot-swap.
    ///
    /// Every fallible target-dependent step completes before the live agent is
    /// mutated: the exact provider/model profile is resolved through this
    /// agent's captured effective registry, the next durable session value is
    /// serialized through the session metadata authority, and auth rotation is
    /// staged. The final client, request policy, durable identity, and active
    /// profile publication is therefore an infallible in-memory commit.
    ///
    /// A target whose operator-instruction lowering (the request policy's)
    /// cannot carry the entry rows the session wrote itself where they
    /// stand is refused before anything changes
    /// ([`crate::InstructionEntryPlacement::refusal`]).
    pub fn hot_swap_llm_identity(
        &mut self,
        client: Arc<C>,
        identity: crate::SessionLlmIdentity,
        request_policy: crate::SessionLlmRequestPolicy,
    ) -> Result<(), AgentError> {
        if request_policy.model != identity.model {
            return Err(AgentError::ConfigError(format!(
                "live LLM hot-swap target model '{}' does not match request policy model '{}'",
                identity.model, request_policy.model
            )));
        }
        if request_policy.provider_params != identity.provider_params {
            return Err(AgentError::ConfigError(
                "live LLM hot-swap request policy provider params do not match the durable target identity"
                    .to_string(),
            ));
        }
        // Every request carries the operator-instruction entry rows this
        // session wrote itself where they stand: a target that cannot carry
        // them there would refuse every later request. Every live model
        // change reaches this swap, a direct session-service caller's
        // included, so none bypasses it.
        if let Some(refusal) = self
            .session
            .own_operator_instruction_entry_placement()?
            .refusal(request_policy.operator_instruction_lowering)
        {
            return Err(AgentError::ConfigError(format!(
                "live LLM hot-swap target '{}:{}' cannot represent the operator-instruction entries already applied in session {}: {refusal}",
                identity.provider.as_str(),
                identity.model,
                self.session.id()
            )));
        }
        let target_profile = self
            .effective_model_registry
            .as_deref()
            .ok_or_else(|| {
                AgentError::ConfigError(
                    "live LLM hot-swap requires the agent's captured effective model registry"
                        .to_string(),
                )
            })?
            .profile_witness_for_provider(identity.provider, &identity.model)
            .ok_or_else(|| {
                AgentError::ConfigError(format!(
                    "live LLM hot-swap target '{}:{}' is absent from the agent's effective model registry",
                    identity.provider.as_str(),
                    identity.model
                ))
            })?;

        let current_metadata = self
            .session
            .try_session_metadata()
            .map_err(|error| {
                AgentError::ConfigError(format!(
                    "failed to restore current session metadata before live LLM hot-swap: {error}"
                ))
            })?
            .ok_or_else(|| {
                AgentError::ConfigError(
                    "live LLM hot-swap requires durable session metadata".to_string(),
                )
            })?;
        let mut next_metadata = current_metadata;
        next_metadata.apply_llm_identity(&identity);
        let mut next_session = self.session.clone();
        next_session
            .set_session_metadata(next_metadata)
            .map_err(|error| {
                AgentError::ConfigError(format!(
                    "failed to prepare hot-swapped durable LLM identity: {error}"
                ))
            })?;

        let next_model = request_policy.model;
        let next_provider_params = crate::lifecycle::run_primitive::ProviderParamsCarrier {
            params: request_policy.provider_params.unwrap_or_default(),
            tool_defaults: request_policy.provider_tool_defaults,
        };
        let next_provider_native_tools = self
            .config
            .provider_native_tools
            .narrow(request_policy.provider_native_tools);
        let next_auth_credential_identity = request_policy.credential_identity;
        // The swap's witness is the model's catalog row, and the agent holds
        // no config to judge the new binding: operator instructions lower as
        // the host resolved for that binding's backend.
        let next_operator_instruction_lowering = request_policy.operator_instruction_lowering;

        let _auth_rotation = self.stage_auth_lease_credential_identity(
            self.auth_credential_identity.as_ref(),
            next_auth_credential_identity.as_ref(),
        )?;

        // Infallible publication boundary: no validation, serialization, auth
        // transition, or other result-bearing operation may follow the first
        // field mutation in this block.
        self.client = client;
        self.config.model = next_model;
        self.config.provider_params = next_provider_params;
        self.config.provider_native_tools = next_provider_native_tools;
        self.auth_credential_identity = next_auth_credential_identity;
        self.session = next_session;
        self.tool_application_observations.refresh(&self.session);
        self.active_model_profile = Some(target_profile);
        self.operator_instruction_lowering = Some(next_operator_instruction_lowering);
        Ok(())
    }

    /// Move runtime auth-lease tracking alongside a live LLM identity swap.
    ///
    /// The target's lease is acquired when absent; the previous credential's
    /// lease is left as it is (see
    /// `Self::stage_auth_lease_credential_identity`).
    pub fn rotate_auth_lease_auth_binding(
        &self,
        previous: Option<&crate::AuthBindingRef>,
        target: Option<&crate::AuthBindingRef>,
    ) -> Result<(), AgentError> {
        let previous = previous.map(crate::AuthCredentialIdentity::from_auth_binding);
        let target = target.map(crate::AuthCredentialIdentity::from_auth_binding);
        self.stage_auth_lease_credential_identity(previous.as_ref(), target.as_ref())
            .map(|_| ())
    }

    /// Stage a session's move to another credential.
    ///
    /// A credential's lease is that credential's lifecycle on the lease
    /// handle, and every session of a host shares the handle. A session that
    /// leaves a credential therefore releases nothing: the other sessions on
    /// it, and the sessions started on it later, keep it. Only a sign-out or
    /// a credential removal withdraws a lease, for every session at once.
    ///
    /// The target's lease is acquired only when it is absent, and only then
    /// is its exact generated lifecycle snapshot retained, so a later
    /// model-routing rejection undoes this session's own acquire and never
    /// rewrites a lease other sessions already use.
    pub(crate) fn stage_auth_lease_credential_identity(
        &self,
        previous: Option<&crate::AuthCredentialIdentity>,
        target: Option<&crate::AuthCredentialIdentity>,
    ) -> Result<StagedAuthLeaseRotation, AgentError> {
        let nothing_staged = StagedAuthLeaseRotation {
            handle: None,
            snapshots: Vec::new(),
        };
        let Some(generated_handle) = self.auth_lease_handle.as_ref() else {
            return Ok(nothing_staged);
        };
        let handle = generated_handle.as_handle();
        if previous == target {
            return Ok(nothing_staged);
        }
        let Some(target_identity) = target else {
            return Ok(nothing_staged);
        };
        let target_key = crate::handles::LeaseKey::from_credential_identity(target_identity);
        let target_snapshot = handle.snapshot(&target_key);
        if target_snapshot.credential_present && target_snapshot.phase.is_some() {
            return Ok(nothing_staged);
        }
        let staged = StagedAuthLeaseRotation {
            handle: Some(generated_handle.clone()),
            snapshots: vec![handle.capture_auth_lifecycle_restore_snapshot(&target_key)],
        };
        if let Err(error) = handle.acquire_lease(&target_key, u64::MAX) {
            let rollback = staged.rollback();
            return Err(match rollback {
                Ok(()) => AgentError::ConfigError(format!(
                    "failed to rotate auth lease to credential {target_key}: {error}"
                )),
                Err(rollback_error) => AgentError::ConfigError(format!(
                    "failed to rotate auth lease to credential {target_key}: {error}; \
                     additionally failed to restore staged auth state: {rollback_error}"
                )),
            });
        }
        Ok(staged)
    }

    /// Cloneable producer handle for boundary-only cancellation requests.
    ///
    /// Returns a sender on the typed cancel-after-boundary command channel.
    /// The requesting surface sends a [`crate::agent::CancelAfterBoundaryCommand`]; the agent
    /// loop observes it at the next turn boundary.
    pub fn cancel_after_boundary_handle(&self) -> super::CancelAfterBoundarySender {
        self.cancel_after_boundary_tx.clone()
    }

    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn pending_cancel_after_boundary_commands(&self) -> usize {
        self.cancel_after_boundary_rx.len()
    }

    /// Observe entry into CallingLlm before boundary notices or request work.
    /// The test owns any clock and recorder; the callback receives no authority
    /// and returns no decision. It is not retained by isolated operation agents.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn __test_set_model_preparation_observer(
        &mut self,
        observer: Option<Arc<dyn Fn() + Send + Sync>>,
    ) {
        self.model_preparation_observer = observer;
    }

    /// Observe each durable round commit, first and second, with the cursor
    /// it wrote (a first commit stages the round's message). Called
    /// after the commit's checkpoint returned its receipt and before any tool
    /// of a first commit's round is admitted. The callback receives no
    /// authority and returns no decision.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn __test_set_round_commit_observer(
        &mut self,
        observer: Option<crate::agent::RoundCommitObserver>,
    ) {
        self.round_commit_observer = observer;
    }

    /// Get the runtime-backed turn-state handle, when this agent was built with one.
    pub fn turn_state_handle(&self) -> Option<Arc<dyn crate::TurnStateHandle>> {
        self.turn_state_handle.clone()
    }

    /// Persist the currently committed visible tool set into canonical session metadata.
    pub(crate) fn publish_committed_visible_set(&mut self) -> Result<(), AgentError> {
        // Session metadata is a durable projection/export of the canonical
        // visibility owner state so checkpoint/recovery stays aligned. The
        // projection only exists when a generated MeerkatMachine authority owns
        // it; standalone builds use a read-only local projection with nothing to
        // persist, so this is a no-op there (not a durable-write fault). When
        // the projection IS owned, a write failure is a genuine fault that must
        // propagate — never be swallowed while a boundary-applied success is
        // reported, which would diverge the recovery source from in-memory
        // authority.
        if !self.tool_scope.owns_durable_visibility_projection() {
            return Ok(());
        }
        let authorized_visibility_state =
            self.tool_scope
                .authorized_visibility_state()
                .map_err(|err| {
                    AgentError::InternalError(format!(
                        "failed to authorize canonical tool visibility state: {err}"
                    ))
                })?;
        self.session
            .set_tool_visibility_state(authorized_visibility_state)
            .map_err(|err| {
                AgentError::InternalError(format!(
                    "failed to persist canonical tool visibility state: {err}"
                ))
            })
    }

    /// Dispatch one external tool call through the canonical tool dispatcher.
    ///
    /// This reuses the same visibility owner and session-effect application path
    /// as ordinary LLM-driven tool batches, but without synthesizing a full turn.
    pub async fn dispatch_external_tool_call(
        &mut self,
        call: crate::types::ToolCall,
    ) -> Result<ToolDispatchOutcome, AgentError> {
        self.dispatch_external_tool_call_with_timeout_policy(
            call,
            ToolDispatchTimeoutPolicy::Disabled,
        )
        .await
    }

    /// Dispatch an external product/runtime tool call with an optional
    /// caller-owned timeout. Timeout terminalization is still canonical:
    /// timeout expiry becomes `ToolError::Timeout`, then flows through
    /// `terminal_tool_outcome_for_error` like normal tool execution failures.
    pub async fn dispatch_external_tool_call_with_timeout_policy(
        &mut self,
        call: crate::types::ToolCall,
        timeout_policy: ToolDispatchTimeoutPolicy,
    ) -> Result<ToolDispatchOutcome, AgentError> {
        let visible_tool_names = self
            .tool_scope
            .visible_tool_names()
            .map_err(|err| AgentError::InternalError(err.to_string()))?
            .into_iter()
            .collect::<ToolNameSet>();
        // A gated name hidden only by its closed grant gate goes on to the
        // dispatch gate, which adjudicates the grants: one refusal site.
        let precheck = if self.call_reaches_tool_grant_gate(call.name.as_str()) {
            Ok(())
        } else {
            precheck_visible_tool_call(self.tools.as_ref(), &visible_tool_names, call.name.as_str())
        };
        if let Err(error) = precheck {
            return Ok(crate::ops::terminal_tool_outcome_for_error(call.id, error));
        }
        // An external call belongs to no round of the agent's loop: it
        // carries no dedupe key, whatever round the agent bound last.
        // Arguments that use a key the JSON layer reserves for itself are
        // refused by the dispatch itself, as in a round of the loop: the
        // call is answered with an invalid-arguments tool error and its tool
        // does not run.
        let context = self
            .observed_tool_dispatch_context(self.operation_review.clone())
            .outside_round();
        let mut outcome = self
            .dispatch_host_tool_call(call, timeout_policy, context)
            .await?;
        // A call the host dispatches itself is in no round of a turn: there
        // is no turn round whose end could end the turn, so a declaration of
        // no action is refused, typed, instead of being answered "the turn
        // ends".
        crate::no_action::refuse_no_action_declaration(
            &mut outcome,
            crate::no_action::NoActionRefusal::NoTurnRound,
        );
        if !outcome.session_effects.is_empty() {
            self.apply_session_effects(&outcome.session_effects, None)?;
        }
        Ok(outcome)
    }

    async fn dispatch_host_tool_call(
        &mut self,
        call: crate::types::ToolCall,
        timeout_policy: ToolDispatchTimeoutPolicy,
        dispatch_context: crate::ToolDispatchContext,
    ) -> Result<ToolDispatchOutcome, AgentError> {
        super::tool_application_execution::dispatch_host_tool_call(
            &self.tools,
            call,
            timeout_policy,
            dispatch_context,
        )
        .await
    }

    #[cfg(test)]
    pub(crate) fn inject_tool_scope_boundary_failure_once_for_test(&self) {
        self.tool_scope.inject_boundary_failure_once_for_test();
    }
}

impl<C, T, S> Agent<C, T, S>
where
    C: AgentLlmClient + ?Sized + 'static,
    T: AgentToolDispatcher + ?Sized + 'static,
    S: AgentSessionStore + ?Sized + 'static,
{
    /// Create a new agent builder
    pub fn builder() -> AgentBuilder {
        AgentBuilder::new()
    }

    /// Get the current session
    pub fn session(&self) -> &Session {
        &self.session
    }

    /// The product guidance this agent's build matched to its session: what
    /// a fresh run start gives when the session is owed it.
    pub fn product_guidance(&self) -> &[crate::ProductGuidance] {
        &self.product_guidance
    }

    /// Get mutable access to the session (for setting metadata)
    pub fn session_mut(&mut self) -> &mut Session {
        self.tool_application_observations.invalidate();
        &mut self.session
    }

    /// Adopt the compaction cadence the agent's session carries.
    ///
    /// The agent keeps its cadence beside the session and writes it back at
    /// every boundary. A host that swaps in a durable snapshot of the session
    /// (a live-session sync after a transcript edit) calls this after the
    /// swap, so the cadence follows the transcript it measures instead of
    /// writing back an input anchor or a context refusal recorded on the
    /// transcript the snapshot replaced.
    pub fn reload_compaction_cadence(
        &mut self,
    ) -> Result<(), crate::agent::compact::CompactionCadenceError> {
        self.compaction_cadence =
            crate::agent::compact::load_compaction_cadence(&mut self.session)?;
        Ok(())
    }

    /// Read host-only tool observations without borrowing the running Agent.
    pub fn tool_application_observation_reader(
        &self,
    ) -> crate::tool_application::ToolApplicationObservationReader {
        self.tool_application_observations.reader()
    }

    /// Publish the canonical transcript between native actor commands.
    pub fn publish_idle_tool_application_observations(&self) {
        self.tool_application_observations
            .publish_idle(&self.session);
    }

    /// Consume the latest successful provisional write for `run_id`.
    ///
    /// Fresh-run entry clears stale transport state before the first
    /// suspension point. A mismatched receipt here is therefore invariant
    /// corruption, not absence: fail closed so terminalization cannot fall
    /// back to a second persistence path while a physical provisional tail may
    /// exist.
    pub fn take_run_checkpoint_receipt(
        &mut self,
        run_id: &crate::lifecycle::RunId,
    ) -> Result<Option<crate::RunCheckpointReceipt>, crate::error::AgentError> {
        let Some(receipt) = self.latest_run_checkpoint_receipt.take() else {
            return Ok(None);
        };
        if receipt.session_id() != self.session.id() {
            return Err(crate::error::AgentError::InternalError(format!(
                "provisional receipt belongs to session {}, not actor session {}",
                receipt.session_id(),
                self.session.id()
            )));
        }
        if receipt.run_id() != run_id {
            return Err(crate::error::AgentError::InternalError(format!(
                "provisional receipt belongs to run {}, not terminal run {}",
                receipt.run_id(),
                run_id
            )));
        }
        Ok(Some(receipt))
    }

    /// Get the current budget
    pub fn budget(&self) -> &Budget {
        &self.budget
    }

    /// Get the current loop state.
    ///
    /// Returns the snapshotted [`LoopState`] when a runtime-backed turn-state
    /// handle is attached, `Ok(LoopState::CallingLlm)` when the agent runs
    /// standalone (no handle, so no machine-owned loop state to project), and a
    /// typed [`SnapshotProjectionError`] when the handle is present but its
    /// counters cannot be projected. A projection fault is never laundered into
    /// a fabricated running state.
    pub fn state(&self) -> Result<LoopState, SnapshotProjectionError> {
        match self.execution_snapshot()? {
            Some(snapshot) => Ok(snapshot.loop_state),
            // No runtime handle attached: standalone/ephemeral execution has no
            // machine-owned loop state, so report the default entry state. This
            // is a genuine "no handle" case, distinct from a projection failure.
            None => Ok(LoopState::CallingLlm),
        }
    }

    /// Snapshot the agent's live execution state for diagnostics and mapping.
    ///
    /// Returns `Ok(None)` when the agent has no runtime-backed turn-state
    /// handle attached (standalone/ephemeral execution paths), and a typed
    /// [`SnapshotProjectionError`] when the handle is present but a turn-state
    /// counter overflows the snapshot projection.
    pub fn execution_snapshot(
        &self,
    ) -> Result<Option<crate::AgentExecutionSnapshot>, SnapshotProjectionError> {
        let Some(handle) = self.turn_state_handle.as_deref() else {
            return Ok(None);
        };
        runtime_execution_snapshot(handle, self.applied_cursor).map(Some)
    }

    /// Snapshot the agent's live tool-scope state for diagnostics and mapping.
    pub fn tool_scope_snapshot(&self) -> Option<crate::ToolScopeSnapshot> {
        self.tool_scope.snapshot()
    }

    /// How this agent's next model request projects its tool catalog, read
    /// without changing anything ([`crate::ToolCatalogView`]): the catalog
    /// mode and, per catalog entry, its deferral eligibility, callability
    /// and visibility to the model, by the rules each model-call boundary
    /// applies. `None` when the tool scope's state cannot be read.
    pub fn tool_catalog_view(&self) -> Option<crate::ToolCatalogView> {
        let capabilities = self.tools.tool_catalog_capabilities();
        let exact_catalog = capabilities.exact_catalog;
        let catalog = self.tools.tool_catalog();
        let projection = crate::tool_catalog::catalog_boundary_projection(
            capabilities,
            exact_catalog.then_some(catalog.as_ref()),
            crate::select_tool_catalog_mode(self.tools.as_ref()),
        );
        let mode = if projection.defers {
            crate::ToolCatalogMode::Deferred
        } else {
            crate::ToolCatalogMode::Inline
        };
        let preview = self
            .tool_scope
            .preview_catalog_visibility(
                self.tools.tools(),
                projection.control_tool_names,
                projection.deferred_tool_names,
            )
            .ok()?;
        Some(crate::ToolCatalogView {
            mode,
            exact_catalog,
            pending_sources: if exact_catalog {
                self.tools.pending_catalog_sources().to_vec()
            } else {
                Vec::new()
            },
            staged_changes_pending: preview.staged_changes_pending,
            entries: catalog
                .iter()
                .map(|entry| crate::ToolCatalogViewEntry {
                    name: entry.tool.name.clone(),
                    plane: entry.plane,
                    deferred_eligibility: entry.deferred_eligibility.clone(),
                    callability: entry.callability,
                    visibility: preview
                        .visibility
                        .get(&entry.tool.name)
                        .copied()
                        .unwrap_or(crate::ToolCatalogVisibility::Hidden),
                })
                .collect(),
        })
    }

    /// The provider-visible tool definitions as shared handles. Unchanged
    /// tools keep their allocation across calls, so callers can detect a
    /// change by pointer instead of comparing schemas.
    pub fn visible_tool_defs_shared(&self) -> Arc<[Arc<crate::ToolDef>]> {
        self.tool_scope.visible_tools()
    }

    /// Snapshot the provider-visible tool definitions for the active LLM model.
    pub fn visible_tool_defs(&self) -> Vec<crate::ToolDef> {
        self.tool_scope
            .visible_tools()
            .iter()
            .map(|tool| tool.as_ref().clone())
            .collect()
    }

    /// Snapshot the live external tool-surface state, if supported by the dispatcher chain.
    pub fn external_tool_surface_snapshot(&self) -> Option<crate::ExternalToolSurfaceSnapshot> {
        if let Some(handle) = self.external_tool_surface_handle.as_deref() {
            if let Some(snapshot) = runtime_external_tool_surface_snapshot(handle) {
                return Some(snapshot);
            }
            tracing::warn!(
                "failed to convert runtime external-tool-surface snapshot; falling back to dispatcher snapshot"
            );
        }
        self.tools.external_tool_surface_snapshot()
    }

    /// Get the retry policy
    pub fn retry_policy(&self) -> &RetryPolicy {
        &self.retry_policy
    }

    /// Get the current nesting depth
    pub fn depth(&self) -> u32 {
        self.depth
    }

    /// Get the event tap for interaction-scoped streaming.
    pub fn event_tap(&self) -> &crate::event_tap::EventTap {
        &self.event_tap
    }

    /// Access the live tool-scope projection bridge.
    pub fn tool_scope(&self) -> &crate::ToolScope {
        &self.tool_scope
    }

    /// Clone the request-only exact-boundary context coordinator.
    pub fn transient_turn_context_state(&self) -> crate::session::TransientTurnContextStateHandle {
        self.transient_turn_context_state.clone()
    }

    /// Validate the policy surface supported by the experimental
    /// noncommitting live bridge profile.
    pub fn validate_noncommitting_live_bridge_policy(&self) -> Result<(), AgentError> {
        if self.hook_engine.is_some() {
            return Err(AgentError::ConfigError(
                "live bridge execution requires an explicitly bridge-qualified hook profile; this member has ordinary-turn hooks"
                .to_string(),
            ));
        }
        let visible_tools = self.tool_scope.visible_tools_result().map_err(|error| {
            AgentError::ConfigError(format!(
                "live bridge could not resolve the member's committed tool surface: {error}"
            ))
        })?;
        if visible_tools.iter().any(|tool| {
            tool.provenance
                .as_ref()
                .is_some_and(|provenance| provenance.kind == crate::ToolSourceKind::Callback)
        }) {
            return Err(AgentError::ConfigError(
                "live bridge execution does not support callback-provenance tools".to_string(),
            ));
        }
        if self.tools.tool_catalog_capabilities().exact_catalog {
            let visible_names = visible_tools
                .iter()
                .map(|tool| tool.name.clone())
                .collect::<std::collections::BTreeSet<_>>();
            let has_non_fast_contract = self.tools.tool_catalog().iter().any(|entry| {
                visible_names.contains(&entry.tool.name)
                    && (entry.execution.default_mode() != crate::ToolExecutionMode::Fast
                        || entry.execution.supported_modes().len() != 1
                        || !entry
                            .execution
                            .supported_modes()
                            .contains(&crate::ToolExecutionMode::Fast))
            });
            if has_non_fast_contract {
                return Err(AgentError::ConfigError(
                    "live bridge execution supports only tools with a Fast-only execution contract"
                        .to_string(),
                ));
            }
        }
        Ok(())
    }

    /// Side-effect-free eligibility preflight for the experimental
    /// noncommitting live bridge profile.
    ///
    /// This validates the exact current member policy/tool surface and proves
    /// that its installed client can mint an event-isolated operation fork.
    /// The fork is discarded without provider I/O and no operation authority
    /// is consumed.
    pub fn validate_noncommitting_live_bridge_eligibility(&self) -> Result<(), AgentError> {
        self.validate_noncommitting_live_bridge_policy()?;
        let _isolated_client = self.client.fork_noncommitting_live_bridge()?;
        Ok(())
    }
    /// Clone the current Session and install the authorized durable tool
    /// visibility projection. Transient turn context is deliberately absent.
    pub fn session_with_control_state(&self) -> Result<Session, AgentControlStateError> {
        let mut session = self.session.clone();
        if self.tool_scope.owns_durable_visibility_projection() {
            let visibility_state = self
                .tool_scope
                .authorized_visibility_state()
                .map_err(AgentControlStateError::ToolVisibilityAuthorization)?;
            session
                .set_tool_visibility_state(visibility_state)
                .map_err(AgentControlStateError::ToolVisibility)?;
        }
        Ok(session)
    }
    /// Synchronize only durable agent control projections into the Session.
    #[doc(hidden)]
    pub fn sync_control_state_to_session(&mut self) -> Result<(), AgentControlStateError> {
        if self.tool_scope.owns_durable_visibility_projection() {
            let visibility_state = self
                .tool_scope
                .authorized_visibility_state()
                .map_err(AgentControlStateError::ToolVisibilityAuthorization)?;
            self.session
                .set_tool_visibility_state(visibility_state)
                .map_err(AgentControlStateError::ToolVisibility)?;
        }
        Ok(())
    }
    pub(crate) async fn take_transient_turn_context_at_boundary(
        &self,
        run_id: &crate::lifecycle::RunId,
        acceptance: crate::lifecycle::boundary_delivery::BoundaryDeliveryAcceptance,
    ) -> Result<crate::lifecycle::boundary_delivery::TakenBoundaryDelivery, AgentControlStateError>
    {
        self.transient_turn_context_state
            .take_pending_at_exact_boundary(run_id, acceptance)
            .await
            .map_err(AgentControlStateError::Boundary)
    }

    /// Write one accepted durable boundary delivery into the running turn.
    ///
    /// Called in the same synchronous segment that took the delivery (no await
    /// in between), so a hard-cancel future drop cannot split the witness from
    /// the Session write. The messages were lowered when the runtime built the
    /// delivery, so the write itself cannot fail. The delivery's peer reply
    /// capabilities join the running turn's dispatch context in the same
    /// segment (typed, so that cannot fail either), so `reply_to_peer` can
    /// answer it from the next tool call on, and its request-only context
    /// joins the turn's own: the values the turn does not carry yet reach
    /// this request and every later one of the run, never as a row. Returns
    /// the events to publish when the appends were written
    /// (`BoundaryAppendApplied`, then one `PeerContentIngested` per incoming
    /// comms block, exactly as the turn-start path publishes them); `None`
    /// when the delivery was withdrawn first (the actor was revoked), in which
    /// case nothing is written.
    pub(crate) fn apply_durable_boundary_appends(
        &mut self,
        run_id: &crate::lifecycle::RunId,
        accepted: crate::lifecycle::boundary_delivery::AcceptedDurableTurnAppends,
    ) -> Option<Vec<AgentEvent>> {
        let crate::lifecycle::boundary_delivery::AcceptedDurableTurnAppends { appends, witness } =
            accepted;
        if !self
            .transient_turn_context_state
            .record_durable_apply(&witness)
        {
            return None;
        }
        let crate::lifecycle::boundary_delivery::DurableTurnBoundaryAppendParts {
            input_id,
            messages,
            model_projection,
            peer_ingested_events,
            peer_reply_capabilities,
            request_only_context,
        } = appends.into_parts();
        let append_count = u32::try_from(messages.len()).unwrap_or(u32::MAX);
        let transcript_start = self.session.messages().len() as u64;
        let mut notices = Vec::new();
        for (append_ordinal, mut message) in messages.into_iter().enumerate() {
            if let Message::SystemNotice(notice) = &mut message {
                notice.runtime_origin = Some(crate::types::RuntimeAppendOrigin {
                    session_id: self.session.id().clone(),
                    run_id: run_id.clone(),
                    input_id: input_id.clone(),
                    append_ordinal: append_ordinal as u64,
                });
                notices.push(notice.clone());
            }
            self.session.push(message);
        }
        // The input is now in the running turn's transcript: it binds to the
        // run, and the run's next round commit lists it in its cursor.
        self.round_commits.bind_input(input_id.clone());
        self.tool_dispatch_context
            .record_boundary_peer_replies(peer_reply_capabilities);
        for context in request_only_context {
            if !self.active_turn_request_contexts.contains(&context) {
                self.active_turn_request_contexts.push(context);
            }
        }
        let mut events = Vec::with_capacity(1 + peer_ingested_events.len());
        events.push(AgentEvent::BoundaryAppendApplied {
            run_id: run_id.clone(),
            input_id,
            content: model_projection,
            append_count,
            notices,
            transcript_start: Some(transcript_start),
        });
        events.extend(peer_ingested_events);
        Some(events)
    }
    /// Whether requests composed for this agent carry the request-only
    /// structured-output instruction projection.
    ///
    /// The projection rewrites the leading system prompt of the request, so
    /// provider-authored cache breakpoints computed over such a request do not
    /// describe the canonical transcript. Request composition and cache-claim
    /// promotion both read this one fact so they cannot disagree.
    pub(crate) fn requests_carry_output_schema_projection(&self) -> bool {
        self.config.output_schema.is_some() && !self.request_system_prompt_owned_by_cached_content()
    }

    /// Whether provider-side cached content owns the request's system prompt.
    ///
    /// Gemini explicit context caching (`cached_content_name`) keeps the
    /// system instruction inside the cached content, and GenerateContent does
    /// not accept a request that references cached content while setting a
    /// system instruction of its own. Such requests are left exactly as they
    /// are; validate-first and the extraction fallback still apply.
    fn request_system_prompt_owned_by_cached_content(&self) -> bool {
        // A provider-parameter merge fault terminalizes the request on its
        // own path before any projection could matter.
        self.config
            .provider_params
            .effective_params()
            .is_ok_and(|params| {
                matches!(
                    params.provider_tag,
                    Some(crate::lifecycle::run_primitive::ProviderTag::Gemini(ref tag))
                        if tag.cached_content_name.is_some()
                )
            })
    }

    /// The structured-output instruction section for this agent's requests,
    /// or `None` when no output schema is configured.
    ///
    /// The model is shown the schema the active provider compiles for
    /// validation, so it is asked for exactly the shape the validator accepts.
    /// A schema the provider cannot compile is shown as configured; the run
    /// then surfaces the compile fault through the ordinary extraction path.
    pub(crate) fn output_schema_request_instructions(&self) -> Option<String> {
        if !self.requests_carry_output_schema_projection() {
            return None;
        }
        let output_schema = self.config.output_schema.as_ref()?;
        let rendered = match self.client.compile_schema(output_schema) {
            Ok(compiled) => {
                crate::structured_output::render_output_schema_instructions(&compiled.schema)
            }
            Err(_) => crate::structured_output::render_output_schema_instructions(
                output_schema.schema.as_value(),
            ),
        };
        Some(rendered)
    }

    /// Re-render the structured-output section of a request that was
    /// composed before a sticky model fallback switched the active client.
    ///
    /// `previous` is the section the request was composed with. The retried
    /// request goes to the fallback target, whose compiled schema is also the
    /// one terminal validation uses from now on, so it must show that schema
    /// rather than the failed provider's. Whether a section is projected at
    /// all does not depend on the active client, so only its bytes can change.
    pub(crate) fn reproject_output_schema_instructions_after_fallback(
        &self,
        messages: &mut [Message],
        previous: Option<&str>,
    ) {
        let (Some(previous), Some(next)) = (previous, self.output_schema_request_instructions())
        else {
            return;
        };
        if previous != next {
            // A request that does not end its leading system prompt with the
            // section it was composed with is left as it is.
            let _ = crate::structured_output::replace_output_schema_instructions(
                messages, previous, &next,
            );
        }
    }

    /// The request of the model call at this boundary and, when a compaction
    /// check is parked at it, the measures that check reads: both come from
    /// one model boundary projection of the session.
    pub(crate) fn llm_messages_for_boundary(
        &self,
        include_turn_request_context: bool,
    ) -> Result<
        (
            Arc<Vec<Message>>,
            Option<Box<super::compact::ComposedBoundaryMeasures>>,
        ),
        AgentError,
    > {
        self.session
            .validate_instruction_activation_turn_readiness()
            .map_err(AgentError::InstructionActivation)?;
        // A parked check reads the model boundary projection the request is
        // composed from, so the projection is measured for it here, before
        // the request-only steps below write into the rows.
        let check_reads_the_boundary = self.compaction_check.pending() && self.compactor.is_some();
        // Operator-instruction rows a fork copied that this model cannot
        // lower where they stand are left out of its request.
        let (mut messages, boundary_measures) =
            self.session.messages_for_model_request_reading_boundary(
                self.operator_instruction_lowering(),
                |boundary| {
                    check_reads_the_boundary.then(|| {
                        Box::new(super::compact::ComposedBoundaryMeasures::of(
                            &self.session,
                            boundary,
                        ))
                    })
                },
            )?;
        if let Some(instructions) = self.output_schema_request_instructions() {
            crate::structured_output::project_output_schema_instructions(
                Arc::make_mut(&mut messages),
                &instructions,
            );
        }
        if !self.active_turn_request_contexts.is_empty() {
            project_turn_request_context(
                Arc::make_mut(&mut messages),
                &self.active_turn_request_contexts,
                include_turn_request_context,
            );
        }
        Ok((messages, boundary_measures))
    }
    /// Synchronize actor-owned control state before the service/runtime owns the
    /// terminal durable boundary.
    ///
    /// In-run checkpoints own only provisional physical successors. The
    /// service/runtime boundary is the sole final commit authority, so a
    /// successful run must not issue a second, unbound persistence operation.
    #[doc(hidden)]
    pub fn sync_current_session_control_state(&mut self) -> Result<(), AgentError> {
        self.sync_control_state_to_session()
            .map_err(|err| AgentError::InternalError(err.to_string()))?;
        Ok(())
    }

    /// Validate the exact mandatory hook topology this run would execute,
    /// including run overrides and a custom engine's own attestation, before
    /// RunStarted hooks, run publication and the user append. The check reads
    /// the engine and overrides the run will use, so a changed gate set is
    /// validated again rather than authorized by an earlier run. Rejection is
    /// an unsupported configuration, not a policy denial or a failed run.
    /// The validated topology is retained for the run, so recovery honours
    /// exactly the gates admission accepted.
    fn admit_mandatory_hook_topology(&mut self) -> Result<(), AgentError> {
        self.admitted_hook_topology = crate::hooks::HookMandatoryTopology::none();
        let Some(engine) = self.hook_engine.as_ref() else {
            // Without an engine nothing executes run overrides, so a
            // mandatory override would be silently skipped: reject it.
            if let Some(entry) = self.hook_run_overrides.entries.iter().find(|entry| {
                entry.enabled && entry.capability == crate::hooks::HookCapability::Guardrail
            }) {
                return Err(AgentError::HookConfigInvalid {
                    reason: format!(
                        "mandatory hook override '{}' at {:?} has no hook engine to run it",
                        entry.id, entry.point
                    ),
                });
            }
            return Ok(());
        };
        let topology = engine
            .mandatory_topology(Some(&self.hook_run_overrides))
            .map_err(crate::hooks::HookEngineError::into_agent_error)?;
        let controller_retained = self
            .tool_dispatch_context
            .work_authorization()
            .and_then(|work| work.controller_client())
            .is_some();
        topology
            .validate_admission(controller_retained)
            .map_err(|error| AgentError::HookConfigInvalid {
                reason: error.to_string(),
            })?;
        self.admitted_hook_topology = topology;
        Ok(())
    }

    /// Admit a staged create-time prompt that a live open delivers to the
    /// realtime model in place of a turn: the mandatory hook topology and the
    /// `RunStarted` hooks a turn carrying the prompt would run, over a run
    /// input of exactly that prompt. A hook denial is returned as the turn
    /// would see it, and the caller keeps the prompt staged.
    pub async fn admit_staged_prompt_for_live_open(
        &mut self,
        prompt: &ContentInput,
    ) -> Result<(), AgentError> {
        self.admit_mandatory_hook_topology()?;
        let input = RunInput::Content {
            content: prompt.clone(),
        };
        self.run_started_hooks(&input, None).await
    }

    async fn run_started_hooks(
        &mut self,
        input: &RunInput,
        event_tx: Option<&mpsc::Sender<AgentEvent>>,
    ) -> Result<(), AgentError> {
        let report = self
            .execute_hooks(
                HookInvocation::run_started(self.session.id().clone(), input.clone()),
                event_tx,
            )
            .await?;

        if let Some(error) = report.denial_error(HookPoint::RunStarted) {
            return Err(error);
        }
        Ok(())
    }

    pub(super) async fn run_completed_hooks(
        &mut self,
        result: &mut RunResult,
        event_tx: Option<&mpsc::Sender<AgentEvent>>,
    ) -> Result<(), AgentError> {
        let report = self
            .execute_hooks(
                HookInvocation::run_completed(self.session.id().clone(), result.turns),
                event_tx,
            )
            .await?;

        if let Some(error) = report.denial_error(HookPoint::RunCompleted) {
            return Err(error);
        }

        self.run_completed_hooks_applied = true;
        Ok(())
    }

    /// Project the same interaction/objective lineage used by the transcript,
    /// with only the run id already selected by the execution authority.
    fn live_run_identity(&self) -> TranscriptMessageIdentity {
        let mut identity = self.active_transcript_identity.clone().unwrap_or_default();
        // Before a run starts (for example a hook denial), retain its admitted
        // interaction but do not claim a caller-supplied or previous run id.
        identity.run_id = self.runtime_started_run_id.clone();
        identity
    }

    pub(super) async fn emit_run_completed_event(
        &self,
        result: &RunResult,
        extraction_required: bool,
        event_tx: Option<&mpsc::Sender<AgentEvent>>,
    ) {
        self.publish_run_lifecycle_event(
            crate::agent::RunLifecycleEvent::Terminal,
            event_tx,
            AgentEvent::RunCompleted {
                session_id: self.session.id().clone(),
                identity: self.live_run_identity(),
                result: result.text.clone(),
                structured_output: result.structured_output.clone(),
                extraction_required,
                usage: result.usage.clone().into(),
                terminal_cause_kind: result.terminal_cause_kind,
                // Tracked by the loop, not read back from `result.text`, so a
                // RunCompleted hook that rewrites the text cannot re-point it.
                assistant_message_id: self.run_result_assistant_message,
            },
        )
        .await;
    }

    /// Publish one run lifecycle event to the event tap and then the run's
    /// event stream, recording each sink as it receives it (see
    /// [`crate::agent::RunLifecyclePublication`]).
    async fn publish_run_lifecycle_event(
        &self,
        lifecycle: crate::agent::RunLifecycleEvent,
        event_tx: Option<&mpsc::Sender<AgentEvent>>,
        event: AgentEvent,
    ) {
        crate::event_tap::tap_try_send(&self.event_tap, &event);
        self.run_lifecycle_publication.mark_tapped(lifecycle);
        if let Some(tx) = event_tx
            && tx.send(event).await.is_ok()
        {
            self.run_lifecycle_publication.mark_streamed(lifecycle);
        }
    }

    pub(super) async fn emit_extraction_succeeded_event(
        &self,
        structured_output: serde_json::Value,
        schema_warnings: Option<Vec<crate::schema::SchemaWarning>>,
        origin: crate::event::StructuredOutputOrigin,
        event_tx: Option<&mpsc::Sender<AgentEvent>>,
    ) {
        let _ = crate::event_tap::tap_emit(
            &self.event_tap,
            event_tx,
            AgentEvent::ExtractionSucceeded {
                session_id: self.session.id().clone(),
                structured_output,
                schema_warnings,
                request_usage: self.extraction_state.request_usage().to_vec(),
                origin,
            },
        )
        .await;
    }

    pub(super) async fn emit_extraction_failed_event(
        &self,
        error: &crate::types::ExtractionError,
        event_tx: Option<&mpsc::Sender<AgentEvent>>,
    ) {
        let _ = crate::event_tap::tap_emit(
            &self.event_tap,
            event_tx,
            AgentEvent::ExtractionFailed {
                session_id: self.session.id().clone(),
                last_output: error.last_output.clone(),
                attempts: error.attempts,
                reason: error.reason.clone(),
                request_usage: self.extraction_state.request_usage().to_vec(),
            },
        )
        .await;
    }

    pub(super) async fn emit_run_started_event(
        &self,
        input: RunInput,
        reasoning_effort: Option<crate::ReasoningEffortResolution>,
        event_tx: Option<&mpsc::Sender<AgentEvent>>,
    ) {
        self.run_lifecycle_publication.announce_start();
        self.publish_run_lifecycle_event(
            crate::agent::RunLifecycleEvent::Started,
            event_tx,
            AgentEvent::RunStarted {
                session_id: self.session.id().clone(),
                identity: self.live_run_identity(),
                input,
                request_reasoning: self.active_turn_request_reasoning,
                reasoning_effort,
            },
        )
        .await;
    }

    /// Announce a run that resumes from its run cursor, in place of
    /// `RunStarted`: the run's terminal is owed on the same sinks as for a
    /// started run.
    pub(super) async fn emit_run_resumed_event(
        &self,
        run_id: &crate::lifecycle::RunId,
        cursor: &crate::SessionRunCursor,
        reasoning_effort: Option<crate::ReasoningEffortResolution>,
        event_tx: Option<&mpsc::Sender<AgentEvent>>,
    ) {
        self.run_lifecycle_publication.announce_start();
        self.publish_run_lifecycle_event(
            crate::agent::RunLifecycleEvent::Started,
            event_tx,
            AgentEvent::RunResumed {
                session_id: self.session.id().clone(),
                run_id: run_id.clone(),
                round: cursor.round,
                resume_point: crate::event::RunResumePointKind::from(&cursor.resume_point),
                reasoning_effort,
            },
        )
        .await;
    }

    async fn emit_run_failed_event(
        &self,
        error: &AgentError,
        event_tx: Option<&mpsc::Sender<AgentEvent>>,
    ) {
        let event = self.run_failed_event(error);
        self.publish_run_lifecycle_event(
            crate::agent::RunLifecycleEvent::Terminal,
            event_tx,
            event,
        )
        .await;
    }

    fn run_failed_event(&self, error: &AgentError) -> AgentEvent {
        let error_report = crate::event::AgentErrorReport::from_agent_error(error);
        let terminal_cause_kind = match error {
            AgentError::TerminalFailure { cause_kind, .. }
                if cause_kind.is_specific_failure_cause() =>
            {
                Some(*cause_kind)
            }
            _ => match self.execution_snapshot() {
                Ok(snapshot) => snapshot
                    .and_then(|snapshot| snapshot.terminal_cause_kind)
                    .filter(|cause_kind| *cause_kind != TurnTerminalCauseKind::Unknown),
                Err(err) => {
                    // The run is already terminalizing into a failure event; a
                    // snapshot projection fault here only means we cannot
                    // recover a more specific terminal cause kind. Surface the
                    // typed fault rather than laundering it, but still emit the
                    // failure event with no derived cause kind.
                    tracing::warn!(
                        error = %err,
                        "failed to project execution snapshot while emitting run-failed event"
                    );
                    None
                }
            },
        };
        AgentEvent::RunFailed {
            session_id: self.session.id().clone(),
            identity: self.live_run_identity(),
            error_report,
            terminal_cause_kind,
        }
    }

    /// [`Self::handle_run_failure_unboxed`], built and boxed in its own
    /// frame: every exit of a run awaits it, and a debug build reserves
    /// room for an awaited future at each of those sites in the run's poll
    /// frame. A failure path only: nothing is allocated for a run that
    /// succeeds.
    #[inline(never)]
    fn handle_run_failure<'a>(
        &'a mut self,
        error: &'a AgentError,
        event_tx: Option<&'a mpsc::Sender<AgentEvent>>,
    ) -> super::state::BoxedAgentFuture<'a, ()> {
        Box::pin(self.handle_run_failure_unboxed(error, event_tx))
    }

    async fn handle_run_failure_unboxed(
        &mut self,
        error: &AgentError,
        event_tx: Option<&mpsc::Sender<AgentEvent>>,
    ) {
        if let Err(hook_err) = self.run_failed_hooks(error, event_tx).await {
            tracing::warn!(?hook_err, "run_failed hook execution failed");
        }
        self.emit_run_failed_event(error, event_tx).await;
    }

    /// Settle a run error against any live compaction transaction. Callback
    /// pending is a commit-worthy external-continuation boundary: the session
    /// layer serializes that live mutation for RuntimeStore::atomic_apply, so
    /// its rewrite+projection intent must remain intact. Every actual failed
    /// boundary rolls the pre-compaction transcript/control parent back and
    /// aborts its invisible memory stages while retaining real provider usage
    /// and failed-attempt cadence.
    #[inline(never)]
    fn settle_compaction_after_run_error(
        &mut self,
        error: AgentError,
    ) -> super::state::BoxedAgentFuture<'_, AgentError> {
        Box::pin(self.settle_compaction_after_run_error_unboxed(error))
    }

    /// Awaited through [`Self::settle_compaction_after_run_error`], its
    /// boxed form (a failure path awaited at every exit of a run).
    async fn settle_compaction_after_run_error_unboxed(&mut self, error: AgentError) -> AgentError {
        if matches!(
            error,
            AgentError::CallbackPending { .. } | AgentError::CallbackBatchPending { .. }
        ) {
            return error;
        }
        match self.abort_uncommitted_compaction_projections().await {
            Ok(()) => error,
            Err(abort) => error
                .with_ancillary_failure("failed to abort uncommitted compaction projection", abort),
        }
    }

    /// Fence new transcript work behind the typed compaction transaction.
    ///
    /// Awaiting runtime commit and runtime-committed transactions are owned by
    /// the runtime outbox and cannot be crossed by another turn. Abort cleanup
    /// is different: it is retried at ingress and the turn may proceed only
    /// after every exact invisible stage has drained.
    async fn prepare_compaction_ingress(&mut self) -> Result<(), AgentError> {
        let phase = self
            .compaction_transaction
            .as_ref()
            .map(|transaction| &transaction.phase);
        match phase {
            Some(crate::agent::CompactionTransactionPhase::AwaitingRuntimeCommit(_)) => {
                return Err(AgentError::InternalError(
                    "cannot start a new run while compaction awaits runtime commit".to_string(),
                ));
            }
            Some(crate::agent::CompactionTransactionPhase::RuntimeCommitted { .. }) => {
                return Err(AgentError::InternalError(
                    "cannot start a new run while runtime-committed compaction finalization is pending"
                        .to_string(),
                ));
            }
            Some(crate::agent::CompactionTransactionPhase::AbortPending { .. }) | None => {}
        }

        if self.compaction_transaction.is_some() || self.in_flight_compaction_stage.is_some() {
            self.abort_uncommitted_compaction_projections().await?;
        }
        if self.compaction_transaction.is_some() || self.in_flight_compaction_stage.is_some() {
            return Err(AgentError::InternalError(
                "compaction abort cleanup remained pending at run ingress".to_string(),
            ));
        }
        Ok(())
    }

    async fn run_failed_hooks(
        &mut self,
        error: &AgentError,
        event_tx: Option<&mpsc::Sender<AgentEvent>>,
    ) -> Result<(), AgentError> {
        let report = self
            .execute_hooks(
                HookInvocation::run_failed(self.session.id().clone(), error),
                event_tx,
            )
            .await?;

        if let Some(error) = report.denial_error(HookPoint::RunFailed) {
            return Err(error);
        }
        Ok(())
    }

    /// Run the agent with a user message.
    pub async fn run(&mut self, user_input: ContentInput) -> Result<RunResult, AgentError> {
        let scope = WorkAuthorizationRunScope::new(self, None);
        scope
            .agent
            .run_inner(user_input, Vec::new(), Vec::new(), None, None)
            .await
    }

    /// As [`Self::run`], with the physical dispatch observations on either
    /// success or error. Counting is independent of token accounting.
    pub async fn run_counted(
        &mut self,
        user_input: ContentInput,
    ) -> Result<crate::CountedRunResult, crate::CountedRunFailure> {
        self.run_counted_with_work_authorization(user_input, None)
            .await
    }

    /// Like [`Self::run_counted`], with this work owner's authorization for the
    /// duration of the run. A checked native send names its operation in the observations.
    pub async fn run_counted_with_work_authorization(
        &mut self,
        user_input: ContentInput,
        work_authorization: Option<crate::WorkAuthorizationContext>,
    ) -> Result<crate::CountedRunResult, crate::CountedRunFailure> {
        let mut scope = WorkAuthorizationRunScope::new(self, work_authorization);
        let counter = scope.start_counting(crate::lifecycle::RuntimeExecutionKind::ContentTurn);
        let result = scope
            .agent
            .run_inner(user_input, Vec::new(), Vec::new(), None, None)
            .await;
        counter.finish(result)
    }

    /// Run the agent with events streamed to the provided channel.
    pub async fn run_with_events(
        &mut self,
        user_input: ContentInput,
        event_tx: mpsc::Sender<AgentEvent>,
    ) -> Result<RunResult, AgentError> {
        self.run_with_events_and_work_authorization(
            user_input,
            Vec::new(),
            Vec::new(),
            None,
            event_tx,
            None,
        )
        .await
    }

    /// Execute one live bridge request through this exact agent's client,
    /// dispatcher, tool scope, and policy objects without committing a second
    /// user turn to the durable member transcript.
    ///
    /// The session actor serializes this call with ordinary member work. This
    /// method temporarily installs the retained canonical Session clone and
    /// suppresses ambient persistence, comms-drain, hooks, and compaction.
    /// Explicit tools still use the original dispatcher objects and are gated
    /// at dispatch time by `dispatch_admission`. The canonical live Session is
    /// restored after success, failure, or operation-local cancellation.
    #[cfg(test)]
    pub(crate) async fn run_live_bridge_noncommitting(
        &mut self,
        snapshot: Session,
        semantic_request: ContentInput,
        dispatch_admission: crate::LiveBridgeToolDispatchAdmission,
        run_permit: crate::LiveBridgeNoncommittingRunPermit,
        mut cancellation: tokio::sync::watch::Receiver<bool>,
    ) -> Result<RunResult, AgentError> {
        if snapshot.id() != self.session.id() {
            return Err(AgentError::ConfigError(
                "live bridge snapshot does not belong to this durable member session".to_string(),
            ));
        }
        let expected_revision = snapshot
            .canonical_context_revision()
            .map_err(|error| AgentError::ConfigError(error.to_string()))?;
        let current_revision = self
            .session
            .canonical_context_revision()
            .map_err(|error| AgentError::ConfigError(error.to_string()))?;
        if expected_revision != current_revision {
            return Err(AgentError::ConfigError(
                "live bridge snapshot revision is no longer the durable member head".to_string(),
            ));
        }
        self.validate_noncommitting_live_bridge_policy()?;

        let frozen_tool_defs = self.tool_scope.visible_tools_result().map_err(|error| {
            AgentError::InternalError(format!(
                "live bridge could not capture the durable member's committed tool scope: {error}"
            ))
        })?;

        run_permit.consume(
            dispatch_admission.operation_id(),
            snapshot.id(),
            &expected_revision,
        )?;

        let isolated_turn_state_handle = self
            .turn_state_handle
            .as_ref()
            .ok_or_else(|| {
                AgentError::ConfigError(
                    "durable member has no turn-state authority from which to mint an isolated live bridge child"
                        .to_string(),
                )
            })?
            .isolated_live_bridge_child()
            .map_err(|error| AgentError::ConfigError(error.to_string()))?;

        let canonical_session = std::mem::replace(&mut self.session, snapshot);
        let saved_tool_application_observations =
            std::mem::take(&mut self.tool_application_observations);
        let saved_checkpointer = self.checkpointer.take();
        let saved_comms_runtime = self.comms_runtime.take();
        let saved_hook_engine = self.hook_engine.take();
        let saved_event_tap =
            std::mem::replace(&mut self.event_tap, crate::event_tap::new_event_tap());
        // Provider adapters can retain clones of the original tap Arc. Taking
        // its subscriber state suppresses those emissions too; replacing only
        // the Agent field would still leak adapter-originated TextDelta.
        let saved_event_tap_state = saved_event_tap.lock().take();
        let (bridge_cancel_after_boundary_tx, bridge_cancel_after_boundary_rx) =
            tokio::sync::mpsc::unbounded_channel();
        let saved_cancel_after_boundary_tx = std::mem::replace(
            &mut self.cancel_after_boundary_tx,
            bridge_cancel_after_boundary_tx,
        );
        let saved_cancel_after_boundary_rx = std::mem::replace(
            &mut self.cancel_after_boundary_rx,
            bridge_cancel_after_boundary_rx,
        );
        let saved_transient_turn_context_state =
            std::mem::take(&mut self.transient_turn_context_state);
        let saved_compactor = self.compactor.take();
        let saved_compaction_curator = self.compaction_curator.take();
        let saved_last_input_tokens = self.last_input_tokens;
        let saved_run_usage_baseline = self.run_usage_baseline.clone();
        let saved_run_request_usage = std::mem::take(&mut self.run_request_usage);
        let saved_run_reasoning_effort = self.run_reasoning_effort.take();
        let saved_run_usage_suspended_run = self.run_usage_suspended_run.take();
        let saved_compaction_cadence = self.compaction_cadence.clone();
        // A nested run borrows neither the outer boundary nor its event stream.
        let saved_compaction_check = std::mem::take(&mut self.compaction_check);
        let saved_post_compaction_pressure_check = self.post_compaction_pressure_check.take();
        let saved_compaction_transaction = self.compaction_transaction.take();
        let saved_in_flight_compaction_stage = self.in_flight_compaction_stage.take();
        let saved_memory_store = self.memory_store.take();
        let saved_compaction_coordinator = self.compaction_commit_coordinator.take();
        let saved_skill_references = self.pending_skill_references.take();
        let saved_default_event_tx = self.default_event_tx.take();
        let saved_completion_feed = self.completion_feed.take();
        let saved_completion_enrichment = self.completion_enrichment.take();
        let saved_turn_state_handle = self.turn_state_handle.take();
        let saved_model_routing_handle = self.model_routing_handle.take();
        let saved_sticky_coordinator = self.sticky_model_fallback_commit_coordinator.take();
        let saved_runtime_execution_kind_required = self.runtime_execution_kind_required;
        let saved_runtime_execution_kind = self.runtime_execution_kind;
        let saved_runtime_started_run_id = self.runtime_started_run_id.take();
        let saved_run_started_fresh = self.run_started_fresh;
        // The member's own run start: what its operator-instruction entry
        // changed, whether its run started and a checkpoint holds the entry,
        // and the run id it reserved. The bridge run neither notes nor adopts
        // them.
        let saved_unconcluded_run_start_instructions =
            self.unconcluded_run_start_instructions.take();
        let saved_run_start_reserved_run_id = self.run_start_reserved_run_id.take();
        let saved_input_restart = self.run_start_interrupted_calls.take();
        let saved_runtime_terminal_failure_witness = self.runtime_terminal_failure_witness.take();
        let saved_active_transcript_identity = self.active_transcript_identity.take();
        let saved_active_turn_request_contexts =
            std::mem::take(&mut self.active_turn_request_contexts);
        let saved_active_turn_request_reasoning = self.active_turn_request_reasoning.take();
        let saved_latest_run_checkpoint_receipt = self.latest_run_checkpoint_receipt.take();
        let saved_terminal_error_detail = self.terminal_error_detail.take();
        let saved_terminal_error_metadata = self.terminal_error_metadata.take();
        let saved_run_completed_hooks_applied = self.run_completed_hooks_applied;
        let saved_run_completed_event_emitted = self.run_completed_event_emitted;
        let saved_run_lifecycle_publication = std::mem::take(&mut self.run_lifecycle_publication);
        let saved_run_result_assistant_message = self.run_result_assistant_message.take();
        let saved_extraction_state = std::mem::take(&mut self.extraction_state);
        let saved_pending_callback_async_ops = self.pending_callback_async_ops.take();
        let saved_dispatch_admission = self.live_bridge_dispatch_admission.take();
        let saved_live_bridge_tool_defs = self.live_bridge_tool_defs.take();
        let saved_noncommitting = self.noncommitting_live_bridge_run;
        let saved_tool_dispatch_context = std::mem::take(&mut self.tool_dispatch_context);

        self.runtime_execution_kind_required = false;
        // A live bridge operation is not an ordinary content turn. Its typed
        // authority is the LiveBridge admission/effect/terminal machine.
        self.runtime_execution_kind = None;
        // The ordinary member handle projects into its durable runtime
        // machine and cannot authorize this noncommitting operation. This
        // fresh generated, process-local turn machine is discarded below.
        self.turn_state_handle = Some(isolated_turn_state_handle);
        self.live_bridge_dispatch_admission = Some(dispatch_admission);
        self.live_bridge_tool_defs = Some(frozen_tool_defs);
        self.noncommitting_live_bridge_run = true;

        let result = {
            let run = self.run(semantic_request);
            tokio::pin!(run);
            tokio::select! {
                result = &mut run => result,
                () = async {
                    loop {
                        if *cancellation.borrow() {
                            break;
                        }
                        if cancellation.changed().await.is_err() {
                            // Losing the observer is not operation-local
                            // cancellation authority. The actor keeps custody
                            // until execution reaches its own terminal.
                            std::future::pending::<()>().await;
                        }
                    }
                } => Err(AgentError::Cancelled),
            }
        };
        if matches!(result, Err(AgentError::Cancelled)) {
            // The bridge run intentionally detached the durable member's
            // runtime turn handle above. This resets only the Agent-local run
            // authority whose future was just dropped, never Mob/session
            // lifecycle or a successor ordinary run.
            self.cancel();
        }

        self.session = canonical_session;
        self.tool_application_observations = saved_tool_application_observations;
        self.checkpointer = saved_checkpointer;
        self.comms_runtime = saved_comms_runtime;
        self.hook_engine = saved_hook_engine;
        *saved_event_tap.lock() = saved_event_tap_state;
        self.event_tap = saved_event_tap;
        self.cancel_after_boundary_tx = saved_cancel_after_boundary_tx;
        self.cancel_after_boundary_rx = saved_cancel_after_boundary_rx;
        self.transient_turn_context_state = saved_transient_turn_context_state;
        self.compactor = saved_compactor;
        self.compaction_curator = saved_compaction_curator;
        self.last_input_tokens = saved_last_input_tokens;
        self.run_usage_baseline = saved_run_usage_baseline;
        self.run_request_usage = saved_run_request_usage;
        self.run_reasoning_effort = saved_run_reasoning_effort;
        self.run_usage_suspended_run = saved_run_usage_suspended_run;
        self.compaction_cadence = saved_compaction_cadence;
        self.compaction_check = saved_compaction_check;
        self.post_compaction_pressure_check = saved_post_compaction_pressure_check;
        self.compaction_transaction = saved_compaction_transaction;
        self.in_flight_compaction_stage = saved_in_flight_compaction_stage;
        self.memory_store = saved_memory_store;
        self.compaction_commit_coordinator = saved_compaction_coordinator;
        self.pending_skill_references = saved_skill_references;
        self.default_event_tx = saved_default_event_tx;
        self.completion_feed = saved_completion_feed;
        self.completion_enrichment = saved_completion_enrichment;
        self.turn_state_handle = saved_turn_state_handle;
        self.model_routing_handle = saved_model_routing_handle;
        self.sticky_model_fallback_commit_coordinator = saved_sticky_coordinator;
        self.runtime_execution_kind_required = saved_runtime_execution_kind_required;
        self.runtime_execution_kind = saved_runtime_execution_kind;
        self.runtime_started_run_id = saved_runtime_started_run_id;
        self.run_started_fresh = saved_run_started_fresh;
        self.unconcluded_run_start_instructions = saved_unconcluded_run_start_instructions;
        self.run_start_reserved_run_id = saved_run_start_reserved_run_id;
        self.run_start_interrupted_calls = saved_input_restart;
        self.runtime_terminal_failure_witness = saved_runtime_terminal_failure_witness;
        self.active_transcript_identity = saved_active_transcript_identity;
        self.active_turn_request_contexts = saved_active_turn_request_contexts;
        self.active_turn_request_reasoning = saved_active_turn_request_reasoning;
        self.latest_run_checkpoint_receipt = saved_latest_run_checkpoint_receipt;
        self.terminal_error_detail = saved_terminal_error_detail;
        self.terminal_error_metadata = saved_terminal_error_metadata;
        self.run_completed_hooks_applied = saved_run_completed_hooks_applied;
        self.run_completed_event_emitted = saved_run_completed_event_emitted;
        self.run_lifecycle_publication = saved_run_lifecycle_publication;
        self.run_result_assistant_message = saved_run_result_assistant_message;
        self.extraction_state = saved_extraction_state;
        self.pending_callback_async_ops = saved_pending_callback_async_ops;
        self.live_bridge_dispatch_admission = saved_dispatch_admission;
        self.live_bridge_tool_defs = saved_live_bridge_tool_defs;
        self.noncommitting_live_bridge_run = saved_noncommitting;
        self.tool_dispatch_context = saved_tool_dispatch_context;
        result
    }

    /// Run the agent with provider-facing prompt content derived from typed
    /// runtime appends, while persisting those appends according to their roles.
    ///
    /// `injected_context` carries host-attached ambient context for the direct
    /// (non-runtime) path: each entry materializes as a separate typed
    /// injected-context user-channel message immediately before the turn's
    /// user message. When `typed_turn_appends` is non-empty the runtime
    /// authored the admitted transcript appends for this turn (injected context
    /// arrives as `InjectedContext`-role appends), so passing both is a
    /// caller error — exactly one lowering owner per mode. Core adds resolved
    /// per-turn skill context to either mode before committing the transcript.
    pub async fn run_with_events_and_typed_turn_appends(
        &mut self,
        user_input: ContentInput,
        typed_turn_appends: Vec<ConversationAppend>,
        injected_context: Vec<ContentInput>,
        transcript_identity: Option<TranscriptMessageIdentity>,
        event_tx: mpsc::Sender<AgentEvent>,
    ) -> Result<RunResult, AgentError> {
        self.run_with_events_and_work_authorization(
            user_input,
            typed_turn_appends,
            injected_context,
            transcript_identity,
            event_tx,
            None,
        )
        .await
    }

    /// Run with the exact native owner's process-local work context.
    ///
    /// This always replaces the prior context, including when `None` is
    /// supplied, and clears it on completion or future cancellation. It does
    /// not infer input coordinates or authenticate a supplied association.
    pub async fn run_with_events_and_work_authorization(
        &mut self,
        user_input: ContentInput,
        typed_turn_appends: Vec<ConversationAppend>,
        injected_context: Vec<ContentInput>,
        transcript_identity: Option<TranscriptMessageIdentity>,
        event_tx: mpsc::Sender<AgentEvent>,
        work_authorization: Option<crate::WorkAuthorizationContext>,
    ) -> Result<RunResult, AgentError> {
        let scope = WorkAuthorizationRunScope::new(self, work_authorization);
        scope
            .agent
            .run_inner(
                user_input,
                typed_turn_appends,
                injected_context,
                transcript_identity,
                Some(event_tx),
            )
            .await
    }

    /// Deliver the fork seed recorded on this session when it was created
    /// as a fork child ([`crate::fork_notice::ForkSeed`]): the planned
    /// context of a prompt-context fork as one injected-context row, then the
    /// typed fork notice, computed against this child's own instruction keys
    /// and visible tools now. The seed is removed with the delivery, in the
    /// same session state the run commits.
    fn deliver_fork_seed(&mut self) -> Result<(), AgentError> {
        let Some(value) = self
            .session
            .metadata()
            .get(crate::fork_notice::SESSION_FORK_SEED_KEY)
            .cloned()
        else {
            return Ok(());
        };
        let child = self.session.id().clone();
        let seed: crate::fork_notice::ForkSeed = match serde_json::from_value(value) {
            Ok(seed) => seed,
            Err(error) => {
                // A seed this release cannot read (a corrupt record, or one a
                // later release wrote) must not stop the session: it is
                // dropped, and the child is told once, by a fork notice of
                // its own that carries nothing, that its fork context is
                // gone. The notice keeps every row the child holds copied
                // history, as the undelivered seed did, so no skill body
                // those rows loaded reaches the model.
                tracing::warn!(
                    session_id = %child,
                    %error,
                    "dropping a fork seed this release cannot read"
                );
                if !crate::fork_notice::holds_fork_notice_for(self.session.messages(), &child) {
                    self.session.push(Message::SystemNotice(
                        crate::types::SystemNoticeMessage::fork_boundary(
                            crate::fork_notice::ForkBoundaryNotice::for_unreadable_seed(child),
                        ),
                    ));
                }
                self.session
                    .remove_metadata(crate::fork_notice::SESSION_FORK_SEED_KEY);
                return Ok(());
            }
        };
        if !crate::fork_notice::holds_fork_notice_for(self.session.messages(), &child) {
            let child_instructions =
                crate::fork_notice::effective_instruction_keys(self.session.messages(), |origin| {
                    origin == &child
                });
            let child_tools = self.tool_scope.visible_tool_names().map_err(|error| {
                AgentError::InternalError(format!(
                    "the visible tools of fork child {child} are unreadable: {error}"
                ))
            })?;
            let notice = seed.notice(child, &child_instructions, &child_tools);
            if let Some(planned) = seed.planned_context {
                let row = self.stamp_user_message_identity(UserMessage::injected_context(planned));
                self.session.push(Message::User(row));
            }
            self.session.push(Message::SystemNotice(
                crate::types::SystemNoticeMessage::fork_boundary(notice),
            ));
        }
        self.session
            .remove_metadata(crate::fork_notice::SESSION_FORK_SEED_KEY);
        Ok(())
    }

    fn stamp_user_message_identity(&self, mut message: UserMessage) -> UserMessage {
        if let Some(identity) = self.active_transcript_identity.as_ref() {
            message.identity = identity.clone();
        }
        message
    }

    pub(super) fn stamp_assistant_message_identity(
        &self,
        mut message: BlockAssistantMessage,
        run_id: &crate::lifecycle::RunId,
        assistant_message_id: crate::types::AssistantMessageId,
    ) -> BlockAssistantMessage {
        message.identity = self
            .active_transcript_identity
            .clone()
            .unwrap_or_default()
            .with_run_id(run_id.clone());
        message.with_assistant_message_id(assistant_message_id)
    }

    /// Run the agent using the pending continuation boundary already in the session.
    ///
    /// This is useful when the session has been pre-populated with a continuation
    /// boundary (for example a deferred first-turn user message or staged callback
    /// tool results). Unlike `run()`, this method does NOT add a new user message;
    /// it runs directly from the session's current state.
    ///
    /// Returns `NoPendingBoundary` when generated pending-continuation
    /// authority does not admit the current transcript tail.
    pub async fn run_pending(&mut self) -> Result<RunResult, AgentError> {
        let scope = WorkAuthorizationRunScope::new(self, None);
        scope.agent.run_pending_inner(None).await
    }

    /// As [`Self::run_pending`], with a dispatch count. A callback continuation
    /// includes the previous segment only when that segment was counted too.
    pub async fn run_pending_counted(
        &mut self,
    ) -> Result<crate::CountedRunResult, crate::CountedRunFailure> {
        self.run_pending_counted_with_work_authorization(None).await
    }

    /// A counted callback or deferred boundary with its own work authorization;
    /// a previous segment's operation checks are never inherited.
    pub async fn run_pending_counted_with_work_authorization(
        &mut self,
        work_authorization: Option<crate::WorkAuthorizationContext>,
    ) -> Result<crate::CountedRunResult, crate::CountedRunFailure> {
        let mut scope = WorkAuthorizationRunScope::new(self, work_authorization);
        let counter = scope.start_counting(crate::lifecycle::RuntimeExecutionKind::ResumePending);
        let result = scope.agent.run_pending_inner(None).await;
        counter.finish(result)
    }

    /// Run the agent using the pending continuation boundary, with event streaming.
    ///
    /// Like `run_pending()`, but emits events to the provided channel.
    pub async fn run_pending_with_events(
        &mut self,
        event_tx: mpsc::Sender<AgentEvent>,
    ) -> Result<RunResult, AgentError> {
        self.run_pending_with_events_and_work_authorization(event_tx, None)
            .await
    }

    /// Continue an admitted callback/deferred boundary with its own context.
    /// A prior content turn's authorization is never used as a fallback.
    pub async fn run_pending_with_events_and_work_authorization(
        &mut self,
        event_tx: mpsc::Sender<AgentEvent>,
        work_authorization: Option<crate::WorkAuthorizationContext>,
    ) -> Result<RunResult, AgentError> {
        let scope = WorkAuthorizationRunScope::new(self, work_authorization);
        scope.agent.run_pending_inner(Some(event_tx)).await
    }

    /// Resume a durable run from its run cursor after a restart.
    ///
    /// The session layer calls this, in place of a content or pending run,
    /// for a session whose provisional tail recovery classified as a
    /// continuable run. The agent was built over that tail, which carries
    /// `cursor`; `receipt` is the tail's checkpoint receipt, from which the
    /// run's checkpoints chain. The run keeps its run id (the turn authority
    /// must have started the cursor's run), its bound inputs (the cursor's:
    /// inputs staged with [`Self::set_run_start_input_ids`] must be exactly
    /// those), its round index, counters, usage account and the turn horizon
    /// it had used.
    ///
    /// - At either tools-pending cursor the staged assistant message stands
    ///   in for the model response. A refusal recorded before dispatch
    ///   restores the original invalid-arguments error. The remaining
    ///   calls are considered for replay under their original call ids, with
    ///   the same dedupe keys, each through the full admission path (pre- and
    ///   post-tool hooks, visibility, review; no earlier approval is reused).
    ///   A call that admission refuses now answers outcome-uncertain with the
    ///   refusal, because it may have taken effect before the restart.
    ///   Delivery is at least once. Three kinds of call are answered as
    ///   interrupted, with an outcome-uncertain result, instead of running
    ///   again: a call whose process `interrupted_calls` shows may have run, a
    ///   call to one of Core's comms tools that sends to another agent, and a
    ///   call whose plan is Detached under a runner that cannot resume or
    ///   repeat it. A staged call whose arguments use a reserved key (an
    ///   object key that begins with `$serde_json::private::`) is answered
    ///   the same way, whatever its kind and whatever `interrupted_calls`
    ///   shows of its process, with the namespace named: it is not run
    ///   again, and the run that staged it may have run it.
    /// - At `AwaitingModel` the run makes its next model call. Asynchronous
    ///   operations the run was to wait for ended with the restart; it does
    ///   not wait for them, and the model is told so.
    ///
    /// No run-start hook runs and no `RunStarted` is published: the run
    /// started before the restart. `RunResumed` announces it instead, and its
    /// terminal follows as for any run. The tools of a resumed run see no
    /// current-turn content, as for a pending continuation.
    pub async fn resume_run(
        &mut self,
        cursor: crate::SessionRunCursor,
        receipt: crate::RunCheckpointReceipt,
        event_tx: Option<mpsc::Sender<AgentEvent>>,
        work_authorization: Option<crate::WorkAuthorizationContext>,
        interrupted_calls: Vec<crate::tool_process::InterruptedToolCall>,
    ) -> Result<RunResult, AgentError> {
        let scope = WorkAuthorizationRunScope::new(self, work_authorization);
        scope
            .agent
            .resume_run_inner(cursor, receipt, event_tx, interrupted_calls)
            .await
    }

    /// As [`Self::resume_run`]. A restart can lose an inference dispatch
    /// between transport entry and the next committed round, so the physical
    /// total for a cold-resumed run is unknown, not its post-restart count.
    pub async fn resume_run_counted(
        &mut self,
        cursor: crate::SessionRunCursor,
        receipt: crate::RunCheckpointReceipt,
        event_tx: Option<mpsc::Sender<AgentEvent>>,
        work_authorization: Option<crate::WorkAuthorizationContext>,
        interrupted_calls: Vec<crate::tool_process::InterruptedToolCall>,
    ) -> Result<crate::CountedRunResult, crate::CountedRunFailure> {
        let scope = WorkAuthorizationRunScope::new(self, work_authorization);
        let counter = crate::ModelRequestCounter::unobserved();
        scope.agent.run_model_request_counter = Some(counter.clone());
        let result = scope
            .agent
            .resume_run_inner(cursor, receipt, event_tx, interrupted_calls)
            .await;
        counter.finish(result)
    }

    fn push_transcript_append(&mut self, append: ConversationAppend) -> Result<(), AgentError> {
        if append.role != ConversationAppendRole::System && append.identity.is_some() {
            return Err(AgentError::ConfigError(
                "conversation append identity is valid only for role=system".to_string(),
            ));
        }
        match append.role {
            ConversationAppendRole::System => {
                let (source, idempotency_key) = append.identity.map_or((None, None), |identity| {
                    (identity.source, identity.idempotency_key)
                });
                self.session
                    .append_system_message_idempotent(
                        append.content.render_text(),
                        source,
                        idempotency_key,
                        crate::types::message_timestamp_now(),
                    )
                    .map_err(|error| AgentError::ConfigError(error.to_string()))?;
            }
            ConversationAppendRole::User => {
                let message = self.stamp_user_message_identity(
                    user_message_from_operator_renderable(append.content)?,
                );
                self.session.push(Message::User(message));
            }
            ConversationAppendRole::SystemNotice => {
                let mut notice = append.content.into_system_notice_message();
                if let Some(source) = append.runtime_source {
                    // Queued appends are written before run_loop caches its run.
                    // The runtime has already started this exact primitive in
                    // generated authority; neither caller metadata nor the
                    // predecessor's cached run may name this application.
                    let run_id = self
                        .started_primitive_run_from_authority()?
                        .ok_or_else(|| {
                            AgentError::InternalError(
                                "runtime notice source requires an already-started primitive"
                                    .to_string(),
                            )
                        })?;
                    notice.runtime_origin = Some(crate::types::RuntimeAppendOrigin {
                        session_id: self.session.id().clone(),
                        run_id,
                        input_id: source.input_id,
                        append_ordinal: source.append_ordinal,
                    });
                }
                self.session.push(Message::SystemNotice(notice));
            }
            ConversationAppendRole::InjectedContext => {
                let message = self.stamp_user_message_identity(
                    injected_context_message_from_operator_renderable(append.content)?,
                );
                self.session.push(Message::User(message));
            }
            ConversationAppendRole::Assistant | ConversationAppendRole::Tool => {
                return Err(AgentError::ConfigError(
                    "runtime transcript append role is not supported for turn start".to_string(),
                ));
            }
        }
        Ok(())
    }

    /// Core run implementation shared by `run()` and `run_with_events()`.
    ///
    /// Adds user_input as a user message, emits lifecycle events when `event_tx`
    /// is provided, and delegates to `run_loop`.
    async fn run_inner(
        &mut self,
        user_input: ContentInput,
        mut typed_turn_appends: Vec<ConversationAppend>,
        injected_context: Vec<ContentInput>,
        transcript_identity: Option<TranscriptMessageIdentity>,
        event_tx: Option<mpsc::Sender<AgentEvent>>,
    ) -> Result<RunResult, AgentError> {
        self.reset_runtime_terminal_failure_witness();
        if let Err(err) =
            self.require_runtime_execution_kind(crate::lifecycle::RuntimeExecutionKind::ContentTurn)
        {
            self.clear_runtime_execution_kind();
            return Err(err);
        }
        if let Err(err) = self.admit_mandatory_hook_topology() {
            self.clear_runtime_execution_kind();
            return Err(err);
        }
        if let Err(error) = self.prepare_compaction_ingress().await {
            self.clear_runtime_execution_kind();
            return Err(error);
        }
        let event_tx = event_tx.or_else(|| self.default_event_tx.clone());
        self.set_active_transcript_identity(transcript_identity);

        // Exactly one lowering owner per mode: when the runtime authored the
        // turn's typed appends, injected context must arrive as
        // `InjectedContext`-role appends — a separate direct-path carrier here
        // would double-append or silently drop. Fail closed instead.
        if !typed_turn_appends.is_empty() && !injected_context.is_empty() {
            self.clear_runtime_execution_kind();
            return Err(AgentError::ConfigError(
                "injected context must be lowered into typed turn appends when the runtime \
                 authors the turn transcript"
                    .to_string(),
            ));
        }

        // Reset state for new run (allows multi-turn on same agent).
        self.extraction_state.reset();
        self.terminal_error_detail = None;
        self.terminal_error_metadata = None;
        self.run_completed_hooks_applied = false;
        self.run_completed_event_emitted = false;
        self.run_lifecycle_publication.reset();
        self.run_result_assistant_message = None;
        self.clear_staged_model_routing_handoff();

        // Apply canonical per-turn skill references staged by the surface.
        // Resolved activations travel as typed `SkillContext` blocks prepended
        // to the turn input, preserving activation provenance in the durable
        // transcript instead of folding skill bodies into operator text.
        let skill_blocks = match self.resolve_pending_skill_context(event_tx.as_ref()).await {
            Ok(blocks) => blocks,
            Err(err) => {
                self.handle_run_failure(&err, event_tx.as_ref()).await;
                self.clear_runtime_execution_kind();
                return Err(err);
            }
        };
        // Product guidance that is due at this fresh run start travels the
        // same way, at the head of the input: one typed `SkillContext` block
        // per guidance. It is the product's own (the build matched it to
        // the session), so a text that does not resolve never fails the
        // run; it is recorded as unavailable below.
        let (guidance_blocks, run_start_guidance) = self.resolve_due_guidance(&skill_blocks).await;
        let skill_blocks = if guidance_blocks.is_empty() {
            skill_blocks
        } else {
            let mut blocks = guidance_blocks;
            blocks.extend(skill_blocks);
            blocks
        };
        if !typed_turn_appends.is_empty()
            && let Err(err) =
                lower_skill_context_into_turn_appends(&mut typed_turn_appends, skill_blocks.clone())
        {
            self.handle_run_failure(&err, event_tx.as_ref()).await;
            self.clear_runtime_execution_kind();
            return Err(err);
        }
        let user_input = if skill_blocks.is_empty() {
            user_input
        } else {
            let mut blocks = skill_blocks;
            match user_input {
                ContentInput::Text(text) if text.is_empty() => {}
                other => blocks.extend(other.into_blocks()),
            }
            ContentInput::Blocks(blocks)
        };

        // Hooks/events receive the typed run input; the external hook wire
        // envelope derives its text projection at serialization time only.
        let run_prompt_input = RunInput::from(user_input.clone());

        // Run-start hooks own the start veto. They must run — and be able to
        // deny — BEFORE we publish `RunStarted` or commit the user message to
        // the transcript. Otherwise observers see a `RunStarted` for a run that
        // immediately fails at run-start (a false-start window), and the denied
        // run leaves a stray user message in the session. On denial we emit a
        // terminal-failure event with no preceding `RunStarted`.
        if let Err(err) = self
            .run_started_hooks(&run_prompt_input, event_tx.as_ref())
            .await
        {
            self.handle_run_failure(&err, event_tx.as_ref()).await;
            self.clear_runtime_execution_kind();
            return Err(err);
        }

        // A fork child is given what its forking side recorded once, before
        // the first run's own input rows, whoever authored that run.
        if let Err(err) = self.deliver_fork_seed() {
            self.handle_run_failure(&err, event_tx.as_ref()).await;
            self.clear_runtime_execution_kind();
            return Err(err);
        }

        if typed_turn_appends.is_empty() {
            // Materialize host-attached injected context as separate typed
            // user-channel messages immediately BEFORE the turn's user
            // message, in delivery order. The typed slot the content arrived
            // in mints the transcript role — never free-form role strings.
            for entry in injected_context {
                let injected_message = if entry.has_non_text_content() {
                    crate::types::UserMessage::injected_context_with_blocks(entry.into_blocks())
                } else {
                    crate::types::UserMessage::injected_context(entry.text_content())
                };
                let injected_message = self.stamp_user_message_identity(injected_message);
                self.session.push(Message::User(injected_message));
            }
            // Add user message — preserve image blocks when present.
            let user_message = if user_input.has_non_text_content() {
                crate::types::UserMessage::with_blocks(user_input.into_blocks())
            } else {
                crate::types::UserMessage::text(user_input.text_content())
            };
            let user_message = self.stamp_user_message_identity(user_message);
            self.session.push(Message::User(user_message));
        } else {
            for append in typed_turn_appends {
                // Project the peer-ingestion observe fact BEFORE the append is
                // consumed: one PeerContentIngested event per incoming comms
                // block the transcript commit carries (queued peer deliveries).
                let ingested_events = crate::event::peer_content_ingested_events(&append.content);
                if let Err(err) = self.push_transcript_append(append) {
                    self.clear_runtime_execution_kind();
                    return Err(err);
                }
                for event in ingested_events {
                    let _ =
                        crate::event_tap::tap_emit(&self.event_tap, event_tx.as_ref(), event).await;
                }
            }
        }
        // The run's input is in the transcript, with the guidance blocks at
        // its head: the session's document authority records each guidance
        // as given, in the same session state the transcript row is saved
        // with.
        self.record_run_start_guidance(run_start_guidance, event_tx.as_ref())
            .await;

        let mut dispatch_metadata = self.turn_tool_dispatch_metadata.clone();
        if let Some(objective_id) = self
            .active_transcript_identity
            .as_ref()
            .and_then(|identity| identity.objective_id)
        {
            dispatch_metadata.insert(
                crate::agent::TOOL_DISPATCH_OBJECTIVE_ID_KEY.to_string(),
                serde_json::Value::String(objective_id.to_string()),
            );
        }
        self.tool_dispatch_context = crate::ToolDispatchContext::from_run_input(&run_prompt_input)
            .with_work_authorization(self.tool_dispatch_context.work_authorization().cloned())
            .with_turn_metadata(dispatch_metadata)
            .with_runtime_identity(
                self.session.id().clone(),
                self.active_transcript_identity
                    .as_ref()
                    .and_then(|identity| identity.interaction_id),
            )
            .with_requester(
                self.active_transcript_identity
                    .as_ref()
                    .and_then(|identity| identity.requester.clone()),
            );
        if let Some(admission) = self.live_bridge_dispatch_admission.clone() {
            self.tool_dispatch_context = self
                .tool_dispatch_context
                .clone()
                .with_live_bridge_admission(admission);
        }
        let loop_result = self
            .run_loop(Some(run_prompt_input), event_tx.clone(), None, None)
            .await;
        self.tool_dispatch_context = crate::ToolDispatchContext::default()
            .with_work_authorization(self.tool_dispatch_context.work_authorization().cloned());

        match loop_result {
            Ok(mut result) => {
                if !self.run_completed_hooks_applied
                    && let Err(err) = self
                        .run_completed_hooks(&mut result, event_tx.as_ref())
                        .await
                {
                    self.handle_run_failure(&err, event_tx.as_ref()).await;
                    let err = self.settle_compaction_after_run_error(err).await;
                    self.clear_runtime_execution_kind();
                    return Err(err);
                }
                if !self.run_completed_event_emitted {
                    self.emit_run_completed_event(&result, false, event_tx.as_ref())
                        .await;
                    self.run_completed_event_emitted = true;
                }
                if let Err(err) = self.sync_current_session_control_state() {
                    self.handle_run_failure(&err, event_tx.as_ref()).await;
                    let err = self.settle_compaction_after_run_error(err).await;
                    self.clear_runtime_execution_kind();
                    return Err(err);
                }
                self.clear_runtime_execution_kind();
                Ok(result)
            }
            Err(err) => {
                let err = self.record_terminal_failure_witness(err);
                self.handle_run_failure(&err, event_tx.as_ref()).await;
                let err = self.settle_compaction_after_run_error(err).await;
                self.clear_runtime_execution_kind();
                Err(err)
            }
        }
    }

    /// Core run-pending implementation shared by `run_pending()` and
    /// `run_pending_with_events()`.
    ///
    /// Uses the existing pending continuation boundary in the session (does NOT
    /// push a new user message). Emits lifecycle events when `event_tx` is
    /// provided. Also used by continuation paths after response injection or
    /// staged callback tool-result admission.
    pub(super) async fn run_pending_inner(
        &mut self,
        event_tx: Option<mpsc::Sender<AgentEvent>>,
    ) -> Result<RunResult, AgentError> {
        self.reset_runtime_terminal_failure_witness();
        if let Err(err) = self
            .require_runtime_execution_kind(crate::lifecycle::RuntimeExecutionKind::ResumePending)
        {
            self.clear_runtime_execution_kind();
            return Err(err);
        }
        if let Err(err) = self.admit_mandatory_hook_topology() {
            self.clear_runtime_execution_kind();
            return Err(err);
        }
        if let Err(error) = self.prepare_compaction_ingress().await {
            self.clear_runtime_execution_kind();
            return Err(error);
        }
        let event_tx = event_tx.or_else(|| self.default_event_tx.clone());

        let session_tail = observe_session_tail(self.session.messages());
        let pending_resolution = match resolve_pending_continuation(session_tail, 0) {
            Ok(resolution) => resolution,
            Err(error) => {
                self.clear_runtime_execution_kind();
                return Err(AgentError::InternalError(format!(
                    "generated pending-continuation authority rejected run_pending: {error}"
                )));
            }
        };
        let prompt = match pending_resolution.disposition {
            PendingContinuationDisposition::RunPending => {
                if let Some(terminal) = pending_resolution.public_terminal {
                    self.clear_runtime_execution_kind();
                    return Err(AgentError::InternalError(format!(
                        "generated pending-continuation authority emitted terminal {terminal:?} for runnable continuation"
                    )));
                }
                match run_input_from_admitted_pending_tail(self.session.messages(), session_tail) {
                    Ok(prompt) => prompt,
                    Err(error) => {
                        self.clear_runtime_execution_kind();
                        return Err(error);
                    }
                }
            }
            PendingContinuationDisposition::NoPendingBoundary => {
                self.clear_runtime_execution_kind();
                return if pending_resolution.public_terminal
                    == Some(PendingContinuationPublicTerminal::NoPendingBoundary)
                {
                    Err(AgentError::NoPendingBoundary)
                } else {
                    Err(AgentError::InternalError(
                        "generated pending-continuation authority omitted NoPendingBoundary terminal witness".to_string(),
                    ))
                };
            }
        };

        // Read the exact applied callback receipt before publishing its
        // post-tool effects. Fresh content runs never receive this marker.
        let deferred_callback = self
            .session
            .deferred_callback_continuation()
            .map_err(|error| {
                AgentError::InternalError(format!(
                    "failed to restore callback failure continuation: {error}"
                ))
            })?;
        let committed_images = self
            .session
            .apply_pending_callback_resume_effects()
            .map_err(|error| {
                AgentError::InternalError(format!(
                    "failed to apply callback-staged resume effects: {error}"
                ))
            })?;
        for (assistant_message_id, image) in committed_images {
            let event = AgentEvent::AssistantImageAppended {
                image,
                assistant_message_id,
            };
            crate::event_tap::tap_try_send(&self.event_tap, &event);
            if let Some(ref tx) = event_tx
                && tx.send(event).await.is_err()
            {
                tracing::warn!(
                    "agent event stream receiver dropped while publishing callback-staged image"
                );
                break;
            }
        }

        // Reset state for new run (allows multi-turn on same agent).
        self.extraction_state.reset();
        self.terminal_error_detail = None;
        self.terminal_error_metadata = None;
        self.run_completed_hooks_applied = false;
        self.run_completed_event_emitted = false;
        self.run_lifecycle_publication.reset();
        self.run_result_assistant_message = None;
        self.clear_staged_model_routing_handoff();

        // Run-start hooks own the start veto on the pending-continuation path
        // too: they must run — and be able to deny — BEFORE we publish
        // `RunStarted`, mirroring `run_inner`. Otherwise observers see a
        // `RunStarted` for a run that immediately fails at run-start (a
        // false-start window).
        if let Err(err) = self.run_started_hooks(&prompt, event_tx.as_ref()).await {
            self.handle_run_failure(&err, event_tx.as_ref()).await;
            self.clear_runtime_execution_kind();
            return Err(err);
        }

        let mut dispatch_metadata = self.turn_tool_dispatch_metadata.clone();
        if let Some(objective_id) = self
            .active_transcript_identity
            .as_ref()
            .and_then(|identity| identity.objective_id)
        {
            dispatch_metadata.insert(
                crate::agent::TOOL_DISPATCH_OBJECTIVE_ID_KEY.to_string(),
                serde_json::Value::String(objective_id.to_string()),
            );
        }
        self.tool_dispatch_context = crate::ToolDispatchContext::from_run_input(&prompt)
            .with_work_authorization(self.tool_dispatch_context.work_authorization().cloned())
            .with_turn_metadata(dispatch_metadata)
            .with_runtime_identity(
                self.session.id().clone(),
                self.active_transcript_identity
                    .as_ref()
                    .and_then(|identity| identity.interaction_id),
            )
            .with_requester(
                self.active_transcript_identity
                    .as_ref()
                    .and_then(|identity| identity.requester.clone()),
            );
        let loop_result = self
            .run_loop(Some(prompt), event_tx.clone(), deferred_callback, None)
            .await;
        self.tool_dispatch_context = crate::ToolDispatchContext::default()
            .with_work_authorization(self.tool_dispatch_context.work_authorization().cloned());

        match loop_result {
            Ok(mut result) => {
                if !self.run_completed_hooks_applied
                    && let Err(err) = self
                        .run_completed_hooks(&mut result, event_tx.as_ref())
                        .await
                {
                    self.handle_run_failure(&err, event_tx.as_ref()).await;
                    let err = self.settle_compaction_after_run_error(err).await;
                    self.clear_runtime_execution_kind();
                    return Err(err);
                }
                if !self.run_completed_event_emitted {
                    self.emit_run_completed_event(&result, false, event_tx.as_ref())
                        .await;
                    self.run_completed_event_emitted = true;
                }
                if let Err(err) = self.sync_current_session_control_state() {
                    self.handle_run_failure(&err, event_tx.as_ref()).await;
                    let err = self.settle_compaction_after_run_error(err).await;
                    self.clear_runtime_execution_kind();
                    return Err(err);
                }
                self.clear_runtime_execution_kind();
                Ok(result)
            }
            Err(err) => {
                let err = self.record_terminal_failure_witness(err);
                self.handle_run_failure(&err, event_tx.as_ref()).await;
                let err = self.settle_compaction_after_run_error(err).await;
                self.clear_runtime_execution_kind();
                Err(err)
            }
        }
    }

    async fn resume_run_inner(
        &mut self,
        cursor: crate::SessionRunCursor,
        receipt: crate::RunCheckpointReceipt,
        event_tx: Option<mpsc::Sender<AgentEvent>>,
        interrupted_calls: Vec<crate::tool_process::InterruptedToolCall>,
    ) -> Result<RunResult, AgentError> {
        self.reset_runtime_terminal_failure_witness();
        if let Err(err) = self.require_resumed_run_execution_kind() {
            self.clear_runtime_execution_kind();
            return Err(err);
        }
        if let Err(err) = self.check_resumed_run_inputs(&cursor) {
            self.clear_runtime_execution_kind();
            return Err(err);
        }
        if let Err(err) = self.admit_mandatory_hook_topology() {
            self.clear_runtime_execution_kind();
            return Err(err);
        }
        if let Err(error) = self.prepare_compaction_ingress().await {
            self.clear_runtime_execution_kind();
            return Err(error);
        }
        let event_tx = event_tx.or_else(|| self.default_event_tx.clone());

        // Reset state for new run (allows multi-turn on same agent).
        self.extraction_state.reset();
        self.terminal_error_detail = None;
        self.terminal_error_metadata = None;
        self.run_completed_hooks_applied = false;
        self.run_completed_event_emitted = false;
        self.run_lifecycle_publication.reset();
        self.run_result_assistant_message = None;
        self.clear_staged_model_routing_handoff();

        let mut dispatch_metadata = self.turn_tool_dispatch_metadata.clone();
        if let Some(objective_id) = self
            .active_transcript_identity
            .as_ref()
            .and_then(|identity| identity.objective_id)
        {
            dispatch_metadata.insert(
                crate::agent::TOOL_DISPATCH_OBJECTIVE_ID_KEY.to_string(),
                serde_json::Value::String(objective_id.to_string()),
            );
        }
        self.tool_dispatch_context = crate::ToolDispatchContext::default()
            .with_work_authorization(self.tool_dispatch_context.work_authorization().cloned())
            .with_turn_metadata(dispatch_metadata)
            .with_runtime_identity(
                self.session.id().clone(),
                self.active_transcript_identity
                    .as_ref()
                    .and_then(|identity| identity.interaction_id),
            )
            .with_requester(
                self.active_transcript_identity
                    .as_ref()
                    .and_then(|identity| identity.requester.clone()),
            );
        let resumed = super::state::ResumedRunStart {
            cursor,
            receipt,
            interrupted_calls,
        };
        let loop_result = self
            .run_loop(None, event_tx.clone(), None, Some(resumed))
            .await;
        self.tool_dispatch_context = crate::ToolDispatchContext::default()
            .with_work_authorization(self.tool_dispatch_context.work_authorization().cloned());

        match loop_result {
            Ok(mut result) => {
                if !self.run_completed_hooks_applied
                    && let Err(err) = self
                        .run_completed_hooks(&mut result, event_tx.as_ref())
                        .await
                {
                    self.handle_run_failure(&err, event_tx.as_ref()).await;
                    let err = self.settle_compaction_after_run_error(err).await;
                    self.clear_runtime_execution_kind();
                    return Err(err);
                }
                if !self.run_completed_event_emitted {
                    self.emit_run_completed_event(&result, false, event_tx.as_ref())
                        .await;
                    self.run_completed_event_emitted = true;
                }
                if let Err(err) = self.sync_current_session_control_state() {
                    self.handle_run_failure(&err, event_tx.as_ref()).await;
                    let err = self.settle_compaction_after_run_error(err).await;
                    self.clear_runtime_execution_kind();
                    return Err(err);
                }
                self.clear_runtime_execution_kind();
                Ok(result)
            }
            Err(err) => {
                let err = self.record_terminal_failure_witness(err);
                self.handle_run_failure(&err, event_tx.as_ref()).await;
                let err = self.settle_compaction_after_run_error(err).await;
                self.clear_runtime_execution_kind();
                Err(err)
            }
        }
    }

    /// A resumed run runs only as the runtime dispatched it. A runtime-stamped
    /// agent resumes only under `RuntimeExecutionKind::ResumeRun`, never under
    /// a content turn's or a pending continuation's execution kind, whose
    /// admission is not a resume's. An agent the runtime does not stamp (a
    /// direct embedding) resumes as its host calls it.
    fn require_resumed_run_execution_kind(&self) -> Result<(), AgentError> {
        self.require_runtime_execution_kind(crate::lifecycle::RuntimeExecutionKind::ResumeRun)
    }

    /// The inputs the session layer staged for a resumed run must be the
    /// cursor's bound inputs: a resumed run's batch is exactly the inputs
    /// bound to the run, and the cursor is their record. Staging none (a
    /// direct resume) leaves the cursor's.
    fn check_resumed_run_inputs(&self, cursor: &crate::SessionRunCursor) -> Result<(), AgentError> {
        // A staged batch enters the same id-keyed dispatch path as a
        // live response. Check it before run admission, even on a direct
        // resume with no staged input ids.
        if let Some(assistant_message) = cursor.resume_point.staged_message() {
            super::validate_tool_batch_identity(&assistant_message.blocks, &[]).map_err(
                |error| AgentError::InternalError(format!("invalid staged tool batch: {error}")),
            )?;
        }
        if self.run_start_input_ids.is_empty() {
            return Ok(());
        }
        let staged = self.run_start_input_ids.iter().collect::<HashSet<_>>();
        let bound = cursor.bound_input_ids.iter().collect::<HashSet<_>>();
        if staged != bound {
            return Err(AgentError::InternalError(format!(
                "a resumed run's dispatched inputs ({} staged) are not the {} inputs its cursor \
                 binds to run {}",
                staged.len(),
                bound.len(),
                cursor.run_id
            )));
        }
        Ok(())
    }

    /// Cancel a run after its execution future has been dropped.
    ///
    /// Discards the run's terminal event; surfaces that stream run events use
    /// [`Agent::cancel_dropped_run`] instead.
    pub fn cancel(&mut self) {
        let _ = self.cancel_dropped_run();
    }

    /// Cancel a run after its execution future has been dropped and return
    /// the run's canonical terminal event.
    ///
    /// A hard interrupt drops the run future before it reaches
    /// `handle_run_failure`, so a run that published `RunStarted` would end
    /// without a terminal. This returns `RunFailed` with the `cancelled` error
    /// class when the run's event stream saw the run start (or the run
    /// announces no start) and received no terminal; the caller publishes it
    /// on that stream after the events the dropped future had queued. The
    /// event tap is offered the same terminal under the same rule, on its own
    /// facts, so neither sink gets a second terminal.
    pub fn cancel_dropped_run(&mut self) -> Option<AgentEvent> {
        self.runtime_terminal_failure_witness = None;
        // The dropped run's last round commit keeps its cursor in the store;
        // the live session keeps none, so no later save of it commits one,
        // and a call the host dispatches next carries no round's key.
        self.session.clear_run_cursor();
        self.tool_dispatch_context.clear_round();
        if let Err(error) = self.observe_dropped_run_cancellation() {
            tracing::warn!(%error, "generated authority rejected dropped-run cancellation");
        }
        let terminal = self.dropped_run_terminal_event();
        // The execution stamp and run identity belong to the dropped run. The
        // cancel inputs read the turn phase through the stamp gate and the
        // terminal event carries the run identity, so both are cleared last.
        self.clear_runtime_execution_kind();
        let (event, owed) = terminal?;
        // Each sink gets the terminal it is still owed, and nothing more: the
        // tap may already hold a terminal the stream never received.
        if owed.tap {
            crate::event_tap::tap_try_send(&self.event_tap, &event);
            self.run_lifecycle_publication
                .mark_tapped(crate::agent::RunLifecycleEvent::Terminal);
        }
        owed.stream.then_some(event)
    }

    /// End the run-scoped tool grants of the run [`Self::cancel_dropped_run`]
    /// ended, through the build's grant gate, once. The cancel is
    /// synchronous and the gate's end is not, so the caller awaits this right
    /// after the cancel, as the session task does after a hard interrupt.
    /// Best effort, as at any run's end: a failure is logged, and the grants
    /// still admit no use of a later run, whose first use ends them. Without
    /// a cancelled run or a gate it ends nothing.
    pub async fn end_dropped_run_tool_grants(&mut self) {
        let Some(run_id) = self.dropped_run_tool_grants_owed.take() else {
            return;
        };
        let Some(gate) = self.tool_grant_gate.clone() else {
            return;
        };
        if let Err(refusal) = gate.end_run(&run_id).await {
            tracing::warn!(
                error = %refusal,
                "the dropped run's end could not end its run-scoped tool grants"
            );
        }
    }

    /// End a run whose execution future the host dropped to suspend it, for
    /// a stop that keeps the session's queued work (a host draining and
    /// requeueing, for a deploy) or for a store fence gap (the session
    /// checkpointer's writer stayed stopped through the run's dispatch wait,
    /// see [`crate::SessionCheckpointer::dispatch_fence_ready`]), and say
    /// where the suspended run stood; `None` when no run had started.
    ///
    /// [`crate::DroppedRunSuspension::Resumable`]: the run's last round
    /// commit, cursor included, stays its resume point. Unlike
    /// [`Self::cancel_dropped_run`] this realizes nothing: no terminal is
    /// published on the stream or the tap, nothing is applied to the turn
    /// authority (the runtime suspends the run in its own machine), and
    /// nothing is written. The agent's run state is cleared, the live session
    /// keeps no cursor and the dispatch context no round, and the session
    /// layer answers the turn with [`AgentError::RunSuspended`].
    ///
    /// The two other outcomes are not suspensions, and nothing of the run is
    /// cleared: the caller ends it with [`Self::cancel_dropped_run`], which
    /// publishes the run's terminal where it is still owed, as for every
    /// stop. [`crate::DroppedRunSuspension::PastFinalSave`]: the run's save
    /// without the cursor had landed, so its work is committed, nothing is
    /// left to resume, and its inputs must not run again.
    /// [`crate::DroppedRunSuspension::NotResumable`]: the run takes no round
    /// commits, so it has no resume point.
    pub fn suspend_dropped_run(&mut self) -> Option<crate::DroppedRunSuspension> {
        let run_id = self.runtime_started_run_id.clone();
        if let Some(run_id) = run_id.as_ref() {
            if !self.round_commits.commits_enabled() {
                return Some(crate::DroppedRunSuspension::NotResumable {
                    run_id: run_id.clone(),
                });
            }
            if self.round_commits.final_save_written() {
                return Some(crate::DroppedRunSuspension::PastFinalSave {
                    run_id: run_id.clone(),
                });
            }
        }
        self.runtime_terminal_failure_witness = None;
        self.session.clear_run_cursor();
        self.tool_dispatch_context.clear_round();
        self.clear_runtime_execution_kind();
        run_id.map(|run_id| crate::DroppedRunSuspension::Resumable { run_id })
    }

    fn dropped_run_terminal_event(&self) -> Option<(AgentEvent, crate::agent::OwedRunTerminal)> {
        self.runtime_started_run_id.as_ref()?;
        let owed = self.run_lifecycle_publication.owed_terminal();
        (owed.tap || owed.stream).then(|| (self.run_failed_event(&AgentError::Cancelled), owed))
    }

    fn observe_dropped_run_cancellation(&mut self) -> Result<(), AgentError> {
        use crate::turn_execution_authority::TurnExecutionInput;

        let snapshot = self
            .turn_state_handle
            .as_deref()
            .map(crate::handles::TurnStateHandle::snapshot);
        match snapshot.and_then(|s| s.active_run_id) {
            Some(run_id) => {
                self.apply_turn_input(TurnExecutionInput::CancelNow {
                    run_id: run_id.clone(),
                })?;
                // Exclusive Agent ownership is returned only after the run
                // future is gone. Report that observation to the turn owner,
                // then realize its terminal effect through the ordinary seam.
                let transition =
                    self.apply_turn_input(TurnExecutionInput::CancellationObserved { run_id })?;
                for effect in &transition.effects {
                    self.execute_turn_terminal_effect(effect)?;
                    self.owe_dropped_run_tool_grant_end(effect);
                }
            }
            None => {
                self.apply_turn_input(TurnExecutionInput::ForceCancelNoRun)?;
            }
        }
        Ok(())
    }

    /// Consume canonical pending `skill_references` staged by the surface and
    /// resolve them into typed [`ContentBlock::SkillContext`] blocks for the
    /// next user input.
    ///
    /// Per-turn skill activation is a typed operational effect, not operator
    /// text: a successful resolution emits the typed
    /// [`AgentEvent::SkillsResolved`] (carrying the canonical [`SkillKey`]s and
    /// injection byte count) AND yields typed skill-context blocks that the
    /// durable transcript preserves with their activation provenance — the
    /// rendered body is never folded into anonymous operator text. A failed
    /// resolution emits the typed [`AgentEvent::SkillResolutionFailed`]
    /// (carrying the typed `SkillKey` and typed
    /// [`SkillResolutionFailureReason`]) rather than being swallowed by a log
    /// line.
    ///
    /// Compatibility slash refs are handled at transport/resolver boundaries;
    /// core runtime no longer parses slash refs directly.
    ///
    /// [`SkillKey`]: crate::skills::SkillKey
    /// [`SkillResolutionFailureReason`]: crate::event::SkillResolutionFailureReason
    async fn resolve_pending_skill_context(
        &mut self,
        event_tx: Option<&mpsc::Sender<AgentEvent>>,
    ) -> Result<Vec<crate::types::ContentBlock>, AgentError> {
        let mut skill_blocks: Vec<crate::types::ContentBlock> = Vec::new();

        // Consume pending_skill_references (from wire format / API)
        if let Some(refs) = self.pending_skill_references.take()
            && !refs.is_empty()
        {
            let canonical_keys: Vec<crate::skills::SkillKey> = refs.into_iter().collect();
            // An explicit selection never silently downgrades to an ordinary
            // turn: without an engine it fails typed, before any provider call.
            let Some(engine) = self.skill_engine.clone() else {
                let skill_key = canonical_keys.first().cloned();
                let reason = crate::event::SkillResolutionFailureReason::NoSkillEngine {
                    requested: canonical_keys,
                };
                let _ = crate::event_tap::tap_emit(
                    &self.event_tap,
                    event_tx,
                    AgentEvent::SkillResolutionFailed {
                        skill_key: skill_key.clone(),
                        reason: reason.clone(),
                    },
                )
                .await;
                return Err(AgentError::SkillResolutionFailed {
                    skill_key,
                    reason: Box::new(reason),
                });
            };
            match engine.resolve_and_render(&canonical_keys).await {
                Ok(resolved) => {
                    // Typed activation effect: resolved skills are observable as
                    // a structured event carrying the canonical keys, distinct
                    // from any operator-typed text. The rendered bodies travel
                    // as typed skill-context blocks, not folded prompt text.
                    let mut injection_bytes = 0usize;
                    let mut activated_keys: Vec<crate::skills::SkillKey> =
                        Vec::with_capacity(resolved.len());
                    for skill in &resolved {
                        tracing::info!(
                            skill_key = %skill.key,
                            "Per-turn skill activation via skill_references"
                        );
                        injection_bytes = injection_bytes.saturating_add(skill.byte_size);
                        activated_keys.push(skill.key.clone());
                        skill_blocks.push(crate::types::ContentBlock::SkillContext {
                            skill_key: skill.key.clone(),
                            text: skill.rendered_body.clone(),
                        });
                    }
                    if !activated_keys.is_empty() {
                        let _ = crate::event_tap::tap_emit(
                            &self.event_tap,
                            event_tx,
                            AgentEvent::SkillsResolved {
                                skills: activated_keys,
                                injection_bytes,
                            },
                        )
                        .await;
                    }
                }
                Err(e) => {
                    // Fail-explicit: emit the typed resolution failure carrying
                    // the typed reason and the canonical key we attempted to
                    // resolve, instead of swallowing the signal in a log line.
                    let reason = crate::event::SkillResolutionFailureReason::from_skill_error(&e);
                    let skill_key = canonical_keys.first().cloned();
                    tracing::warn!(
                        error = %e,
                        "Failed to resolve source-pinned skill_references"
                    );
                    let _ = crate::event_tap::tap_emit(
                        &self.event_tap,
                        event_tx,
                        AgentEvent::SkillResolutionFailed {
                            skill_key: skill_key.clone(),
                            reason: reason.clone(),
                        },
                    )
                    .await;
                    return Err(AgentError::SkillResolutionFailed {
                        skill_key,
                        reason: Box::new(reason),
                    });
                }
            }
        }

        Ok(skill_blocks)
    }
}

impl Agent<dyn AgentLlmClient, dyn AgentToolDispatcher, dyn AgentSessionStore> {
    /// Prepare one concurrent noncommitting bridge execution from this exact
    /// live member without borrowing or mutating the ordinary Agent.
    ///
    /// Preparation consumes the generated model-computation permit before the
    /// caller may publish acceptance. The returned future owns only
    /// operation-local mutable state; provider/auth and dispatcher/policy
    /// identity remain shared with the durable member.
    pub fn prepare_live_bridge_noncommitting(
        &self,
        snapshot: Session,
        semantic_request: ContentInput,
        dispatch_admission: crate::LiveBridgeToolDispatchAdmission,
        run_permit: crate::LiveBridgeNoncommittingRunPermit,
        mut cancellation: tokio::sync::watch::Receiver<bool>,
    ) -> Result<LiveBridgePreparedOperation, AgentError> {
        if snapshot.id() != self.session.id() {
            return Err(AgentError::ConfigError(
                "live bridge snapshot does not belong to this durable member session".to_string(),
            ));
        }
        let expected_revision = snapshot
            .canonical_context_revision()
            .map_err(|error| AgentError::ConfigError(error.to_string()))?;
        let current_revision = self
            .session
            .canonical_context_revision()
            .map_err(|error| AgentError::ConfigError(error.to_string()))?;
        if expected_revision != current_revision {
            return Err(AgentError::ConfigError(
                "live bridge snapshot revision is no longer the durable member head".to_string(),
            ));
        }
        self.validate_noncommitting_live_bridge_policy()?;

        let frozen_tool_defs = self.tool_scope.visible_tools_result().map_err(|error| {
            AgentError::InternalError(format!(
                "live bridge could not capture the durable member's committed tool scope: {error}"
            ))
        })?;
        let isolated_client = self.client.fork_noncommitting_live_bridge()?;
        let isolated_turn_state_handle = self
            .turn_state_handle
            .as_ref()
            .ok_or_else(|| {
                AgentError::ConfigError(
                    "durable member has no turn-state authority from which to mint an isolated live bridge child"
                        .to_string(),
                )
            })?
            .isolated_live_bridge_child()
            .map_err(|error| AgentError::ConfigError(error.to_string()))?;

        run_permit.consume(
            dispatch_admission.operation_id(),
            snapshot.id(),
            &expected_revision,
        )?;

        let (cancel_after_boundary_tx, cancel_after_boundary_rx) =
            tokio::sync::mpsc::unbounded_channel();
        let post_commit_hooks = Arc::new(crate::hooks::PostCommitHookDispatcher::new(
            snapshot.id().clone(),
        ));
        let durable_row_floor = snapshot.messages().len();
        let mut operation_agent = Agent {
            config: self.config.clone(),
            client: isolated_client,
            tools: Arc::clone(&self.tools),
            tool_scope: self.tool_scope.clone(),
            tool_grant_gate: self.tool_grant_gate.clone(),
            dropped_run_tool_grants_owed: None,
            store: Arc::clone(&self.store),
            session: snapshot,
            budget: self.budget.fork_shared_accounting(),
            retry_policy: self.retry_policy.clone(),
            depth: self.depth,
            comms_runtime: None,
            hook_engine: None,
            hook_run_overrides: self.hook_run_overrides.clone(),
            admitted_hook_topology: crate::hooks::HookMandatoryTopology::none(),
            post_commit_hooks,
            compactor: None,
            tells_compaction_is_near: self.tells_compaction_is_near,
            // The child speaks for its parent, so it carries whether a
            // request of the parent has been answered.
            model_request_answered: self.model_request_answered,
            compaction_curator: None,
            last_input_tokens: self.last_input_tokens,
            run_usage_baseline: crate::types::Usage::default(),
            run_request_usage: Vec::new(),
            run_model_request_counter: None,
            run_reasoning_effort: None,
            run_usage_suspended_run: None,
            compaction_cadence: self.compaction_cadence.clone(),
            compaction_check: Default::default(),
            post_compaction_pressure_check: None,
            memory_store: None,
            compaction_commit_coordinator: None,
            compaction_transaction: None,
            in_flight_compaction_stage: None,
            skill_engine: self.skill_engine.clone(),
            pending_skill_references: None,
            product_guidance: Vec::new(),
            product_guidance_road: crate::GuidanceBuildRoad::SkillsUnavailable,
            event_tap: crate::event_tap::new_event_tap(),
            #[cfg(any(test, feature = "test-support"))]
            model_preparation_observer: None,
            #[cfg(any(test, feature = "test-support"))]
            round_commit_observer: None,
            transient_turn_context_state: crate::session::TransientTurnContextStateHandle::new(),
            default_event_tx: None,
            checkpointer: None,
            // An isolated operation agent runs on a disposable session
            // snapshot with no checkpointer, so it can neither be told to
            // stage a permanent routing handoff nor commit one.
            model_routing_handoff_staging: None,
            latest_run_checkpoint_receipt: None,
            round_commits: Default::default(),
            run_start_input_ids: Vec::new(),
            run_start_interrupted_calls: None,
            pending_resumed_round: None,
            pending_resumed_no_action: None,
            tool_application_observations: Default::default(),
            durable_row_floor,
            blob_store: self.blob_store.clone(),
            terminal_error_detail: None,
            terminal_error_metadata: None,
            fallback_resume_sign_in: None,
            run_completed_hooks_applied: false,
            run_completed_event_emitted: false,
            run_lifecycle_publication: crate::agent::RunLifecyclePublication::default(),
            run_result_assistant_message: None,
            silent_comms_intents: self.silent_comms_intents.clone(),
            ops_lifecycle: None,
            completion_feed: None,
            epoch_cursor_state: None,
            applied_cursor: self.applied_cursor,
            completion_enrichment: None,
            mob_authority_handle: self.mob_authority_handle.clone(),
            turn_state_handle: Some(isolated_turn_state_handle),
            model_routing_handle: None,
            sticky_model_fallback_commit_coordinator: None,
            pending_sticky_model_fallback_activation: None,
            pending_callback_async_ops: None,
            effective_model_registry: self.effective_model_registry.clone(),
            active_model_profile: self.active_model_profile.clone(),
            operator_instruction_lowering: self.operator_instruction_lowering,
            runtime_execution_kind_required: false,
            runtime_execution_kind: None,
            runtime_started_run_id: None,
            run_started_fresh: false,
            run_start_reserved_run_id: None,
            unconcluded_run_start_instructions: None,
            runtime_terminal_failure_witness: None,
            active_transcript_identity: None,
            active_turn_request_contexts: Vec::new(),
            active_turn_request_reasoning: None,
            external_tool_surface_handle: None,
            live_mcp_attachment: None,
            auth_lease_handle: None,
            auth_credential_identity: self.auth_credential_identity.clone(),
            mcp_server_lifecycle_handle: None,
            tool_call_outer_bound: self.tool_call_outer_bound.clone(),
            cancel_after_boundary_tx,
            cancel_after_boundary_rx,
            model_defaults_resolver: self.model_defaults_resolver.clone(),
            call_timeout_override: self.call_timeout_override.clone(),
            stream_inactivity_timeout_override: self.stream_inactivity_timeout_override.clone(),
            extraction_state: super::extraction::ExtractionState::default(),
            last_hidden_deferred_catalog_names: Default::default(),
            last_pending_catalog_sources: Default::default(),
            tool_dispatch_context: Default::default(),
            operation_review: self.operation_review.clone(),
            refusal_observer: self.refusal_observer.clone(),
            run_consent_attempts: Default::default(),
            live_bridge_dispatch_admission: Some(dispatch_admission),
            live_bridge_tool_defs: Some(frozen_tool_defs),
            noncommitting_live_bridge_run: true,
            turn_tool_dispatch_metadata: Default::default(),
            turn_tool_choice_plan: Vec::new(),
            turn_output_form_required: false,
            turn_answers_operator_prompt: false,
            tools_config: self.tools_config.clone(),
            // The operation agent borrows this agent's resources; it never
            // releases them.
            owned_releases: Vec::new(),
        };

        Ok(Box::pin(async move {
            let result = {
                let run = operation_agent.run(semantic_request);
                tokio::pin!(run);
                tokio::select! {
                    result = &mut run => result,
                    () = async {
                        loop {
                            if *cancellation.borrow() {
                                break;
                            }
                            if cancellation.changed().await.is_err() {
                                std::future::pending::<()>().await;
                            }
                        }
                    } => Err(AgentError::Cancelled),
                }
            };
            if matches!(result, Err(AgentError::Cancelled)) {
                operation_agent.cancel();
            }
            result
        }))
    }
}

#[cfg(test)]
#[allow(clippy::panic)]
mod typed_transcript_contract_tests {
    use super::*;

    #[test]
    fn user_role_accepts_only_operator_text_or_blocks() {
        assert!(
            user_message_from_operator_renderable(CoreRenderable::Text {
                text: "hello".to_string(),
            })
            .is_ok()
        );
        assert!(
            user_message_from_operator_renderable(CoreRenderable::Blocks {
                blocks: vec![crate::types::ContentBlock::Text {
                    text: "hello".to_string(),
                }],
            })
            .is_ok()
        );
    }

    #[test]
    fn user_role_rejects_runtime_authored_renderables() {
        for content in [
            CoreRenderable::SystemNotice {
                kind: crate::types::SystemNoticeKind::Comms,
                body: Some("runtime".to_string()),
                blocks: Vec::new(),
            },
            CoreRenderable::Json {
                value: serde_json::json!({"runtime": true}),
            },
            CoreRenderable::Reference {
                uri: "artifact://runtime".to_string(),
                label: Some("runtime".to_string()),
            },
        ] {
            let err = match user_message_from_operator_renderable(content) {
                Ok(message) => {
                    panic!("runtime renderable must not become user text: {message:?}")
                }
                Err(err) => err,
            };
            assert!(
                matches!(err, AgentError::ConfigError(ref message) if message.contains("role=user")),
                "unexpected error: {err:?}"
            );
        }
    }

    #[test]
    fn transient_turn_context_projects_at_request_tail_without_transcript_anchor() {
        let mut messages = vec![
            Message::SystemNotice(crate::types::SystemNoticeMessage::new(
                crate::types::SystemNoticeKind::Comms,
                "first peer delivery",
            )),
            Message::SystemNotice(crate::types::SystemNoticeMessage::new(
                crate::types::SystemNoticeKind::Comms,
                "second peer delivery",
            )),
        ];
        let contexts = ["caller facts", "first admitted steer"]
            .into_iter()
            .map(
                |text| match crate::lifecycle::run_primitive::TurnRequestContext::new(text) {
                    Ok(context) => context,
                    Err(error) => panic!("fixture context rejected: {error}"),
                },
            )
            .collect::<Vec<_>>();

        project_turn_request_context(&mut messages, &contexts, true);
        assert_eq!(messages.len(), 4);
        assert!(
            matches!(&messages[0], Message::SystemNotice(notice) if notice.body.as_deref() == Some("first peer delivery"))
        );
        assert!(
            matches!(&messages[1], Message::SystemNotice(notice) if notice.body.as_deref() == Some("second peer delivery"))
        );
        for (index, expected) in [(2, "caller facts"), (3, "first admitted steer")] {
            assert!(matches!(
                &messages[index],
                Message::User(user)
                    if user.transcript_role.is_injected_context()
                        && user.text_content() == expected
            ));
        }
    }

    #[test]
    fn extraction_projection_excludes_transient_turn_context() {
        let context = match crate::lifecycle::run_primitive::TurnRequestContext::new("large facts")
        {
            Ok(context) => context,
            Err(error) => panic!("fixture context rejected: {error}"),
        };
        let mut messages = vec![Message::User(UserMessage::text("extraction input"))];
        project_turn_request_context(&mut messages, std::slice::from_ref(&context), false);
        assert_eq!(messages.len(), 1);
        assert!(matches!(
            &messages[0],
            Message::User(user) if user.transcript_role.is_conversational()
        ));
    }
}

/// Gate tests for per-turn skill activation as a typed operational effect.
///
/// Row #65: a failing per-turn `skill_references` resolution must emit the
/// typed [`AgentEvent::SkillResolutionFailed`] carrying the typed `SkillKey`
/// and typed [`crate::event::SkillResolutionFailureReason`], not just a
/// `tracing::warn` log line (the old behavior swallowed the signal after
/// consuming the refs).
///
/// Row #84: a successful per-turn activation must produce a typed activation
/// record — the typed [`AgentEvent::SkillsResolved`] carrying the canonical
/// `SkillKey`s — distinct from any operator-typed text smuggled into the user
/// input.
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod skill_activation_effect_tests {
    use super::*;
    use crate::skills::{
        ResolvedSkill, SkillCollection, SkillDescriptor, SkillEngine, SkillError, SkillFilter,
        SkillKey, SkillName, SkillRuntime, SourceUuid,
    };
    use crate::types::{AssistantBlock, StopReason, ToolDef, Usage};
    use std::future::Future;
    use std::sync::atomic::{AtomicBool, Ordering};

    fn normalized_test_usage(client: &dyn AgentLlmClient, usage: Usage) -> Usage {
        crate::TurnUsage::host_declared(client.provider(), client.model(), usage).into_inner()
    }

    fn fixture_skill_key(name: &str) -> SkillKey {
        SkillKey::new(
            SourceUuid::parse("dc256086-0d2f-4f61-a307-320d4148107f")
                .expect("valid fixture source uuid"),
            SkillName::parse(name).expect("valid fixture skill name"),
        )
    }

    struct StaticLlmClient;

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl AgentLlmClient for StaticLlmClient {
        async fn stream_response(
            &self,
            _messages: &[Message],
            _tools: &[Arc<ToolDef>],
            _max_tokens: u32,
            _temperature: Option<f32>,
            _provider_params: Option<&crate::lifecycle::run_primitive::ProviderParamsOverride>,
        ) -> Result<super::super::LlmStreamResult, AgentError> {
            Ok(super::super::LlmStreamResult::new(
                vec![AssistantBlock::Text {
                    text: "ok".to_string(),
                    meta: None,
                }],
                StopReason::EndTurn,
                normalized_test_usage(self, Usage::default()),
            ))
        }

        fn provider(&self) -> crate::provider::Provider {
            crate::provider::Provider::Other
        }

        fn model(&self) -> &'static str {
            "mock-model"
        }
    }

    struct PendingLlmClient;

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl AgentLlmClient for PendingLlmClient {
        async fn stream_response(
            &self,
            _messages: &[Message],
            _tools: &[Arc<ToolDef>],
            _max_tokens: u32,
            _temperature: Option<f32>,
            _provider_params: Option<&crate::lifecycle::run_primitive::ProviderParamsOverride>,
        ) -> Result<super::super::LlmStreamResult, AgentError> {
            std::future::pending().await
        }

        fn provider(&self) -> crate::provider::Provider {
            crate::provider::Provider::Other
        }

        fn model(&self) -> &'static str {
            "pending-mock-model"
        }
    }

    struct ProjectionRejectingLlmClient {
        called: Arc<AtomicBool>,
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl AgentLlmClient for ProjectionRejectingLlmClient {
        async fn stream_response(
            &self,
            _messages: &[Message],
            _tools: &[Arc<ToolDef>],
            _max_tokens: u32,
            _temperature: Option<f32>,
            _provider_params: Option<&crate::lifecycle::run_primitive::ProviderParamsOverride>,
        ) -> Result<super::super::LlmStreamResult, AgentError> {
            self.called.store(true, Ordering::SeqCst);
            Err(AgentError::llm(
                "anthropic",
                crate::error::LlmFailureReason::ProviderError(
                    crate::error::LlmProviderError::non_retryable(
                        crate::error::LlmProviderErrorKind::InvalidRequest,
                        serde_json::json!({"message": "unrepresentable ordered transcript"}),
                    ),
                ),
                "provider request projection rejected the ordered transcript",
            ))
        }

        fn provider(&self) -> crate::provider::Provider {
            crate::provider::Provider::Anthropic
        }

        fn model(&self) -> &'static str {
            "shape-limited-model"
        }
    }

    struct NoTools;

    struct AllowBridgeDispatch;

    #[async_trait]
    impl crate::ToolDispatchAdmission for AllowBridgeDispatch {
        async fn await_dispatch_admission(
            &self,
            _call: crate::ToolCallView<'_>,
            _context: Option<&crate::ToolDispatchContext>,
            _effect_kind: crate::LiveBridgeEffectKind,
        ) -> Result<(), ToolError> {
            Ok(())
        }
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl AgentToolDispatcher for NoTools {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            Arc::new([])
        }

        async fn dispatch(
            &self,
            call: crate::types::ToolCallView<'_>,
        ) -> Result<crate::ops::ToolDispatchOutcome, ToolError> {
            Err(ToolError::NotFound {
                name: call.name.into(),
            })
        }
    }

    struct NoopStore;

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl AgentSessionStore for NoopStore {
        async fn save(&self, _session: &crate::session::Session) -> Result<(), AgentError> {
            Ok(())
        }

        async fn load(&self, _id: &str) -> Result<Option<crate::session::Session>, AgentError> {
            Ok(None)
        }
    }

    struct VisibilityReadFailingOwner;

    impl crate::tool_scope::ToolVisibilityOwner for VisibilityReadFailingOwner {
        fn visibility_state(
            &self,
        ) -> Result<crate::session::SessionToolVisibilityState, ToolScopeApplyError> {
            Err(ToolScopeApplyError::Owner {
                message: "visibility read fixture failed".to_string(),
            })
        }

        fn replace_visibility_state(
            &self,
            _visibility_state: crate::session::SessionToolVisibilityState,
        ) -> Result<(), ToolScopeApplyError> {
            Ok(())
        }

        fn stage_persistent_filter(
            &self,
            _filter: ToolFilter,
            _witnesses: std::collections::BTreeMap<
                crate::ToolName,
                crate::session::ToolVisibilityWitness,
            >,
        ) -> Result<ToolScopeRevision, ToolScopeStageError> {
            Err(ToolScopeStageError::Owner {
                message: "visibility read fixture failed".to_string(),
            })
        }

        fn stage_requested_deferred_names(
            &self,
            _names: std::collections::BTreeSet<crate::ToolName>,
        ) -> Result<ToolScopeRevision, ToolScopeStageError> {
            Err(ToolScopeStageError::Owner {
                message: "visibility read fixture failed".to_string(),
            })
        }

        fn request_deferred_tools(
            &self,
            _authorities: Vec<crate::session::DeferredToolLoadAuthority>,
        ) -> Result<ToolScopeRevision, ToolScopeStageError> {
            Err(ToolScopeStageError::Owner {
                message: "visibility read fixture failed".to_string(),
            })
        }

        fn boundary_applied(
            &self,
        ) -> Result<crate::session::SessionToolVisibilityState, ToolScopeApplyError> {
            Err(ToolScopeApplyError::Owner {
                message: "visibility read fixture failed".to_string(),
            })
        }
    }

    #[tokio::test]
    async fn generated_visibility_export_read_failure_fails_closed() {
        let owner: Arc<dyn crate::tool_scope::ToolVisibilityOwner> =
            Arc::new(VisibilityReadFailingOwner);
        let agent = AgentBuilder::new()
            .with_tool_visibility_owner(
                crate::tool_scope::generated_test_tool_visibility_owner_from(owner),
            )
            .build_standalone(
                Arc::new(StaticLlmClient),
                Arc::new(NoTools),
                Arc::new(NoopStore),
            )
            .await;

        let err = agent
            .session_with_control_state()
            .expect_err("generated owner read failures must not export partial visibility state");
        assert!(matches!(
            err,
            AgentControlStateError::ToolVisibilityAuthorization(ToolScopeApplyError::Owner { .. })
        ));
    }

    /// A `SkillEngine` whose `resolve_and_render` always fails with a typed
    /// `NotFound` error carrying the requested key.
    struct FailingSkillEngine;

    // Test mock mirrors the `SkillEngine` trait's `-> impl Future + Send`
    // method shapes verbatim; the manual-future form keeps the mock aligned
    // with the trait signatures it implements.
    #[allow(clippy::manual_async_fn)]
    impl SkillEngine for FailingSkillEngine {
        fn inventory_section(&self) -> impl Future<Output = Result<String, SkillError>> + Send {
            async move { Ok(String::new()) }
        }

        fn resolve_and_render(
            &self,
            keys: &[SkillKey],
        ) -> impl Future<Output = Result<Vec<ResolvedSkill>, SkillError>> + Send {
            let missing = keys
                .first()
                .cloned()
                .unwrap_or_else(|| fixture_skill_key("unknown"));
            async move { Err(SkillError::NotFound { key: missing }) }
        }

        fn collections(
            &self,
        ) -> impl Future<Output = Result<Vec<SkillCollection>, SkillError>> + Send {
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
        ) -> impl Future<Output = Result<Vec<crate::skills::SkillQuarantineDiagnostic>, SkillError>> + Send
        {
            async move { Ok(Vec::new()) }
        }

        fn health_snapshot(
            &self,
        ) -> impl Future<Output = Result<crate::skills::SourceHealthSnapshot, SkillError>> + Send
        {
            async move { Ok(crate::skills::SourceHealthSnapshot::default()) }
        }

        fn list_artifacts(
            &self,
            key: &SkillKey,
        ) -> impl Future<Output = Result<Vec<crate::skills::SkillArtifact>, SkillError>> + Send
        {
            let missing = key.clone();
            async move { Err(SkillError::NotFound { key: missing }) }
        }

        fn read_artifact(
            &self,
            key: &SkillKey,
            _artifact_path: &str,
        ) -> impl Future<Output = Result<crate::skills::SkillArtifactContent, SkillError>> + Send
        {
            let missing = key.clone();
            async move { Err(SkillError::NotFound { key: missing }) }
        }

        fn invoke_function(
            &self,
            key: &SkillKey,
            _function_name: &crate::skills::SkillFunctionName,
            _arguments: crate::event::ToolCallArguments,
        ) -> impl Future<Output = Result<crate::skills::SkillFunctionOutput, SkillError>> + Send
        {
            let missing = key.clone();
            async move { Err(SkillError::NotFound { key: missing }) }
        }
    }

    /// A `SkillEngine` whose `resolve_and_render` always succeeds, returning a
    /// single rendered skill keyed by the first requested key.
    struct SucceedingSkillEngine;

    // Test mock mirrors the `SkillEngine` trait's `-> impl Future + Send`
    // method shapes verbatim (see `FailingSkillEngine` above).
    #[allow(clippy::manual_async_fn)]
    impl SkillEngine for SucceedingSkillEngine {
        fn inventory_section(&self) -> impl Future<Output = Result<String, SkillError>> + Send {
            async move { Ok(String::new()) }
        }

        fn resolve_and_render(
            &self,
            keys: &[SkillKey],
        ) -> impl Future<Output = Result<Vec<ResolvedSkill>, SkillError>> + Send {
            let key = keys
                .first()
                .cloned()
                .unwrap_or_else(|| fixture_skill_key("email-extractor"));
            async move {
                Ok(vec![ResolvedSkill {
                    key,
                    name: "email-extractor".into(),
                    rendered_body: "<skill>injected canonical skill</skill>".to_string(),
                    byte_size: 34,
                }])
            }
        }

        fn collections(
            &self,
        ) -> impl Future<Output = Result<Vec<SkillCollection>, SkillError>> + Send {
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
        ) -> impl Future<Output = Result<Vec<crate::skills::SkillQuarantineDiagnostic>, SkillError>> + Send
        {
            async move { Ok(Vec::new()) }
        }

        fn health_snapshot(
            &self,
        ) -> impl Future<Output = Result<crate::skills::SourceHealthSnapshot, SkillError>> + Send
        {
            async move { Ok(crate::skills::SourceHealthSnapshot::default()) }
        }

        fn list_artifacts(
            &self,
            key: &SkillKey,
        ) -> impl Future<Output = Result<Vec<crate::skills::SkillArtifact>, SkillError>> + Send
        {
            let missing = key.clone();
            async move { Err(SkillError::NotFound { key: missing }) }
        }

        fn read_artifact(
            &self,
            key: &SkillKey,
            _artifact_path: &str,
        ) -> impl Future<Output = Result<crate::skills::SkillArtifactContent, SkillError>> + Send
        {
            let missing = key.clone();
            async move { Err(SkillError::NotFound { key: missing }) }
        }

        fn invoke_function(
            &self,
            key: &SkillKey,
            _function_name: &crate::skills::SkillFunctionName,
            _arguments: crate::event::ToolCallArguments,
        ) -> impl Future<Output = Result<crate::skills::SkillFunctionOutput, SkillError>> + Send
        {
            let missing = key.clone();
            async move { Err(SkillError::NotFound { key: missing }) }
        }
    }

    #[cfg(feature = "workspace-tests")]
    async fn build_agent_with_engine<E: SkillEngine + 'static>(
        engine: E,
    ) -> Agent<StaticLlmClient, NoTools, NoopStore> {
        let skill_runtime = Arc::new(SkillRuntime::new(Arc::new(engine)));
        with_test_turn_state_handle(AgentBuilder::new())
            .with_skill_engine(skill_runtime)
            .build_standalone(
                Arc::new(StaticLlmClient),
                Arc::new(NoTools),
                Arc::new(NoopStore),
            )
            .await
    }

    fn skill_append(role: ConversationAppendRole, content: CoreRenderable) -> ConversationAppend {
        ConversationAppend {
            runtime_source: None,
            role,
            content,
            identity: None,
        }
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn runtime_skill_lowering_preserves_mixed_appends_and_media() {
        use crate::types::{ContentBlock, ImageData};

        let image = ContentBlock::Image {
            media_type: "image/png".into(),
            data: ImageData::Inline {
                data: "synthetic-image".into(),
            },
        };
        let mut system = skill_append(
            ConversationAppendRole::System,
            CoreRenderable::text("system"),
        );
        system.identity = Some(crate::types::SystemMessageIdentity {
            source: Some("host".into()),
            idempotency_key: Some("ordered-system".into()),
        });
        let mut appends = vec![
            system,
            skill_append(
                ConversationAppendRole::SystemNotice,
                CoreRenderable::SystemNotice {
                    kind: crate::types::SystemNoticeKind::Comms,
                    body: Some("peer context".into()),
                    blocks: vec![crate::types::SystemNoticeBlock::Comms {
                        kind: crate::types::CommsNoticeKind::Message,
                        direction: crate::types::SystemNoticeDirection::Incoming,
                        peer: Some(crate::types::SystemNoticePeer {
                            id: crate::comms::PeerId::new(),
                            display_name: Some("peer".into()),
                        }),
                        request_id: Some("peer-request".into()),
                        sender_taint: Some(crate::comms::SenderContentTaint::Tainted),
                        intent: None,
                        status: None,
                        summary: None,
                        payload: None,
                        content: vec![image.clone()],
                        delivery_id: None,
                        in_reply_to: None,
                    }],
                },
            ),
            skill_append(
                ConversationAppendRole::InjectedContext,
                CoreRenderable::Blocks {
                    blocks: vec![
                        ContentBlock::Text {
                            text: "ambient".into(),
                        },
                        image.clone(),
                    ],
                },
            ),
            skill_append(
                ConversationAppendRole::User,
                CoreRenderable::Blocks {
                    blocks: vec![
                        ContentBlock::Text {
                            text: "first".into(),
                        },
                        image,
                    ],
                },
            ),
            skill_append(
                ConversationAppendRole::System,
                CoreRenderable::text("later system"),
            ),
            skill_append(ConversationAppendRole::User, CoreRenderable::text("second")),
        ];
        let before = appends.clone();
        let skills = ["first-skill", "second-skill"].map(|name| ContentBlock::SkillContext {
            skill_key: fixture_skill_key(name),
            text: format!("full {name} body"),
        });
        lower_skill_context_into_turn_appends(&mut appends, skills.to_vec()).unwrap();
        assert_eq!(appends.len(), before.len());
        for index in [0, 1, 2, 4, 5] {
            assert_eq!(appends[index], before[index]);
        }
        let CoreRenderable::Blocks { blocks } = &appends[3].content else {
            panic!("user must retain typed blocks");
        };
        let CoreRenderable::Blocks { blocks: original } = &before[3].content else {
            unreachable!();
        };
        assert_eq!(&blocks[..2], skills.as_slice());
        assert_eq!(&blocks[2..], original);
        assert_eq!(appends[3].role, before[3].role);
        assert_eq!(appends[3].identity, before[3].identity);
        let unchanged = appends.clone();
        lower_skill_context_into_turn_appends(&mut appends, Vec::new()).unwrap();
        assert_eq!(appends, unchanged, "no activation must be an exact no-op");

        let mut agent = build_agent_with_engine(SucceedingSkillEngine).await;
        let identity = TranscriptMessageIdentity {
            interaction_id: Some(crate::interaction::InteractionId(uuid::Uuid::from_u128(72))),
            ..Default::default()
        };
        let (tx, mut rx) = mpsc::channel(64);
        agent
            .run_with_events_and_typed_turn_appends(
                "first\nsecond".into(),
                appends,
                Vec::new(),
                Some(identity.clone()),
                tx,
            )
            .await
            .unwrap();
        let restored: Session =
            serde_json::from_value(serde_json::to_value(agent.session()).unwrap()).unwrap();
        let messages = restored.messages();
        assert_eq!(messages.len(), 7);
        assert!(
            matches!(&messages[0], Message::System(message) if message.identity == before[0].identity)
        );
        let expected_notice = before[1].content.clone().into_system_notice_message();
        assert!(matches!(&messages[1], Message::SystemNotice(message)
            if message.kind == expected_notice.kind
                && message.body == expected_notice.body
                && message.blocks == expected_notice.blocks));
        for index in [2, 3, 5] {
            let Message::User(user) = &messages[index] else {
                panic!("runtime-authored user role lost");
            };
            assert_eq!(user.identity, identity);
            let expected = if index == 2 {
                injected_context_message_from_operator_renderable(unchanged[index].content.clone())
                    .unwrap()
            } else {
                user_message_from_operator_renderable(unchanged[index].content.clone()).unwrap()
            };
            assert_eq!(user.content, expected.content);
            assert_eq!(user.transcript_role, expected.transcript_role);
        }
        assert!(
            matches!(&messages[4], Message::System(message) if message.content == "later system")
        );
        let mut peer_events = 0;
        while let Ok(event) = rx.try_recv() {
            if matches!(event, AgentEvent::PeerContentIngested { .. }) {
                peer_events += 1;
            }
        }
        assert_eq!(
            peer_events, 1,
            "skill enrichment must not duplicate peer ingestion"
        );
    }

    /// A notice-only runtime turn of a deferred session gets the staged
    /// create-time prompt as one User append after the leading InjectedContext
    /// rows (the session task's lowering). Skill context then enriches that
    /// staged row, the first User append, instead of a new trailing User row.
    #[test]
    fn skill_context_enriches_the_inserted_staged_row_not_a_trailing_user_row() {
        use crate::types::ContentBlock;

        let staged = "Remember the codeword ORBIT-7 for later.";
        let mut appends = vec![
            skill_append(
                ConversationAppendRole::InjectedContext,
                CoreRenderable::text("ambient"),
            ),
            skill_append(ConversationAppendRole::User, CoreRenderable::text(staged)),
            skill_append(
                ConversationAppendRole::SystemNotice,
                CoreRenderable::SystemNotice {
                    kind: crate::types::SystemNoticeKind::Generic,
                    body: Some("a peer said hello".into()),
                    blocks: Vec::new(),
                },
            ),
        ];
        let before = appends.clone();
        let skill = ContentBlock::SkillContext {
            skill_key: fixture_skill_key("staged-row-skill"),
            text: "full staged-row-skill body".into(),
        };
        lower_skill_context_into_turn_appends(&mut appends, vec![skill.clone()]).unwrap();
        assert_eq!(appends.len(), before.len(), "no trailing User row is added");
        assert_eq!(appends[0], before[0]);
        assert_eq!(appends[2], before[2]);
        assert_eq!(appends[1].role, ConversationAppendRole::User);
        assert_eq!(
            appends[1].content,
            CoreRenderable::Blocks {
                blocks: vec![
                    skill,
                    ContentBlock::Text {
                        text: staged.into()
                    }
                ],
            },
            "skills must land in the staged row, ahead of its text"
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn runtime_skill_activation_commits_once_with_identity_and_hook_input() {
        let mut agent = build_agent_with_engine(SucceedingSkillEngine).await;
        let key = fixture_skill_key("email-extractor");
        agent.pending_skill_references = Some(vec![key.clone()]);
        let identity = TranscriptMessageIdentity {
            interaction_id: Some(crate::interaction::InteractionId(uuid::Uuid::from_u128(71))),
            ..Default::default()
        };
        let (tx, mut rx) = mpsc::channel(64);
        agent
            .run_with_events_and_typed_turn_appends(
                "first\nsecond".into(),
                vec![
                    skill_append(
                        ConversationAppendRole::InjectedContext,
                        CoreRenderable::text("ambient"),
                    ),
                    skill_append(ConversationAppendRole::User, CoreRenderable::text("first")),
                    skill_append(ConversationAppendRole::User, CoreRenderable::text("second")),
                ],
                Vec::new(),
                Some(identity.clone()),
                tx,
            )
            .await
            .unwrap();
        let users: Vec<_> = agent
            .session()
            .messages()
            .iter()
            .filter_map(|message| {
                if let Message::User(user) = message {
                    Some(user)
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(users.len(), 3);
        assert_eq!(
            users[0].transcript_role,
            crate::types::TranscriptUserRole::InjectedContext
        );
        assert_eq!(users[0].text_content(), "ambient");
        assert_eq!(users[2].text_content(), "second");
        for user in &users {
            assert_eq!(user.identity, identity);
        }
        let crate::types::ContentBlock::SkillContext { skill_key, text } = &users[1].content[0]
        else {
            panic!("resolved context must be committed, not only emitted");
        };
        assert_eq!(skill_key, &key);
        assert_eq!(text, "<skill>injected canonical skill</skill>");
        assert_eq!(users[1].content.len(), 2);
        let mut started = 0;
        while let Ok(event) = rx.try_recv() {
            if let AgentEvent::RunStarted { input, .. } = event {
                started += 1;
                assert!(serde_json::to_string(&input).unwrap().contains(text));
            }
        }
        assert_eq!(started, 1);
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn standalone_skill_activation_keeps_typed_context() {
        let mut agent = build_agent_with_engine(SucceedingSkillEngine).await;
        let key = fixture_skill_key("email-extractor");
        agent.pending_skill_references = Some(vec![key.clone()]);
        let (tx, _rx) = mpsc::channel(64);
        agent
            .run_with_events("standalone prompt".into(), tx)
            .await
            .unwrap();
        let Message::User(user) = &agent.session().messages()[0] else {
            panic!("standalone user message");
        };
        assert_eq!(
            user.content,
            vec![
                crate::types::ContentBlock::SkillContext {
                    skill_key: key,
                    text: "<skill>injected canonical skill</skill>".into(),
                },
                crate::types::ContentBlock::Text {
                    text: "standalone prompt".into(),
                },
            ],
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn runtime_skill_activation_preserves_system_only_turns() {
        let mut agent = build_agent_with_engine(SucceedingSkillEngine).await;
        agent.pending_skill_references = Some(vec![fixture_skill_key("email-extractor")]);
        let (tx, _rx) = mpsc::channel(64);
        agent
            .run_with_events_and_typed_turn_appends(
                "system context".into(),
                vec![skill_append(
                    ConversationAppendRole::System,
                    CoreRenderable::text("system context"),
                )],
                Vec::new(),
                None,
                tx,
            )
            .await
            .unwrap();
        let messages = agent.session().messages();
        assert!(
            matches!(&messages[0], Message::System(system) if system.content == "system context")
        );
        assert!(
            matches!(&messages[1], Message::User(user) if matches!(&user.content[..],
            [crate::types::ContentBlock::SkillContext { .. }]))
        );
    }

    struct DenySkillTurn;

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl crate::HookEngine for DenySkillTurn {
        fn mandatory_topology(
            &self,
            _overrides: Option<&crate::config::HookRunOverrides>,
        ) -> Result<crate::hooks::HookMandatoryTopology, crate::hooks::HookEngineError> {
            Ok(crate::hooks::HookMandatoryTopology::none())
        }

        async fn execute(
            &self,
            invocation: crate::HookInvocation,
            _overrides: Option<&crate::HookRunOverrides>,
        ) -> Result<crate::HookExecutionReport, crate::HookEngineError> {
            Ok(crate::HookExecutionReport {
                started: Vec::new(),
                outcomes: Vec::new(),
                launch_refusals: Vec::new(),
                background_skips: Vec::new(),
                decision: (invocation.point == HookPoint::RunStarted).then(|| {
                    crate::HookDecision::deny(
                        crate::HookId::new("deny-skill-turn"),
                        crate::HookReasonCode::PolicyViolation,
                        "synthetic denial",
                        None,
                    )
                }),
            })
        }
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn runtime_skill_activation_hook_denial_commits_no_appends() {
        let mut agent = build_agent_with_engine(SucceedingSkillEngine).await;
        agent.hook_engine = Some(Arc::new(DenySkillTurn));
        agent.pending_skill_references = Some(vec![fixture_skill_key("email-extractor")]);
        let before = agent.session().messages().to_vec();
        let (tx, mut rx) = mpsc::channel(64);
        let result = agent
            .run_with_events_and_typed_turn_appends(
                "denied".into(),
                vec![
                    skill_append(
                        ConversationAppendRole::System,
                        CoreRenderable::text("uncommitted system"),
                    ),
                    skill_append(
                        ConversationAppendRole::InjectedContext,
                        CoreRenderable::text("uncommitted context"),
                    ),
                    skill_append(ConversationAppendRole::User, CoreRenderable::text("denied")),
                ],
                Vec::new(),
                None,
                tx,
            )
            .await;
        assert!(matches!(result, Err(AgentError::HookDenied { .. })));
        assert_eq!(agent.session().messages(), before);
        while let Ok(event) = rx.try_recv() {
            assert!(!matches!(event, AgentEvent::RunStarted { .. }));
        }
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn runtime_skill_activation_invalid_user_shape_fails_before_any_append() {
        let mut agent = build_agent_with_engine(SucceedingSkillEngine).await;
        agent.pending_skill_references = Some(vec![fixture_skill_key("email-extractor")]);
        let before = agent.session().messages().to_vec();
        let (tx, _rx) = mpsc::channel(64);
        let error = agent
            .run_with_events_and_typed_turn_appends(
                "invalid".into(),
                vec![
                    skill_append(
                        ConversationAppendRole::System,
                        CoreRenderable::text("uncommitted"),
                    ),
                    skill_append(
                        ConversationAppendRole::User,
                        CoreRenderable::Json {
                            value: serde_json::json!({"not": "operator"}),
                        },
                    ),
                ],
                Vec::new(),
                None,
                tx,
            )
            .await
            .unwrap_err();
        assert!(matches!(error, AgentError::ConfigError(_)));
        assert_eq!(agent.session().messages(), before);
    }

    #[cfg(feature = "workspace-tests")]
    fn with_test_turn_state_handle(builder: AgentBuilder) -> AgentBuilder {
        use crate::agent::test_turn_state_handle::TestTurnStateHandle;

        let mut session = crate::Session::new();
        session
            .set_build_state(crate::SessionBuildState::default())
            .expect("test session build state should serialize");
        builder
            .resume_session(session)
            .with_turn_state_handle(Arc::new(TestTurnStateHandle::new()))
            .with_runtime_execution_kind_for_test(
                crate::lifecycle::RuntimeExecutionKind::ContentTurn,
            )
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn external_dispatch_preserves_observation_infrastructure_and_settlement_companion() {
        struct ErrorTools(ToolError);

        #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
        #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
        impl AgentToolDispatcher for ErrorTools {
            fn tools(&self) -> Arc<[Arc<ToolDef>]> {
                Arc::from([Arc::new(ToolDef::new(
                    "probe",
                    "test",
                    serde_json::json!({"type":"object"}),
                ))])
            }

            async fn dispatch(
                &self,
                _call: crate::ToolCallView<'_>,
            ) -> Result<crate::ToolDispatchOutcome, ToolError> {
                Err(self.0.clone())
            }
        }

        let companion = crate::ops::ToolDispatchSettlementFailure {
            admission_source: crate::ops::ToolDispatchAdmissionSource::ContextGate,
            effect_kind: crate::LiveBridgeEffectKind::ToolDispatch,
            physical_outcome: crate::LiveBridgeEffectOutcome::Failed,
            failure_kind: crate::ToolDispatchTerminalErrorKind::ExecutionFailed,
        };
        for infrastructure in [true, false] {
            let primary = if infrastructure {
                ToolError::OperationObservationUnavailable
            } else {
                ToolError::AccessDenied {
                    name: "probe".into(),
                }
            };
            let expected = primary.with_settlement_failures(vec![companion.clone()]);
            let mut agent = with_test_turn_state_handle(AgentBuilder::new())
                .build_standalone(
                    Arc::new(StaticLlmClient),
                    Arc::new(ErrorTools(expected.clone())),
                    Arc::new(NoopStore),
                )
                .await;
            let result = agent
                .dispatch_external_tool_call_with_timeout_policy(
                    crate::ToolCall::new(
                        "call-probe".into(),
                        "probe".into(),
                        serde_json::json!({}),
                    ),
                    ToolDispatchTimeoutPolicy::Disabled,
                )
                .await;
            if infrastructure {
                let AgentError::Tool { error } =
                    result.expect_err("infrastructure must remain an engine error")
                else {
                    panic!("lost typed external infrastructure error");
                };
                assert_eq!(error, expected);
                assert_eq!(
                    error.settlement_failures().cloned().collect::<Vec<_>>(),
                    vec![companion.clone()]
                );
            } else {
                let outcome = result.expect("ordinary denial remains tool feedback");
                assert!(outcome.result.is_error);
                assert_eq!(outcome.result.tool_use_id, "call-probe");
                assert_eq!(outcome.result.settlement_failures, vec![companion.clone()]);
                assert_eq!(
                    outcome.terminal_cause().unwrap().kind(),
                    crate::ToolDispatchTerminalErrorKind::AccessDenied
                );
            }
        }
    }

    struct ObservationLlmClient {
        first: AtomicBool,
        final_entered: tokio::sync::Semaphore,
        final_release: tokio::sync::Semaphore,
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl AgentLlmClient for ObservationLlmClient {
        async fn stream_response(
            &self,
            messages: &[Message],
            _: &[Arc<ToolDef>],
            _: u32,
            _: Option<f32>,
            _: Option<&crate::lifecycle::run_primitive::ProviderParamsOverride>,
        ) -> Result<super::super::LlmStreamResult, AgentError> {
            let (blocks, reason) = if self.first.swap(false, Ordering::SeqCst) {
                (
                    vec![AssistantBlock::ToolUse {
                        id: "live-result".into(),
                        name: "show".into(),
                        args: serde_json::value::to_raw_value(&serde_json::json!({})).unwrap(),
                        meta: None,
                    }],
                    StopReason::ToolUse,
                )
            } else {
                let results: Vec<_> = messages
                    .iter()
                    .filter_map(|message| match message {
                        Message::ToolResults { results, .. } => Some(results),
                        _ => None,
                    })
                    .flatten()
                    .collect();
                assert_eq!(results.len(), 1);
                assert!(
                    !results[0].is_error,
                    "native tool was refused: {}",
                    results[0].text_content()
                );
                assert_eq!(results[0].text_content(), "text fallback");
                assert!(
                    results[0].host_metadata.is_empty(),
                    "host data cannot enter the model request"
                );
                self.final_entered.add_permits(1);
                self.final_release.acquire().await.unwrap().forget();
                (
                    vec![AssistantBlock::Text {
                        text: "done".into(),
                        meta: None,
                    }],
                    StopReason::EndTurn,
                )
            };
            Ok(super::super::LlmStreamResult::new(
                blocks,
                reason,
                normalized_test_usage(self, Usage::default()),
            ))
        }
        fn provider(&self) -> crate::provider::Provider {
            crate::provider::Provider::Other
        }
        fn model(&self) -> &'static str {
            "observation-mock"
        }
    }

    /// [`ObservationTools`] whose dispatch first spends `delay` of wall
    /// time on a blocking thread, as a starved host makes it slow.
    struct StarvedObservationTools {
        delay: std::time::Duration,
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl AgentToolDispatcher for StarvedObservationTools {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            ObservationTools.tools()
        }
        async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
            let delay = self.delay;
            tokio::task::spawn_blocking(move || std::thread::sleep(delay))
                .await
                .unwrap();
            ObservationTools.dispatch(call).await
        }
        async fn resolve_tool_application(
            &self,
            tool_name: &str,
            request: &crate::ToolApplicationRequest,
            host_metadata: &serde_json::Value,
            context: &crate::ToolDispatchContext,
        ) -> Result<crate::tool_application::ToolApplicationResolution, ToolError> {
            ObservationTools
                .resolve_tool_application(tool_name, request, host_metadata, context)
                .await
        }
    }

    struct ObservationTools;
    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl AgentToolDispatcher for ObservationTools {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            Arc::from([Arc::new(ToolDef::new(
                "show",
                "show a widget",
                serde_json::json!({"type":"object"}),
            ))])
        }
        async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
            let mut result = crate::ToolResult::new(call.id.into(), "text fallback".into(), false);
            result.host_metadata.insert(
                "test.app".into(),
                serde_json::json!({"private":"private-ui"}),
            );
            Ok(result.into())
        }
        async fn resolve_tool_application(
            &self,
            _: &str,
            _: &crate::ToolApplicationRequest,
            _: &serde_json::Value,
            _: &crate::ToolDispatchContext,
        ) -> Result<crate::tool_application::ToolApplicationResolution, ToolError> {
            Ok(crate::tool_application::ToolApplicationResolution::Value(
                serde_json::json!("observed"),
            ))
        }
    }

    /// On a paused clock, so the 5 s guard on the final request comes due
    /// only when the runtime idles with the run stuck, not because a loaded
    /// host is slow.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test(start_paused = true)]
    async fn application_observation_is_visible_while_final_model_is_pending_and_clears_on_exit() {
        for cancel in [false, true] {
            let client = Arc::new(ObservationLlmClient {
                first: AtomicBool::new(true),
                final_entered: tokio::sync::Semaphore::new(0),
                final_release: tokio::sync::Semaphore::new(0),
            });
            let mut agent = with_test_turn_state_handle(AgentBuilder::new())
                .build_standalone(
                    client.clone(),
                    Arc::new(ObservationTools),
                    Arc::new(NoopStore),
                )
                .await;
            let reader = agent.tool_application_observation_reader();
            agent.publish_idle_tool_application_observations();
            assert_eq!(reader.idle_snapshot(), Some(Vec::new()));
            let (events_tx, mut events_rx) = tokio::sync::mpsc::channel(100);
            let mut run = Box::pin(agent.run_with_events("show a widget".into(), events_tx));
            tokio::select! {
                _ = client.final_entered.acquire() => {}
                result = &mut run => panic!("run ended before final request: {result:?}"),
                () = tokio::time::sleep(std::time::Duration::from_secs(5)) => panic!("final request did not enter"),
            }
            let (_, observations) = reader.snapshot().expect("native active observation");
            assert_eq!(observations.len(), 1);
            assert_eq!(observations[0].tool_call_id, "live-result");
            assert_eq!(observations[0].tool_name, "show");
            assert_eq!(
                observations[0].host_metadata["test.app"]["private"],
                "private-ui"
            );
            assert!(reader.idle_snapshot().is_none());
            while let Ok(event) = events_rx.try_recv() {
                assert!(
                    !serde_json::to_string(&event)
                        .unwrap()
                        .contains("private-ui")
                );
            }
            if cancel {
                drop(run);
            } else {
                client.final_release.add_permits(1);
                run.await.expect("completed native run");
            }
            assert!(reader.snapshot().is_none());
            assert!(
                reader.idle_snapshot().is_none(),
                "idle publication must be explicit after run settlement"
            );
            agent.publish_idle_tool_application_observations();
            assert_eq!(reader.idle_snapshot().map(|rows| rows.len()), Some(1));
        }
    }

    /// On a paused clock, so the 5 s guard on the bridge comes due only when
    /// the runtime idles with the bridge stuck, not because a loaded host is
    /// slow: the paused clock does not advance while the bridge's slow tool
    /// dispatch runs on its blocking thread.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test(start_paused = true)]
    async fn app_executor_never_accepts_disposable_live_bridge_results() {
        let client = Arc::new(ObservationLlmClient {
            first: AtomicBool::new(true),
            final_entered: tokio::sync::Semaphore::new(0),
            final_release: tokio::sync::Semaphore::new(0),
        });
        let mut agent = with_test_turn_state_handle(AgentBuilder::new())
            .build_standalone(
                client.clone(),
                // The bridge's tool dispatch is slow, as on a starved host.
                Arc::new(StarvedObservationTools {
                    delay: std::time::Duration::from_millis(5500),
                }),
                Arc::new(NoopStore),
            )
            .await;
        let executor = agent.tool_application_executor();
        let snapshot = agent.session.clone();
        let session_id = snapshot.id().clone();
        let revision = snapshot.canonical_context_revision().unwrap();
        let (_cancel, cancel_rx) = tokio::sync::watch::channel(false);
        let mut operation = Box::pin(agent.run_live_bridge_noncommitting(
            snapshot,
            "temporary widget".into(),
            crate::LiveBridgeToolDispatchAdmission::__test_new(
                "isolated-widget",
                Arc::new(AllowBridgeDispatch),
            ),
            crate::LiveBridgeNoncommittingRunPermit::__test_new(
                "isolated-widget",
                session_id.clone(),
                revision,
            ),
            cancel_rx,
        ));
        tokio::select! {
            _ = client.final_entered.acquire() => {},
            result = &mut operation => panic!("bridge ended before tool result: {result:?}"),
            () = tokio::time::sleep(std::time::Duration::from_secs(5)) => panic!("bridge did not accept tool result"),
        }
        let request = crate::ToolApplicationRequest {
            tool_call_id: "live-result".into(),
            extension: "test.app".into(),
            operation: crate::ToolApplicationOperation::Resolve,
        };
        let control = crate::ToolApplicationControlRequest::from_trusted_ingress(
            session_id,
            request.clone(),
            Arc::new(AppTestIngress),
        )
        .unwrap();
        assert!(matches!(
            executor
                .execute(
                    request,
                    crate::ToolDispatchContext::default().with_tool_application_control(control)
                )
                .await
                .into_immediate_result(),
            Ok(Err(_))
        ));
        client.final_release.add_permits(1);
        operation.await.unwrap();
        assert!(
            agent.session.messages().is_empty(),
            "disposable tool result must not become canonical"
        );
    }

    struct AppTestIngress;
    impl crate::ToolApplicationIngress for AppTestIngress {
        fn revalidate(&self) -> Result<(), crate::OperationAuthorizationError> {
            Ok(())
        }
        fn as_any(&self) -> &(dyn std::any::Any + Send + Sync) {
            self
        }
    }

    struct AppTestTools {
        entered: Arc<AtomicBool>,
        effects: Vec<crate::ops::SessionEffect>,
        settlement_failures: Vec<crate::ops::ToolDispatchSettlementFailure>,
    }
    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl AgentToolDispatcher for AppTestTools {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            Arc::from([
                Arc::new(ToolDef::new(
                    "show",
                    "model source",
                    serde_json::json!({"type":"object"}),
                )),
                Arc::new(
                    ToolDef::new("action", "app action", serde_json::json!({"type":"object"}))
                        .with_audience(crate::ToolAudience::App),
                ),
            ])
        }
        async fn resolve_tool_application(
            &self,
            source: &str,
            _: &crate::ToolApplicationRequest,
            invocation: &serde_json::Value,
            _: &crate::ToolDispatchContext,
        ) -> Result<crate::tool_application::ToolApplicationResolution, ToolError> {
            assert_eq!(source, "show");
            assert_eq!(invocation, &serde_json::json!({"original":true}));
            Ok(crate::tool_application::ToolApplicationResolution::Call {
                name: "action".into(),
                binding: crate::tool_application::ToolApplicationBinding::new(
                    "test.app",
                    serde_json::json!({"bound":true}),
                ),
                project_result: |result| Ok(serde_json::json!({"text":result.text_content()})),
            })
        }
        async fn dispatch(&self, _: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
            panic!("app dispatch must retain its context")
        }
        async fn dispatch_with_context(
            &self,
            call: ToolCallView<'_>,
            context: &crate::ToolDispatchContext,
        ) -> Result<ToolDispatchOutcome, ToolError> {
            assert_eq!(call.name, "action");
            assert!(
                context.work_authorization().is_none(),
                "must not borrow previous run authority"
            );
            assert_eq!(context.application_binding().unwrap().extension, "test.app");
            assert!(context.tool_application_control().is_some());
            self.entered.store(true, Ordering::SeqCst);
            let mut result = crate::ToolResult::new(call.id.into(), "clicked".into(), false);
            result
                .host_metadata
                .insert("private".into(), serde_json::json!("private-app-result"));
            result.settlement_failures = self.settlement_failures.clone();
            Ok(ToolDispatchOutcome::new(
                result,
                Vec::new(),
                self.effects.clone(),
            ))
        }
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn app_action_uses_committed_invocation_and_fresh_context_separate_from_model_visibility()
    {
        let entered = Arc::new(AtomicBool::new(false));
        let mut agent = with_test_turn_state_handle(AgentBuilder::new())
            .build_standalone(
                Arc::new(StaticLlmClient),
                Arc::new(AppTestTools {
                    entered: entered.clone(),
                    effects: Vec::new(),
                    settlement_failures: Vec::new(),
                }),
                Arc::new(NoopStore),
            )
            .await;
        agent
            .session
            .push(Message::BlockAssistant(BlockAssistantMessage::new(
                vec![AssistantBlock::ToolUse {
                    id: "original".into(),
                    name: "show".into(),
                    args: serde_json::value::to_raw_value(&serde_json::json!({})).unwrap(),
                    meta: None,
                }],
                StopReason::ToolUse,
            )));
        let mut original = crate::ToolResult::new("original".into(), "text fallback".into(), false);
        original
            .host_metadata
            .insert("test.app".into(), serde_json::json!({"original":true}));
        agent.session.push(Message::ToolResults {
            results: vec![original],
            created_at: crate::types::message_timestamp_now(),
        });
        agent.tool_dispatch_context = crate::ToolDispatchContext::default()
            .with_work_authorization(Some(attachment_context()));
        let request = crate::ToolApplicationRequest {
            tool_call_id: "original".into(),
            extension: "test.app".into(),
            operation: crate::ToolApplicationOperation::CallTool {
                name: "raw-action".into(),
                arguments: serde_json::json!({}),
            },
        };
        let control = crate::ToolApplicationControlRequest::from_trusted_ingress(
            agent.session.id().clone(),
            request.clone(),
            Arc::new(AppTestIngress),
        )
        .unwrap();
        let context = crate::ToolDispatchContext::default().with_tool_application_control(control);
        let result = agent
            .tool_application(request.clone(), context.clone())
            .await
            .unwrap();
        assert_eq!(result, serde_json::json!({"text":"clicked"}));
        assert!(entered.load(Ordering::SeqCst));
        entered.store(false, Ordering::SeqCst);
        assert!(
            agent
                .tool_application(request.clone(), context)
                .await
                .is_err(),
            "direct Agent entry must consume the execution receipt once"
        );
        assert!(!entered.load(Ordering::SeqCst));
        let model = agent
            .dispatch_external_tool_call(crate::ToolCall::new(
                "model".into(),
                "action".into(),
                serde_json::json!({}),
            ))
            .await
            .unwrap();
        assert!(
            model.result.is_error,
            "app-only action must remain hidden from model callers"
        );
        assert!(!entered.load(Ordering::SeqCst));
        let mut forged = request;
        forged.tool_call_id = "unknown".into();
        let control = crate::ToolApplicationControlRequest::from_trusted_ingress(
            agent.session.id().clone(),
            forged.clone(),
            Arc::new(AppTestIngress),
        )
        .unwrap();
        assert!(
            agent
                .tool_application(
                    forged,
                    crate::ToolDispatchContext::default().with_tool_application_control(control)
                )
                .await
                .is_err()
        );
        assert!(!entered.load(Ordering::SeqCst));
    }

    /// An application's call whose arguments use a key the JSON layer
    /// reserves for itself is answered by an invalid-arguments tool error
    /// that names the reserved keys, wherever the key stands among the keys
    /// of its object: no hook is handed the arguments, and the tool is not
    /// entered. One warning is logged for the refusal, with the size of the
    /// arguments and nothing of them.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn an_application_call_with_a_reserved_key_in_its_arguments_is_answered_by_a_tool_error_naming_the_reserved_key()
     {
        /// Records the tool of every call a pre-tool hook is handed.
        struct RecordingPreToolHook {
            handed: Arc<std::sync::Mutex<Vec<String>>>,
        }
        #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
        #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
        impl crate::hooks::HookEngine for RecordingPreToolHook {
            fn mandatory_topology(
                &self,
                _overrides: Option<&crate::config::HookRunOverrides>,
            ) -> Result<crate::hooks::HookMandatoryTopology, crate::hooks::HookEngineError>
            {
                Ok(crate::hooks::HookMandatoryTopology::none())
            }

            async fn execute(
                &self,
                invocation: crate::hooks::HookInvocation,
                _overrides: Option<&crate::config::HookRunOverrides>,
            ) -> Result<crate::hooks::HookExecutionReport, crate::hooks::HookEngineError>
            {
                if invocation.point == crate::hooks::HookPoint::PreToolExecution
                    && let Some(call) = &invocation.tool_call
                {
                    self.handed.lock().unwrap().push(call.name.clone());
                }
                Ok(crate::hooks::HookExecutionReport::empty())
            }
        }

        let mut every_case_is_refused = true;
        let mut observed = Vec::new();
        for (case, arguments) in [
            (
                "the reserved key first among the keys of its object",
                serde_json::json!({"path": "x", "$serde_json::private::RawValue": "{}"}),
            ),
            (
                "the reserved key behind a key that sorts before it",
                serde_json::json!({"!path": "x", "$serde_json::private::RawValue": "{}"}),
            ),
        ] {
            let (warnings, _installed) =
                crate::agent::refusal_warning_capture::RefusalWarnings::install();
            let arguments_bytes = serde_json::to_string(&arguments).unwrap().len();
            let entered = Arc::new(AtomicBool::new(false));
            let handed = Arc::new(std::sync::Mutex::new(Vec::new()));
            let mut agent = with_test_turn_state_handle(AgentBuilder::new())
                .with_hook_engine(Arc::new(RecordingPreToolHook {
                    handed: Arc::clone(&handed),
                }))
                .build_standalone(
                    Arc::new(StaticLlmClient),
                    Arc::new(AppTestTools {
                        entered: entered.clone(),
                        effects: Vec::new(),
                        settlement_failures: Vec::new(),
                    }),
                    Arc::new(NoopStore),
                )
                .await;
            agent
                .session
                .push(Message::BlockAssistant(BlockAssistantMessage::new(
                    vec![AssistantBlock::ToolUse {
                        id: "original".into(),
                        name: "show".into(),
                        args: serde_json::value::to_raw_value(&serde_json::json!({})).unwrap(),
                        meta: None,
                    }],
                    StopReason::ToolUse,
                )));
            let mut original =
                crate::ToolResult::new("original".into(), "text fallback".into(), false);
            original
                .host_metadata
                .insert("test.app".into(), serde_json::json!({"original":true}));
            agent.session.push(Message::ToolResults {
                results: vec![original],
                created_at: crate::types::message_timestamp_now(),
            });
            let request = crate::ToolApplicationRequest {
                tool_call_id: "original".into(),
                extension: "test.app".into(),
                operation: crate::ToolApplicationOperation::CallTool {
                    name: "raw-action".into(),
                    arguments,
                },
            };
            let control = crate::ToolApplicationControlRequest::from_trusted_ingress(
                agent.session.id().clone(),
                request.clone(),
                Arc::new(AppTestIngress),
            )
            .unwrap();
            let result = agent
                .tool_application(
                    request,
                    crate::ToolDispatchContext::default().with_tool_application_control(control),
                )
                .await;
            let answer = match &result {
                Ok(value) => format!("answered {value}"),
                Err(error) => format!("refused: {error}"),
            };
            let names_the_reserved_keys_only = answer.contains("`$serde_json::private::`")
                && !answer.contains("RawValue")
                && !answer.contains("path");
            let refused_as_invalid_arguments = result
                .as_ref()
                .err()
                .and_then(crate::error::AgentError::tool_error_code)
                == Some("invalid_arguments");
            let was_entered = entered.load(Ordering::SeqCst);
            let handed = handed.lock().unwrap().clone();
            let logged = warnings.logged();
            let one_warning_with_the_size_only = matches!(
                logged.as_slice(),
                [warning] if warning.contains(&format!("arguments_bytes={arguments_bytes} "))
                    && warning.contains("reserved")
                    && !warning.contains("RawValue")
            );
            every_case_is_refused &= refused_as_invalid_arguments
                && names_the_reserved_keys_only
                && !was_entered
                && handed.is_empty()
                && one_warning_with_the_size_only;
            observed.push(format!(
                "{case}: {answer}; tool entered: {was_entered}; calls handed to a pre-tool hook: {handed:?}; warnings: {logged:?}"
            ));
        }
        assert!(
            every_case_is_refused,
            "each call is answered by an invalid-arguments tool error that names the reserved \
             keys only, before any hook and without entering the tool, and logs one warning \
             with the size of its arguments:\n{}",
            observed.join("\n")
        );
    }

    /// The application test dispatcher, whose action also declares that the
    /// agent takes no action, as the declaring tool's dispatch does.
    #[cfg(feature = "workspace-tests")]
    struct DeclaringAppTools(AppTestTools);
    #[cfg(feature = "workspace-tests")]
    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl AgentToolDispatcher for DeclaringAppTools {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            self.0.tools()
        }
        async fn resolve_tool_application(
            &self,
            source: &str,
            request: &crate::ToolApplicationRequest,
            invocation: &serde_json::Value,
            context: &crate::ToolDispatchContext,
        ) -> Result<crate::tool_application::ToolApplicationResolution, ToolError> {
            self.0
                .resolve_tool_application(source, request, invocation, context)
                .await
        }
        async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
            self.0.dispatch(call).await
        }
        async fn dispatch_with_context(
            &self,
            call: ToolCallView<'_>,
            context: &crate::ToolDispatchContext,
        ) -> Result<ToolDispatchOutcome, ToolError> {
            Ok(self
                .0
                .dispatch_with_context(call, context)
                .await?
                .with_no_action_declaration(crate::KnownNoActionReason::NothingToDo))
        }
    }

    /// An application's call runs in no round of a turn, so a declaration of
    /// no action it carries has no turn to end. The call is answered with
    /// the typed refusal, through the application's own projection, and the
    /// application call itself does not fail.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn a_declaration_in_an_application_call_is_refused_typed() {
        let entered = Arc::new(AtomicBool::new(false));
        let mut agent = with_test_turn_state_handle(AgentBuilder::new())
            .build_standalone(
                Arc::new(StaticLlmClient),
                Arc::new(DeclaringAppTools(AppTestTools {
                    entered: entered.clone(),
                    effects: Vec::new(),
                    settlement_failures: Vec::new(),
                })),
                Arc::new(NoopStore),
            )
            .await;
        agent
            .session
            .push(Message::BlockAssistant(BlockAssistantMessage::new(
                vec![AssistantBlock::ToolUse {
                    id: "original".into(),
                    name: "show".into(),
                    args: serde_json::value::to_raw_value(&serde_json::json!({})).unwrap(),
                    meta: None,
                }],
                StopReason::ToolUse,
            )));
        let mut original = crate::ToolResult::new("original".into(), "text fallback".into(), false);
        original
            .host_metadata
            .insert("test.app".into(), serde_json::json!({"original":true}));
        agent.session.push(Message::ToolResults {
            results: vec![original],
            created_at: crate::types::message_timestamp_now(),
        });
        let request = crate::ToolApplicationRequest {
            tool_call_id: "original".into(),
            extension: "test.app".into(),
            operation: crate::ToolApplicationOperation::CallTool {
                name: "raw-action".into(),
                arguments: serde_json::json!({}),
            },
        };
        let control = crate::ToolApplicationControlRequest::from_trusted_ingress(
            agent.session.id().clone(),
            request.clone(),
            Arc::new(AppTestIngress),
        )
        .unwrap();
        let context = crate::ToolDispatchContext::default().with_tool_application_control(control);
        let result = agent
            .tool_application(request, context)
            .await
            .expect("the application call is answered, not failed");
        assert!(entered.load(Ordering::SeqCst), "the action ran");
        let answer: serde_json::Value =
            serde_json::from_str(result["text"].as_str().expect("the projected text"))
                .expect("the answer is the typed refusal");
        assert_eq!(answer["declared"], "no_action");
        assert_eq!(answer["recorded"], false);
        assert_eq!(answer["refusal"], "no_turn_round");
        assert!(
            answer.get("turn").is_none(),
            "a refused declaration ends nothing: {answer}"
        );
    }

    /// An ingress that names `0` as the caller it authenticated.
    struct RequesterIngress(Option<crate::PrincipalRef>);
    impl crate::ToolApplicationIngress for RequesterIngress {
        fn revalidate(&self) -> Result<(), crate::OperationAuthorizationError> {
            Ok(())
        }
        fn requester(&self) -> Option<crate::PrincipalRef> {
            self.0.clone()
        }
        fn as_any(&self) -> &(dyn std::any::Any + Send + Sync) {
            self
        }
    }

    /// App tools that record the requester each app action's dispatch
    /// context names.
    struct RequesterAppTools {
        seen: Arc<std::sync::Mutex<Vec<Option<crate::types::TurnRequester>>>>,
    }
    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl AgentToolDispatcher for RequesterAppTools {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            Arc::from([
                Arc::new(ToolDef::new(
                    "show",
                    "model source",
                    serde_json::json!({"type":"object"}),
                )),
                Arc::new(
                    ToolDef::new("action", "app action", serde_json::json!({"type":"object"}))
                        .with_audience(crate::ToolAudience::App),
                ),
            ])
        }
        async fn resolve_tool_application(
            &self,
            _: &str,
            _: &crate::ToolApplicationRequest,
            _: &serde_json::Value,
            _: &crate::ToolDispatchContext,
        ) -> Result<crate::tool_application::ToolApplicationResolution, ToolError> {
            Ok(crate::tool_application::ToolApplicationResolution::Call {
                name: "action".into(),
                binding: crate::tool_application::ToolApplicationBinding::new(
                    "test.app",
                    serde_json::json!({"bound":true}),
                ),
                project_result: |result| Ok(serde_json::json!({"text":result.text_content()})),
            })
        }
        async fn dispatch(&self, _: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
            panic!("app dispatch must retain its context")
        }
        async fn dispatch_with_context(
            &self,
            call: ToolCallView<'_>,
            context: &crate::ToolDispatchContext,
        ) -> Result<ToolDispatchOutcome, ToolError> {
            self.seen
                .lock()
                .expect("requester log")
                .push(context.requester().cloned());
            Ok(crate::ToolResult::new(call.id.into(), "clicked".into(), false).into())
        }
    }

    fn app_person(subject: &str) -> crate::PrincipalRef {
        crate::PrincipalRef::in_domain(
            crate::PrincipalKind::Human,
            subject,
            crate::TrustDomainId::new("oidc-issuer:https://issuer.example").expect("trust domain"),
        )
        .expect("qualified person")
    }

    /// An app action runs for the requester its trusted ingress names, as a
    /// direct requester, never for the requester of the model run before it.
    /// An ingress that names none dispatches with none, and an ingress that
    /// names an unqualified principal is refused at submission.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn app_action_dispatch_carries_its_ingress_requester() {
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut agent = with_test_turn_state_handle(AgentBuilder::new())
            .build_standalone(
                Arc::new(StaticLlmClient),
                Arc::new(RequesterAppTools {
                    seen: Arc::clone(&seen),
                }),
                Arc::new(NoopStore),
            )
            .await;
        agent
            .session
            .push(Message::BlockAssistant(BlockAssistantMessage::new(
                vec![AssistantBlock::ToolUse {
                    id: "original".into(),
                    name: "show".into(),
                    args: serde_json::value::to_raw_value(&serde_json::json!({})).unwrap(),
                    meta: None,
                }],
                StopReason::ToolUse,
            )));
        let mut original = crate::ToolResult::new("original".into(), "text fallback".into(), false);
        original
            .host_metadata
            .insert("test.app".into(), serde_json::json!({"original":true}));
        agent.session.push(Message::ToolResults {
            results: vec![original],
            created_at: crate::types::message_timestamp_now(),
        });
        // The model run's own requester, which no app action borrows: the
        // agent holds it, and the context each action is handed carries it
        // too, as a host that clones its run's context would pass it.
        let model_run = || Some(crate::types::TurnRequester::direct(app_person("model-run")));
        agent.tool_dispatch_context =
            crate::ToolDispatchContext::default().with_requester(model_run());
        let request = crate::ToolApplicationRequest {
            tool_call_id: "original".into(),
            extension: "test.app".into(),
            operation: crate::ToolApplicationOperation::CallTool {
                name: "raw-action".into(),
                arguments: serde_json::json!({}),
            },
        };
        for (named, expected) in [
            (
                Some(app_person("alice")),
                Some(crate::types::TurnRequester::direct(app_person("alice"))),
            ),
            (None, None),
        ] {
            let control = crate::ToolApplicationControlRequest::from_trusted_ingress(
                agent.session.id().clone(),
                request.clone(),
                Arc::new(RequesterIngress(named)),
            )
            .expect("a current ingress submits");
            let result = agent
                .tool_application(
                    request.clone(),
                    crate::ToolDispatchContext::default()
                        .with_requester(model_run())
                        .with_tool_application_control(control),
                )
                .await
                .expect("the app action runs");
            assert_eq!(result, serde_json::json!({"text":"clicked"}));
            assert_eq!(
                seen.lock().expect("requester log").pop(),
                Some(expected.clone()),
                "the action's dispatch names its ingress's requester: {expected:?}"
            );
        }

        let unqualified =
            crate::PrincipalRef::new(crate::PrincipalKind::Human, "alice").expect("principal");
        assert!(
            matches!(
                crate::ToolApplicationControlRequest::from_trusted_ingress(
                    agent.session.id().clone(),
                    request,
                    Arc::new(RequesterIngress(Some(unqualified))),
                ),
                Err(crate::OperationAuthorizationError::Unavailable)
            ),
            "an ingress naming an unqualified requester is refused"
        );
    }

    struct AppActionHooks {
        deny: Option<HookPoint>,
        fail: Option<HookPoint>,
        revoke: Option<HookPoint>,
        live: Arc<AtomicBool>,
        seen: Arc<std::sync::Mutex<Vec<HookInvocation>>>,
        entered: Arc<AtomicBool>,
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl crate::HookEngine for AppActionHooks {
        fn mandatory_topology(
            &self,
            _overrides: Option<&crate::config::HookRunOverrides>,
        ) -> Result<crate::hooks::HookMandatoryTopology, crate::hooks::HookEngineError> {
            Ok(crate::hooks::HookMandatoryTopology::none())
        }

        async fn execute(
            &self,
            invocation: HookInvocation,
            overrides: Option<&crate::HookRunOverrides>,
        ) -> Result<crate::HookExecutionReport, crate::HookEngineError> {
            assert!(
                overrides.is_none(),
                "an old run cannot disable app guardrails"
            );
            assert!(invocation.run_id.is_none());
            assert!(invocation.turn_number.is_none());
            assert_eq!(
                self.entered.load(Ordering::SeqCst),
                invocation.point == HookPoint::PostToolExecution
            );
            assert!(
                !serde_json::to_string(&invocation)
                    .unwrap()
                    .contains("private-app-result")
            );
            if let Some(call) = &invocation.tool_call {
                assert_eq!(call.name, "action");
                assert!(call.tool_use_id.starts_with("app-"));
            }
            if let Some(result) = &invocation.tool_result {
                assert_eq!(result.name, "action");
                assert_eq!(result.text_projection(), "clicked");
            }
            self.seen.lock().unwrap().push(invocation.clone());
            if self.revoke == Some(invocation.point) {
                self.live.store(false, Ordering::SeqCst);
            }
            let hook_id = crate::HookId::new("app-guardrail");
            if self.fail == Some(invocation.point) {
                return Err(crate::HookEngineError::Timeout {
                    hook_id,
                    timeout_ms: 10,
                });
            }
            let mut report = crate::HookExecutionReport::empty();
            report.started.push(hook_id.clone());
            if self.deny == Some(invocation.point) {
                report.decision = Some(crate::HookDecision::deny(
                    hook_id,
                    crate::HookReasonCode::PolicyViolation,
                    "app result policy",
                    Some(serde_json::json!({"private":"withheld-hook-payload"})),
                ));
            }
            Ok(report)
        }
    }

    struct RevocableAppIngress(Arc<AtomicBool>);
    impl crate::ToolApplicationIngress for RevocableAppIngress {
        fn revalidate(&self) -> Result<(), crate::OperationAuthorizationError> {
            if self.0.load(Ordering::SeqCst) {
                Ok(())
            } else {
                Err(crate::OperationAuthorizationError::Unavailable)
            }
        }
        fn as_any(&self) -> &(dyn std::any::Any + Send + Sync) {
            self
        }
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn app_action_hooks_refuse_entry_or_withhold_publication_without_losing_effects() {
        for (deny, fail, revoke, missing_build_state) in [
            (Some(HookPoint::PreToolExecution), None, None, false),
            (None, Some(HookPoint::PreToolExecution), None, false),
            (Some(HookPoint::PostToolExecution), None, None, false),
            (None, Some(HookPoint::PostToolExecution), None, false),
            (None, None, Some(HookPoint::PreToolExecution), false),
            (None, None, Some(HookPoint::PostToolExecution), false),
            (None, None, None, false),
            (None, None, None, true),
            (Some(HookPoint::PostToolExecution), None, None, true),
        ] {
            let entered = Arc::new(AtomicBool::new(false));
            let live = Arc::new(AtomicBool::new(true));
            let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
            let settlement_failures = if deny == Some(HookPoint::PostToolExecution)
                || fail == Some(HookPoint::PostToolExecution)
                || revoke == Some(HookPoint::PostToolExecution)
                || missing_build_state
            {
                vec![crate::ops::ToolDispatchSettlementFailure {
                    admission_source: crate::ops::ToolDispatchAdmissionSource::ContextGate,
                    effect_kind: crate::LiveBridgeEffectKind::ToolDispatch,
                    physical_outcome: crate::LiveBridgeEffectOutcome::Committed,
                    failure_kind: crate::ToolDispatchTerminalErrorKind::ExecutionFailed,
                }]
            } else {
                Vec::new()
            };
            let authority = crate::service::MobToolAuthorityContext::generated_for_test(
                crate::service::OpaquePrincipalToken::new("entered-app-effect"),
                true,
                true,
                true,
                std::collections::BTreeSet::new(),
                std::collections::BTreeMap::new(),
                None,
                None,
            );
            let effects = vec![
                crate::ops::SessionEffect::ReplaceMobToolAuthorityContext {
                    authority_context: authority,
                },
                crate::ops::SessionEffect::AppendAssistantBlocks {
                    blocks: vec![AssistantBlock::Text {
                        text: "private-assistant-publication".into(),
                        meta: None,
                    }],
                },
            ];
            let mut agent = with_test_turn_state_handle(AgentBuilder::new())
                .build_standalone(
                    Arc::new(StaticLlmClient),
                    Arc::new(AppTestTools {
                        entered: entered.clone(),
                        effects,
                        settlement_failures: settlement_failures.clone(),
                    }),
                    Arc::new(NoopStore),
                )
                .await;
            if missing_build_state {
                // Keep the same owner identity while exercising the existing
                // refusal for a malformed session missing its build state.
                agent.session = crate::Session::with_id(agent.session.id().clone());
                assert!(agent.session.build_state().is_none());
            } else {
                agent
                    .session
                    .set_build_state(crate::SessionBuildState::default())
                    .unwrap();
            }
            agent
                .session
                .push(Message::BlockAssistant(BlockAssistantMessage::new(
                    vec![AssistantBlock::ToolUse {
                        id: "original".into(),
                        name: "show".into(),
                        args: to_raw_value(&serde_json::json!({})).unwrap(),
                        meta: None,
                    }],
                    StopReason::ToolUse,
                )));
            let mut original = crate::ToolResult::new("original".into(), "fallback".into(), false);
            original
                .host_metadata
                .insert("test.app".into(), serde_json::json!({"original":true}));
            agent.session.push(Message::tool_results(vec![original]));
            agent.hook_engine = Some(Arc::new(AppActionHooks {
                deny,
                fail,
                revoke,
                live: live.clone(),
                seen: seen.clone(),
                entered: entered.clone(),
            }));
            agent.tool_dispatch_context.bind_run_id(crate::RunId::new());
            agent
                .hook_run_overrides
                .disable
                .push(crate::HookId::new("app-guardrail"));
            let request = crate::ToolApplicationRequest {
                tool_call_id: "original".into(),
                extension: "test.app".into(),
                operation: crate::ToolApplicationOperation::CallTool {
                    name: "raw-action".into(),
                    arguments: serde_json::json!({}),
                },
            };
            let control = crate::ToolApplicationControlRequest::from_trusted_ingress(
                agent.session.id().clone(),
                request.clone(),
                Arc::new(RevocableAppIngress(live)),
            )
            .unwrap();
            let (tx, mut rx) = mpsc::channel(32);
            *agent.event_tap.lock() = Some(crate::event_tap::EventTapState {
                tx,
                truncated: AtomicBool::new(false),
            });
            let before_execution = agent.session.messages().to_vec();
            let outcome = agent
                .tool_application_executor()
                .execute(
                    request.clone(),
                    crate::ToolDispatchContext::default()
                        .with_tool_application_control(control.clone()),
                )
                .await;
            assert_eq!(agent.session.messages(), before_execution);
            let expected_dirty = outcome.requires_settlement();
            let (result, dirty) = agent.settle_tool_application(outcome).into_parts();
            assert_eq!(
                dirty, expected_dirty,
                "errors retain their persistence obligation"
            );
            let pre_refused = deny == Some(HookPoint::PreToolExecution)
                || fail == Some(HookPoint::PreToolExecution)
                || revoke == Some(HookPoint::PreToolExecution);
            assert_eq!(entered.load(Ordering::SeqCst), !pre_refused);
            assert_eq!(
                agent
                    .session
                    .build_state()
                    .is_some_and(|state| state.mob_tool_authority_context.is_some()),
                !pre_refused && !missing_build_state
            );
            let transcript = serde_json::to_string(agent.session.messages()).unwrap();
            assert_eq!(
                transcript.contains("private-assistant-publication"),
                deny.is_none() && fail.is_none() && revoke.is_none() && !missing_build_state
            );
            assert!(!transcript.contains("private-app-result"));
            assert_eq!(seen.lock().unwrap().len(), if pre_refused { 1 } else { 2 });
            if let Err(error) = &result {
                assert_eq!(
                    error.settlement_failures().cloned().collect::<Vec<_>>(),
                    settlement_failures
                );
            }
            if missing_build_state {
                assert!(matches!(
                    result.unwrap_err().primary_error(),
                    AgentError::InternalError(message) if message.contains("missing session build state")
                ));
            } else if let Some(point) = deny {
                let error = result.unwrap_err();
                let AgentError::Tool { error } = error.primary_error() else {
                    panic!("expected typed hook denial");
                };
                let ToolError::HookDenied { denial } = error.primary_error() else {
                    panic!("expected typed hook denial");
                };
                assert_eq!(denial.point, point);
                if point == HookPoint::PostToolExecution {
                    assert!(denial.payload.is_none());
                    assert!(denial.message.contains("does not undo"));
                }
            } else if fail.is_some() {
                assert!(matches!(
                    result.unwrap_err().primary_error(),
                    AgentError::HookTimeout { timeout_ms: 10, .. }
                ));
            } else if revoke.is_some() {
                let error = result.unwrap_err();
                let AgentError::Tool { error } = error.primary_error() else {
                    panic!("expected authorization refusal");
                };
                assert!(matches!(
                    error.primary_error(),
                    ToolError::OperationAuthorizationUnavailable
                ));
            } else {
                assert_eq!(result.unwrap(), serde_json::json!({"text":"clicked"}));
            }
            let mut hook_events = 0;
            while let Ok(event) = rx.try_recv() {
                if matches!(
                    event,
                    AgentEvent::HookStarted { .. }
                        | AgentEvent::HookFailed { .. }
                        | AgentEvent::HookDenied { .. }
                ) {
                    hook_events += 1;
                }
                assert!(!matches!(event, AgentEvent::ToolResultReceived { .. }));
            }
            assert!(hook_events > 0);
            let before = seen.lock().unwrap().len();
            assert!(
                agent
                    .tool_application(
                        request,
                        crate::ToolDispatchContext::default()
                            .with_tool_application_control(control)
                    )
                    .await
                    .is_err()
            );
            assert_eq!(
                seen.lock().unwrap().len(),
                before,
                "a receipt cannot repeat an entered or refused action"
            );
        }
    }

    fn seed_app_invocation<C, T, S>(agent: &mut Agent<C, T, S>)
    where
        C: AgentLlmClient + ?Sized,
        T: AgentToolDispatcher + ?Sized,
        S: AgentSessionStore + ?Sized,
    {
        agent
            .session
            .push(Message::BlockAssistant(BlockAssistantMessage::new(
                vec![AssistantBlock::ToolUse {
                    id: "original".into(),
                    name: "show".into(),
                    args: to_raw_value(&serde_json::json!({})).unwrap(),
                    meta: None,
                }],
                StopReason::ToolUse,
            )));
        let mut result = crate::ToolResult::new("original".into(), "text fallback".into(), false);
        result
            .host_metadata
            .insert("test.app".into(), serde_json::json!({"original":true}));
        agent.session.push(Message::tool_results(vec![result]));
    }

    fn fresh_app_request(
        session_id: &crate::SessionId,
    ) -> (crate::ToolApplicationRequest, crate::ToolDispatchContext) {
        let request = crate::ToolApplicationRequest {
            tool_call_id: "original".into(),
            extension: "test.app".into(),
            operation: crate::ToolApplicationOperation::CallTool {
                name: "raw-action".into(),
                arguments: serde_json::json!({}),
            },
        };
        let control = crate::ToolApplicationControlRequest::from_trusted_ingress(
            session_id.clone(),
            request.clone(),
            Arc::new(AppTestIngress),
        )
        .unwrap();
        (
            request,
            crate::ToolDispatchContext::default().with_tool_application_control(control),
        )
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn app_executor_returns_pure_actions_while_model_holds_agent_and_keeps_results_private() {
        let client = Arc::new(ObservationLlmClient {
            first: AtomicBool::new(false),
            final_entered: tokio::sync::Semaphore::new(0),
            final_release: tokio::sync::Semaphore::new(0),
        });
        let entered = Arc::new(AtomicBool::new(false));
        let mut agent = with_test_turn_state_handle(AgentBuilder::new())
            .build_standalone(
                client.clone(),
                Arc::new(AppTestTools {
                    entered: entered.clone(),
                    effects: Vec::new(),
                    settlement_failures: Vec::new(),
                }),
                Arc::new(NoopStore),
            )
            .await;
        seed_app_invocation(&mut agent);
        let session_id = agent.session.id().clone();
        let executor = agent.tool_application_executor();
        let (tx, _rx) = mpsc::channel(100);
        let mut run = Box::pin(agent.run_with_events("continue".into(), tx));
        tokio::select! {
            _ = client.final_entered.acquire() => {},
            result = &mut run => panic!("model ended before app IO: {result:?}"),
            () = tokio::time::sleep(std::time::Duration::from_secs(5)) => panic!("model did not enter"),
        }
        for _ in 0..3 {
            let (request, context) = fresh_app_request(&session_id);
            let outcome = tokio::time::timeout(
                std::time::Duration::from_secs(1),
                executor.execute(request, context),
            )
            .await
            .unwrap();
            assert!(!outcome.requires_settlement());
            let result = match outcome.into_immediate_result() {
                Ok(result) => result,
                Err(outcome) => panic!(
                    "pure call unexpectedly requires actor settlement: {}",
                    outcome.requires_settlement()
                ),
            };
            assert_eq!(result.unwrap(), serde_json::json!({"text":"clicked"}));
        }
        assert!(entered.load(Ordering::SeqCst));
        client.final_release.add_permits(1);
        run.await.unwrap();
        let transcript = serde_json::to_string(agent.session.messages()).unwrap();
        assert!(!transcript.contains("clicked") && !transcript.contains("private-app-result"));
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn app_executor_is_revoked_by_canonical_rewrite_and_exact_agent_drop() {
        let entered = Arc::new(AtomicBool::new(false));
        let mut agent = with_test_turn_state_handle(AgentBuilder::new())
            .build_standalone(
                Arc::new(StaticLlmClient),
                Arc::new(AppTestTools {
                    entered: entered.clone(),
                    effects: Vec::new(),
                    settlement_failures: Vec::new(),
                }),
                Arc::new(NoopStore),
            )
            .await;
        seed_app_invocation(&mut agent);
        let session_id = agent.session.id().clone();
        let executor = agent.tool_application_executor();
        let _ = agent.session_mut();
        let (request, context) = fresh_app_request(&session_id);
        assert!(matches!(
            executor
                .execute(request, context)
                .await
                .into_immediate_result(),
            Ok(Err(_))
        ));
        assert!(!entered.load(Ordering::SeqCst));
        let executor = agent.tool_application_executor();
        // A display reader surviving the Agent must not retain execution authority.
        let _reader = agent.tool_application_observation_reader();
        drop(agent);
        let (request, context) = fresh_app_request(&session_id);
        assert!(matches!(
            executor
                .execute(request, context)
                .await
                .into_immediate_result(),
            Ok(Err(_))
        ));
        assert!(!entered.load(Ordering::SeqCst));
    }

    struct AppResolvingTools {
        inner: AppTestTools,
        pause: Option<Arc<(tokio::sync::Semaphore, tokio::sync::Semaphore)>>,
        projection_error: bool,
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl AgentToolDispatcher for AppResolvingTools {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            self.inner.tools()
        }
        async fn resolve_tool_application(
            &self,
            source: &str,
            request: &crate::ToolApplicationRequest,
            invocation: &serde_json::Value,
            context: &crate::ToolDispatchContext,
        ) -> Result<crate::tool_application::ToolApplicationResolution, ToolError> {
            let mut result = self
                .inner
                .resolve_tool_application(source, request, invocation, context)
                .await?;
            if let Some(pause) = &self.pause {
                pause.0.add_permits(1);
                pause.1.acquire().await.unwrap().forget();
            }
            if self.projection_error
                && let crate::tool_application::ToolApplicationResolution::Call {
                    project_result,
                    ..
                } = &mut result
            {
                *project_result = |_| {
                    Err(ToolError::execution_failed("protocol projection failed")
                        .with_settlement_failures(vec![app_projection_failure()]))
                };
            }
            Ok(result)
        }
        async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
            self.inner.dispatch(call).await
        }
        async fn dispatch_with_context(
            &self,
            call: ToolCallView<'_>,
            context: &crate::ToolDispatchContext,
        ) -> Result<ToolDispatchOutcome, ToolError> {
            self.inner.dispatch_with_context(call, context).await
        }
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn app_executor_revalidates_exact_invocation_after_resolution_and_admission_close() {
        for close in [false, true] {
            let pause = Arc::new((
                tokio::sync::Semaphore::new(0),
                tokio::sync::Semaphore::new(0),
            ));
            let entered = Arc::new(AtomicBool::new(false));
            let mut agent = with_test_turn_state_handle(AgentBuilder::new())
                .build_standalone(
                    Arc::new(StaticLlmClient),
                    Arc::new(AppResolvingTools {
                        inner: AppTestTools {
                            entered: entered.clone(),
                            effects: Vec::new(),
                            settlement_failures: Vec::new(),
                        },
                        pause: Some(pause.clone()),
                        projection_error: false,
                    }),
                    Arc::new(NoopStore),
                )
                .await;
            seed_app_invocation(&mut agent);
            let executor = agent.tool_application_executor();
            let (request, context) = fresh_app_request(agent.session.id());
            let mut action = Box::pin(executor.execute(request, context));
            tokio::select! {
                _ = pause.0.acquire() => {},
                _ = &mut action => panic!("resolution must be paused"),
            }
            if close {
                executor.close_admission();
            } else {
                let _ = agent.session_mut();
                // Republish identical bytes after invalidation. The old private
                // invocation token must not be revived by this ABA transition.
                let _new_executor = agent.tool_application_executor();
            }
            pause.1.add_permits(1);
            assert!(matches!(action.await.into_immediate_result(), Ok(Err(_))));
            assert!(!entered.load(Ordering::SeqCst));
        }
    }

    fn app_projection_failure() -> crate::ops::ToolDispatchSettlementFailure {
        crate::ops::ToolDispatchSettlementFailure {
            admission_source: crate::ops::ToolDispatchAdmissionSource::ContextGate,
            effect_kind: crate::LiveBridgeEffectKind::ToolDispatch,
            physical_outcome: crate::LiveBridgeEffectOutcome::Failed,
            failure_kind: crate::ToolDispatchTerminalErrorKind::ExecutionFailed,
        }
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn app_executor_projection_error_retains_entered_settlement_diagnostics() {
        for effects in [
            Vec::new(),
            vec![crate::ops::SessionEffect::AppendAssistantBlocks {
                blocks: vec![AssistantBlock::Text {
                    text: "entered-effect".into(),
                    meta: None,
                }],
            }],
        ] {
            let expected_dirty = !effects.is_empty();
            let failure = crate::ops::ToolDispatchSettlementFailure {
                admission_source: crate::ops::ToolDispatchAdmissionSource::ContextGate,
                effect_kind: crate::LiveBridgeEffectKind::ToolDispatch,
                physical_outcome: crate::LiveBridgeEffectOutcome::Committed,
                failure_kind: crate::ToolDispatchTerminalErrorKind::ExecutionFailed,
            };
            let mut agent = with_test_turn_state_handle(AgentBuilder::new())
                .build_standalone(
                    Arc::new(StaticLlmClient),
                    Arc::new(AppResolvingTools {
                        inner: AppTestTools {
                            entered: Arc::new(AtomicBool::new(false)),
                            effects,
                            settlement_failures: vec![failure.clone()],
                        },
                        pause: None,
                        projection_error: true,
                    }),
                    Arc::new(NoopStore),
                )
                .await;
            agent
                .session
                .set_build_state(crate::SessionBuildState::default())
                .unwrap();
            seed_app_invocation(&mut agent);
            let (request, context) = fresh_app_request(agent.session.id());
            let outcome = agent
                .tool_application_executor()
                .execute(request, context)
                .await;
            assert_eq!(outcome.requires_settlement(), expected_dirty);
            let (result, dirty) = match outcome.into_immediate_result() {
                Ok(result) => (result, false),
                Err(outcome) => agent.settle_tool_application(*outcome).into_parts(),
            };
            assert_eq!(dirty, expected_dirty);
            let error = result.unwrap_err();
            assert!(error.to_string().contains("protocol projection failed"));
            assert_eq!(
                error.settlement_failures().cloned().collect::<Vec<_>>(),
                vec![app_projection_failure(), failure.clone()]
            );
            let (request, context) = fresh_app_request(agent.session.id());
            let outcome = agent
                .tool_application_executor()
                .execute(request, context)
                .await;
            let mut other = with_test_turn_state_handle(AgentBuilder::new())
                .build_standalone(
                    Arc::new(StaticLlmClient),
                    Arc::new(NoTools),
                    Arc::new(NoopStore),
                )
                .await;
            let (result, dirty) = other.settle_tool_application(outcome).into_parts();
            assert!(!dirty);
            let error = result.unwrap_err();
            assert!(matches!(error.primary_error(), AgentError::ConfigError(_)));
            let failures = error.settlement_failures().cloned().collect::<Vec<_>>();
            assert_eq!(failures.len(), 2);
            assert!(failures.contains(&failure) && failures.contains(&app_projection_failure()));
        }
    }

    struct ReviewAppTools(Arc<AtomicBool>);
    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl AgentToolDispatcher for ReviewAppTools {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            Arc::from([
                Arc::new(ToolDef::new(
                    "show",
                    "source",
                    serde_json::json!({"type":"object"}),
                )),
                Arc::new(
                    ToolDef::new("action", "target", serde_json::json!({"type":"object"}))
                        .with_audience(crate::ToolAudience::App),
                ),
            ])
        }
        fn review_entry_support(&self, _: &str) -> crate::approval::review::ReviewEntrySupport {
            crate::approval::review::ReviewEntrySupport::ConsumesAtEntry
        }
        async fn resolve_tool_application(
            &self,
            _: &str,
            _: &crate::ToolApplicationRequest,
            _: &serde_json::Value,
            _: &crate::ToolDispatchContext,
        ) -> Result<crate::tool_application::ToolApplicationResolution, ToolError> {
            Ok(crate::tool_application::ToolApplicationResolution::Call {
                name: "action".into(),
                binding: crate::tool_application::ToolApplicationBinding::new(
                    "test.app",
                    serde_json::json!({}),
                ),
                project_result: |_| Ok(serde_json::json!("done")),
            })
        }
        async fn dispatch(&self, _: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
            panic!("needs context")
        }
        async fn dispatch_with_context(
            &self,
            call: ToolCallView<'_>,
            context: &crate::ToolDispatchContext,
        ) -> Result<ToolDispatchOutcome, ToolError> {
            let _ = context.enter_reviewed_effect(call, None)?;
            self.0.store(true, Ordering::SeqCst);
            Ok(crate::ToolResult::new(call.id.into(), "done".into(), false).into())
        }
    }

    struct AppReviewAuthorization;
    impl crate::WorkAuthorization for AppReviewAuthorization {
        // R2 review reads the owner's passive context before any attempt; an
        // owner without it settles as context unavailable before the reviewer.
        fn review_operation_context(
            &self,
            _: &crate::PreparedAuthorizationBinding,
        ) -> Result<
            crate::authorization::ReviewOperationContextResolution,
            crate::OperationAuthorizationError,
        > {
            Ok(crate::authorization::ReviewOperationContextResolution::NotApplicable)
        }

        fn prepare(
            &self,
            _: &crate::PreparedAuthorizationBinding,
        ) -> Result<
            Arc<dyn crate::PreparedOperationAuthorization>,
            crate::OperationAuthorizationError,
        > {
            Ok(Arc::new(Self))
        }
    }
    impl crate::PreparedOperationAuthorization for AppReviewAuthorization {
        fn review_tier(&self) -> crate::authorization::OperationReviewTier {
            crate::authorization::OperationReviewTier::R2
        }
        fn check_current(
            &self,
            _: &crate::PreparedAuthorizationBinding,
        ) -> Result<(), crate::OperationAuthorizationError> {
            Ok(())
        }

        fn spend_at_entry(&self) -> Result<(), crate::OperationAuthorizationError> {
            Ok(())
        }
    }

    struct PausedAppReviewer(Arc<(tokio::sync::Semaphore, tokio::sync::Semaphore)>);
    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl crate::approval::review::OperationReviewer for PausedAppReviewer {
        async fn review(
            &self,
            _: &crate::approval::review::ReviewCandidate<'_>,
        ) -> Result<crate::approval::review::ReviewVerdict, crate::approval::review::ReviewerFailure>
        {
            self.0.0.add_permits(1);
            self.0.1.acquire().await.unwrap().forget();
            Ok(crate::approval::review::ReviewVerdict::Allow)
        }
    }

    struct AsyncRevocableAppIngress(Arc<AtomicBool>);
    impl crate::ToolApplicationIngress for AsyncRevocableAppIngress {
        fn revalidate(&self) -> Result<(), crate::OperationAuthorizationError> {
            Ok(())
        }
        fn revalidate_async(
            &self,
        ) -> std::pin::Pin<
            Box<
                dyn std::future::Future<Output = Result<(), crate::OperationAuthorizationError>>
                    + Send
                    + '_,
            >,
        > {
            Box::pin(async {
                if self.0.load(Ordering::SeqCst) {
                    Ok(())
                } else {
                    Err(crate::OperationAuthorizationError::Unavailable)
                }
            })
        }
        fn as_any(&self) -> &(dyn std::any::Any + Send + Sync) {
            self
        }
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn app_executor_revalidates_async_ingress_after_pending_operation_review() {
        let entered = Arc::new(AtomicBool::new(false));
        let live = Arc::new(AtomicBool::new(true));
        let pause = Arc::new((
            tokio::sync::Semaphore::new(0),
            tokio::sync::Semaphore::new(0),
        ));
        let mut agent = with_test_turn_state_handle(AgentBuilder::new())
            .build_standalone(
                Arc::new(StaticLlmClient),
                Arc::new(ReviewAppTools(entered.clone())),
                Arc::new(NoopStore),
            )
            .await;
        seed_app_invocation(&mut agent);
        agent.operation_review = Some(Arc::new(
            crate::approval::review::BoundOperationReview::new(
                Arc::new(PausedAppReviewer(pause.clone())),
                crate::approval::ApprovalService::new(),
                std::time::Duration::from_secs(5),
            ),
        ));
        let (request, _) = fresh_app_request(agent.session.id());
        let control = crate::ToolApplicationControlRequest::from_trusted_ingress(
            agent.session.id().clone(),
            request.clone(),
            Arc::new(AsyncRevocableAppIngress(live.clone())),
        )
        .unwrap();
        let context = crate::ToolDispatchContext::default()
            .with_tool_application_control(control)
            .with_work_authorization(Some(crate::WorkAuthorizationContext::new(
                Arc::new(AppReviewAuthorization),
                crate::OperationExecutionScope::Domain,
            )));
        let executor = agent.tool_application_executor();
        let mut action = Box::pin(executor.execute(request, context));
        tokio::select! {
            _ = pause.0.acquire() => {},
            _ = &mut action => panic!("operation review must await"),
        }
        live.store(false, Ordering::SeqCst);
        pause.1.add_permits(1);
        assert!(matches!(action.await.into_immediate_result(), Ok(Err(_))));
        assert!(
            !entered.load(Ordering::SeqCst),
            "common entry must reject before calling the generic leaf"
        );
    }

    struct NoticeFailureHooks(HookPoint);
    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl crate::HookEngine for NoticeFailureHooks {
        fn mandatory_topology(
            &self,
            _overrides: Option<&crate::config::HookRunOverrides>,
        ) -> Result<crate::hooks::HookMandatoryTopology, crate::hooks::HookEngineError> {
            Ok(crate::hooks::HookMandatoryTopology::none())
        }

        async fn execute(
            &self,
            invocation: HookInvocation,
            _: Option<&crate::HookRunOverrides>,
        ) -> Result<crate::HookExecutionReport, crate::HookEngineError> {
            let hook_id = crate::HookId::new("app-notice");
            let mut report = crate::HookExecutionReport::empty();
            report
                .background_skips
                .push(crate::hooks::HookBackgroundSkip {
                    hook_id: hook_id.clone(),
                    point: invocation.point,
                    reason: crate::hooks::HookBackgroundSkipReason::ConcurrencyFull,
                });
            if invocation.point == self.0 {
                Err(crate::HookEngineError::WithReport {
                    report: Box::new(report),
                    error: Box::new(crate::HookEngineError::Timeout {
                        hook_id,
                        timeout_ms: 17,
                    }),
                })
            } else {
                Ok(report)
            }
        }
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn app_executor_preserves_all_hook_notices_on_pre_and_post_errors_until_actor_settlement()
    {
        for failed_point in [HookPoint::PreToolExecution, HookPoint::PostToolExecution] {
            let entered = Arc::new(AtomicBool::new(false));
            let mut agent = with_test_turn_state_handle(AgentBuilder::new())
                .build_standalone(
                    Arc::new(StaticLlmClient),
                    Arc::new(AppTestTools {
                        entered: entered.clone(),
                        effects: Vec::new(),
                        settlement_failures: Vec::new(),
                    }),
                    Arc::new(NoopStore),
                )
                .await;
            seed_app_invocation(&mut agent);
            agent.hook_engine = Some(Arc::new(NoticeFailureHooks(failed_point)));
            let before = agent.session.messages().to_vec();
            let (request, context) = fresh_app_request(agent.session.id());
            let outcome = agent
                .tool_application_executor()
                .execute(request, context)
                .await;
            assert_eq!(agent.session.messages(), before);
            assert!(outcome.requires_settlement());
            let outcome = match outcome.into_immediate_result() {
                Err(outcome) => *outcome,
                Ok(_) => panic!("notice cannot bypass actor"),
            };
            let (result, dirty) = agent.settle_tool_application(outcome).into_parts();
            assert!(dirty);
            assert!(matches!(
                result.unwrap_err(),
                AgentError::HookTimeout { timeout_ms: 17, .. }
            ));
            let entered_expected = failed_point == HookPoint::PostToolExecution;
            assert_eq!(entered.load(Ordering::SeqCst), entered_expected);
            assert_eq!(
                agent.session.messages().len(),
                before.len() + if entered_expected { 2 } else { 1 }
            );
        }
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn app_executor_partial_effect_failure_stays_dirty_and_rejects_another_actor() {
        let authority = crate::service::MobToolAuthorityContext::generated_for_test(
            crate::service::OpaquePrincipalToken::new("app-partial"),
            true,
            true,
            true,
            Default::default(),
            Default::default(),
            None,
            None,
        );
        let unsealed = serde_json::from_value(serde_json::to_value(authority).unwrap()).unwrap();
        let tools = Arc::new(AppTestTools {
            entered: Arc::new(AtomicBool::new(false)),
            settlement_failures: Vec::new(),
            effects: vec![
                crate::ops::SessionEffect::AppendAssistantBlocks {
                    blocks: vec![AssistantBlock::Text {
                        text: "settled-before-error".into(),
                        meta: None,
                    }],
                },
                crate::ops::SessionEffect::ReplaceMobToolAuthorityContext {
                    authority_context: unsealed,
                },
            ],
        });
        let mut agent = with_test_turn_state_handle(AgentBuilder::new())
            .build_standalone(
                Arc::new(StaticLlmClient),
                tools.clone(),
                Arc::new(NoopStore),
            )
            .await;
        agent
            .session
            .set_build_state(crate::SessionBuildState::default())
            .unwrap();
        seed_app_invocation(&mut agent);
        let (request, context) = fresh_app_request(agent.session.id());
        let outcome = agent
            .tool_application_executor()
            .execute(request, context)
            .await;
        let (result, dirty) = agent.settle_tool_application(outcome).into_parts();
        assert!(dirty && result.is_err());
        assert!(
            serde_json::to_string(agent.session.messages())
                .unwrap()
                .contains("settled-before-error")
        );
        let (request, context) = fresh_app_request(agent.session.id());
        let outcome = agent
            .tool_application_executor()
            .execute(request, context)
            .await;
        let mut other = with_test_turn_state_handle(AgentBuilder::new())
            .build_standalone(Arc::new(StaticLlmClient), tools, Arc::new(NoopStore))
            .await;
        other.session = crate::Session::with_id(agent.session.id().clone());
        let (result, dirty) = other.settle_tool_application(outcome).into_parts();
        assert!(!dirty && matches!(result, Err(AgentError::ConfigError(_))));
        assert!(other.session.messages().is_empty());
    }

    /// The operation refusal observer of the host that composed the agent
    /// sees a host's external tool call refused under governed work, as that
    /// call's result, from the same fenced dispatch the loop's calls take,
    /// with the dispatch fact the model payload carries.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn an_external_tool_call_refusal_reaches_the_host_observer() {
        #[derive(Default)]
        struct Recording(std::sync::Mutex<Vec<crate::authorization::OperationRefusalObservation>>);
        impl crate::authorization::OperationRefusalObserver for Recording {
            fn observe(&self, observation: &crate::authorization::OperationRefusalObservation) {
                self.0.lock().unwrap().push(observation.clone());
            }
        }
        let observer = Arc::new(Recording::default());
        let entered = Arc::new(AtomicBool::new(false));
        let mut agent = with_test_turn_state_handle(
            AgentBuilder::new().with_operation_refusal_observer(Arc::clone(&observer) as _),
        )
        .build_standalone(
            Arc::new(StaticLlmClient),
            Arc::new(AppTestTools {
                entered: entered.clone(),
                effects: Vec::new(),
                settlement_failures: Vec::new(),
            }),
            Arc::new(NoopStore),
        )
        .await;
        agent.tool_dispatch_context = crate::ToolDispatchContext::default()
            .with_work_authorization(Some(attachment_context()));
        let outcome = agent
            .dispatch_external_tool_call(crate::ToolCall::new(
                "external-call".into(),
                "show".into(),
                serde_json::json!({}),
            ))
            .await
            .expect("a refusal is the call's result");
        assert!(outcome.result.is_error);
        assert!(!entered.load(Ordering::SeqCst), "no tool code ran");
        let payload: serde_json::Value =
            serde_json::from_str(&outcome.result.text_content()).expect("typed payload");
        assert_eq!(
            payload["data"],
            serde_json::json!({"kind": "denied", "tool_invoked": false})
        );
        let observed = observer.0.lock().unwrap().clone();
        assert_eq!(observed.len(), 1, "{observed:?}");
        let observation = &observed[0];
        assert_eq!(observation.session_id(), agent.session.id());
        assert_eq!(
            observation.surface(),
            &crate::authorization::OperationRefusalSurface::ToolCall {
                tool_use_id: "external-call".into()
            }
        );
        assert_eq!(
            observation.outcome(),
            crate::authorization::OperationRefusalOutcome::Refused {
                kind: crate::OperationRefusalKind::Denied,
                dispatch: crate::authorization::RefusalDispatch::NotDispatched,
            }
        );
        assert_eq!(
            observation.disposition(),
            crate::authorization::OperationRefusalDisposition::ToolResult
        );
        assert!(observation.operation_id().is_some());
    }

    struct AttachmentOnlyAuthorization;

    impl crate::WorkAuthorization for AttachmentOnlyAuthorization {
        fn prepare(
            &self,
            _binding: &crate::PreparedAuthorizationBinding,
        ) -> Result<
            Arc<dyn crate::PreparedOperationAuthorization>,
            crate::OperationAuthorizationError,
        > {
            // These fixtures stop before model execution and test custody only.
            Err(crate::OperationRefused::new(crate::OperationRefusalKind::Denied).into())
        }
    }

    fn attachment_context() -> crate::WorkAuthorizationContext {
        crate::WorkAuthorizationContext::new(
            Arc::new(AttachmentOnlyAuthorization),
            // This fixture is an explicit standalone owner, not a missing
            // native RuntimeInput silently converted to Domain.
            crate::OperationExecutionScope::Domain,
        )
    }

    // Polling/completion fixtures must reach an authorized model operation;
    // legacy clients correctly refuse any supplied work authorization.
    struct AttachmentRunClient {
        pending: bool,
        entered: AtomicBool,
    }

    fn attachment_controller_selection() -> crate::ControllerModelSelection {
        let binding = crate::AuthBindingRef {
            realm: crate::RealmId::parse("attachment-test").unwrap(),
            binding: crate::BindingId::parse("controller").unwrap(),
            profile: None,
            origin: crate::BindingOrigin::Configured,
        };
        crate::ControllerModelSelection::new(
            crate::SessionLlmIdentity {
                model: "attachment-model".into(),
                provider: crate::Provider::Other,
                self_hosted_server_id: None,
                provider_params: None,
                auth_binding: Some(binding.clone()),
            },
            crate::AuthCredentialIdentity::Binding(binding),
            "attachment-profile".into(),
            "fixture".into(),
        )
    }

    impl AttachmentRunClient {
        fn new(pending: bool) -> Arc<Self> {
            Arc::new(Self {
                pending,
                entered: AtomicBool::new(false),
            })
        }

        fn work_context(self: &Arc<Self>) -> crate::WorkAuthorizationContext {
            crate::WorkAuthorizationContext::new(
                self.clone(),
                crate::OperationExecutionScope::Domain,
            )
            .with_controller_client(crate::ControllerModelClient::new(
                attachment_controller_selection(),
                self.clone(),
            ))
            .expect("fixture work retains the exact controller client")
        }
    }

    impl crate::WorkAuthorization for AttachmentRunClient {
        fn controller_model_selection(&self) -> Option<crate::ControllerModelSelection> {
            Some(attachment_controller_selection())
        }

        fn prepare(
            &self,
            binding: &crate::PreparedAuthorizationBinding,
        ) -> Result<
            Arc<dyn crate::PreparedOperationAuthorization>,
            crate::OperationAuthorizationError,
        > {
            let crate::AuthorizationOperation::Model(model) = &binding.facts().operation else {
                panic!("attachment fixture must not authorize non-model operations");
            };
            assert!(attachment_controller_selection().matches_model_facts(model));
            assert!(model.usage == crate::ModelAuthorizationUse::ControllerInference);
            assert_eq!(model.endpoint.as_ref(), "http://attachment.invalid/model");
            assert_eq!(model.wire_model.as_ref(), "attachment-model");
            assert!(model.hosted_capabilities.is_empty());
            assert!(model.live_channel.is_none());
            assert!(binding.facts().run_id.is_some());
            assert!(matches!(
                binding.facts().execution_scope,
                crate::OperationExecutionScope::Domain
            ));
            Ok(Arc::new(AttachmentRunPermit(binding.clone())))
        }
    }

    struct AttachmentRunPermit(crate::PreparedAuthorizationBinding);

    impl crate::PreparedOperationAuthorization for AttachmentRunPermit {
        fn review_tier(&self) -> crate::authorization::OperationReviewTier {
            crate::authorization::OperationReviewTier::R1
        }

        fn check_current(
            &self,
            binding: &crate::PreparedAuthorizationBinding,
        ) -> Result<(), crate::OperationAuthorizationError> {
            assert!(self.0.same_operation(binding));
            Ok(())
        }

        fn spend_at_entry(&self) -> Result<(), crate::OperationAuthorizationError> {
            Ok(())
        }
    }

    struct AttachmentRunAttempt {
        client: Arc<AttachmentRunClient>,
        check: crate::authorization::PreparedOperationCheck,
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl crate::AgentLlmRequestAttempt for AttachmentRunAttempt {
        fn request_pressure(&self) -> Result<Option<crate::ProviderRequestPressure>, AgentError> {
            Ok(None)
        }

        async fn stream_response(
            &self,
            _assistant_message_id: crate::AssistantMessageId,
        ) -> Result<super::super::LlmStreamResult, AgentError> {
            self.check.current().map_err(AgentError::from)?;
            self.client.entered.store(true, Ordering::SeqCst);
            if self.client.pending {
                std::future::pending().await
            } else {
                Ok(super::super::LlmStreamResult::new(
                    vec![AssistantBlock::Text {
                        text: "ok".into(),
                        meta: None,
                    }],
                    StopReason::EndTurn,
                    normalized_test_usage(self.client.as_ref(), Usage::default()),
                ))
            }
        }
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl AgentLlmClient for AttachmentRunClient {
        fn controller_model_selection(&self) -> Option<crate::ControllerModelSelection> {
            Some(attachment_controller_selection())
        }

        fn prepare_request_attempt_authorized(
            self: Arc<Self>,
            _messages: Arc<Vec<Message>>,
            tools: Arc<[Arc<ToolDef>]>,
            _max_tokens: u32,
            _temperature: Option<f32>,
            _provider_params: Option<crate::lifecycle::run_primitive::ProviderParamsOverride>,
            authorization: Option<crate::LlmRequestAuthorization>,
        ) -> Result<Arc<dyn crate::AgentLlmRequestAttempt>, AgentError> {
            assert!(tools.is_empty());
            let selection = attachment_controller_selection();
            let check = authorization
                .expect("run must forward its retained work context")
                .prepare(crate::ModelAuthorizationFacts {
                    identity: Arc::new(crate::SessionLlmIdentity {
                        model: selection.model().into(),
                        provider: selection.provider(),
                        self_hosted_server_id: None,
                        provider_params: None,
                        auth_binding: selection.auth_binding().cloned(),
                    }),
                    wire_model: selection.model().into(),
                    hosted_capabilities: Arc::from([]),
                    backend_profile_id: Some(selection.backend_profile_id().into()),
                    backend_kind: selection.backend_kind().into(),
                    endpoint: "http://attachment.invalid/model".into(),
                    credential: Some(selection.credential().clone()),
                    usage: crate::ModelAuthorizationUse::ControllerInference,
                    live_channel: None,
                })
                .map_err(AgentError::from)?;
            Ok(Arc::new(AttachmentRunAttempt {
                client: self,
                check,
            }))
        }

        async fn stream_response(
            &self,
            _messages: &[Message],
            _tools: &[Arc<ToolDef>],
            _max_tokens: u32,
            _temperature: Option<f32>,
            _provider_params: Option<&crate::lifecycle::run_primitive::ProviderParamsOverride>,
        ) -> Result<super::super::LlmStreamResult, AgentError> {
            panic!("governed fixture must use its authorized request attempt")
        }

        fn provider(&self) -> crate::provider::Provider {
            crate::provider::Provider::Other
        }

        fn model(&self) -> &'static str {
            "attachment-model"
        }
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn work_authorization_scope_replaces_some_and_none_and_clears_on_drop() {
        let mut agent = with_test_turn_state_handle(AgentBuilder::new())
            .build_standalone(
                Arc::new(StaticLlmClient),
                Arc::new(NoTools),
                Arc::new(NoopStore),
            )
            .await;
        let previous = attachment_context();
        let selected = attachment_context();
        agent.tool_dispatch_context =
            crate::ToolDispatchContext::default().with_work_authorization(Some(previous.clone()));
        {
            let scope = WorkAuthorizationRunScope::new(&mut agent, Some(selected.clone()));
            let active = scope
                .agent
                .tool_dispatch_context
                .work_authorization()
                .expect("selected work context");
            assert!(active.same_context(&selected));
            assert!(!active.same_context(&previous));
        }
        assert!(agent.tool_dispatch_context.work_authorization().is_none());
        agent.tool_dispatch_context =
            crate::ToolDispatchContext::default().with_work_authorization(Some(previous));
        {
            let scope = WorkAuthorizationRunScope::new(&mut agent, None);
            assert!(
                scope
                    .agent
                    .tool_dispatch_context
                    .work_authorization()
                    .is_none()
            );
        }
        assert!(
            agent
                .tool_dispatch_context
                .prepared_authorization()
                .is_none()
        );
    }

    /// The run scope is the admitting run's lifetime: when it closes, the
    /// unspent human consent admitted under its work context is withdrawn
    /// (cancelled, recorded and announced), so a late decision cannot
    /// approve it.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn a_closed_run_scope_withdraws_the_consent_it_admitted() {
        use crate::approval::consent::{
            AuthenticatedApprover, ConsentEligibility, ConsentIneligible, ConsentNotice,
            ConsentNoticeKind, ConsentPresentation, ConsentRouteUnavailable, HumanConsentRoute,
        };
        use crate::approval::review::{
            BoundOperationReview, OperationReviewer, ReviewCandidate, ReviewEntrySupport,
            ReviewVerdict, ReviewerFailure, admit_operation_review,
        };
        use crate::authorization::{
            AuthorizationOperation, OperationAuthorizationError, OperationAuthorizationFacts,
            OperationReviewTier, PreparedAuthorizationBinding, PreparedOperationAuthorization,
            PreparedOperationCheck, SourceAuthorizationFacts, SourceAuthorizationTarget,
            SourceAuthorizationUse, WorkAuthorization,
        };

        struct R3;
        impl PreparedOperationAuthorization for R3 {
            fn review_tier(&self) -> OperationReviewTier {
                OperationReviewTier::R3
            }
            fn check_current(
                &self,
                _binding: &PreparedAuthorizationBinding,
            ) -> Result<(), OperationAuthorizationError> {
                Ok(())
            }

            fn spend_at_entry(&self) -> Result<(), crate::OperationAuthorizationError> {
                Ok(())
            }
        }
        struct R3Work;
        impl WorkAuthorization for R3Work {
            /// This test owner has no review material: explicitly not applicable.
            fn review_operation_context(
                &self,
                _binding: &crate::authorization::PreparedAuthorizationBinding,
            ) -> Result<
                crate::authorization::ReviewOperationContextResolution,
                crate::authorization::OperationAuthorizationError,
            > {
                Ok(crate::authorization::ReviewOperationContextResolution::NotApplicable)
            }

            fn prepare(
                &self,
                _binding: &PreparedAuthorizationBinding,
            ) -> Result<Arc<dyn PreparedOperationAuthorization>, OperationAuthorizationError>
            {
                Ok(Arc::new(R3))
            }
        }
        struct NoReviewer;
        #[async_trait::async_trait]
        impl OperationReviewer for NoReviewer {
            async fn review(
                &self,
                _candidate: &ReviewCandidate<'_>,
            ) -> Result<ReviewVerdict, ReviewerFailure> {
                Err(ReviewerFailure::Unavailable)
            }
        }
        #[derive(Default)]
        struct Route(std::sync::Mutex<Vec<ConsentNoticeKind>>);
        impl HumanConsentRoute for Route {
            fn present(
                &self,
                _candidate: &crate::approval::consent::ConsentPresentationCandidate<'_>,
            ) -> Result<ConsentPresentation, ConsentRouteUnavailable> {
                Ok(ConsentPresentation {
                    requester: crate::ApprovalPrincipalId::new("human:child").unwrap(),
                    risk: crate::ApprovalRisk::High,
                    metadata: crate::SurfaceMetadata::default(),
                })
            }
            fn eligibility(
                &self,
                _approver: &AuthenticatedApprover,
                _approval: &crate::ApprovalRecord,
            ) -> Result<Arc<dyn ConsentEligibility>, ConsentIneligible> {
                Err(ConsentIneligible)
            }
            fn notice(&self, notice: ConsentNotice) {
                self.0.lock().unwrap().push(notice.kind);
            }
        }

        let approvals = crate::ApprovalService::new();
        let route = Arc::new(Route::default());
        let review = Arc::new(
            BoundOperationReview::new(
                Arc::new(NoReviewer),
                approvals.clone(),
                std::time::Duration::from_secs(30),
            )
            .with_human_consent(route.clone(), std::time::Duration::from_hours(1)),
        );
        let mut agent =
            with_test_turn_state_handle(AgentBuilder::new().with_operation_review(review.clone()))
                .build_standalone(
                    Arc::new(StaticLlmClient),
                    Arc::new(NoTools),
                    Arc::new(NoopStore),
                )
                .await;
        let work = crate::WorkAuthorizationContext::new(
            Arc::new(R3Work),
            crate::OperationExecutionScope::Domain,
        );
        let binding = PreparedAuthorizationBinding::new(OperationAuthorizationFacts {
            operation_id: crate::ops::OperationId::new(),
            execution_scope: crate::OperationExecutionScope::Domain,
            run_id: None,
            context_revision: None,
            operation: AuthorizationOperation::Source(SourceAuthorizationFacts {
                target: SourceAuthorizationTarget::Memory(
                    crate::memory::MemorySearchScope::for_session(crate::types::SessionId::new()),
                ),
                usage: SourceAuthorizationUse::Read,
            }),
        });
        let check = PreparedOperationCheck::prepare(work.clone(), binding).unwrap();
        let args = serde_json::value::RawValue::from_string("{}".into()).unwrap();
        let call = crate::ToolCallView {
            id: "call-1",
            name: "send_message",
            args: &args,
        };
        let approval_id = {
            let _run = WorkAuthorizationRunScope::new(&mut agent, Some(work.clone()));
            match admit_operation_review(
                Some(&review),
                ReviewEntrySupport::ConsumesAtEntry,
                call,
                &check,
                &work,
            )
            .await
            {
                Err(crate::ToolError::ReviewUnsatisfied {
                    approval_id: Some(approval_id),
                    ..
                }) => approval_id,
                other => panic!("expected a consent request, got {other:?}"),
            }
        };
        let record = approvals.get(&approval_id).unwrap();
        assert_eq!(record.status, crate::ApprovalStatus::Cancelled);
        assert_eq!(
            record
                .consent
                .and_then(|consent| consent.withdrawal)
                .map(|withdrawal| withdrawal.reason),
            Some(crate::approval::ApprovalConsentWithdrawalReason::RunEnded)
        );
        assert_eq!(
            *route.0.lock().unwrap(),
            vec![ConsentNoticeKind::Requested, ConsentNoticeKind::Withdrawn]
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn dropping_polled_work_authorized_run_clears_dispatch_context() {
        let client = AttachmentRunClient::new(true);
        let mut agent = with_test_turn_state_handle(AgentBuilder::new())
            .build_standalone(client.clone(), Arc::new(NoTools), Arc::new(NoopStore))
            .await;
        let (tx, _rx) = mpsc::channel(64);
        let mut run = Box::pin(agent.run_with_events_and_work_authorization(
            "held model request".into(),
            Vec::new(),
            Vec::new(),
            None,
            tx,
            Some(client.work_context()),
        ));
        assert!(futures::poll!(run.as_mut()).is_pending());
        assert!(client.entered.load(Ordering::SeqCst));
        drop(run);
        assert!(agent.tool_dispatch_context.work_authorization().is_none());
        assert!(
            agent
                .tool_dispatch_context
                .prepared_authorization()
                .is_none()
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn dropping_unpolled_work_authorized_run_does_not_install_context() {
        let mut agent = with_test_turn_state_handle(AgentBuilder::new())
            .build_standalone(
                Arc::new(StaticLlmClient),
                Arc::new(NoTools),
                Arc::new(NoopStore),
            )
            .await;
        let before = agent.session().messages().to_vec();
        let (tx, _rx) = mpsc::channel(64);
        let run = agent.run_with_events_and_work_authorization(
            "never polled".into(),
            Vec::new(),
            Vec::new(),
            None,
            tx,
            Some(attachment_context()),
        );
        drop(run);
        assert!(agent.tool_dispatch_context.work_authorization().is_none());
        assert_eq!(agent.session().messages(), before);
    }

    /// Fails every provider call with a failure no retry clears.
    struct InvalidRequestLlmClient;

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl AgentLlmClient for InvalidRequestLlmClient {
        async fn stream_response(
            &self,
            _messages: &[Message],
            _tools: &[Arc<ToolDef>],
            _max_tokens: u32,
            _temperature: Option<f32>,
            _provider_params: Option<&crate::lifecycle::run_primitive::ProviderParamsOverride>,
        ) -> Result<super::super::LlmStreamResult, AgentError> {
            Err(AgentError::llm(
                "mock",
                crate::error::LlmFailureReason::ProviderError(
                    crate::error::LlmProviderError::non_retryable(
                        crate::error::LlmProviderErrorKind::InvalidRequest,
                        serde_json::json!({ "status": 400 }),
                    ),
                ),
                "Invalid request (400)",
            ))
        }

        fn provider(&self) -> crate::provider::Provider {
            crate::provider::Provider::Other
        }

        fn model(&self) -> &'static str {
            "mock-model"
        }
    }

    /// The typed turn error's kind is the generated terminal cause, never the
    /// diagnostic sidecar's: a sidecar that names another kind is refused,
    /// so provider facts cannot relabel a terminal. Here the generated cause
    /// is `llm_failure` and the sidecar claims `retry_exhausted`.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn runtime_witness_refuses_a_sidecar_kind_other_than_the_generated_cause() {
        let mut agent = with_test_turn_state_handle(AgentBuilder::new())
            .build_standalone(
                Arc::new(InvalidRequestLlmClient),
                Arc::new(NoTools),
                Arc::new(NoopStore),
            )
            .await;
        agent.set_runtime_execution_kind(Some(crate::lifecycle::RuntimeExecutionKind::ContentTurn));
        let error = agent
            .run("a provider failure no retry clears".to_string().into())
            .await
            .expect_err("the provider failure fails the run");
        let honest = agent
            .take_runtime_terminal_failure_witness()
            .expect("the terminal witness projects")
            .expect("a failed runtime turn carries its typed turn error");
        assert_eq!(honest.kind, crate::TurnTerminalCauseKind::LlmFailure);

        let snapshot = agent
            .execution_snapshot()
            .expect("snapshot projects")
            .expect("the test turn-state handle exposes a snapshot");
        assert_eq!(
            snapshot.terminal_cause_kind,
            Some(crate::TurnTerminalCauseKind::LlmFailure)
        );

        // Re-arm the finished run's witness inputs and offer a sidecar that
        // carries the same provider facts under another kind.
        let mut relabelled = honest;
        relabelled.kind = crate::TurnTerminalCauseKind::RetryExhausted;
        relabelled.retryable = Some(true);
        agent.terminal_error_metadata = Some(relabelled);
        agent.runtime_started_run_id = snapshot.terminal_run_id.clone();
        agent.set_runtime_execution_kind(Some(crate::lifecycle::RuntimeExecutionKind::ContentTurn));
        let error = agent.record_terminal_failure_witness(error);
        assert_eq!(error.provider_error_cause(), None);

        let refused = agent
            .take_runtime_terminal_failure_witness()
            .expect_err("a sidecar kind other than the generated cause is refused");
        assert!(
            matches!(
                &refused,
                AgentError::InternalError(message)
                    if message.contains("disagreed with generated terminal truth")
            ),
            "{refused:?}"
        );

        // The facts the retry-exhausted constructor builds are refused the
        // same way beside this `llm_failure` terminal: it can only describe a
        // terminal the machine itself ended as `retry_exhausted`.
        let retried_failure = AgentError::llm_empty_response("mock");
        let retry_exhausted =
            crate::TurnErrorMetadata::retry_exhausted_from_llm_error(&retried_failure)
                .expect("a completed empty response is a retried class");
        assert_eq!(
            retry_exhausted.provider_error_cause(),
            Some(crate::error::LlmProviderErrorCause::EmptyProviderResponse)
        );
        assert_eq!(
            retry_exhausted.kind,
            crate::TurnTerminalCauseKind::RetryExhausted
        );
        agent.terminal_error_metadata = Some(retry_exhausted);
        agent.runtime_started_run_id = snapshot.terminal_run_id;
        agent.set_runtime_execution_kind(Some(crate::lifecycle::RuntimeExecutionKind::ContentTurn));
        let error = agent.record_terminal_failure_witness(error);
        assert_eq!(error.provider_error_cause(), None);

        let refused = agent
            .take_runtime_terminal_failure_witness()
            .expect_err("retry-exhausted facts beside another generated cause are refused");
        assert!(
            matches!(
                &refused,
                AgentError::InternalError(message)
                    if message.contains("disagreed with generated terminal truth")
            ),
            "{refused:?}"
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn work_authorization_clears_after_completion_and_early_refusal() {
        let client = AttachmentRunClient::new(false);
        let mut agent = with_test_turn_state_handle(AgentBuilder::new())
            .build_standalone(client.clone(), Arc::new(NoTools), Arc::new(NoopStore))
            .await;
        let (tx, _rx) = mpsc::channel(64);
        agent
            .run_with_events_and_work_authorization(
                "allowed mechanics".into(),
                Vec::new(),
                Vec::new(),
                None,
                tx,
                Some(client.work_context()),
            )
            .await
            .expect("ordinary no-tool run completes");
        assert!(client.entered.load(Ordering::SeqCst));
        assert!(agent.tool_dispatch_context.work_authorization().is_none());

        agent.set_runtime_execution_kind(Some(crate::lifecycle::RuntimeExecutionKind::ContentTurn));
        client.entered.store(false, Ordering::SeqCst);
        let (tx, _rx) = mpsc::channel(64);
        let error = agent
            .run_with_events_and_work_authorization(
                "invalid duplicate lowering".into(),
                vec![skill_append(
                    ConversationAppendRole::User,
                    CoreRenderable::text("typed"),
                )],
                vec!["injected".into()],
                None,
                tx,
                Some(attachment_context()),
            )
            .await
            .expect_err("two owners of injected context refuse before execution");
        assert!(matches!(error, AgentError::ConfigError(_)));
        assert!(!client.entered.load(Ordering::SeqCst));
        assert!(agent.tool_dispatch_context.work_authorization().is_none());
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn work_authorization_clears_after_pending_boundary_refusal() {
        let mut agent = with_test_turn_state_handle(AgentBuilder::new())
            .build_standalone(
                Arc::new(StaticLlmClient),
                Arc::new(NoTools),
                Arc::new(NoopStore),
            )
            .await;
        agent.set_runtime_execution_kind(Some(
            crate::lifecycle::RuntimeExecutionKind::ResumePending,
        ));
        let (tx, _rx) = mpsc::channel(64);
        let error = agent
            .run_pending_with_events_and_work_authorization(tx, Some(attachment_context()))
            .await
            .expect_err("empty session has no pending continuation");
        assert!(matches!(error, AgentError::NoPendingBoundary));
        assert!(agent.tool_dispatch_context.work_authorization().is_none());
        agent.set_runtime_execution_kind(Some(
            crate::lifecycle::RuntimeExecutionKind::ResumePending,
        ));
        let failed = agent
            .run_pending_counted_with_work_authorization(Some(attachment_context()))
            .await
            .expect_err("counted preflight also refuses");
        assert!(matches!(*failed.error, AgentError::NoPendingBoundary));
        assert_eq!(failed.model_request_count, Some(0));
        assert!(failed.model_requests.is_empty());
        assert!(agent.tool_dispatch_context.work_authorization().is_none());
        assert!(
            agent
                .tool_dispatch_context
                .prepared_authorization()
                .is_none()
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn dropping_polled_pending_work_run_clears_dispatch_context() {
        let client = AttachmentRunClient::new(true);
        let mut agent = with_test_turn_state_handle(AgentBuilder::new())
            .build_standalone(client.clone(), Arc::new(NoTools), Arc::new(NoopStore))
            .await;
        agent
            .session_mut()
            .push(Message::User(UserMessage::text("pending first turn")));
        agent.set_runtime_execution_kind(Some(
            crate::lifecycle::RuntimeExecutionKind::ResumePending,
        ));
        let (tx, _rx) = mpsc::channel(64);
        let mut run = Box::pin(
            agent.run_pending_with_events_and_work_authorization(tx, Some(client.work_context())),
        );
        assert!(futures::poll!(run.as_mut()).is_pending());
        assert!(client.entered.load(Ordering::SeqCst));
        drop(run);
        assert!(agent.tool_dispatch_context.work_authorization().is_none());
        assert!(
            agent
                .tool_dispatch_context
                .prepared_authorization()
                .is_none()
        );
    }

    struct CountingLlmClient {
        calls: std::sync::atomic::AtomicUsize,
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl AgentLlmClient for CountingLlmClient {
        async fn stream_response(
            &self,
            messages: &[Message],
            tools: &[Arc<ToolDef>],
            max_tokens: u32,
            temperature: Option<f32>,
            provider_params: Option<&crate::lifecycle::run_primitive::ProviderParamsOverride>,
        ) -> Result<super::super::LlmStreamResult, AgentError> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            StaticLlmClient
                .stream_response(messages, tools, max_tokens, temperature, provider_params)
                .await
        }

        fn provider(&self) -> crate::provider::Provider {
            crate::provider::Provider::Other
        }

        fn model(&self) -> &'static str {
            "mock-model"
        }
    }

    /// An explicit, nonempty skill selection on an agent built without a skill
    /// engine fails with the typed `NoSkillEngine` reason, emits the native
    /// `SkillResolutionFailed` event, and never reaches the provider. The old
    /// behavior returned an empty activation and ran an ordinary turn.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn explicit_skill_selection_without_engine_fails_typed_before_provider() {
        let client = Arc::new(CountingLlmClient {
            calls: std::sync::atomic::AtomicUsize::new(0),
        });
        let mut agent = with_test_turn_state_handle(AgentBuilder::new())
            .build_standalone(client.clone(), Arc::new(NoTools), Arc::new(NoopStore))
            .await;
        let first = fixture_skill_key("email-extractor");
        let second = fixture_skill_key("other-skill");
        agent.pending_skill_references = Some(vec![first.clone(), second.clone()]);
        let before = agent.session().messages().to_vec();

        let (tx, mut rx) = mpsc::channel::<AgentEvent>(64);
        let err = agent
            .run_with_events("selected prompt".into(), tx)
            .await
            .expect_err("explicit selection without an engine must fail");

        let expected_reason = crate::event::SkillResolutionFailureReason::NoSkillEngine {
            requested: vec![first.clone(), second],
        };
        match &err {
            AgentError::SkillResolutionFailed { skill_key, reason } => {
                assert_eq!(skill_key.as_ref(), Some(&first));
                assert_eq!(reason.as_ref(), &expected_reason);
            }
            other => panic!("expected typed SkillResolutionFailed, got {other:?}"),
        }
        assert_eq!(
            client.calls.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "the provider must not be called for an unresolvable selection"
        );
        assert!(agent.pending_skill_references.is_none());
        assert_eq!(agent.session().messages(), before);

        let mut failures = 0;
        while let Ok(event) = rx.try_recv() {
            match event {
                AgentEvent::SkillResolutionFailed { skill_key, reason } => {
                    failures += 1;
                    assert_eq!(skill_key, Some(first.clone()));
                    assert_eq!(reason, expected_reason);
                }
                AgentEvent::SkillsResolved { .. } => panic!("no activation without an engine"),
                _ => {}
            }
        }
        assert_eq!(failures, 1);
    }

    /// A fork seed this release cannot read (one a later release wrote,
    /// read after a downgrade) does not stop the session: the seed is
    /// dropped, the child is told once, by a fork notice of its own, that its
    /// fork context could not be read, and its runs go on.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn an_unreadable_fork_seed_is_dropped_with_one_notice_and_runs_go_on() {
        let mut agent = with_test_turn_state_handle(AgentBuilder::new())
            .build_standalone(
                Arc::new(StaticLlmClient),
                Arc::new(NoTools),
                Arc::new(NoopStore),
            )
            .await;
        agent
            .session_mut()
            .try_set_metadata(
                crate::fork_notice::SESSION_FORK_SEED_KEY,
                serde_json::json!({"fork": "a_kind_from_a_later_release"}),
            )
            .expect("the seed is recorded");
        for prompt in ["first", "second"] {
            let (tx, _rx) = mpsc::channel::<AgentEvent>(64);
            agent
                .run_with_events(prompt.into(), tx)
                .await
                .expect("an unreadable seed does not fail the run");
        }
        assert!(
            agent
                .session()
                .metadata()
                .get(crate::fork_notice::SESSION_FORK_SEED_KEY)
                .is_none(),
            "the unreadable seed is dropped"
        );
        let child = agent.session().id().clone();
        let notices = agent
            .session()
            .messages()
            .iter()
            .filter(|message| {
                matches!(
                    message,
                    Message::SystemNotice(notice)
                        if notice.blocks.iter().any(|block| matches!(
                            block,
                            crate::types::SystemNoticeBlock::ForkBoundary(fork)
                                if fork.child_session_id == child
                                    && fork.summary.contains("fork context")
                        ))
                )
            })
            .count();
        assert_eq!(notices, 1, "the child is told once, by its own fork notice");
    }

    /// A fork seed this release cannot read, a corrupt one or one a later
    /// release wrote, carries nothing: the child gets a fork notice of its
    /// own that carries nothing, so every row it held stays copied history,
    /// and no request of the child carries the body of a skill those rows
    /// loaded, even when the seed says the skill is carried.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn an_unreadable_fork_seed_keeps_copied_skill_bodies_from_the_model() {
        const SKILL_SOURCE: &str = "dc256086-0d2f-4f61-a307-320d4148107f";
        const LOADED_BODY: &str = "COPIED-SKILL-BODY-MARKER";
        const CONTEXT_BODY: &str = "COPIED-SKILL-CONTEXT-MARKER";

        struct RecordingLlmClient(std::sync::Mutex<Vec<Vec<Message>>>);

        #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
        #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
        impl AgentLlmClient for RecordingLlmClient {
            async fn stream_response(
                &self,
                messages: &[Message],
                _tools: &[Arc<ToolDef>],
                _max_tokens: u32,
                _temperature: Option<f32>,
                _provider_params: Option<&crate::lifecycle::run_primitive::ProviderParamsOverride>,
            ) -> Result<super::super::LlmStreamResult, AgentError> {
                self.0.lock().unwrap().push(messages.to_vec());
                Ok(super::super::LlmStreamResult::new(
                    vec![AssistantBlock::Text {
                        text: "ok".to_string(),
                        meta: None,
                    }],
                    StopReason::EndTurn,
                    normalized_test_usage(self, Usage::default()),
                ))
            }

            fn provider(&self) -> crate::provider::Provider {
                crate::provider::Provider::Other
            }

            fn model(&self) -> &'static str {
                "mock-model"
            }
        }

        let skill = fixture_skill_key("pdf-processing");
        let corrupt_seed = serde_json::json!("not a fork seed");
        // A later release's seed: a source-tools status this release does
        // not know, and the skill carried.
        let later_release_seed = serde_json::json!({
            "fork": "transcript",
            "source": {"session_id": crate::types::SessionId::new().to_string()},
            "skills_carried": [{"source_uuid": SKILL_SOURCE, "skill_name": "pdf-processing"}],
            "source_tools": {"status": "read_from_member_host", "names": []},
        });
        for seed in [corrupt_seed, later_release_seed] {
            let client = Arc::new(RecordingLlmClient(std::sync::Mutex::new(Vec::new())));
            let mut agent = with_test_turn_state_handle(AgentBuilder::new())
                .build_standalone(client.clone(), Arc::new(NoTools), Arc::new(NoopStore))
                .await;
            let copied = agent.session_mut();
            copied.push(Message::User(UserMessage::text("load the skill")));
            copied.push(Message::BlockAssistant(BlockAssistantMessage::new(
                vec![AssistantBlock::ToolUse {
                    id: "load-1".to_string(),
                    name: crate::skills::LOAD_SKILL_TOOL_NAME.to_string(),
                    args: to_raw_value(&serde_json::json!({
                        "source_uuid": SKILL_SOURCE,
                        "skill_name": "pdf-processing",
                    }))
                    .unwrap(),
                    meta: None,
                }],
                StopReason::ToolUse,
            )));
            copied.push(Message::ToolResults {
                results: vec![crate::types::ToolResult::new(
                    "load-1".to_string(),
                    LOADED_BODY.to_string(),
                    false,
                )],
                created_at: crate::types::message_timestamp_now(),
            });
            let mut with_context = UserMessage::text("a turn with skill context");
            with_context
                .content
                .push(crate::types::ContentBlock::SkillContext {
                    skill_key: skill.clone(),
                    text: CONTEXT_BODY.to_string(),
                });
            copied.push(Message::User(with_context));
            copied.push(Message::BlockAssistant(BlockAssistantMessage::new(
                vec![AssistantBlock::Text {
                    text: "loaded".to_string(),
                    meta: None,
                }],
                StopReason::EndTurn,
            )));
            copied
                .try_set_metadata(crate::fork_notice::SESSION_FORK_SEED_KEY, seed.clone())
                .expect("the seed is recorded");
            for prompt in ["first", "second"] {
                let (tx, _rx) = mpsc::channel::<AgentEvent>(64);
                agent
                    .run_with_events(prompt.into(), tx)
                    .await
                    .expect("an unreadable seed does not fail the run");
            }

            let requests = client.0.lock().unwrap().clone();
            assert_eq!(requests.len(), 2, "one request per run ({seed})");
            for request in &requests {
                let text = serde_json::to_string(request).unwrap();
                assert!(
                    !text.contains(LOADED_BODY) && !text.contains(CONTEXT_BODY),
                    "no copied skill body reaches the model ({seed}): {text}"
                );
                assert!(
                    text.contains(&format!(
                        "skill {skill} was loaded here; its body is not carried into this fork"
                    )),
                    "the copied result names the skill ({seed}): {text}"
                );
            }
            let child = agent.session().id().clone();
            let (_, notice) =
                crate::fork_notice::own_fork_notice(agent.session().messages(), &child)
                    .expect("the child holds a fork notice of its own");
            assert!(
                notice.instructions_carried.is_empty()
                    && notice.skills_carried.is_empty()
                    && notice.injected_rows_carried == 0
                    && notice.source.member.is_none()
                    && notice.source.session_id.is_none(),
                "the notice carries nothing and names no source ({seed}): {notice:?}"
            );
            assert_eq!(
                serde_json::to_value(&notice.tools).unwrap(),
                serde_json::json!({"comparison": "not_compared", "reason": "seed_unreadable"}),
                "the notice says the seed could not be read ({seed})"
            );
            assert!(
                notice.summary.contains("could not be read"),
                "{}",
                notice.summary
            );
        }
    }

    /// Without an engine, a turn that selects no skills still runs normally.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn empty_skill_selection_without_engine_runs_ordinary_turn() {
        let client = Arc::new(CountingLlmClient {
            calls: std::sync::atomic::AtomicUsize::new(0),
        });
        let mut agent = with_test_turn_state_handle(AgentBuilder::new())
            .build_standalone(client.clone(), Arc::new(NoTools), Arc::new(NoopStore))
            .await;
        agent.pending_skill_references = Some(Vec::new());
        let (tx, _rx) = mpsc::channel::<AgentEvent>(64);
        agent
            .run_with_events("plain prompt".into(), tx)
            .await
            .expect("an empty selection is an ordinary turn");
        assert_eq!(client.calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    /// Row #65: a failing `skill_references` resolution emits the typed
    /// `SkillResolutionFailed` event (carrying the typed `SkillKey` + typed
    /// reason). The old behavior only logged and returned the input untouched,
    /// so no event reaches the channel — this test fails on that behavior.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn failed_skill_resolution_emits_typed_failure_event() {
        let mut agent = build_agent_with_engine(FailingSkillEngine).await;
        let key = fixture_skill_key("email-extractor");
        agent.pending_skill_references = Some(vec![key.clone()]);

        let (tx, mut rx) = mpsc::channel::<AgentEvent>(8);
        let err = agent
            .resolve_pending_skill_context(Some(&tx))
            .await
            .expect_err("skill resolution failures must fail closed");
        drop(tx);

        match err {
            AgentError::SkillResolutionFailed {
                skill_key: Some(failed_key),
                reason,
            } => match *reason {
                crate::event::SkillResolutionFailureReason::NotFound { key: missing_key } => {
                    assert_eq!(failed_key, key);
                    assert_eq!(missing_key, key);
                }
                other => panic!("unexpected skill resolution reason: {other:?}"),
            },
            other => panic!("unexpected skill resolution error: {other:?}"),
        }

        let mut events = Vec::new();
        while let Ok(event) = rx.try_recv() {
            events.push(event);
        }

        let failure = events
            .iter()
            .find_map(|event| match event {
                AgentEvent::SkillResolutionFailed {
                    skill_key, reason, ..
                } => Some((skill_key.clone(), reason.clone())),
                _ => None,
            })
            .expect("failed resolution must emit a typed SkillResolutionFailed event");

        assert_eq!(
            failure.0,
            Some(key.clone()),
            "event must carry the typed SkillKey we attempted to resolve"
        );
        assert_eq!(
            failure.1,
            crate::event::SkillResolutionFailureReason::NotFound { key },
            "event must carry the typed failure reason, not a stringified log"
        );
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, AgentEvent::SkillsResolved { .. })),
            "a failed resolution must not also report a successful activation"
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn run_fails_closed_when_per_turn_skill_resolution_fails() {
        let mut agent = build_agent_with_engine(FailingSkillEngine).await;
        let key = fixture_skill_key("email-extractor");
        agent.pending_skill_references = Some(vec![key.clone()]);
        let initial_message_count = agent.session().messages().len();

        let (tx, mut rx) = mpsc::channel::<AgentEvent>(8);
        let err = agent
            .run_with_events("hello".to_string().into(), tx)
            .await
            .expect_err("missing per-turn skill refs must fail the run");

        match err {
            AgentError::SkillResolutionFailed {
                skill_key: Some(failed_key),
                reason,
            } => match *reason {
                crate::event::SkillResolutionFailureReason::NotFound { key: missing_key } => {
                    assert_eq!(failed_key, key);
                    assert_eq!(missing_key, key);
                }
                other => panic!("unexpected skill resolution reason: {other:?}"),
            },
            other => panic!("unexpected skill resolution error: {other:?}"),
        }
        assert_eq!(
            agent.session().messages().len(),
            initial_message_count,
            "failed per-turn skill resolution must not commit the user message"
        );

        let mut saw_skill_failure = false;
        let mut saw_run_failed = false;
        let mut saw_run_started = false;
        while let Ok(event) = rx.try_recv() {
            match event {
                AgentEvent::SkillResolutionFailed { .. } => saw_skill_failure = true,
                AgentEvent::RunFailed { error_report, .. } => {
                    saw_run_failed = true;
                    assert_eq!(error_report.class, crate::event::AgentErrorClass::Skill);
                }
                AgentEvent::RunStarted { .. } => saw_run_started = true,
                _ => {}
            }
        }

        assert!(
            saw_skill_failure,
            "typed skill failure event should be emitted"
        );
        assert!(saw_run_failed, "run should terminalize with RunFailed");
        assert!(
            !saw_run_started,
            "run must fail before publishing RunStarted"
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn runtime_transcript_identity_is_persisted_on_user_and_assistant_messages() {
        let mut agent = build_agent_with_engine(SucceedingSkillEngine).await;
        let interaction_id = crate::interaction::InteractionId(uuid::Uuid::from_u128(0xfeed_beef));
        let objective_id = crate::interaction::ObjectiveId(uuid::Uuid::from_u128(0xfeed_bee0));
        let realtime_origin = crate::types::RealtimeMessageOrigin::new(
            agent.session().id().clone(),
            crate::LiveChannelId::new("lineage-test-channel"),
            7,
        )
        .with_context_observation(crate::types::LiveContextObservationId::new(
            "lineage-test",
            crate::LiveChannelId::new("lineage-test-channel"),
        ))
        .with_provider_item_ids(vec![
            "provider-item-a".to_string(),
            "provider-item-b".to_string(),
        ]);
        let transcript_identity = crate::types::TranscriptMessageIdentity {
            realtime_origin: Some(realtime_origin),
            interaction_id: Some(interaction_id),
            run_id: None,
            objective_id: Some(objective_id),
            turn_input: None,
            requester: None,
        };

        let (tx, mut rx) = mpsc::channel::<AgentEvent>(64);
        agent
            .run_with_events_and_typed_turn_appends(
                "Still here.".to_string().into(),
                Vec::new(),
                Vec::new(),
                Some(transcript_identity.clone()),
                tx,
            )
            .await
            .expect("mock turn should complete");

        let user = agent
            .session()
            .messages()
            .iter()
            .find_map(|message| match message {
                Message::User(message) => Some(message),
                _ => None,
            })
            .expect("turn should persist a user transcript message");
        assert_eq!(
            user.identity.interaction_id,
            Some(interaction_id),
            "runtime-stamped interaction id must survive into persisted user history"
        );
        assert_eq!(user.identity.run_id, None);
        assert_eq!(user.identity, transcript_identity);

        let assistant = agent
            .session()
            .messages()
            .iter()
            .rev()
            .find_map(|message| match message {
                Message::BlockAssistant(message) => Some(message),
                _ => None,
            })
            .expect("turn should persist a block assistant transcript message");
        assert_eq!(
            assistant.identity.interaction_id,
            Some(interaction_id),
            "persisted assistant history must carry the same id as live InteractionComplete"
        );
        assert!(
            assistant.identity.run_id.is_some(),
            "assistant transcript identity must include the concrete run id for exact run-scoped joins"
        );
        assert_eq!(
            assistant.identity.objective_id,
            transcript_identity.objective_id
        );
        assert_eq!(
            assistant.identity.realtime_origin,
            transcript_identity.realtime_origin
        );
        let expected = serde_json::to_value(&assistant.identity).unwrap();
        let mut events = Vec::new();
        while let Ok(event) = rx.try_recv() {
            events.push(serde_json::to_value(event).unwrap());
        }
        let starts = events
            .iter()
            .filter(|event| event["type"] == "run_started")
            .collect::<Vec<_>>();
        assert_eq!(starts.len(), 1);
        assert_eq!(starts[0]["identity"], expected);
        let complete = events
            .iter()
            .find(|event| event["type"] == "run_completed")
            .unwrap();
        assert_eq!(complete["identity"], expected);
        let start_index = events
            .iter()
            .position(|event| event["type"] == "run_started")
            .unwrap();
        let first_output = events
            .iter()
            .position(|event| {
                matches!(
                    event["type"].as_str(),
                    Some(
                        "text_delta"
                            | "text_complete"
                            | "reasoning_delta"
                            | "tool_call_requested"
                            | "assistant_image_appended"
                    )
                )
            })
            .unwrap();
        assert!(start_index < first_output);
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn peer_notice_ids_do_not_override_runtime_owned_run_lineage() {
        let mut agent = build_agent_with_engine(SucceedingSkillEngine).await;
        let owner_id = crate::interaction::InteractionId(uuid::Uuid::from_u128(0xfeed_2001));
        let notice_id = uuid::Uuid::from_u128(0xfeed_2002).to_string();
        let comms: crate::types::SystemNoticeBlock = serde_json::from_value(serde_json::json!({
            "type": "comms", "kind": "request", "direction": "incoming",
            "request_id": notice_id, "content": [{"type": "text", "text": "same text"}],
        }))
        .unwrap();
        let (tx, mut rx) = mpsc::channel(64);
        agent
            .run_with_events_and_typed_turn_appends(
                "same text".into(),
                vec![ConversationAppend {
                    runtime_source: None,
                    role: ConversationAppendRole::SystemNotice,
                    content: CoreRenderable::SystemNotice {
                        kind: crate::types::SystemNoticeKind::Comms,
                        body: Some("Peer request".into()),
                        blocks: vec![comms],
                    },
                    identity: None,
                }],
                Vec::new(),
                Some(TranscriptMessageIdentity {
                    interaction_id: Some(owner_id),
                    ..Default::default()
                }),
                tx,
            )
            .await
            .unwrap();
        let mut events = Vec::new();
        while let Ok(event) = rx.try_recv() {
            events.push(serde_json::to_value(event).unwrap());
        }
        let ingestion = events
            .iter()
            .find(|event| event["type"] == "peer_content_ingested")
            .unwrap();
        assert_eq!(ingestion["request_id"], notice_id);
        let start = events
            .iter()
            .find(|event| event["type"] == "run_started")
            .unwrap();
        assert_eq!(start["identity"]["interaction_id"], owner_id.to_string());
        assert_ne!(start["identity"]["interaction_id"], ingestion["request_id"]);
        let assistant = agent
            .session()
            .messages()
            .iter()
            .rev()
            .find_map(|message| match message {
                Message::BlockAssistant(message) => Some(message),
                _ => None,
            })
            .unwrap();
        assert_eq!(
            start["identity"],
            serde_json::to_value(&assistant.identity).unwrap()
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn equal_content_in_distinct_interactions_retains_distinct_live_lineage() {
        let mut agent = build_agent_with_engine(SucceedingSkillEngine).await;
        let mut run_ids = Vec::new();
        for value in [0xfeed_3001, 0xfeed_3002] {
            let interaction_id = crate::interaction::InteractionId(uuid::Uuid::from_u128(value));
            let (tx, mut rx) = mpsc::channel(64);
            agent
                .run_with_events_and_typed_turn_appends(
                    "same text".into(),
                    Vec::new(),
                    Vec::new(),
                    Some(TranscriptMessageIdentity {
                        interaction_id: Some(interaction_id),
                        ..Default::default()
                    }),
                    tx,
                )
                .await
                .unwrap();
            let mut events = Vec::new();
            while let Ok(event) = rx.try_recv() {
                events.push(serde_json::to_value(event).unwrap());
            }
            let start = events
                .iter()
                .find(|event| event["type"] == "run_started")
                .unwrap();
            let end = events
                .iter()
                .find(|event| event["type"] == "run_completed")
                .unwrap();
            assert_eq!(
                start["identity"]["interaction_id"],
                interaction_id.to_string()
            );
            assert_eq!(start["identity"], end["identity"]);
            assert!(start["identity"]["run_id"].is_string());
            run_ids.push(start["identity"]["run_id"].clone());
        }
        assert_ne!(run_ids[0], run_ids[1]);
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn run_failure_carries_the_exact_started_identity() {
        let mut agent = build_agent_with_engine(SucceedingSkillEngine).await;
        let interaction_id = crate::interaction::InteractionId(uuid::Uuid::from_u128(0xfeed_4001));
        let run_id = crate::lifecycle::RunId::new();
        agent.set_active_transcript_identity(Some(TranscriptMessageIdentity {
            interaction_id: Some(interaction_id),
            ..Default::default()
        }));
        agent.runtime_started_run_id = Some(run_id.clone());
        let (tx, mut rx) = mpsc::channel(8);
        agent
            .emit_run_failed_event(&AgentError::ConfigError("after start".into()), Some(&tx))
            .await;
        let event = serde_json::to_value(rx.recv().await.unwrap()).unwrap();
        assert_eq!(
            event["identity"]["interaction_id"],
            interaction_id.to_string()
        );
        assert_eq!(event["identity"]["run_id"], run_id.to_string());
    }

    fn subscribe_tap(
        agent: &Agent<StaticLlmClient, NoTools, NoopStore>,
    ) -> mpsc::Receiver<AgentEvent> {
        let (tap_tx, tap_rx) = mpsc::channel(16);
        *agent.event_tap().lock() = Some(crate::event_tap::EventTapState {
            tx: tap_tx,
            truncated: std::sync::atomic::AtomicBool::new(false),
        });
        tap_rx
    }

    fn lifecycle_kinds(rx: &mut mpsc::Receiver<AgentEvent>) -> Vec<&'static str> {
        let mut kinds = Vec::new();
        while let Ok(event) = rx.try_recv() {
            kinds.push(match event {
                AgentEvent::RunStarted { .. } => "started",
                AgentEvent::RunFailed { .. } => "failed",
                AgentEvent::RunCompleted { .. } => "completed",
                _ => continue,
            });
        }
        kinds
    }

    /// #1233: the tap is offered a lifecycle event before the stream send
    /// resolves. A hard interrupt that drops the run mid-send of its own
    /// `RunFailed` leaves the tap holding that terminal and the stream
    /// without one: the dropped-run terminal goes to the stream only, so each
    /// sink ends with exactly one terminal.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn a_terminal_dropped_mid_send_is_owed_to_the_stream_only() {
        let mut agent = build_agent_with_engine(SucceedingSkillEngine).await;
        let mut tap = subscribe_tap(&agent);
        agent.runtime_started_run_id = Some(crate::lifecycle::RunId::new());
        let (tx, mut rx) = mpsc::channel(1);
        agent
            .emit_run_started_event(
                RunInput::Content {
                    content: "go".to_string().into(),
                },
                None,
                Some(&tx),
            )
            .await;
        // The stream is full, so the terminal's send parks after the tap got it.
        {
            let failed = agent.emit_run_failed_event(&AgentError::Cancelled, Some(&tx));
            tokio::pin!(failed);
            tokio::select! {
                biased;
                () = &mut failed => panic!("the full stream parks the send"),
                () = std::future::ready(()) => {}
            }
        }
        assert_eq!(lifecycle_kinds(&mut tap), vec!["started", "failed"]);
        assert_eq!(lifecycle_kinds(&mut rx), vec!["started"]);

        let owed = agent.cancel_dropped_run();
        assert!(
            matches!(owed, Some(AgentEvent::RunFailed { .. })),
            "the stream is still owed the terminal: {owed:?}"
        );
        assert!(
            lifecycle_kinds(&mut tap).is_empty(),
            "the tap already holds the run's terminal"
        );
    }

    /// #1233: a drop mid-send of `RunStarted` leaves the stream without the
    /// run's start. The stream then gets no terminal either, while the tap,
    /// which saw the start, gets one.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn a_start_dropped_mid_send_owes_the_stream_no_terminal() {
        let mut agent = build_agent_with_engine(SucceedingSkillEngine).await;
        let mut tap = subscribe_tap(&agent);
        agent.runtime_started_run_id = Some(crate::lifecycle::RunId::new());
        let (tx, mut rx) = mpsc::channel(1);
        tx.send(AgentEvent::TextDelta {
            delta: "filler".to_string(),
            assistant_message_id: None,
        })
        .await
        .unwrap();
        {
            let started = agent.emit_run_started_event(
                RunInput::Content {
                    content: "go".to_string().into(),
                },
                None,
                Some(&tx),
            );
            tokio::pin!(started);
            tokio::select! {
                biased;
                () = &mut started => panic!("the full stream parks the send"),
                () = std::future::ready(()) => {}
            }
        }
        assert!(agent.cancel_dropped_run().is_none());
        assert_eq!(lifecycle_kinds(&mut tap), vec!["started", "failed"]);
        assert!(lifecycle_kinds(&mut rx).is_empty());
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn failure_before_execution_keeps_interaction_without_inventing_a_run() {
        let mut agent = build_agent_with_engine(SucceedingSkillEngine).await;
        let interaction_id = crate::interaction::InteractionId(uuid::Uuid::from_u128(0xfeed_1001));
        agent.set_active_transcript_identity(Some(TranscriptMessageIdentity {
            interaction_id: Some(interaction_id),
            run_id: Some(crate::lifecycle::RunId::new()),
            ..Default::default()
        }));
        let (tx, mut rx) = mpsc::channel(8);
        agent
            .emit_run_failed_event(&AgentError::ConfigError("before start".into()), Some(&tx))
            .await;
        let event = serde_json::to_value(rx.recv().await.unwrap()).unwrap();
        assert_eq!(
            event["identity"]["interaction_id"],
            interaction_id.to_string()
        );
        assert!(event["identity"].get("run_id").is_none());
    }

    /// Ask-15 addendum pin: a committed turn's interaction id survives the
    /// full persist → reload cycle on the transcript messages (the exact
    /// read a console session-history backfill performs), so backfilled
    /// frames can be stamped with the same id as the live
    /// `InteractionComplete` frames.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn transcript_interaction_id_survives_session_persist_reload() {
        let mut agent = build_agent_with_engine(SucceedingSkillEngine).await;
        let interaction_id = crate::interaction::InteractionId(uuid::Uuid::from_u128(0xfeed_f00d));
        let transcript_identity = crate::types::TranscriptMessageIdentity {
            realtime_origin: None,
            interaction_id: Some(interaction_id),
            run_id: None,
            objective_id: None,
            turn_input: None,
            requester: None,
        };

        let (tx, _rx) = mpsc::channel::<AgentEvent>(8);
        agent
            .run_with_events_and_typed_turn_appends(
                "Commit me durably.".to_string().into(),
                Vec::new(),
                Vec::new(),
                Some(transcript_identity),
                tx,
            )
            .await
            .expect("mock turn should complete");

        // Persist + reload: the canonical session wire round-trip every
        // session store implementation flows through.
        let persisted = serde_json::to_value(agent.session())
            .expect("session should serialize for persistence");
        let reloaded: crate::session::Session =
            serde_json::from_value(persisted).expect("persisted session should reload");

        let user = reloaded
            .messages()
            .iter()
            .find_map(|message| match message {
                Message::User(message) => Some(message),
                _ => None,
            })
            .expect("reloaded transcript should carry the user message");
        assert_eq!(
            user.identity.interaction_id,
            Some(interaction_id),
            "the reloaded user message must carry the committed interaction id"
        );

        let assistant = reloaded
            .messages()
            .iter()
            .rev()
            .find_map(|message| match message {
                Message::BlockAssistant(message) => Some(message),
                _ => None,
            })
            .expect("reloaded transcript should carry the assistant message");
        assert_eq!(
            assistant.identity.interaction_id,
            Some(interaction_id),
            "the reloaded assistant message must carry the committed interaction id"
        );
        assert!(
            assistant.identity.run_id.is_some(),
            "the reloaded assistant message must keep the resolving run id"
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn append_assistant_blocks_effect_stamps_active_transcript_identity_and_run_id() {
        let mut agent = build_agent_with_engine(SucceedingSkillEngine).await;
        let interaction_id = crate::interaction::InteractionId(uuid::Uuid::from_u128(0xfeed_cafe));
        let run_id = crate::lifecycle::RunId::new();
        agent.set_active_transcript_identity(Some(crate::types::TranscriptMessageIdentity {
            realtime_origin: None,
            interaction_id: Some(interaction_id),
            run_id: None,
            objective_id: None,
            turn_input: None,
            requester: None,
        }));

        agent
            .apply_session_effects(
                &[crate::ops::SessionEffect::AppendAssistantBlocks {
                    blocks: vec![AssistantBlock::Text {
                        text: "effect assistant".to_string(),
                        meta: None,
                    }],
                }],
                Some(&run_id),
            )
            .expect("assistant append effect should apply");

        let assistant = agent
            .session()
            .messages()
            .iter()
            .rev()
            .find_map(|message| match message {
                Message::BlockAssistant(message) => Some(message),
                _ => None,
            })
            .expect("effect should persist a block assistant message");
        assert_eq!(assistant.identity.interaction_id, Some(interaction_id));
        assert_eq!(assistant.identity.run_id, Some(run_id));
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn noncommitting_live_bridge_rejects_deferred_tool_effect_without_mutation() {
        let mut agent = build_agent_with_engine(SucceedingSkillEngine).await;
        let session_before = serde_json::to_value(agent.session()).expect("serialize session");
        let tool_scope_before = agent.tool_scope_snapshot();
        agent.noncommitting_live_bridge_run = true;

        let error = agent
            .apply_session_effects(
                &[crate::ops::SessionEffect::RequestDeferredTools {
                    authorities: vec![crate::DeferredToolLoadAuthority::new(
                        "deferred_tool",
                        crate::ToolVisibilityWitness {
                            last_seen_provenance: Some(crate::ToolProvenance {
                                kind: crate::ToolSourceKind::Callback,
                                source_id: "bridge-effect-test".into(),
                                artifact: None,
                            }),
                        },
                    )],
                }],
                None,
            )
            .expect_err("noncommitting bridge must reject deferred-tool mutation");

        assert!(error.to_string().contains("may not mutate deferred-tool"));
        assert_eq!(
            serde_json::to_value(agent.session()).expect("serialize session after rejection"),
            session_before
        );
        assert_eq!(agent.tool_scope_snapshot(), tool_scope_before);

        let mob_authority = crate::service::MobToolAuthorityContext::generated_for_test(
            crate::service::OpaquePrincipalToken::new("bridge-effect-test"),
            true,
            true,
            true,
            std::collections::BTreeSet::new(),
            std::collections::BTreeMap::new(),
            None,
            None,
        );
        let error = agent
            .apply_session_effects(
                &[crate::ops::SessionEffect::ReplaceMobToolAuthorityContext {
                    authority_context: mob_authority,
                }],
                None,
            )
            .expect_err("noncommitting bridge must reject mob authority mutation");
        assert!(error.to_string().contains("may not mutate deferred-tool"));
        assert_eq!(
            serde_json::to_value(agent.session())
                .expect("serialize session after second rejection"),
            session_before
        );
        assert_eq!(agent.tool_scope_snapshot(), tool_scope_before);
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn live_bridge_cancellation_preserves_pending_ordinary_transient_context_boundary() {
        let skill_runtime = Arc::new(SkillRuntime::new(Arc::new(SucceedingSkillEngine)));
        let mut agent = with_test_turn_state_handle(AgentBuilder::new())
            .with_skill_engine(skill_runtime)
            .build_standalone(
                Arc::new(PendingLlmClient),
                Arc::new(NoTools),
                Arc::new(NoopStore),
            )
            .await;
        let ordinary_context_state = agent.transient_turn_context_state();
        let ordinary_run_id = crate::RunId::new();
        ordinary_context_state
            .open_next_boundary(&ordinary_run_id)
            .expect("open ordinary context boundary");
        let prepare_state = ordinary_context_state.clone();
        let prepare_run_id = ordinary_run_id.clone();
        let prepare_task = tokio::spawn(async move {
            prepare_state
                .prepare_active_turn_boundary(
                    &prepare_run_id,
                    crate::lifecycle::TurnBoundaryDelivery::RequestOnly(vec![
                        crate::lifecycle::run_primitive::TurnRequestContext::new(
                            "ordinary pending context",
                        )
                        .expect("context"),
                    ]),
                )
                .await
        });
        tokio::task::yield_now().await;
        let take_state = ordinary_context_state.clone();
        let take_run_id = ordinary_run_id.clone();
        let take_task = tokio::spawn(async move {
            take_state
                .take_pending_at_exact_boundary(
                    &take_run_id,
                    crate::lifecycle::boundary_delivery::BoundaryDeliveryAcceptance::RequestOnlyAndDurable,
                )
                .await
        });
        let mut prepared = tokio::time::timeout(std::time::Duration::from_secs(1), prepare_task)
            .await
            .expect("ordinary context preparation parked")
            .expect("preparation task")
            .expect("prepare ordinary context");

        let snapshot = agent.session().clone();
        let revision = snapshot
            .canonical_context_revision()
            .expect("canonical revision");
        let (_cancel_tx, cancel_rx) = tokio::sync::watch::channel(true);
        let cancelled = agent
            .run_live_bridge_noncommitting(
                snapshot.clone(),
                "temporary bridge request".to_string().into(),
                crate::LiveBridgeToolDispatchAdmission::__test_new(
                    "ordinary-context-preservation",
                    Arc::new(AllowBridgeDispatch),
                ),
                crate::LiveBridgeNoncommittingRunPermit::__test_new(
                    "ordinary-context-preservation",
                    snapshot.id().clone(),
                    revision,
                ),
                cancel_rx,
            )
            .await
            .expect_err("pre-signalled bridge cancellation");
        assert!(matches!(cancelled, AgentError::Cancelled));

        crate::lifecycle::core_executor::CoreBoundaryStageCommitAuthority::commit(&mut prepared)
            .expect("commit original ordinary context boundary");
        let contexts = tokio::time::timeout(std::time::Duration::from_secs(1), take_task)
            .await
            .expect("ordinary boundary resumed")
            .expect("take task")
            .expect("take original ordinary context");
        assert!(contexts.durable.is_empty());
        let contexts = contexts.request_only;
        assert_eq!(contexts.len(), 1);
        assert_eq!(contexts[0].as_str(), "ordinary pending context");
        assert!(
            ordinary_context_state
                .take_pending_at_exact_boundary(
                    &ordinary_run_id,
                    crate::lifecycle::boundary_delivery::BoundaryDeliveryAcceptance::RequestOnlyAndDurable,
                )
                .await
                .is_err(),
            "original ordinary context request must resolve exactly once"
        );
    }

    /// Ask 1 direct-path lowering: each injected-context entry materializes as
    /// a SEPARATE typed injected-context user-channel message immediately
    /// BEFORE the turn's user message, in delivery order.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn direct_path_materializes_injected_context_before_user_message() {
        let mut agent = build_agent_with_engine(SucceedingSkillEngine).await;

        let (tx, _rx) = mpsc::channel::<AgentEvent>(8);
        agent
            .run_with_events_and_typed_turn_appends(
                "the actual prompt".to_string().into(),
                Vec::new(),
                vec![
                    "first ambient entry".to_string().into(),
                    crate::types::ContentInput::Blocks(vec![crate::types::ContentBlock::Text {
                        text: "second ambient entry".to_string(),
                    }]),
                ],
                None,
                tx,
            )
            .await
            .expect("mock turn should complete");

        let user_messages: Vec<&crate::types::UserMessage> = agent
            .session()
            .messages()
            .iter()
            .filter_map(|message| match message {
                Message::User(message) => Some(message),
                _ => None,
            })
            .collect();
        assert_eq!(
            user_messages.len(),
            3,
            "two injected-context messages plus the turn's user message"
        );
        assert!(
            user_messages[0].transcript_role.is_injected_context(),
            "first injected entry must carry the typed injected-context role"
        );
        assert_eq!(user_messages[0].text_content(), "first ambient entry");
        assert!(
            user_messages[1].transcript_role.is_injected_context(),
            "second injected entry must carry the typed injected-context role"
        );
        assert_eq!(user_messages[1].text_content(), "second ambient entry");
        assert!(
            user_messages[2].transcript_role.is_conversational(),
            "the turn's user message stays conversational"
        );
        assert_eq!(user_messages[2].text_content(), "the actual prompt");
    }

    /// Exactly one lowering owner per mode: when the runtime authored the
    /// turn's typed appends, a direct-path injected-context carrier must fail
    /// closed instead of double-appending or silently dropping.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn injected_context_with_typed_turn_appends_fails_closed() {
        let mut agent = build_agent_with_engine(SucceedingSkillEngine).await;
        let initial_message_count = agent.session().messages().len();

        let (tx, _rx) = mpsc::channel::<AgentEvent>(8);
        let err = agent
            .run_with_events_and_typed_turn_appends(
                "prompt".to_string().into(),
                vec![crate::lifecycle::run_primitive::ConversationAppend {
                    runtime_source: None,
                    role: ConversationAppendRole::User,
                    identity: None,
                    content: CoreRenderable::Text {
                        text: "runtime-authored prompt".to_string(),
                    },
                }],
                vec!["ambient".to_string().into()],
                None,
                tx,
            )
            .await
            .expect_err("both carriers non-empty must fail closed");

        assert!(
            matches!(err, AgentError::ConfigError(_)),
            "expected typed config error, got {err:?}"
        );
        assert_eq!(
            agent.session().messages().len(),
            initial_message_count,
            "fail-closed rejection must not commit any transcript message"
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn provider_projection_failure_does_not_retract_authored_system_row() {
        use crate::agent::test_turn_state_handle::TestTurnStateHandle;

        let mut session = crate::Session::new();
        session
            .set_build_state(crate::SessionBuildState::default())
            .expect("test session build state should serialize");
        session.push(Message::User(UserMessage::text("existing turn")));
        let original_messages = session.messages().to_vec();
        let provider_called = Arc::new(AtomicBool::new(false));
        let mut agent = AgentBuilder::new()
            .resume_session(session)
            .with_turn_state_handle(Arc::new(TestTurnStateHandle::new()))
            .with_runtime_execution_kind_for_test(
                crate::lifecycle::RuntimeExecutionKind::ContentTurn,
            )
            .build_standalone(
                Arc::new(ProjectionRejectingLlmClient {
                    called: Arc::clone(&provider_called),
                }),
                Arc::new(NoTools),
                Arc::new(NoopStore),
            )
            .await;

        let interaction_id = crate::interaction::InteractionId(uuid::Uuid::from_u128(0xfeed_7001));
        let (tx, mut rx) = mpsc::channel::<AgentEvent>(64);
        let error = agent
            .run_with_events_and_typed_turn_appends(
                "projected prompt".to_string().into(),
                vec![
                    crate::lifecycle::run_primitive::ConversationAppend {
                        runtime_source: None,
                        role: ConversationAppendRole::System,
                        identity: None,
                        content: CoreRenderable::Text {
                            text: "late instruction".to_string(),
                        },
                    },
                    crate::lifecycle::run_primitive::ConversationAppend {
                        runtime_source: None,
                        role: ConversationAppendRole::User,
                        identity: None,
                        content: CoreRenderable::Text {
                            text: "projected prompt".to_string(),
                        },
                    },
                ],
                Vec::new(),
                Some(TranscriptMessageIdentity {
                    interaction_id: Some(interaction_id),
                    ..Default::default()
                }),
                tx,
            )
            .await
            .expect_err("limited provider projection must fail typed");

        let events = std::iter::from_fn(|| rx.try_recv().ok()).collect::<Vec<_>>();
        let (start_index, started_identity) = events
            .iter()
            .enumerate()
            .find_map(|(index, event)| match event {
                AgentEvent::RunStarted { identity, .. } => Some((index, identity)),
                _ => None,
            })
            .expect("the provider request follows a typed run boundary");
        let (failure_index, failed_identity) = events
            .iter()
            .enumerate()
            .find_map(|(index, event)| match event {
                AgentEvent::RunFailed { identity, .. } => Some((index, identity)),
                _ => None,
            })
            .expect("the actual provider failure has a typed terminal");
        assert_eq!(started_identity.interaction_id, Some(interaction_id));
        assert!(started_identity.run_id.is_some());
        assert_eq!(failed_identity, started_identity);
        assert!(start_index < failure_index);
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, AgentEvent::RunCompleted { .. }))
        );

        assert!(
            provider_called.load(Ordering::SeqCst),
            "the failing result must come after provider projection was attempted: {error:?}"
        );
        assert_eq!(
            &agent.session().messages()[..original_messages.len()],
            original_messages
        );
        assert_eq!(
            agent.session().messages().len(),
            original_messages.len() + 2
        );
        assert!(matches!(
            &agent.session().messages()[original_messages.len()],
            Message::System(system) if system.content == "late instruction"
        ));
        assert!(matches!(
            &agent.session().messages()[original_messages.len() + 1],
            Message::User(user) if user.text_content() == "projected prompt"
        ));
    }

    /// Runtime-mode lowering owner: an `InjectedContext`-role typed append
    /// lowers into a typed injected-context user message, preserving append
    /// order relative to the user append.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn injected_context_typed_append_lowers_to_typed_user_message() {
        let mut agent = build_agent_with_engine(SucceedingSkillEngine).await;

        let (tx, _rx) = mpsc::channel::<AgentEvent>(8);
        agent
            .run_with_events_and_typed_turn_appends(
                "projected prompt".to_string().into(),
                vec![
                    crate::lifecycle::run_primitive::ConversationAppend {
                        runtime_source: None,
                        role: ConversationAppendRole::InjectedContext,
                        identity: None,
                        content: CoreRenderable::Text {
                            text: "runtime-lowered ambient context".to_string(),
                        },
                    },
                    crate::lifecycle::run_primitive::ConversationAppend {
                        runtime_source: None,
                        role: ConversationAppendRole::User,
                        identity: None,
                        content: CoreRenderable::Text {
                            text: "the user prompt".to_string(),
                        },
                    },
                ],
                Vec::new(),
                None,
                tx,
            )
            .await
            .expect("mock turn should complete");

        let user_messages: Vec<&crate::types::UserMessage> = agent
            .session()
            .messages()
            .iter()
            .filter_map(|message| match message {
                Message::User(message) => Some(message),
                _ => None,
            })
            .collect();
        assert_eq!(user_messages.len(), 2);
        assert!(user_messages[0].transcript_role.is_injected_context());
        assert_eq!(
            user_messages[0].text_content(),
            "runtime-lowered ambient context"
        );
        assert!(user_messages[1].transcript_role.is_conversational());
        assert_eq!(user_messages[1].text_content(), "the user prompt");
    }

    /// An `InjectedContext` append only accepts operator text or content
    /// blocks — the same operator-renderable restriction as the user role.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn injected_context_typed_append_rejects_non_operator_renderable() {
        let mut agent = build_agent_with_engine(SucceedingSkillEngine).await;

        let (tx, _rx) = mpsc::channel::<AgentEvent>(8);
        let err = agent
            .run_with_events_and_typed_turn_appends(
                "prompt".to_string().into(),
                vec![crate::lifecycle::run_primitive::ConversationAppend {
                    runtime_source: None,
                    role: ConversationAppendRole::InjectedContext,
                    identity: None,
                    content: CoreRenderable::Json {
                        value: serde_json::json!({"not": "operator content"}),
                    },
                }],
                Vec::new(),
                None,
                tx,
            )
            .await
            .expect_err("json renderable must be rejected for injected-context appends");
        assert!(
            matches!(err, AgentError::ConfigError(_)),
            "expected typed config error, got {err:?}"
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn queued_notice_retry_preserves_origin_and_stamps_actual_run() {
        use crate::lifecycle::run_primitive::RuntimeAppendSource;
        use crate::turn_execution_authority::{
            ContentShape, TurnExecutionInput, TurnPrimitiveKind,
        };

        let mut agent = build_agent_with_engine(SucceedingSkillEngine).await;
        let input_id = crate::lifecycle::InputId::new();
        let old_run = crate::lifecycle::RunId::new();
        let actual_run = crate::lifecycle::RunId::new();
        agent.runtime_started_run_id = Some(old_run.clone());
        agent.set_active_transcript_identity(Some(TranscriptMessageIdentity {
            run_id: Some(old_run),
            ..Default::default()
        }));
        agent
            .apply_turn_input(TurnExecutionInput::StartConversationRun {
                run_id: actual_run.clone(),
                primitive_kind: TurnPrimitiveKind::ConversationTurn,
                admitted_content_shape: ContentShape::Conversation,
                vision_enabled: false,
                image_tool_results_enabled: false,
                max_extraction_retries: 0,
            })
            .expect("generated runtime starts this exact queued attempt");
        let append = ConversationAppend {
            role: ConversationAppendRole::SystemNotice,
            content: CoreRenderable::text("  exact queued notice  "),
            identity: None,
            runtime_source: Some(RuntimeAppendSource {
                input_id: input_id.clone(),
                append_ordinal: 3,
            }),
        };
        let (tx, mut rx) = mpsc::channel(64);
        agent
            .run_with_events_and_typed_turn_appends(
                "  exact queued notice  ".into(),
                vec![append],
                Vec::new(),
                Some(TranscriptMessageIdentity {
                    run_id: Some(crate::lifecycle::RunId::new()),
                    ..Default::default()
                }),
                tx,
            )
            .await
            .expect("queued runtime turn");
        let notice = agent
            .session()
            .messages()
            .iter()
            .find_map(|message| match message {
                Message::SystemNotice(notice)
                    if notice.body.as_deref() == Some("  exact queued notice  ") =>
                {
                    Some(notice)
                }
                _ => None,
            })
            .expect("queued notice persisted");
        assert_eq!(
            notice.runtime_origin,
            Some(crate::types::RuntimeAppendOrigin {
                session_id: agent.session().id().clone(),
                run_id: actual_run,
                input_id,
                append_ordinal: 3,
            })
        );
        while let Ok(event) = rx.try_recv() {
            assert!(
                !matches!(event, AgentEvent::BoundaryAppendApplied { .. }),
                "ordinary queued delivery does not claim an in-turn apply event"
            );
        }
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn queued_notice_seed_requires_started_runtime_authority() {
        let mut agent = build_agent_with_engine(SucceedingSkillEngine).await;
        let before = agent.session().messages().to_vec();
        let mut append = skill_append(
            ConversationAppendRole::SystemNotice,
            CoreRenderable::text("notice"),
        );
        append.runtime_source = Some(crate::lifecycle::run_primitive::RuntimeAppendSource {
            input_id: crate::lifecycle::InputId::new(),
            append_ordinal: 0,
        });
        agent
            .push_transcript_append(append)
            .expect_err("a seed cannot mint its own run");
        assert_eq!(agent.session().messages(), before);
        agent
            .push_transcript_append(skill_append(
                ConversationAppendRole::SystemNotice,
                CoreRenderable::text("unseeded notice"),
            ))
            .expect("unseeded direct notices retain their current behavior");
        let Message::SystemNotice(notice) = agent.session().messages().last().unwrap() else {
            panic!("notice");
        };
        assert!(notice.runtime_origin.is_none());
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn keyed_system_append_converges_mirrors_and_conflicts_fail_closed() {
        let mut agent = build_agent_with_engine(SucceedingSkillEngine).await;
        let keyed = |text: &str| crate::lifecycle::run_primitive::ConversationAppend {
            runtime_source: None,
            role: ConversationAppendRole::System,
            identity: Some(crate::types::SystemMessageIdentity {
                source: Some("released-0.8.10".to_string()),
                idempotency_key: Some("accepted-context-7".to_string()),
            }),
            content: CoreRenderable::Text {
                text: text.to_string(),
            },
        };

        agent
            .push_transcript_append(keyed(" exact bytes "))
            .expect("first migrated copy");
        agent
            .push_transcript_append(keyed(" exact bytes "))
            .expect("mirrored copy is an exact no-op");
        let systems = agent
            .session()
            .messages()
            .iter()
            .filter_map(|message| match message {
                Message::System(system) => Some(system),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(systems.len(), 1);
        assert_eq!(systems[0].content, " exact bytes ");
        assert_eq!(
            systems[0].identity.as_ref(),
            Some(&crate::types::SystemMessageIdentity {
                source: Some("released-0.8.10".to_string()),
                idempotency_key: Some("accepted-context-7".to_string()),
            })
        );
        assert!(matches!(
            agent.push_transcript_append(keyed("different")),
            Err(AgentError::ConfigError(_))
        ));
        assert_eq!(
            agent
                .session()
                .messages()
                .iter()
                .filter(|message| matches!(message, Message::System(_)))
                .count(),
            1,
            "conflict must fail before a second System row is appended"
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn unkeyed_system_role_lowering_preserves_empty_whitespace_and_duplicates() {
        let mut agent = build_agent_with_engine(SucceedingSkillEngine).await;
        for text in ["", " \t ", " \t "] {
            agent
                .push_transcript_append(crate::lifecycle::run_primitive::ConversationAppend {
                    runtime_source: None,
                    role: ConversationAppendRole::System,
                    identity: None,
                    content: CoreRenderable::Text {
                        text: text.to_string(),
                    },
                })
                .expect("ordinary System append");
        }

        assert_eq!(
            agent
                .session()
                .messages()
                .iter()
                .filter_map(|message| match message {
                    Message::System(system) => Some(system.content.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>(),
            vec!["", " \t ", " \t "]
        );
    }

    /// Row #84: a successful activation produces a typed activation record (the
    /// `SkillsResolved` event carrying the canonical `SkillKey`s), distinct
    /// from the operator text. The old behavior folded activation purely into
    /// the prompt string and emitted no typed effect — this test fails on that
    /// behavior because no `SkillsResolved` event reaches the channel.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn successful_skill_activation_emits_typed_activation_record() {
        let mut agent = build_agent_with_engine(SucceedingSkillEngine).await;
        let key = fixture_skill_key("email-extractor");
        agent.pending_skill_references = Some(vec![key.clone()]);

        let (tx, mut rx) = mpsc::channel::<AgentEvent>(8);
        let out = agent
            .resolve_pending_skill_context(Some(&tx))
            .await
            .expect("successful skill resolution should produce skill context");
        drop(tx);

        // The activation yields a typed skill-context block carrying both the
        // canonical key and the rendered body — never an anonymous text fold.
        assert_eq!(out.len(), 1, "one activation yields one typed block");
        let crate::types::ContentBlock::SkillContext { skill_key, text } = &out[0] else {
            panic!("activation must yield a typed SkillContext block, got {out:?}");
        };
        assert_eq!(skill_key, &key, "block must carry the canonical SkillKey");
        assert!(
            text.contains("<skill>injected canonical skill</skill>"),
            "rendered body should reach the typed block, saw: {text}"
        );

        let mut events = Vec::new();
        while let Ok(event) = rx.try_recv() {
            events.push(event);
        }

        let resolved = events
            .iter()
            .find_map(|event| match event {
                AgentEvent::SkillsResolved {
                    skills,
                    injection_bytes,
                } => Some((skills.clone(), *injection_bytes)),
                _ => None,
            })
            .expect("successful activation must emit a typed SkillsResolved record");

        assert_eq!(
            resolved.0,
            vec![key],
            "typed activation record must carry the canonical SkillKey, distinct from operator text"
        );
        assert_eq!(
            resolved.1, 34,
            "typed activation record must carry the injection byte size"
        );
    }

    /// A `SkillEngine` whose health snapshot fails with a typed error.
    struct HealthFaultSkillEngine;

    // Test mock mirrors the `SkillEngine` trait's `-> impl Future + Send`
    // method shapes verbatim (see `FailingSkillEngine` above).
    #[allow(clippy::manual_async_fn)]
    impl SkillEngine for HealthFaultSkillEngine {
        fn inventory_section(&self) -> impl Future<Output = Result<String, SkillError>> + Send {
            async move { Ok(String::new()) }
        }

        fn resolve_and_render(
            &self,
            _keys: &[SkillKey],
        ) -> impl Future<Output = Result<Vec<ResolvedSkill>, SkillError>> + Send {
            async move { Ok(Vec::new()) }
        }

        fn collections(
            &self,
        ) -> impl Future<Output = Result<Vec<SkillCollection>, SkillError>> + Send {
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
        ) -> impl Future<Output = Result<Vec<crate::skills::SkillQuarantineDiagnostic>, SkillError>> + Send
        {
            async move { Ok(Vec::new()) }
        }

        fn health_snapshot(
            &self,
        ) -> impl Future<Output = Result<crate::skills::SourceHealthSnapshot, SkillError>> + Send
        {
            async move {
                Err(SkillError::NotFound {
                    key: fixture_skill_key("health-fault"),
                })
            }
        }

        fn list_artifacts(
            &self,
            key: &SkillKey,
        ) -> impl Future<Output = Result<Vec<crate::skills::SkillArtifact>, SkillError>> + Send
        {
            let missing = key.clone();
            async move { Err(SkillError::NotFound { key: missing }) }
        }

        fn read_artifact(
            &self,
            key: &SkillKey,
            _artifact_path: &str,
        ) -> impl Future<Output = Result<crate::skills::SkillArtifactContent, SkillError>> + Send
        {
            let missing = key.clone();
            async move { Err(SkillError::NotFound { key: missing }) }
        }

        fn invoke_function(
            &self,
            key: &SkillKey,
            _function_name: &crate::skills::SkillFunctionName,
            _arguments: crate::event::ToolCallArguments,
        ) -> impl Future<Output = Result<crate::skills::SkillFunctionOutput, SkillError>> + Send
        {
            let missing = key.clone();
            async move { Err(SkillError::NotFound { key: missing }) }
        }
    }

    /// Dogma row #239: a skill-diagnostics collection fault at run terminality
    /// is recorded as a typed `collection_fault` inside the run result —
    /// surfaces never receive absent or healthy-looking diagnostics in place
    /// of failure truth.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn skill_diagnostics_collection_fault_is_recorded_in_run_result() {
        let skill_runtime = Arc::new(SkillRuntime::new(Arc::new(HealthFaultSkillEngine)));
        let mut agent = AgentBuilder::new()
            .with_skill_engine(skill_runtime)
            .with_turn_state_handle(Arc::new(
                crate::agent::test_turn_state_handle::TestTurnStateHandle::new(),
            ))
            .build_standalone(
                Arc::new(StaticLlmClient),
                Arc::new(NoTools),
                Arc::new(NoopStore),
            )
            .await;

        let result = agent
            .run("hello".to_string().into())
            .await
            .expect("run should complete despite diagnostics collection fault");

        let diagnostics = result
            .skill_diagnostics
            .expect("collection fault must yield fault-carrying diagnostics, not None");
        let fault = diagnostics
            .collection_fault
            .expect("diagnostics must carry the typed collection fault");
        assert!(
            matches!(
                fault,
                crate::event::SkillResolutionFailureReason::NotFound { .. }
            ),
            "fault must preserve the typed failure reason, got {fault:?}"
        );
    }
}

/// Gate tests for typed execution-snapshot projection (row #309).
///
/// A wide (`u64`) turn-state counter that overflows the snapshot's `u32`
/// projection must surface a typed [`SnapshotProjectionError`] — never a
/// fabricated missing snapshot (`None`) or a default running `LoopState`.
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod snapshot_projection_tests {
    use super::*;
    use crate::handles::{DslTransitionError, TurnStateHandle, TurnStateSnapshot};
    use crate::lifecycle::RunId;
    use crate::ops::{AsyncOpRef, OperationId};
    use crate::retry::LlmRetrySchedule;
    use crate::turn_execution_authority::{
        ContentShape, TurnExecutionEffect, TurnExecutionInput, TurnFailureReason, TurnFailureSource,
    };
    use std::collections::BTreeSet;

    /// Minimal `TurnStateHandle` that returns a caller-supplied snapshot.
    ///
    /// Only `snapshot()` is exercised by the projection path under test; the
    /// remaining transition methods are never called and report a transition
    /// refusal rather than panicking.
    struct StubTurnStateHandle {
        snapshot: TurnStateSnapshot,
    }

    fn refused() -> DslTransitionError {
        DslTransitionError::no_matching(
            "stub-turn-state-handle",
            "transition not exercised in test",
        )
    }

    impl TurnStateHandle for StubTurnStateHandle {
        fn apply_turn_input(
            &self,
            _input: TurnExecutionInput,
        ) -> Result<Vec<TurnExecutionEffect>, DslTransitionError> {
            Err(refused())
        }
        fn start_conversation_run(
            &self,
            _run_id: RunId,
            _primitive_kind: TurnPrimitiveKind,
            _admitted_content_shape: ContentShape,
            _vision_enabled: bool,
            _image_tool_results_enabled: bool,
            _max_extraction_retries: u64,
        ) -> Result<(), DslTransitionError> {
            Err(refused())
        }
        fn start_immediate_append(&self, _run_id: RunId) -> Result<(), DslTransitionError> {
            Err(refused())
        }
        fn primitive_applied(&self, _run_id: RunId) -> Result<(), DslTransitionError> {
            Err(refused())
        }
        fn llm_returned_tool_calls(
            &self,
            _run_id: RunId,
            _tool_count: u64,
        ) -> Result<(), DslTransitionError> {
            Err(refused())
        }
        fn llm_returned_terminal(&self, _run_id: RunId) -> Result<(), DslTransitionError> {
            Err(refused())
        }
        fn register_pending_ops(
            &self,
            _run_id: RunId,
            _op_refs: BTreeSet<AsyncOpRef>,
            _barrier_operation_ids: BTreeSet<OperationId>,
        ) -> Result<(), DslTransitionError> {
            Err(refused())
        }
        fn tool_calls_resolved(&self, _run_id: RunId) -> Result<(), DslTransitionError> {
            Err(refused())
        }
        fn ops_barrier_satisfied(
            &self,
            _run_id: RunId,
            _operation_ids: BTreeSet<OperationId>,
        ) -> Result<(), DslTransitionError> {
            Err(refused())
        }
        fn boundary_continue(&self, _run_id: RunId) -> Result<(), DslTransitionError> {
            Err(refused())
        }
        fn boundary_complete(&self, _run_id: RunId) -> Result<(), DslTransitionError> {
            Err(refused())
        }
        fn enter_extraction(
            &self,
            _run_id: RunId,
            _max_retries: u32,
        ) -> Result<(), DslTransitionError> {
            Err(refused())
        }
        fn extraction_start(&self, _run_id: RunId) -> Result<(), DslTransitionError> {
            Err(refused())
        }
        fn extraction_validation_passed(&self, _run_id: RunId) -> Result<(), DslTransitionError> {
            Err(refused())
        }
        fn extraction_validation_failed(
            &self,
            _run_id: RunId,
            _error: String,
        ) -> Result<(), DslTransitionError> {
            Err(refused())
        }
        fn extraction_failed(
            &self,
            _run_id: RunId,
            _error: String,
        ) -> Result<(), DslTransitionError> {
            Err(refused())
        }
        fn recoverable_failure(
            &self,
            _run_id: RunId,
            _retry: LlmRetrySchedule,
        ) -> Result<(), DslTransitionError> {
            Err(refused())
        }
        fn fatal_failure(
            &self,
            _run_id: RunId,
            _failure: TurnFailureSource,
        ) -> Result<(), DslTransitionError> {
            Err(refused())
        }
        fn retry_requested(
            &self,
            _run_id: RunId,
            _retry_attempt: u32,
        ) -> Result<(), DslTransitionError> {
            Err(refused())
        }
        fn cancel_now(&self, _run_id: RunId) -> Result<(), DslTransitionError> {
            Err(refused())
        }
        fn request_cancel_after_boundary(&self, _run_id: RunId) -> Result<(), DslTransitionError> {
            Err(refused())
        }
        fn cancellation_observed(&self, _run_id: RunId) -> Result<(), DslTransitionError> {
            Err(refused())
        }
        fn acknowledge_terminal(&self, _run_id: RunId) -> Result<(), DslTransitionError> {
            Err(refused())
        }
        fn turn_limit_reached(
            &self,
            _run_id: RunId,
            _turn_count: u64,
            _max_turns: u64,
        ) -> Result<(), DslTransitionError> {
            Err(refused())
        }
        fn budget_exhausted(&self, _run_id: RunId) -> Result<(), DslTransitionError> {
            Err(refused())
        }
        fn time_budget_exceeded(&self, _run_id: RunId) -> Result<(), DslTransitionError> {
            Err(refused())
        }
        fn force_cancel_no_run(&self) -> Result<(), DslTransitionError> {
            Err(refused())
        }
        fn run_completed(&self, _run_id: RunId) -> Result<(), DslTransitionError> {
            Err(refused())
        }
        fn run_failed(
            &self,
            _run_id: RunId,
            _reason: TurnFailureReason,
        ) -> Result<(), DslTransitionError> {
            Err(refused())
        }
        fn run_cancelled(&self, _run_id: RunId) -> Result<(), DslTransitionError> {
            Err(refused())
        }
        fn snapshot(&self) -> TurnStateSnapshot {
            self.snapshot.clone()
        }
    }

    fn base_snapshot() -> TurnStateSnapshot {
        TurnStateSnapshot {
            active_run_id: None,
            terminal_run_id: None,
            loop_state: LoopState::WaitingForOps,
            turn_phase: crate::TurnPhase::WaitingForOps,
            turn_terminal: false,
            primitive_kind: None,
            admitted_content_shape: None,
            vision_enabled: false,
            image_tool_results_enabled: false,
            tool_calls_pending: 0,
            pending_op_refs: BTreeSet::new(),
            barrier_operation_ids: BTreeSet::new(),
            has_barrier_ops: false,
            barrier_satisfied: false,
            boundary_count: 0,
            cancel_after_boundary: false,
            terminal_outcome: None,
            terminal_cause_kind: None,
            extraction_attempts: 0,
            max_extraction_retries: 0,
            extraction_active: false,
            llm_retry_attempt: 0,
            llm_retry_max_retries: 0,
            llm_retry_selected_delay_ms: 0,
        }
    }

    #[test]
    fn well_formed_counters_project_cleanly() {
        let mut snapshot = base_snapshot();
        snapshot.tool_calls_pending = 3;
        snapshot.boundary_count = 7;
        let handle = StubTurnStateHandle { snapshot };

        let projected = runtime_execution_snapshot(&handle, 0)
            .expect("in-range counters must project without error");
        assert_eq!(projected.tool_calls_pending, 3);
        assert_eq!(projected.boundary_count, 7);
        assert_eq!(projected.loop_state, LoopState::WaitingForOps);
    }

    #[test]
    fn terminal_witness_rejects_a_different_generated_run() {
        let started = RunId::new();
        let stale_terminal = RunId::new();

        let error = validate_runtime_terminal_run_id(&started, Some(&stale_terminal))
            .expect_err("a stale terminal run must not witness the current call");
        assert!(error.to_string().contains(&started.to_string()));
        assert!(error.to_string().contains(&stale_terminal.to_string()));
        validate_runtime_terminal_run_id(&started, Some(&started))
            .expect("the exact generated terminal run should validate");
    }

    #[test]
    fn overflowing_counter_yields_typed_projection_error() {
        let overflow = u64::from(u32::MAX) + 1;
        let mut snapshot = base_snapshot();
        snapshot.tool_calls_pending = overflow;
        let handle = StubTurnStateHandle { snapshot };

        match runtime_execution_snapshot(&handle, 0) {
            Ok(snapshot) => panic!(
                "overflow must not fabricate a snapshot: {:?}",
                snapshot.loop_state
            ),
            Err(SnapshotProjectionError::CounterOverflow { field, value }) => {
                assert_eq!(field, "tool_calls_pending");
                assert_eq!(value, overflow);
            }
        }
    }

    #[test]
    fn each_wide_counter_field_reports_its_own_overflow() {
        let overflow = u64::from(u32::MAX) + 1;
        let cases: [(&str, fn(&mut TurnStateSnapshot, u64)); 4] = [
            ("tool_calls_pending", |s, v| s.tool_calls_pending = v),
            ("boundary_count", |s, v| s.boundary_count = v),
            ("extraction_attempts", |s, v| s.extraction_attempts = v),
            ("max_extraction_retries", |s, v| {
                s.max_extraction_retries = v;
            }),
        ];
        for (field, set) in cases {
            let mut snapshot = base_snapshot();
            set(&mut snapshot, overflow);
            let handle = StubTurnStateHandle { snapshot };
            match runtime_execution_snapshot(&handle, 0) {
                Err(SnapshotProjectionError::CounterOverflow {
                    field: reported,
                    value,
                }) => {
                    assert_eq!(reported, field);
                    assert_eq!(value, overflow);
                }
                Ok(_) => panic!("{field} overflow must yield a typed projection error"),
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic)]
mod run_input_pending_tail_tests {
    use super::*;
    use crate::types::{ToolResult, UserMessage};

    /// K3 invariant: a pending tool-results tail resolves to the typed
    /// `RunInput::PendingToolResults` variant — never to a fabricated
    /// empty-string prompt.
    #[test]
    fn pending_tool_results_tail_is_typed_variant_not_empty_prompt() {
        let messages = vec![Message::tool_results(vec![ToolResult::new(
            "tc-1".to_string(),
            "ok".to_string(),
            false,
        )])];
        let input =
            run_input_from_admitted_pending_tail(&messages, ObservedSessionTailKind::ToolResults)
                .expect("admitted tool-results tail resolves");
        assert_eq!(input, RunInput::PendingToolResults);
        assert_eq!(
            input.prompt_text(),
            None,
            "pending-tail runs have no prompt; nothing may fabricate an empty string"
        );
    }

    #[test]
    fn user_tail_resolves_to_typed_content() {
        let messages = vec![Message::User(UserMessage::text("hello".to_string()))];
        let input = run_input_from_admitted_pending_tail(&messages, ObservedSessionTailKind::User)
            .expect("admitted user tail resolves");
        assert_eq!(
            input,
            RunInput::Content {
                content: ContentInput::Text("hello".to_string())
            }
        );
    }
}
