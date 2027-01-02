//! CoreExecutor trait — the interface core exposes to the runtime layer.
//!
//! The runtime layer implements this trait (as `AgentCoreExecutor`) to bridge
//! RunPrimitive into Agent session mutations. The trait lives in core so both
//! layers can reference it without circular dependencies.

use super::RunId;
use super::run_primitive::RunPrimitive;
use super::run_receipt::RunBoundaryReceiptDraft;
use crate::error::AgentError;
use crate::service::SessionError;
use crate::turn_execution_authority::{TurnTerminalCauseKind, TurnTerminalOutcome};
use crate::types::{RunResult, SessionId};
use crate::{TurnErrorMetadata, event::AgentEvent, interaction::InteractionId};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::sync::Arc;

/// Exact fixed-size authority returned by the store after committing one
/// session boundary.
///
/// This is deliberately one exhaustive carrier rather than one optional hook
/// per persistence profile. Store-backed wrappers must forward the carrier as
/// a whole, so adding a new authority shape forces every exhaustive forwarding
/// match to be reviewed at compile time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommittedSessionBoundaryAuthority {
    WholeBlob {
        session_id: SessionId,
        committed_store_revision: u64,
        committed_blob_sha256: String,
    },
    HeadCanonical {
        session_id: SessionId,
        committed_head_token: String,
    },
    Provisional {
        session_id: SessionId,
        committed_store_revision: u64,
        committed_authority_token: String,
    },
}

impl CommittedSessionBoundaryAuthority {
    #[must_use]
    pub fn session_id(&self) -> &SessionId {
        match self {
            Self::WholeBlob { session_id, .. }
            | Self::HeadCanonical { session_id, .. }
            | Self::Provisional { session_id, .. } => session_id,
        }
    }
}

/// Closed classifier for failures observed while applying a run primitive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum CoreApplyFailureCauseKind {
    PrimitiveRejected,
    RuntimeContextApply,
    RuntimeTurn,
    HookDenied,
    HookRuntimeFailure,
    ExecutorStopped,
    ExecutorControlFailed,
    ExecutorInternal,
    Unknown,
    /// The executor refused the request before anything of it ran, and the
    /// same request offered again would be refused again. The runtime ends
    /// the run's inputs as never executed after this one apply, without
    /// offering them again, and keeps the runtime that refused the request.
    ///
    /// An executor gives this kind only for a request of which nothing ran
    /// under an earlier apply either. What a caller may rely on is this
    /// kind, on the failed apply it was answered. The reason the runtime
    /// stores for the input ("never executed") is stored for other ends too
    /// (a run that never began executing, a request refused for its
    /// reasoning effort level) and does not by itself say that nothing of
    /// the request ran. A refusal of a
    /// request an earlier apply held (a stage attempt past the first, a
    /// resumed run) is not this kind: it stays a rejected primitive, whose
    /// input is offered again up to the runtime's attempt cap and then ends
    /// by that cap, which says nothing of whether the request ran.
    RequestRefused,
}

impl CoreApplyFailureCauseKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PrimitiveRejected => "PrimitiveRejected",
            Self::RuntimeContextApply => "RuntimeContextApply",
            Self::RuntimeTurn => "RuntimeTurn",
            Self::HookDenied => "HookDenied",
            Self::HookRuntimeFailure => "HookRuntimeFailure",
            Self::ExecutorStopped => "ExecutorStopped",
            Self::ExecutorControlFailed => "ExecutorControlFailed",
            Self::ExecutorInternal => "ExecutorInternal",
            Self::Unknown => "Unknown",
            Self::RequestRefused => "RequestRefused",
        }
    }

    pub fn from_wire_str(value: &str) -> Option<Self> {
        match value {
            "PrimitiveRejected" => Some(Self::PrimitiveRejected),
            "RuntimeContextApply" => Some(Self::RuntimeContextApply),
            "RuntimeTurn" => Some(Self::RuntimeTurn),
            "HookDenied" => Some(Self::HookDenied),
            "HookRuntimeFailure" => Some(Self::HookRuntimeFailure),
            "ExecutorStopped" => Some(Self::ExecutorStopped),
            "ExecutorControlFailed" => Some(Self::ExecutorControlFailed),
            "ExecutorInternal" => Some(Self::ExecutorInternal),
            "Unknown" => Some(Self::Unknown),
            "RequestRefused" => Some(Self::RequestRefused),
            _ => None,
        }
    }
}

/// Typed apply-failure cause plus its human-readable display projection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoreApplyFailureCause {
    pub kind: CoreApplyFailureCauseKind,
    pub message: String,
    /// The typed reason of the error that failed the apply, when the failed
    /// turn's error must carry it: a scoped tool grant gate the session's
    /// build refused, or a refused `reasoning_effort` level. The runtime
    /// puts it on the failed run's [`TurnErrorMetadata::reason`], so a
    /// surface answers the turn as it answers the session error. `None` for
    /// every other failure.
    pub reason: Option<crate::event::AgentErrorReason>,
}

impl CoreApplyFailureCause {
    pub fn new(kind: CoreApplyFailureCauseKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            reason: None,
        }
    }

    /// This cause carrying `reason` as its typed reason.
    #[must_use]
    pub fn with_reason(mut self, reason: crate::event::AgentErrorReason) -> Self {
        self.reason = Some(reason);
        self
    }

    pub fn primitive_rejected(message: impl Into<String>) -> Self {
        Self::new(CoreApplyFailureCauseKind::PrimitiveRejected, message)
    }

    pub fn runtime_context_apply(message: impl Into<String>) -> Self {
        Self::new(CoreApplyFailureCauseKind::RuntimeContextApply, message)
    }

    pub fn runtime_turn(message: impl Into<String>) -> Self {
        Self::new(CoreApplyFailureCauseKind::RuntimeTurn, message)
    }

    pub fn hook_denied(message: impl Into<String>) -> Self {
        Self::new(CoreApplyFailureCauseKind::HookDenied, message)
    }

    pub fn hook_runtime_failure(message: impl Into<String>) -> Self {
        Self::new(CoreApplyFailureCauseKind::HookRuntimeFailure, message)
    }

    pub fn executor_stopped() -> Self {
        Self::new(
            CoreApplyFailureCauseKind::ExecutorStopped,
            "executor is stopped",
        )
    }

    pub fn executor_control_failed(message: impl Into<String>) -> Self {
        Self::new(CoreApplyFailureCauseKind::ExecutorControlFailed, message)
    }

    pub fn executor_internal(message: impl Into<String>) -> Self {
        Self::new(CoreApplyFailureCauseKind::ExecutorInternal, message)
    }

    pub fn unknown(message: impl Into<String>) -> Self {
        Self::new(CoreApplyFailureCauseKind::Unknown, message)
    }

    /// The request was refused before anything of it ran, under this apply
    /// or an earlier one ([`CoreApplyFailureCauseKind::RequestRefused`]).
    pub fn request_refused(message: impl Into<String>) -> Self {
        Self::new(CoreApplyFailureCauseKind::RequestRefused, message)
    }

    pub fn from_agent_error(error: &AgentError) -> Self {
        match error.primary_error() {
            AgentError::HookDenied { .. } => Self::hook_denied(error.to_string()),
            AgentError::HookTimeout { .. }
            | AgentError::HookExecutionFailed { .. }
            | AgentError::HookConfigInvalid { .. }
            | AgentError::HookLaunchRefused { .. } => Self::hook_runtime_failure(error.to_string()),
            // The refusal keeps its type, so the failed turn's error carries
            // it to the surface that answers the turn.
            AgentError::ToolGrantGateRefused(refusal) => Self::runtime_turn(error.to_string())
                .with_reason(crate::event::AgentErrorReason::ToolGrantGateRefused {
                    refusal: (**refusal).clone(),
                }),
            AgentError::ReasoningEffortRefused(refusal) => Self::runtime_turn(error.to_string())
                .with_reason(crate::event::AgentErrorReason::ReasoningEffortRefused {
                    refusal: refusal.clone(),
                }),
            _ => Self::runtime_turn(error.to_string()),
        }
    }

    pub fn from_session_error(error: &SessionError) -> Self {
        match error.primary_error() {
            SessionError::Agent(agent_error) => Self::from_agent_error(agent_error),
            // A build that provider authentication prevented carries no
            // typed reason: the reason is a closed set a released process
            // decodes strictly, and this cause and the turn error made from
            // it keep their released members. The failure's sentence is the
            // message. A surface that holds the typed failure answers it
            // itself (JSON-RPC records it for the turn's inputs).
            _ => Self::runtime_turn(error.to_string()),
        }
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    /// The typed reason this cause carries, if any.
    pub fn reason(&self) -> Option<&crate::event::AgentErrorReason> {
        self.reason.as_ref()
    }
}

impl std::fmt::Display for CoreApplyFailureCause {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// Closed classifier for failures observed while applying control commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum CoreControlFailureCauseKind {
    RuntimeControl,
    ExecutorInternal,
    Unknown,
}

/// Typed control-failure cause plus its human-readable display projection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoreControlFailureCause {
    pub kind: CoreControlFailureCauseKind,
    pub message: String,
}

/// Machine-independent reason an executor can no longer own its live session.
///
/// This is a handoff request, not an ordinary apply failure: the runtime loop
/// must close the staged run, publish the exact executor, and let the
/// machine-owned unregister saga perform external cleanup. Executors must not
/// call unregister (or discard their session) from inside `apply`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum CoreExecutorTeardownReason {
    ArchivedSession,
    SessionUnavailable,
    DurableProjectionAuthorityUnknown,
    /// The runtime loop proved the executor never began executing an exact
    /// staged run: machine authority still reported the run's primitive
    /// un-applied after the bounded staged -> executing window elapsed.
    ///
    /// This reason is concluded by the runtime loop, not requested by the
    /// executor. It exists so a consumer that cannot consume produces a typed
    /// terminal instead of holding a staged input (and its caller) forever.
    ExecutorNotProgressing,
}

impl CoreExecutorTeardownReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ArchivedSession => "ArchivedSession",
            Self::SessionUnavailable => "SessionUnavailable",
            Self::DurableProjectionAuthorityUnknown => "DurableProjectionAuthorityUnknown",
            Self::ExecutorNotProgressing => "ExecutorNotProgressing",
        }
    }

    pub fn from_wire_str(value: &str) -> Option<Self> {
        match value {
            "ArchivedSession" => Some(Self::ArchivedSession),
            "SessionUnavailable" => Some(Self::SessionUnavailable),
            "DurableProjectionAuthorityUnknown" => Some(Self::DurableProjectionAuthorityUnknown),
            "ExecutorNotProgressing" => Some(Self::ExecutorNotProgressing),
            _ => None,
        }
    }
}

impl CoreControlFailureCause {
    pub fn new(kind: CoreControlFailureCauseKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    pub fn runtime_control(message: impl Into<String>) -> Self {
        Self::new(CoreControlFailureCauseKind::RuntimeControl, message)
    }

    pub fn executor_internal(message: impl Into<String>) -> Self {
        Self::new(CoreControlFailureCauseKind::ExecutorInternal, message)
    }

    pub fn unknown(message: impl Into<String>) -> Self {
        Self::new(CoreControlFailureCauseKind::Unknown, message)
    }
}

impl std::fmt::Display for CoreControlFailureCause {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// Errors from CoreExecutor operations.
#[derive(Debug, Clone, thiserror::Error)]
#[non_exhaustive]
pub enum CoreExecutorError {
    /// The primitive could not be applied (conversation mutation failed).
    #[error("Apply failed: {cause}")]
    ApplyFailed { cause: CoreApplyFailureCause },

    /// The core executor observed a machine-owned terminal turn failure while
    /// applying a runtime turn. The runtime loop must preserve this typed
    /// terminal cause instead of reclassifying it as a runtime apply failure.
    #[error("Terminal failure: {outcome:?} ({cause_kind:?}): {message}")]
    TerminalFailure {
        outcome: TurnTerminalOutcome,
        cause_kind: TurnTerminalCauseKind,
        message: String,
    },

    /// The executor's owned session reached a terminal/unavailable condition
    /// that requires canonical teardown after the runtime loop hands off the
    /// exact executor. This variant must never enter failed-batch backlog
    /// retry, and must never be realized by unregistering inside `apply`.
    #[error("Executor requires teardown ({reason:?}): {message}")]
    TeardownRequired {
        reason: CoreExecutorTeardownReason,
        message: String,
    },

    /// The control command could not be executed.
    #[error("Control failed: {cause}")]
    ControlFailed { cause: CoreControlFailureCause },

    /// The executor is in a terminal state and cannot accept more work.
    #[error("Executor is stopped")]
    Stopped,

    /// The applied turn reached the canonical cancellation terminal.
    #[error("Run was cancelled")]
    Cancelled,

    /// The applied run was suspended ([`AgentError::RunSuspended`]), by a
    /// stop that keeps the session's queued work or by a store fence gap: it
    /// is neither cancelled nor failed. Its turn stopped at an await point
    /// and wrote nothing more, so its last round commit stays its resume
    /// point. The runtime loop realizes no terminal for it and leaves its
    /// inputs as they are, bound to it with their stage attempts; it is
    /// never a cancellation, which realizes `RunCancelled` and abandons the
    /// inputs, and never an apply failure, which requeues them.
    #[error("Run {run_id} was suspended; it resumes from its last round commit")]
    Suspended { run_id: RunId },

    /// Internal error.
    #[error("Internal error: {0}")]
    Internal(String),
}

impl CoreExecutorError {
    pub fn apply_failed(cause: CoreApplyFailureCause) -> Self {
        Self::ApplyFailed { cause }
    }

    pub fn apply_failed_primitive_rejected(message: impl Into<String>) -> Self {
        Self::apply_failed(CoreApplyFailureCause::primitive_rejected(message))
    }

    pub fn apply_failed_runtime_context(message: impl Into<String>) -> Self {
        Self::apply_failed(CoreApplyFailureCause::runtime_context_apply(message))
    }

    pub fn apply_failed_runtime_turn(message: impl Into<String>) -> Self {
        Self::apply_failed(CoreApplyFailureCause::runtime_turn(message))
    }

    /// A failed apply whose cause is a refused request
    /// ([`CoreApplyFailureCauseKind::RequestRefused`]): nothing of the
    /// request ran, under this apply or an earlier one, and the runtime does
    /// not offer it again.
    pub fn apply_failed_request_refused(message: impl Into<String>) -> Self {
        Self::apply_failed(CoreApplyFailureCause::request_refused(message))
    }

    pub fn terminal_failure(
        outcome: TurnTerminalOutcome,
        cause_kind: TurnTerminalCauseKind,
        message: impl Into<String>,
    ) -> Self {
        Self::TerminalFailure {
            outcome,
            cause_kind,
            message: message.into(),
        }
    }

    pub fn teardown_required(
        reason: CoreExecutorTeardownReason,
        message: impl Into<String>,
    ) -> Self {
        Self::TeardownRequired {
            reason,
            message: message.into(),
        }
    }

    pub fn archived_session_requires_teardown(message: impl Into<String>) -> Self {
        Self::teardown_required(CoreExecutorTeardownReason::ArchivedSession, message)
    }

    pub fn session_unavailable_requires_teardown(message: impl Into<String>) -> Self {
        Self::teardown_required(CoreExecutorTeardownReason::SessionUnavailable, message)
    }

    pub fn durable_projection_authority_unknown_requires_teardown(
        message: impl Into<String>,
    ) -> Self {
        Self::teardown_required(
            CoreExecutorTeardownReason::DurableProjectionAuthorityUnknown,
            message,
        )
    }

    /// The runtime loop concluded that this executor never began executing an
    /// exact staged run within the bounded staged -> executing window.
    ///
    /// Unlike the reasons above, the executor does not raise this: the loop
    /// mints it after machine authority proved the run's primitive was still
    /// un-applied. Routing it through teardown is deliberate - a consumer that
    /// never drained one run will not drain the next one either, so the exact
    /// executor is handed off instead of being handed more work.
    pub fn executor_not_progressing_requires_teardown(message: impl Into<String>) -> Self {
        Self::teardown_required(CoreExecutorTeardownReason::ExecutorNotProgressing, message)
    }

    pub fn apply_failed_from_session_error(error: SessionError) -> Self {
        if error.requests_runtime_executor_stop() {
            return Self::Stopped;
        }
        if let SessionError::Agent(agent_error) = error.primary_error() {
            match agent_error.primary_error() {
                AgentError::Cancelled => return Self::Cancelled,
                AgentError::RunSuspended { run_id } => {
                    return Self::Suspended {
                        run_id: run_id.clone(),
                    };
                }
                AgentError::StickyModelFallbackAuthorityUnknown { message } => {
                    return Self::session_unavailable_requires_teardown(message.clone());
                }
                AgentError::SessionDurableProjectionAuthorityUnknown { message } => {
                    return Self::durable_projection_authority_unknown_requires_teardown(
                        message.clone(),
                    );
                }
                AgentError::TerminalFailure {
                    outcome,
                    cause_kind,
                    message,
                } if cause_kind.is_specific_failure_cause() => {
                    return Self::terminal_failure(*outcome, *cause_kind, message.clone());
                }
                AgentError::TerminalFailure { cause_kind, .. } => {
                    return Self::Internal(format!(
                        "runtime turn returned unknown machine terminal cause: {cause_kind:?}"
                    ));
                }
                _ => {}
            }
        }
        Self::apply_failed(CoreApplyFailureCause::from_session_error(&error))
    }

    pub fn apply_failed_unknown(message: impl Into<String>) -> Self {
        Self::apply_failed(CoreApplyFailureCause::unknown(message))
    }

    pub fn cancelled() -> Self {
        Self::Cancelled
    }

    pub fn is_cancelled(&self) -> bool {
        matches!(self, Self::Cancelled)
    }

    /// The suspended run's id, when the applied run was suspended
    /// ([`Self::Suspended`]).
    pub fn suspended_run_id(&self) -> Option<&RunId> {
        match self {
            Self::Suspended { run_id } => Some(run_id),
            _ => None,
        }
    }

    pub fn requires_runtime_teardown(&self) -> bool {
        matches!(self, Self::TeardownRequired { .. })
    }

    pub fn control_failed(cause: CoreControlFailureCause) -> Self {
        Self::ControlFailed { cause }
    }

    pub fn control_failed_runtime(message: impl Into<String>) -> Self {
        Self::control_failed(CoreControlFailureCause::runtime_control(message))
    }

    pub fn apply_failure_cause(&self) -> CoreApplyFailureCause {
        match self {
            Self::ApplyFailed { cause } => cause.clone(),
            Self::TerminalFailure { cause_kind, .. } => {
                CoreApplyFailureCause::executor_internal(format!(
                    "typed machine terminal failure escaped runtime-loop handling: {cause_kind:?}"
                ))
            }
            // `ExecutorNotProgressing` is the one teardown reason the executor
            // does not raise: the runtime loop concludes it. Saying "requested"
            // would misattribute agency in the state table an operator reads.
            Self::TeardownRequired {
                reason: CoreExecutorTeardownReason::ExecutorNotProgressing,
                message,
            } => CoreApplyFailureCause::new(
                CoreApplyFailureCauseKind::ExecutorStopped,
                format!(
                    "runtime loop concluded {} teardown: {message}",
                    CoreExecutorTeardownReason::ExecutorNotProgressing.as_str()
                ),
            ),
            Self::TeardownRequired { reason, message } => CoreApplyFailureCause::new(
                CoreApplyFailureCauseKind::ExecutorStopped,
                format!("executor requested {} teardown: {message}", reason.as_str()),
            ),
            Self::ControlFailed { cause } => {
                CoreApplyFailureCause::executor_control_failed(cause.message.clone())
            }
            Self::Stopped => CoreApplyFailureCause::executor_stopped(),
            Self::Cancelled => CoreApplyFailureCause::runtime_turn("cancelled"),
            Self::Suspended { run_id } => CoreApplyFailureCause::executor_internal(format!(
                "suspended run {run_id} escaped runtime-loop handling"
            )),
            Self::Internal(message) => CoreApplyFailureCause::executor_internal(message.clone()),
        }
    }
}

/// Successful result of applying a run primitive.
#[derive(Debug, Clone)]
pub enum CoreApplyTerminal {
    /// The run completed and produced a result.
    RunResult(Box<RunResult>),
    /// A resume-pending request reached the session with no pending boundary.
    NoPendingBoundary,
    /// The exact admitted runtime turn reached a generated hard-failure
    /// terminal after mutating the session. The runtime must atomically commit
    /// the accompanying receipt/session snapshot with failed-run lifecycle;
    /// this is a completed application, not an executor-mechanism error.
    MachineTerminalFailure { error: TurnErrorMetadata },
    /// The run committed a continuation boundary and is waiting for external
    /// tool results before it can continue.
    CallbackPending {
        tool_use_id: String,
        tool_name: String,
        args: Value,
        /// The call's dedupe key, as on
        /// [`crate::error::PendingCallbackToolCall`].
        dedupe_key: Option<crate::ToolCallDedupeKey>,
    },
    /// The run committed one assistant batch containing multiple external
    /// callback calls. All results must be supplied as one exact set.
    CallbackBatchPending {
        pending_tool_calls: Vec<crate::error::PendingCallbackToolCall>,
    },
}

/// Failure to materialize the whole-blob representation of a prepared session
/// boundary.
///
/// `serde_json::Error` is not cloneable, while the single-assignment lazy cell
/// must publish the same terminal result to every racing reader. Preserve its
/// diagnostic text in a cloneable typed error instead of retrying serialization
/// after a failure.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("failed to encode prepared session boundary: {message}")]
pub struct SessionBoundaryEncodeError {
    message: std::sync::Arc<str>,
}

impl SessionBoundaryEncodeError {
    fn from_serde(error: serde_json::Error) -> Self {
        Self {
            message: std::sync::Arc::from(error.to_string()),
        }
    }

    /// The serializer diagnostic retained by the prepared boundary.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }
}

/// One sealed physical mutation admitted at a HeadCanonical boundary.
///
/// Ordinary appends and same-session rewrites remain disjoint carriers. The
/// shared accessors expose only the exact authority facts needed by runtime
/// adoption; stores must match the variant before consuming physical rows.
#[derive(Debug, Clone)]
pub enum PreparedHeadCanonicalPhysicalMutation {
    Ordinary(crate::session_store::PreparedHeadCanonicalMutation),
    Rewrite(crate::session_store::PreparedHeadCanonicalRewriteMutation),
}

impl PreparedHeadCanonicalPhysicalMutation {
    #[must_use]
    pub fn session_id(&self) -> &crate::types::SessionId {
        match self {
            Self::Ordinary(mutation) => mutation.session_id(),
            Self::Rewrite(mutation) => mutation.session_id(),
        }
    }

    #[must_use]
    pub fn predecessor_head(&self) -> Option<&crate::session_store::SessionHead> {
        match self {
            Self::Ordinary(mutation) => mutation.predecessor_head(),
            Self::Rewrite(mutation) => Some(mutation.predecessor_head()),
        }
    }

    #[must_use]
    pub fn predecessor_head_token(&self) -> Option<&str> {
        match self {
            Self::Ordinary(mutation) => mutation.predecessor_head_token(),
            Self::Rewrite(mutation) => Some(mutation.predecessor_head_token()),
        }
    }

    #[must_use]
    pub fn successor_head(&self) -> &crate::session_store::SessionHead {
        match self {
            Self::Ordinary(mutation) => mutation.successor_head(),
            Self::Rewrite(mutation) => mutation.successor_head(),
        }
    }

    #[must_use]
    pub fn successor_head_token(&self) -> &str {
        match self {
            Self::Ordinary(mutation) => mutation.successor_head_token(),
            Self::Rewrite(mutation) => mutation.successor_head_token(),
        }
    }

    #[must_use]
    pub fn ordinary(&self) -> Option<&crate::session_store::PreparedHeadCanonicalMutation> {
        match self {
            Self::Ordinary(mutation) => Some(mutation),
            Self::Rewrite(_) => None,
        }
    }

    #[must_use]
    pub fn rewrite(&self) -> Option<&crate::session_store::PreparedHeadCanonicalRewriteMutation> {
        match self {
            Self::Ordinary(_) => None,
            Self::Rewrite(mutation) => Some(mutation),
        }
    }

    pub(crate) fn validate_live_successor(
        &self,
        session: &crate::Session,
    ) -> Result<(), crate::SessionStoreError> {
        match self {
            Self::Ordinary(mutation) => mutation.validate_live_successor(session),
            Self::Rewrite(mutation) => mutation.validate_live_successor(session),
        }
    }

    pub fn acknowledge_session(
        &self,
        session: &mut crate::Session,
        committed_head_token: &str,
    ) -> Result<(), crate::SessionStoreError> {
        match self {
            Self::Ordinary(mutation) => mutation.acknowledge_session(session, committed_head_token),
            Self::Rewrite(mutation) => mutation.acknowledge_session(session, committed_head_token),
        }
    }
}

impl From<crate::session_store::PreparedHeadCanonicalMutation>
    for PreparedHeadCanonicalPhysicalMutation
{
    fn from(mutation: crate::session_store::PreparedHeadCanonicalMutation) -> Self {
        Self::Ordinary(mutation)
    }
}

impl From<crate::session_store::PreparedHeadCanonicalRewriteMutation>
    for PreparedHeadCanonicalPhysicalMutation
{
    fn from(mutation: crate::session_store::PreparedHeadCanonicalRewriteMutation) -> Self {
        Self::Rewrite(mutation)
    }
}

/// A bounded store-prepared HeadCanonical mutation.
///
/// Runtime/store authority is deliberately absent. The store transaction owns
/// predecessor observation, fencing, and the committed receipt; this carrier
/// binds only the already-prepared physical delta to its live domain Session.
#[derive(Debug, Clone)]
pub struct PreparedHeadCanonicalBoundary {
    mutation: PreparedHeadCanonicalPhysicalMutation,
    compaction_projection_intents: std::sync::Arc<[crate::CompactionProjectionIntent]>,
    catalog_labels: std::collections::BTreeMap<String, String>,
    catalog_lifecycle_terminal: Option<crate::SessionLifecycleTerminal>,
}

impl PreparedHeadCanonicalBoundary {
    #[must_use]
    pub fn mutation(&self) -> &PreparedHeadCanonicalPhysicalMutation {
        &self.mutation
    }

    /// Validated small outbox facts carried by the prepared successor.
    #[must_use]
    pub fn compaction_projection_intents(&self) -> &[crate::CompactionProjectionIntent] {
        self.compaction_projection_intents.as_ref()
    }

    /// Exact bounded label projection captured from the same live successor.
    #[must_use]
    pub fn catalog_labels(&self) -> &std::collections::BTreeMap<String, String> {
        &self.catalog_labels
    }

    /// Exact bounded lifecycle projection captured from the same live successor.
    #[must_use]
    pub const fn catalog_lifecycle_terminal(&self) -> Option<crate::SessionLifecycleTerminal> {
        self.catalog_lifecycle_terminal
    }
}

/// One disjoint session-persistence boundary.
///
/// Whole-blob backends receive either a typed document with lazy single-encode
/// bytes or explicitly untyped compatibility bytes. Head-canonical backends
/// receive only a sealed prepared suffix and small successor authority; that
/// variant cannot expose a `Session` or materialize whole-document bytes.
/// Keeping the variants disjoint makes an accidental O(document) fallback on
/// the ordinary O(delta) path a typed error rather than a performance
/// convention.
#[derive(Debug, Clone)]
enum BoundSessionCommitKind {
    WholeBlobTyped {
        session: std::sync::Arc<crate::Session>,
        whole_blob: std::sync::Arc<
            std::sync::OnceLock<
                Result<
                    std::sync::Arc<crate::SerializedSessionArtifact>,
                    SessionBoundaryEncodeError,
                >,
            >,
        >,
    },
    WholeBlobUntyped {
        whole_blob: std::sync::Arc<
            std::sync::OnceLock<
                Result<
                    std::sync::Arc<crate::SerializedSessionArtifact>,
                    SessionBoundaryEncodeError,
                >,
            >,
        >,
    },
    HeadCanonical {
        boundary: std::sync::Arc<PreparedHeadCanonicalBoundary>,
    },
    /// Final promotion of a provisional physical tail already written by the
    /// exact active run. This variant deliberately carries neither a Session
    /// nor a lazy WholeBlob artifact nor a HeadCanonical delta.
    ProvisionalPromotion {
        receipt: crate::RunCheckpointReceipt,
        /// The live graph's retention cut when the run's last checkpoint
        /// wrote its provisional successor. Intra-run checkpoints prune no
        /// store rows; the promotion applies this deferred cut.
        deferred_transcript_retirement: Option<u64>,
    },
}

#[derive(Debug, Clone)]
pub struct BoundSessionCommit {
    kind: BoundSessionCommitKind,
    #[cfg(test)]
    whole_blob_encode_count: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl BoundSessionCommit {
    /// Seal a typed session as the exact document this boundary will commit.
    ///
    /// This mint intentionally does not serialize. Head-canonical stores can
    /// consume the typed document without ever constructing a whole blob;
    /// whole-blob stores materialize it exactly once through
    /// [`Self::whole_blob_bytes`].
    ///
    /// The fallible return is retained for source compatibility with callers
    /// that previously observed eager JSON serialization here. Construction no
    /// longer has a serialization failure mode.
    pub fn sealed(session: std::sync::Arc<crate::Session>) -> Result<Self, serde_json::Error> {
        Ok(Self {
            kind: BoundSessionCommitKind::WholeBlobTyped {
                session,
                whole_blob: std::sync::Arc::new(std::sync::OnceLock::new()),
            },
            #[cfg(test)]
            whole_blob_encode_count: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        })
    }

    /// Bytes carrying no typed certification: a consumer that needs a
    /// `Session` must deserialize and validate these bytes itself.
    #[must_use]
    pub fn untyped(snapshot: Vec<u8>) -> Self {
        Self {
            kind: BoundSessionCommitKind::WholeBlobUntyped {
                whole_blob: std::sync::Arc::new(std::sync::OnceLock::from(Ok(
                    std::sync::Arc::new(crate::SerializedSessionArtifact::from_raw_bytes(snapshot)),
                ))),
            },
            #[cfg(test)]
            whole_blob_encode_count: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        }
    }

    /// Seal an already serialized WholeBlob artifact without copying its bytes
    /// or recomputing its physical row digest.
    ///
    /// The carrier remains intentionally untyped: callers that need a
    /// `Session` must retain or decode one separately. This constructor exists
    /// for control-plane writers that already own the exact one-pass artifact
    /// accepted by the store.
    #[must_use]
    pub fn from_serialized_artifact(
        artifact: std::sync::Arc<crate::SerializedSessionArtifact>,
    ) -> Self {
        Self {
            kind: BoundSessionCommitKind::WholeBlobUntyped {
                whole_blob: std::sync::Arc::new(std::sync::OnceLock::from(Ok(artifact))),
            },
            #[cfg(test)]
            whole_blob_encode_count: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        }
    }

    /// Seal the exact latest provisional receipt as the final persistence
    /// boundary for its run.
    #[must_use]
    pub fn provisional_promotion(receipt: crate::RunCheckpointReceipt) -> Self {
        Self {
            kind: BoundSessionCommitKind::ProvisionalPromotion {
                receipt,
                deferred_transcript_retirement: None,
            },
            #[cfg(test)]
            whole_blob_encode_count: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        }
    }

    /// Convert a typed whole-blob carrier into a bounded head mutation.
    ///
    /// This compatibility constructor validates the typed successor and then
    /// drops it; the returned carrier is the disjoint head-only variant. New
    /// live actor paths should call [`Self::head_canonical_from_session`]
    /// directly while borrowing the actor-owned session.
    pub fn with_head_canonical_mutation(
        self,
        mutation: crate::session_store::PreparedHeadCanonicalMutation,
    ) -> Result<Self, crate::SessionStoreError> {
        let mutation_session_id = mutation.session_id().clone();
        let invalid = |reason: String| crate::SessionStoreError::InvalidTranscriptRewrite {
            id: mutation_session_id.clone(),
            reason,
        };
        let session = match &self.kind {
            BoundSessionCommitKind::WholeBlobTyped { session, .. } => {
                std::sync::Arc::clone(session)
            }
            BoundSessionCommitKind::WholeBlobUntyped { .. } => {
                return Err(invalid(
                    "head-canonical persistence requires a typed session boundary".to_string(),
                ));
            }
            BoundSessionCommitKind::HeadCanonical { .. } => {
                return Err(invalid(
                    "head-canonical mutation was already attached to this boundary".to_string(),
                ));
            }
            BoundSessionCommitKind::ProvisionalPromotion { .. } => {
                return Err(invalid(
                    "provisional promotion cannot be converted into a head-canonical mutation"
                        .to_string(),
                ));
            }
        };
        Self::head_canonical_from_session(session.as_ref(), mutation)
    }

    /// Mint a bounded head-canonical carrier from a borrowed live session.
    ///
    /// The session is used only while validating the prepared mutation and
    /// small compaction outbox facts. It is deliberately not retained by the
    /// returned carrier: ordinary head-canonical persistence must never turn
    /// an O(delta) suffix into an O(document) `Session` clone or whole-blob
    /// encode merely to cross the runtime boundary.
    pub fn head_canonical_from_session(
        session: &crate::Session,
        mutation: crate::session_store::PreparedHeadCanonicalMutation,
    ) -> Result<Self, crate::SessionStoreError> {
        Self::head_canonical_physical_from_session(session, mutation.into())
    }

    /// Mint a bounded HeadCanonical carrier from either disjoint physical
    /// mutation kind.
    pub fn head_canonical_physical_from_session(
        session: &crate::Session,
        mutation: PreparedHeadCanonicalPhysicalMutation,
    ) -> Result<Self, crate::SessionStoreError> {
        let boundary = Self::prepare_head_canonical_boundary(session, mutation)?;
        Ok(Self {
            kind: BoundSessionCommitKind::HeadCanonical {
                boundary: std::sync::Arc::new(boundary),
            },
            #[cfg(test)]
            whole_blob_encode_count: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        })
    }

    /// Mint a bounded same-session rewrite carrier from a borrowed live
    /// session without retaining or encoding the accumulated document.
    pub fn head_canonical_rewrite_from_session(
        session: &crate::Session,
        mutation: crate::session_store::PreparedHeadCanonicalRewriteMutation,
    ) -> Result<Self, crate::SessionStoreError> {
        Self::head_canonical_physical_from_session(session, mutation.into())
    }

    fn prepare_head_canonical_boundary(
        session: &crate::Session,
        mutation: PreparedHeadCanonicalPhysicalMutation,
    ) -> Result<PreparedHeadCanonicalBoundary, crate::SessionStoreError> {
        let mutation_session_id = mutation.session_id().clone();
        let invalid = |reason: String| crate::SessionStoreError::InvalidTranscriptRewrite {
            id: mutation_session_id.clone(),
            reason,
        };
        if session.id() != mutation.session_id() {
            return Err(invalid(format!(
                "prepared mutation belongs to session {}, not sealed session {}",
                mutation.session_id(),
                session.id()
            )));
        }

        mutation.validate_live_successor(session)?;

        let compaction_projection_intents = session
            .validated_compaction_projection_intents()
            .map_err(|error| {
                invalid(format!(
                    "head-canonical successor carries invalid compaction projection intents: {error}"
                ))
            })?
            .into();
        let catalog_labels = session
            .metadata()
            .get("session_labels")
            .map(|value| {
                serde_json::from_value::<std::collections::BTreeMap<String, String>>(value.clone())
                    .map_err(|error| {
                        invalid(format!(
                            "head-canonical successor carries malformed catalog labels: {error}"
                        ))
                    })
            })
            .transpose()?
            .unwrap_or_default();
        let catalog_lifecycle_terminal = session.try_lifecycle_terminal().map_err(|error| {
            invalid(format!(
                "head-canonical successor carries malformed lifecycle-terminal metadata: {error}"
            ))
        })?;

        Ok(PreparedHeadCanonicalBoundary {
            mutation,
            compaction_projection_intents,
            catalog_labels,
            catalog_lifecycle_terminal,
        })
    }

    /// Prepared bounded mutation and independent authority proofs, when this
    /// boundary is eligible for `HeadCanonicalV1`.
    #[must_use]
    pub fn head_canonical(&self) -> Option<&PreparedHeadCanonicalBoundary> {
        match &self.kind {
            BoundSessionCommitKind::HeadCanonical { boundary } => Some(boundary.as_ref()),
            BoundSessionCommitKind::WholeBlobTyped { .. }
            | BoundSessionCommitKind::WholeBlobUntyped { .. }
            | BoundSessionCommitKind::ProvisionalPromotion { .. } => None,
        }
    }

    /// The same final promotion boundary, carrying the store-side retention
    /// cut the promotion applies: the live graph's retired count when the
    /// run's last checkpoint wrote its provisional successor. A boundary of
    /// another kind is returned unchanged.
    #[must_use]
    pub fn with_deferred_transcript_retirement(mut self, retired: Option<u64>) -> Self {
        if let BoundSessionCommitKind::ProvisionalPromotion {
            deferred_transcript_retirement,
            ..
        } = &mut self.kind
        {
            *deferred_transcript_retirement = retired;
        }
        self
    }

    /// The store-side retention cut a final promotion boundary applies, if
    /// any.
    #[must_use]
    pub fn deferred_transcript_retirement(&self) -> Option<u64> {
        match &self.kind {
            BoundSessionCommitKind::ProvisionalPromotion {
                deferred_transcript_retirement,
                ..
            } => *deferred_transcript_retirement,
            BoundSessionCommitKind::WholeBlobTyped { .. }
            | BoundSessionCommitKind::WholeBlobUntyped { .. }
            | BoundSessionCommitKind::HeadCanonical { .. } => None,
        }
    }

    /// Store-issued provisional physical identity carried by a final promotion
    /// boundary.
    #[must_use]
    pub fn provisional_promotion_receipt(&self) -> Option<&crate::RunCheckpointReceipt> {
        match &self.kind {
            BoundSessionCommitKind::ProvisionalPromotion { receipt, .. } => Some(receipt),
            BoundSessionCommitKind::WholeBlobTyped { .. }
            | BoundSessionCommitKind::WholeBlobUntyped { .. }
            | BoundSessionCommitKind::HeadCanonical { .. } => None,
        }
    }

    /// Verify that an acknowledgement names this exact prepared successor.
    ///
    /// The head-only carrier does not retain the live session. The actor owner
    /// applies only the prepared row/component acknowledgement after this exact
    /// store-issued token check succeeds.
    pub fn acknowledge_head_canonical_commit(
        &self,
        committed_head_cas_token: &str,
    ) -> Result<(), crate::SessionStoreError> {
        let boundary = self.head_canonical().ok_or_else(|| {
            crate::SessionStoreError::Internal(
                "session boundary has no head-canonical mutation to acknowledge".to_string(),
            )
        })?;
        if boundary.mutation().successor_head_token() != committed_head_cas_token {
            return Err(crate::SessionStoreError::TranscriptRevisionConflict {
                id: boundary.mutation().session_id().clone(),
                expected: boundary.mutation().successor_head_token().to_string(),
                actual: committed_head_cas_token.to_string(),
            });
        }
        Ok(())
    }

    /// Materialize the whole-blob representation, if the selected backend
    /// requires one.
    ///
    /// A typed carrier serializes its exact `Session` into this single-assignment
    /// buffer. An untyped carrier returns the bytes supplied to
    /// [`Self::untyped`]. Calling this on the disjoint head-canonical variant
    /// is a typed error.
    pub fn whole_blob_bytes(&self) -> Result<&[u8], SessionBoundaryEncodeError> {
        let (whole_blob, session) = match &self.kind {
            BoundSessionCommitKind::WholeBlobTyped {
                session,
                whole_blob,
            } => (whole_blob, Some(session)),
            BoundSessionCommitKind::WholeBlobUntyped { whole_blob } => (whole_blob, None),
            BoundSessionCommitKind::HeadCanonical { .. } => {
                return Err(SessionBoundaryEncodeError {
                    message: std::sync::Arc::from(
                        "head-canonical boundary has no whole-blob representation",
                    ),
                });
            }
            BoundSessionCommitKind::ProvisionalPromotion { .. } => {
                return Err(SessionBoundaryEncodeError {
                    message: std::sync::Arc::from(
                        "provisional promotion boundary has no whole-blob representation",
                    ),
                });
            }
        };
        whole_blob
            .get_or_init(|| {
                let Some(session) = session else {
                    return Err(SessionBoundaryEncodeError {
                        message: std::sync::Arc::from(
                            "untyped whole-blob carrier lost its compatibility bytes",
                        ),
                    });
                };
                let snapshot = session
                    .to_persisted_artifact()
                    .map_err(SessionBoundaryEncodeError::from_serde)?;
                #[cfg(test)]
                self.whole_blob_encode_count
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                Ok(std::sync::Arc::new(snapshot))
            })
            .as_ref()
            .map(|snapshot| snapshot.bytes())
            .map_err(Clone::clone)
    }

    /// The sealed WholeBlob bytes together with their single-pass physical
    /// row digest.
    ///
    /// Runtime/store WholeBlob paths should consume this artifact directly
    /// and reuse [`crate::SerializedSessionArtifact::row_sha256_token`] rather
    /// than hashing [`Self::whole_blob_bytes`] again.
    pub fn whole_blob_artifact(
        &self,
    ) -> Result<&crate::SerializedSessionArtifact, SessionBoundaryEncodeError> {
        let _ = self.whole_blob_bytes()?;
        let whole_blob = match &self.kind {
            BoundSessionCommitKind::WholeBlobTyped { whole_blob, .. }
            | BoundSessionCommitKind::WholeBlobUntyped { whole_blob } => whole_blob,
            BoundSessionCommitKind::HeadCanonical { .. } => {
                return Err(SessionBoundaryEncodeError {
                    message: std::sync::Arc::from(
                        "head-canonical boundary has no whole-blob representation",
                    ),
                });
            }
            BoundSessionCommitKind::ProvisionalPromotion { .. } => {
                return Err(SessionBoundaryEncodeError {
                    message: std::sync::Arc::from(
                        "provisional promotion boundary has no whole-blob representation",
                    ),
                });
            }
        };
        match whole_blob.get() {
            Some(Ok(artifact)) => Ok(artifact.as_ref()),
            Some(Err(error)) => Err(error.clone()),
            None => Err(SessionBoundaryEncodeError {
                message: std::sync::Arc::from(
                    "whole-blob cell remained empty after successful materialization",
                ),
            }),
        }
    }

    /// The WholeBlob artifact this carrier has already materialized, without
    /// materializing it.
    ///
    /// Clones of one carrier share a single-assignment artifact cell, so after
    /// a store consumed one clone through [`Self::whole_blob_artifact`] every
    /// other clone observes the exact bytes and row digest the store
    /// committed. Returns `None` when nothing was materialized (or the
    /// materialization failed), and for the head-canonical and provisional
    /// promotion variants. Never encodes.
    #[must_use]
    pub fn materialized_whole_blob_artifact(&self) -> Option<&crate::SerializedSessionArtifact> {
        let whole_blob = match &self.kind {
            BoundSessionCommitKind::WholeBlobTyped { whole_blob, .. }
            | BoundSessionCommitKind::WholeBlobUntyped { whole_blob } => whole_blob,
            BoundSessionCommitKind::HeadCanonical { .. }
            | BoundSessionCommitKind::ProvisionalPromotion { .. } => return None,
        };
        match whole_blob.get() {
            Some(Ok(artifact)) => Some(artifact.as_ref()),
            Some(Err(_)) | None => None,
        }
    }

    /// Consume this carrier into a shared whole-blob representation.
    ///
    /// This is the owned counterpart to [`Self::whole_blob_bytes`]. It avoids
    /// copying an already materialized blob; compatibility APIs that still
    /// require `Vec<u8>` may need one final bridge copy.
    pub fn into_whole_blob_bytes(
        self,
    ) -> Result<std::sync::Arc<Vec<u8>>, SessionBoundaryEncodeError> {
        let _ = self.whole_blob_bytes()?;
        let whole_blob = match &self.kind {
            BoundSessionCommitKind::WholeBlobTyped { whole_blob, .. }
            | BoundSessionCommitKind::WholeBlobUntyped { whole_blob } => whole_blob,
            BoundSessionCommitKind::HeadCanonical { .. } => {
                return Err(SessionBoundaryEncodeError {
                    message: std::sync::Arc::from(
                        "head-canonical boundary has no whole-blob representation",
                    ),
                });
            }
            BoundSessionCommitKind::ProvisionalPromotion { .. } => {
                return Err(SessionBoundaryEncodeError {
                    message: std::sync::Arc::from(
                        "provisional promotion boundary has no whole-blob representation",
                    ),
                });
            }
        };
        match whole_blob.get() {
            Some(Ok(snapshot)) => Ok(snapshot.bytes_arc()),
            Some(Err(error)) => Err(error.clone()),
            None => Err(SessionBoundaryEncodeError {
                message: std::sync::Arc::from(
                    "whole-blob cell remained empty after successful materialization",
                ),
            }),
        }
    }

    #[cfg(test)]
    fn whole_blob_encode_count(&self) -> usize {
        self.whole_blob_encode_count
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// The typed session, when the producer certified a WholeBlob document;
    /// identical by construction to [`Self::whole_blob_bytes`].
    #[must_use]
    pub fn session(&self) -> Option<&crate::Session> {
        match &self.kind {
            BoundSessionCommitKind::WholeBlobTyped { session, .. } => Some(session.as_ref()),
            BoundSessionCommitKind::WholeBlobUntyped { .. }
            | BoundSessionCommitKind::HeadCanonical { .. }
            | BoundSessionCommitKind::ProvisionalPromotion { .. } => None,
        }
    }

    /// Borrow the certified session as a shared handle.
    #[must_use]
    pub fn session_arc(&self) -> Option<&std::sync::Arc<crate::Session>> {
        match &self.kind {
            BoundSessionCommitKind::WholeBlobTyped { session, .. } => Some(session),
            BoundSessionCommitKind::WholeBlobUntyped { .. }
            | BoundSessionCommitKind::HeadCanonical { .. }
            | BoundSessionCommitKind::ProvisionalPromotion { .. } => None,
        }
    }

    /// Clone the shared handle to the certified Session without consuming this
    /// carrier or reparsing its WholeBlob bytes.
    #[must_use]
    pub fn session_arc_cloned(&self) -> Option<std::sync::Arc<crate::Session>> {
        self.session_arc().cloned()
    }

    /// Consume the pair into the certified session handle, if any.
    #[must_use]
    pub fn into_session_arc(self) -> Option<std::sync::Arc<crate::Session>> {
        match self.kind {
            BoundSessionCommitKind::WholeBlobTyped { session, .. } => Some(session),
            BoundSessionCommitKind::WholeBlobUntyped { .. }
            | BoundSessionCommitKind::HeadCanonical { .. }
            | BoundSessionCommitKind::ProvisionalPromotion { .. } => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct CoreApplyOutput {
    /// Unsequenced receipt proving boundary application. The runtime driver
    /// mints the final sequenced [`super::run_receipt::RunBoundaryReceipt`]
    /// from the generated machine's per-run boundary counter at commit time
    /// (dogma K10 — executors cannot produce the boundary sequence).
    pub receipt: RunBoundaryReceiptDraft,
    /// The session persistence mutation to commit atomically with the receipt
    /// and input-state updates, held as one disjoint sealed value.
    ///
    /// Private, and readable only through [`Self::committed`] /
    /// [`Self::whole_blob_bytes`] / [`Self::session`]: as two assignable `pub`
    /// halves the seal was a convention a producer could break by overwriting
    /// the bytes after attaching the typed session, or by moving a typed
    /// session into a struct literal beside foreign bytes. One private field
    /// makes re-pairing unrepresentable — a consumer that validates the typed
    /// half and persists the bytes is validating and persisting the same
    /// document by construction.
    ///
    /// Whole-blob variants preserve typed/byte pairing and pay for at most one
    /// encode. The head-canonical variant contains no `Session` at all: it
    /// carries only the prepared suffix and successor authority, so neither a
    /// consumer nor an error fallback can accidentally turn an ordinary
    /// append into O(document) work.
    committed: Option<BoundSessionCommit>,
    /// Terminal payload observation produced by runtime-backed execution.
    ///
    /// `None` means the primitive committed successfully but did not produce
    /// a result payload (for example immediate context appends). Runtime
    /// surfaces must route this payload shape through generated machine
    /// authority before choosing a public completion result class.
    pub terminal: Option<CoreApplyTerminal>,
}

/// Receipt for one exact interaction-terminal publication committed by the
/// session's event journal. Retention follows the runtime persistence profile:
/// persistent journals survive restart; in-memory journals live with their
/// owning actor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoreInteractionTerminalPublicationReceipt {
    interaction_id: InteractionId,
    terminal_seq: u64,
    payload_digest: String,
}

impl CoreInteractionTerminalPublicationReceipt {
    pub fn try_new(event: &AgentEvent, terminal_seq: u64) -> Result<Self, CoreExecutorError> {
        if terminal_seq == 0 {
            return Err(CoreExecutorError::Internal(
                "interaction terminal publication sequence must be non-zero".to_string(),
            ));
        }
        let interaction_id = match event {
            AgentEvent::InteractionComplete { interaction_id, .. }
            | AgentEvent::InteractionCallbackPending { interaction_id, .. }
            | AgentEvent::InteractionFailed { interaction_id, .. } => *interaction_id,
            _ => {
                return Err(CoreExecutorError::Internal(
                    "interaction terminal publication receipt requires an Interaction terminal event"
                        .to_string(),
                ));
            }
        };
        let encoded = serde_json::to_vec(event).map_err(|error| {
            CoreExecutorError::Internal(format!(
                "failed to encode interaction terminal publication receipt: {error}"
            ))
        })?;
        Ok(Self {
            interaction_id,
            terminal_seq,
            payload_digest: format!("{:x}", Sha256::digest(encoded)),
        })
    }

    pub fn interaction_id(&self) -> InteractionId {
        self.interaction_id
    }

    pub fn terminal_seq(&self) -> u64 {
        self.terminal_seq
    }

    pub fn payload_digest(&self) -> &str {
        &self.payload_digest
    }
}

/// Typed failure while preparing or resolving an exact live turn boundary.
///
/// `Unavailable` and `Stale` invalidate only the transient delivery attempt,
/// so a caller may retain an independently accepted durable input for queued
/// delivery. `Stale` specifically means the exact actor/run/generation witness
/// was invalidated. `Fault` means the preparation mechanism itself failed and
/// must not be laundered into ordinary unavailability.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CoreBoundaryStageError {
    #[error("active turn boundary is unavailable: {reason}")]
    Unavailable { reason: String },
    #[error("active turn boundary authority is stale: {reason}")]
    Stale { reason: String },
    #[error("active turn boundary preparation failed: {reason}")]
    Fault { reason: String },
}

impl CoreBoundaryStageError {
    pub fn unavailable(reason: impl Into<String>) -> Self {
        Self::Unavailable {
            reason: reason.into(),
        }
    }

    pub fn stale(reason: impl Into<String>) -> Self {
        Self::Stale {
            reason: reason.into(),
        }
    }

    pub fn fault(reason: impl Into<String>) -> Self {
        Self::Fault {
            reason: reason.into(),
        }
    }

    #[must_use]
    pub fn is_unavailable(&self) -> bool {
        matches!(self, Self::Unavailable { .. })
    }
}

pub(crate) trait CoreBoundaryStageCommitAuthority: Send {
    fn commit(&mut self) -> Result<(), CoreBoundaryStageError>;
    fn abort(&mut self) -> Result<(), CoreBoundaryStageError>;

    /// Attach one more durable delivery to the parked claim. Only a durable
    /// boundary preparation supports it.
    fn attach_durable_delivery(
        &mut self,
        _appends: crate::lifecycle::DurableTurnBoundaryAppends,
    ) -> Result<crate::lifecycle::CoreBoundaryDeliveryWitness, CoreBoundaryStageError> {
        Err(CoreBoundaryStageError::fault(
            "this prepared boundary carries no durable delivery",
        ))
    }

    /// Take one delivery back out of the parked claim before its commit.
    fn withdraw_durable_delivery(
        &mut self,
        _witness: &crate::lifecycle::CoreBoundaryDeliveryWitness,
    ) -> Result<(), CoreBoundaryStageError> {
        Err(CoreBoundaryStageError::fault(
            "this prepared boundary carries no durable delivery",
        ))
    }
}

/// Successful prepare result for one exact parked model boundary.
///
/// The value is deliberately non-`Clone` and `#[must_use]`: it owns the only
/// commit/abort authority for the parked `{actor, run, generation}`. Dropping
/// it synchronously aborts the preparation and wakes the runner.
///
/// `commit` is the publication linearization point, not a claim that the LLM
/// consumed the delivery. A hard cancel that linearizes after publication but
/// before the runner's final synchronous consume still cancels it. For a
/// durable delivery, [`Self::delivery_witness`] is the runner-owned fact that
/// distinguishes those outcomes at the run terminal.
#[must_use = "a prepared boundary must be committed or aborted; dropping it aborts"]
pub struct CoreBoundaryStageOutput {
    /// Optional serialized session snapshot to commit atomically with the
    /// generated receipt and input-state updates.
    session_snapshot: Option<Vec<u8>>,
    /// Witness of a durable boundary delivery; `None` for request-only context.
    delivery_witness: Option<crate::lifecycle::CoreBoundaryDeliveryWitness>,
    authority: Option<Box<dyn CoreBoundaryStageCommitAuthority>>,
}

impl CoreBoundaryStageOutput {
    pub(crate) fn prepared(
        session_snapshot: Option<Vec<u8>>,
        authority: Box<dyn CoreBoundaryStageCommitAuthority>,
    ) -> Self {
        Self {
            session_snapshot,
            delivery_witness: None,
            authority: Some(authority),
        }
    }

    pub(crate) fn with_delivery_witness(
        mut self,
        delivery_witness: Option<crate::lifecycle::CoreBoundaryDeliveryWitness>,
    ) -> Self {
        self.delivery_witness = delivery_witness;
        self
    }

    #[must_use]
    pub fn session_snapshot(&self) -> Option<&[u8]> {
        self.session_snapshot.as_deref()
    }

    /// Witness of the durable delivery this preparation parked, `None` for
    /// request-only context. It is final once the prepared run has ended: the
    /// runner marks it `Applied`, every unapplied delivery is `Withdrawn`, and
    /// the owning service or a compaction rollback marks an applied delivery
    /// whose image did not survive `Discarded`.
    #[must_use]
    pub fn delivery_witness(&self) -> Option<&crate::lifecycle::CoreBoundaryDeliveryWitness> {
        self.delivery_witness.as_ref()
    }

    /// Attach one more durable delivery to this parked durable preparation.
    ///
    /// A durable preparation is one claim on its boundary and one publication
    /// authority. While the runner is parked and before [`Self::commit`], its
    /// holder may attach the deliveries of other inputs that join the same
    /// boundary: the one commit publishes every attached delivery after this
    /// preparation's own, in attach order, and the runner applies them in
    /// that order in one synchronous segment. An abort (or dropping this
    /// value) withdraws them all. Returns the attached delivery's witness,
    /// which is final once the prepared run has ended, as
    /// [`Self::delivery_witness`] is.
    ///
    /// Fails with `Stale` when this value no longer owns its exact parked
    /// generation, and with `Fault` for a request-only preparation.
    pub fn attach_durable_delivery(
        &mut self,
        appends: crate::lifecycle::DurableTurnBoundaryAppends,
    ) -> Result<crate::lifecycle::CoreBoundaryDeliveryWitness, CoreBoundaryStageError> {
        let Some(authority) = self.authority.as_mut() else {
            return Err(CoreBoundaryStageError::stale(
                "prepared boundary authority was already resolved",
            ));
        };
        authority.attach_durable_delivery(appends)
    }

    /// Take one delivery back out of this parked durable preparation before
    /// [`Self::commit`]: its witness becomes `Withdrawn` and the runner never
    /// applies it. `witness` names the delivery: this preparation's own
    /// ([`Self::delivery_witness`]) or one that
    /// [`Self::attach_durable_delivery`] returned. The other deliveries stay.
    pub fn withdraw_durable_delivery(
        &mut self,
        witness: &crate::lifecycle::CoreBoundaryDeliveryWitness,
    ) -> Result<(), CoreBoundaryStageError> {
        let Some(authority) = self.authority.as_mut() else {
            return Err(CoreBoundaryStageError::stale(
                "prepared boundary authority was already resolved",
            ));
        };
        authority.withdraw_durable_delivery(witness)
    }

    /// Publish the prepared candidate exactly once and unblock its runner.
    ///
    /// Success means the exact parked actor accepted publication. Delivery to
    /// the model remains cancellable until the runner consumes its separate
    /// model-boundary witness at the final call seam.
    pub fn commit(mut self) -> Result<(), CoreBoundaryStageError> {
        let Some(mut authority) = self.authority.take() else {
            return Err(CoreBoundaryStageError::stale(
                "prepared boundary authority was already resolved",
            ));
        };
        authority.commit()
    }

    pub fn abort(mut self) -> Result<(), CoreBoundaryStageError> {
        let Some(mut authority) = self.authority.take() else {
            return Err(CoreBoundaryStageError::stale(
                "prepared boundary authority was already resolved",
            ));
        };
        authority.abort()
    }
}

impl std::fmt::Debug for CoreBoundaryStageOutput {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("CoreBoundaryStageOutput")
            .field(
                "session_snapshot_len",
                &self.session_snapshot.as_ref().map(Vec::len),
            )
            .field("delivery_witness", &self.delivery_witness)
            .field("authority", &self.authority.as_ref().map(|_| "prepared"))
            .finish()
    }
}

impl CoreApplyOutput {
    /// An output that commits no session document.
    pub fn new(receipt: RunBoundaryReceiptDraft, terminal: Option<CoreApplyTerminal>) -> Self {
        Self {
            receipt,
            committed: None,
            terminal,
        }
    }

    /// An output whose committed session document is UNCERTIFIED: the bytes
    /// carry no typed half, so a consumer that needs a `Session` deserializes
    /// and validates them itself.
    ///
    /// Producers that hold the typed session use [`Self::with_session`]
    /// instead; it seals the pair and is the only way a typed session ever
    /// accompanies bytes.
    pub fn with_untyped_snapshot(
        receipt: RunBoundaryReceiptDraft,
        untyped_snapshot: Option<Vec<u8>>,
        terminal: Option<CoreApplyTerminal>,
    ) -> Self {
        Self {
            receipt,
            committed: untyped_snapshot.map(BoundSessionCommit::untyped),
            terminal,
        }
    }

    pub fn with_run_result(
        receipt: RunBoundaryReceiptDraft,
        untyped_snapshot: Option<Vec<u8>>,
        run_result: RunResult,
    ) -> Self {
        Self::with_untyped_snapshot(
            receipt,
            untyped_snapshot,
            Some(CoreApplyTerminal::RunResult(Box::new(run_result))),
        )
    }

    /// A callback-pending terminal with no dedupe key; a call that has one
    /// builds [`CoreApplyTerminal::CallbackPending`] with it instead.
    pub fn with_callback_pending(
        receipt: RunBoundaryReceiptDraft,
        untyped_snapshot: Option<Vec<u8>>,
        tool_use_id: impl Into<String>,
        tool_name: impl Into<String>,
        args: Value,
    ) -> Self {
        Self::with_untyped_snapshot(
            receipt,
            untyped_snapshot,
            Some(CoreApplyTerminal::CallbackPending {
                tool_use_id: tool_use_id.into(),
                tool_name: tool_name.into(),
                args,
                dedupe_key: None,
            }),
        )
    }

    pub fn with_callback_batch_pending(
        receipt: RunBoundaryReceiptDraft,
        untyped_snapshot: Option<Vec<u8>>,
        pending_tool_calls: Vec<crate::error::PendingCallbackToolCall>,
    ) -> Self {
        Self::with_untyped_snapshot(
            receipt,
            untyped_snapshot,
            Some(CoreApplyTerminal::CallbackBatchPending { pending_tool_calls }),
        )
    }

    pub fn without_terminal(
        receipt: RunBoundaryReceiptDraft,
        untyped_snapshot: Option<Vec<u8>>,
    ) -> Self {
        Self::with_untyped_snapshot(receipt, untyped_snapshot, None)
    }

    /// Commit the typed session as one sealed prepared boundary document.
    ///
    /// Whole-blob serialization is deferred until the selected persistence
    /// profile requests it. Any uncertified bytes a constructor installed
    /// earlier are replaced wholesale — typed authority and lazy bytes remain
    /// one private carrier, so no producer can certify one transcript while a
    /// different one is committed.
    pub fn with_session(
        mut self,
        session: std::sync::Arc<crate::Session>,
    ) -> Result<Self, serde_json::Error> {
        self.committed = Some(BoundSessionCommit::sealed(session)?);
        Ok(self)
    }

    /// Install an already sealed session boundary carrier.
    ///
    /// This is the profile-aware counterpart to [`Self::with_session`].
    /// Producers that prepared a bounded head-canonical mutation must retain
    /// that mutation on the exact typed carrier handed to RuntimeStore;
    /// reminting from only the `Session` would silently discard its physical
    /// predecessor CAS and suffix proof.
    #[must_use]
    pub fn with_bound_session(mut self, committed: BoundSessionCommit) -> Self {
        self.committed = Some(committed);
        self
    }

    /// The sealed session document this boundary commits, if any.
    #[must_use]
    pub fn committed(&self) -> Option<&BoundSessionCommit> {
        self.committed.as_ref()
    }

    /// Lazily materialize the exact whole-blob bytes this boundary commits.
    pub fn whole_blob_bytes(&self) -> Result<Option<&[u8]>, SessionBoundaryEncodeError> {
        self.committed
            .as_ref()
            .map(BoundSessionCommit::whole_blob_bytes)
            .transpose()
    }

    /// The typed WholeBlob session sealed to [`Self::whole_blob_bytes`], when
    /// the producer certified one.
    #[must_use]
    pub fn session(&self) -> Option<&crate::Session> {
        self.committed
            .as_ref()
            .and_then(BoundSessionCommit::session)
    }

    /// Consume the sealed session document, leaving the receipt and terminal
    /// behind.
    #[must_use]
    pub fn into_committed(self) -> Option<BoundSessionCommit> {
        self.committed
    }

    /// Consume into the receipt, the sealed session document, and the terminal
    /// observation. The document stays sealed across the handoff.
    #[must_use]
    pub fn into_parts(
        self,
    ) -> (
        RunBoundaryReceiptDraft,
        Option<BoundSessionCommit>,
        Option<CoreApplyTerminal>,
    ) {
        (self.receipt, self.committed, self.terminal)
    }
}

/// Cloneable live endpoint for cooperative in-flight turn boundaries.
///
/// ```compile_fail
/// use meerkat_core::lifecycle::CoreExecutorBoundaryHandle;
///
/// async fn boundary_handles_cannot_hard_cancel(handle: &dyn CoreExecutorBoundaryHandle) {
///     handle
///         .hard_cancel_current_run("wrong authority".to_string())
///         .await
///         .unwrap();
/// }
/// ```
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait CoreExecutorBoundaryHandle: Send + Sync {
    /// Request cooperative cancellation for one exact active run.
    async fn cancel_after_boundary(
        &self,
        expected_run_id: &RunId,
        reason: String,
    ) -> Result<(), CoreExecutorError>;

    /// Prepare one typed delivery for one exact cooperative LLM boundary and
    /// return only after the actor is parked immediately before consumption.
    /// The non-clone result owns explicit commit/abort authority.
    ///
    /// [`TurnBoundaryDelivery::RequestOnly`] context is never Session state.
    /// [`TurnBoundaryDelivery::DurableAppends`] become Session state only
    /// through the runner, which writes them into the running turn after the
    /// boundary resolves; the result then carries a
    /// [`CoreBoundaryStageOutput::delivery_witness`]. A durable delivery that
    /// finds no open boundary waits for the next boundary of the same run and
    /// reports `Unavailable` if the run ends first. Neither class carries a
    /// session snapshot: this handle never mutates Session state.
    ///
    /// Implementations must be cancellation-safe: dropping this future before
    /// it returns must revoke the exact pending request and wake any actor
    /// parked on it. Durable input admission must not depend on this
    /// optimization completing.
    ///
    /// [`TurnBoundaryDelivery::RequestOnly`]: crate::lifecycle::TurnBoundaryDelivery::RequestOnly
    /// [`TurnBoundaryDelivery::DurableAppends`]: crate::lifecycle::TurnBoundaryDelivery::DurableAppends
    async fn prepare_turn_boundary_delivery(
        &self,
        _expected_run_id: &RunId,
        _delivery: crate::lifecycle::TurnBoundaryDelivery,
    ) -> Result<CoreBoundaryStageOutput, CoreBoundaryStageError> {
        Err(CoreBoundaryStageError::unavailable(
            "live turn-boundary delivery is unsupported by this executor",
        ))
    }
}

/// Cloneable live endpoint for hard-cancelling the active run immediately.
///
/// # Must not block a thread
///
/// The runtime runs this callback on its process-wide cleanup dispatcher, a
/// small fixed pool (two workers on native targets) shared by every session's
/// cleanup and interrupt work. An implementation must stay asynchronous: hand
/// the cancel to the session's own task and await it, but never block the
/// thread (no synchronous I/O, `std::sync` waits, `thread::sleep` or
/// `block_on`). Two callbacks that block their workers stall the whole pool,
/// and then every interrupt caller in the process gets
/// `InterruptDispatchOutcomeUnknown` once its acknowledgement bound (5 s)
/// elapses, even though the work would otherwise finish in milliseconds.
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait CoreExecutorInterruptHandle: Send + Sync {
    /// Hard-cancel one exact active run.
    ///
    /// Implementations must compare `expected_run_id` at the same actor-local
    /// serialization boundary that publishes the interrupt. `false` means the
    /// run already became non-current; an implementation must never widen a
    /// stale request to the ambient successor run.
    async fn hard_cancel_run_if_current(
        &self,
        expected_run_id: &RunId,
        reason: String,
    ) -> Result<bool, CoreExecutorError>;

    /// Suspend one exact active run for a graceful requeue stop: the turn is
    /// dropped at its next await point, as a hard cancel drops it, but the run
    /// ends with no terminal and no closing write, so its last committed round
    /// stays the point the next start resumes from. The executor's `apply`
    /// then answers with a suspended outcome for the run.
    ///
    /// `Ok(false)` means the run is not current, or this surface cannot
    /// suspend; the stop then hard-cancels the run. The default suspends
    /// nothing. The same exact-run comparison as
    /// [`Self::hard_cancel_run_if_current`] applies.
    ///
    /// A stop or an interrupt that reaches a run while the writer of its
    /// session's fenced store is stopped (a store fence gap) needs this too:
    /// the runtime records the stop and asks for a suspension. Without it the
    /// stop falls back to the hard cancel, which ends the run only in memory:
    /// the gap refuses the cancel's writes, the session reloads, and the
    /// reload resumes the stopped run.
    async fn suspend_run_if_current(
        &self,
        expected_run_id: &RunId,
        reason: String,
    ) -> Result<bool, CoreExecutorError> {
        let _ = (expected_run_id, reason);
        Ok(false)
    }
}

/// Why the runtime settled a run left open across a restart instead of
/// resuming it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SettledRunCause {
    /// The graceful stop that kept the run had outlived its max age when a
    /// later start found the run.
    RequeueExpired,
    /// The runtime refused to resume the run.
    ///
    /// The same cause also names the end of a run left marked resumable with
    /// no input bound to it: nothing refused that run, there was nothing to
    /// resume. Its terminal reads as a refused resume's.
    ResumeRefused,
    /// A stop that keeps no work ended the run before it resumed.
    Cancelled,
}

/// The run terminal owed for a run the runtime settled without resuming it
/// (a run a graceful stop kept, or a crash cut after a round commit). The
/// run's own execution ended in an earlier process, which published no
/// terminal for it, so the session's event stream would otherwise never say
/// that the run ended. The exact live session actor publishes it as the
/// existing [`AgentEvent::RunFailed`] ([`Self::run_failed_event`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettledRunTerminal {
    session_id: SessionId,
    run_id: RunId,
    identity: crate::types::TranscriptMessageIdentity,
    cause: SettledRunCause,
}

impl SettledRunTerminal {
    /// The terminal of `run_id` in `session_id`, under the transcript
    /// identity its rounds carry; the identity's run id is the settled run's.
    pub fn new(
        session_id: SessionId,
        run_id: RunId,
        identity: crate::types::TranscriptMessageIdentity,
        cause: SettledRunCause,
    ) -> Self {
        let identity = identity.with_run_id(run_id.clone());
        Self {
            session_id,
            run_id,
            identity,
            cause,
        }
    }

    pub fn session_id(&self) -> &SessionId {
        &self.session_id
    }

    pub fn run_id(&self) -> &RunId {
        &self.run_id
    }

    pub fn identity(&self) -> &crate::types::TranscriptMessageIdentity {
        &self.identity
    }

    pub fn cause(&self) -> SettledRunCause {
        self.cause
    }

    /// The run's terminal event: a [`AgentEvent::RunFailed`] of class
    /// `Cancelled`, as the terminal of a run whose execution was dropped,
    /// with no typed reason or cause kind and the settlement named in its
    /// message.
    pub fn run_failed_event(&self) -> AgentEvent {
        let message = match self.cause {
            SettledRunCause::RequeueExpired => {
                "the run was settled instead of resumed: the graceful stop that kept it \
                 outlived its max age"
            }
            SettledRunCause::ResumeRefused => {
                "the run was settled instead of resumed: its resume was refused"
            }
            SettledRunCause::Cancelled => "the run was cancelled before it resumed",
        };
        AgentEvent::RunFailed {
            session_id: self.session_id.clone(),
            identity: self.identity.clone(),
            error_report: crate::event::AgentErrorReport {
                class: crate::event::AgentErrorClass::Cancelled,
                reason: None,
                message: message.to_string(),
            },
            terminal_cause_kind: None,
        }
    }
}

/// Cloneable capability for exact durable interaction-terminal publication.
///
/// Runtime control paths may need to terminalize queued or staged directed
/// inputs while the owning executor is in flight (destroy/unregister) or after
/// its loop channels have been detached. Keeping this authority on a separate
/// handle prevents those paths from borrowing or duplicating the executor
/// while still routing publication through the executor's owning session
/// surface.
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait CoreExecutorPublicationHandle: Send + Sync {
    async fn publish_interaction_terminals(
        &self,
        events: &[AgentEvent],
    ) -> Result<Vec<CoreInteractionTerminalPublicationReceipt>, CoreExecutorError>;

    /// The exact live session actor this capability publishes for, when it
    /// is bound to one. The machine retains one capability per executor
    /// attachment and replaces it only under that attachment's mutation
    /// fence, so this names the actor the attachment serves. The default
    /// binds none, and nothing that requires the binding accepts it.
    fn actor_identity(&self) -> Option<CoreExecutorActorIdentity> {
        None
    }

    /// The stable turn-finalization boundary (B) of this capability's
    /// session: the owner's same endpoint the runtime loop holds across each
    /// turn. The default has none.
    fn turn_finalization_boundary(
        &self,
    ) -> Option<Arc<dyn CoreExecutorTurnFinalizationBoundaryHandle>> {
        None
    }

    /// The controller client this capability's exact actor actually
    /// selected, pinned while the caller holds the boundary of
    /// [`Self::turn_finalization_boundary`]: a command to that actor, which
    /// never reacquires the boundary. A replaced or retired actor is an
    /// error, never its successor's pin. The default pins nothing.
    async fn pin_actor_controller_under_turn_boundary(
        &self,
    ) -> Result<crate::ControllerModelClient, CoreExecutorError> {
        Err(CoreExecutorError::control_failed_runtime(
            "executor surface cannot pin its actor's controller under the turn boundary",
        ))
    }

    /// Publish the run terminal of a run the runtime settled without
    /// resuming it, through the exact live actor this capability is bound
    /// to, as its [`SettledRunTerminal::run_failed_event`]. Called after the
    /// settlement committed. Implementations must publish through the
    /// original live actor witness and never resolve the session id to a
    /// successor actor. The default publishes nothing and answers
    /// unsupported.
    async fn publish_settled_run_terminal(
        &self,
        _settled: &SettledRunTerminal,
    ) -> Result<(), CoreExecutorError> {
        Err(CoreExecutorError::Internal(
            "settled run terminal publication is unsupported by this executor".to_string(),
        ))
    }
}

/// One live session actor incarnation, as the session service that owns it
/// reports it to executor attachments. Only that service implements it.
#[doc(hidden)]
pub trait CoreExecutorActorIncarnation: Send + Sync {
    /// Whether the owning service has not revoked this incarnation.
    fn is_live(&self) -> bool;
}

/// The exact live session actor an executor attachment's publication
/// capability is bound to.
///
/// Opaque: it compares by identity only and carries no session data. The
/// owning session service mints it from its own actor incarnation, never from
/// a session id. It is not authority by itself.
#[derive(Clone)]
pub struct CoreExecutorActorIdentity(Arc<dyn CoreExecutorActorIncarnation>);

impl CoreExecutorActorIdentity {
    /// For the actor's owning session service only.
    #[doc(hidden)]
    pub fn new(incarnation: Arc<dyn CoreExecutorActorIncarnation>) -> Self {
        Self(incarnation)
    }

    /// Whether both name the same actor incarnation.
    pub fn is_same_actor(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// Whether the owning service has not revoked that incarnation.
    pub fn is_live(&self) -> bool {
        self.0.is_live()
    }
}

impl std::fmt::Debug for CoreExecutorActorIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CoreExecutorActorIdentity")
            .finish_non_exhaustive()
    }
}

/// Registration-time declaration for durability-reload cleanup semantics.
///
/// Persistent machine registrations accept only the explicit non-terminal
/// capability. The default unsupported state lets unrelated executors remain
/// source-compatible while preventing them from entering a registration that
/// could later require degraded cleanup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoreDurabilityReloadCleanupCapability {
    Unsupported,
    ProcessLocalNonTerminal,
}

/// Cloneable service/surface cleanup authority retained by the runtime entry.
///
/// Unlike adapter unregister, this handle owns only the executor's live actor
/// and surface-local state. `MeerkatMachine` invokes it inside the exact
/// attachment's generated unregister window, and can retry it after a failed
/// or externally initiated drain without resurrecting the executor object.
/// Implementations must therefore be idempotent, including when a prior
/// attempt completed only part of its sidecar cleanup before returning an
/// error.
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait CoreExecutorPostStopCleanupHandle: Send + Sync {
    fn durability_reload_cleanup_capability(&self) -> CoreDurabilityReloadCleanupCapability {
        CoreDurabilityReloadCleanupCapability::Unsupported
    }

    /// Bind any service-local identity needed by degraded cleanup before the
    /// executor attachment is published. Persistent machine registration
    /// invokes this exactly once after validating the explicit capability.
    async fn prepare_durability_reload_cleanup(&self) -> Result<(), CoreExecutorError> {
        Err(CoreExecutorError::control_failed_runtime(
            "executor surface does not support durability-reload cleanup preparation",
        ))
    }

    async fn cleanup_after_runtime_stop_terminalized(&self) -> Result<(), CoreExecutorError>;

    /// Discard process-local executor material after durable authority is lost.
    ///
    /// This is not a stopped or retired lifecycle claim. Implementations may
    /// remove only process-local sidecar material and must not persist a
    /// terminal session or runtime state. This callback runs while another
    /// surface owner may itself be awaiting the degraded-runtime coordinator,
    /// so it must not acquire a turn-finalization boundary, synchronously join
    /// or discard a live actor, or route through ordinary terminal cleanup.
    /// Persistent registration validates the explicit capability above before
    /// publishing an executor attachment. The default remains a defensive
    /// rejection for non-persistent or directly invoked unsupported handles.
    async fn cleanup_after_durability_reload_required(&self) -> Result<(), CoreExecutorError> {
        Err(CoreExecutorError::control_failed_runtime(
            "executor surface does not support durability-reload cleanup",
        ))
    }

    /// Cleanup when the runtime loop already owns this session's stable outer
    /// turn-finalization boundary. Implementations backed by that boundary must
    /// not reacquire it.
    async fn cleanup_after_runtime_stop_terminalized_under_turn_finalization_boundary(
        &self,
    ) -> Result<(), CoreExecutorError> {
        self.cleanup_after_runtime_stop_terminalized().await
    }

    /// Wait until the exact actor this handle's cleanup removed has exited.
    ///
    /// `cleanup_after_runtime_stop_terminalized` already waits for it; the
    /// boundary-owned variant does not, because the actor may need that
    /// boundary to drain. When a boundary-owned callback completed cleanup
    /// first, a later caller that holds no turn-finalization boundary calls
    /// this instead, so completed cleanup is never mistaken for actor exit.
    /// Never call it from the actor's own task or while holding the boundary.
    async fn await_removed_actor_exit(&self) {}
}

/// Opaque RAII witness that one session actor's turn-finalization interval is
/// exclusively owned. The runtime holds this from before queue/effect staging
/// through machine commit, compatibility checkpoint, exact terminal receipt
/// persistence, and waiter resolution.
pub trait CoreExecutorTurnFinalizationGuard: Send {}

impl<T: Send> CoreExecutorTurnFinalizationGuard for T {}

/// Cloneable endpoint for the stable per-session turn-finalization boundary.
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait CoreExecutorTurnFinalizationBoundaryHandle: Send + Sync {
    async fn acquire(
        &self,
    ) -> Result<Box<dyn CoreExecutorTurnFinalizationGuard>, CoreExecutorError>;
}

/// What one pre-dequeue realization pass concluded.
///
/// The two outcomes are kept distinct rather than collapsed into a boolean so
/// callers cannot read "nothing to do" as "something was done".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum CorePreDequeueOutcome {
    /// No committed work was owed; the next input may be admitted unchanged.
    NothingPending,
    /// Committed work was realized and durably recorded before this return.
    Realized,
}

/// Endpoint invoked once per queue-bearing runtime-loop lap, while the caller
/// already holds this session's turn-finalization boundary and BEFORE queue
/// authority is claimed or any input is dequeued. An idle lap with no admitted
/// input does not realize cross-run work early.
///
/// # Why this position, exactly
///
/// A committed cross-run handoff is only actionable after its originating run
/// boundary has landed, and it must take effect before the next input is
/// attempted — otherwise the input the handoff was meant to redirect is served
/// by the old identity and the request silently misses by one turn. The
/// interval between "boundary held" and "queue authority claimed" is the only
/// point where both are simultaneously true, and it is also the only point at
/// which the session actor is provably idle, so realization needs no boundary
/// reacquisition, no self-call into the session task, and no provisional
/// checkpoint.
///
/// # Contract
///
/// * The caller holds the turn-finalization boundary. Implementations MUST NOT
///   reacquire it; doing so self-deadlocks.
/// * Implementations must be idempotent across laps: an already-realized
///   handoff converges instead of rotating identity a second time.
/// * A failure returns typed and leaves the pending input unattempted, so a
///   held or denied handoff can never be papered over by serving the input
///   with the wrong identity.
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait CoreExecutorPreDequeueHandle: Send + Sync {
    async fn realize_committed_handoffs_under_turn_finalization_boundary(
        &self,
    ) -> Result<CorePreDequeueOutcome, CoreExecutorError>;
}

/// Endpoint that records a typed system notice (with the user requests it
/// accounts for, see [`crate::types::SystemNoticeRecord`]) in the session's
/// durable transcript without a turn (no model call).
///
/// The runtime invokes it at the same position as
/// [`CoreExecutorPreDequeueHandle`]: the turn-finalization boundary is held,
/// the session actor is provably idle, and the next admitted input has not
/// been dequeued yet, so the notice is part of the transcript the next real
/// turn sees. Implementations MUST NOT reacquire the boundary, and must be
/// idempotent: appending a notice already in the transcript is a no-op.
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait CoreExecutorTranscriptNoticeHandle: Send + Sync {
    async fn append_system_notice_under_turn_finalization_boundary(
        &self,
        record: crate::types::SystemNoticeRecord,
    ) -> Result<(), CoreExecutorError>;
}

/// Whether the runtime's loop can show that a dispatch is the first one of
/// its run's inputs. The loop states it to the executor right before the
/// `apply` it speaks of ([`CoreExecutor::state_first_dispatch`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum RunFirstDispatch {
    /// The loop staged the run's inputs for this dispatch, the runtime's
    /// machine holds one stage of each of them, and the run is no resumed
    /// one: nothing of the run was handed to an executor before.
    Shown,
    /// A first dispatch cannot be shown. The inputs were staged before (a
    /// failed apply returned one to its lane, a restart rolled a staged
    /// input back, or a staging was refused before any executor was
    /// called), or the run is resumed (it is dispatched again without a new
    /// stage, from a committed round or from its inputs), or the loop could
    /// not read the machine's count for every input. An earlier apply may
    /// have run some of the request. The loop logs which of these it knew.
    ///
    /// The machine counts more than dispatches, so a request of which
    /// nothing ran can read so too.
    NotShown,
}

/// The interface core exposes for the runtime layer to apply run primitives.
///
/// The runtime layer creates an implementation that wraps an `Agent` and
/// translates `RunPrimitive` into session mutations. This trait is defined
/// in core so both layers can depend on it without circular deps.
///
/// # Object Safety
/// This trait is object-safe to allow `Box<dyn CoreExecutor>` usage.
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait CoreExecutor: Send + Sync {
    /// The runtime's loop says, right before each [`Self::apply`] it makes
    /// for a run, whether it can show that this dispatch is the first one
    /// of the run's inputs.
    ///
    /// The default keeps nothing: an executor that asks nothing of a first
    /// dispatch needs no change. An executor that reads the statement keeps
    /// it with the run it names and reads it in the `apply` of that run; an
    /// `apply` with no statement for its run is read as
    /// [`RunFirstDispatch::NotShown`], never as a first dispatch. An
    /// executor that hands `apply` on to another executor hands this
    /// statement on to it too, or that executor reads every dispatch as
    /// one that cannot be shown first.
    fn state_first_dispatch(&mut self, run_id: &RunId, first_dispatch: RunFirstDispatch) {
        let _ = (run_id, first_dispatch);
    }

    /// Require the upcoming apply to honor process evidence of this run
    /// when restarting from its inputs. Only an executor whose actual turn
    /// owner supplies that evidence may accept. A decorator forwards this
    /// to the same executor that applies the run.
    async fn require_input_resume(&self, _run_id: &RunId) -> Result<(), CoreExecutorError> {
        Err(CoreExecutorError::Stopped)
    }

    /// Explicit support for forwarding the native work context into every
    /// model/tool boundary. The runtime refuses governed admission when the
    /// selected executor does not implement this contract.
    fn supports_work_authorization(&self) -> bool {
        false
    }
    /// Optional live cooperative-boundary endpoint.
    ///
    /// Implementations return this only when the underlying live turn can be
    /// signaled while `apply()` is in flight and will also wake any yielding
    /// turn so the boundary request can be observed.
    fn boundary_handle(&self) -> Option<Arc<dyn CoreExecutorBoundaryHandle>> {
        None
    }

    /// Optional live hard-interrupt endpoint.
    ///
    /// Hard cancel is intentionally live-handle-only. It is not available on
    /// the queued in-loop executor channel because user/session interrupt
    /// semantics require prompt delivery during a long in-flight turn.
    fn interrupt_handle(&self) -> Option<Arc<dyn CoreExecutorInterruptHandle>> {
        None
    }

    /// Optional cloneable authority for exact durable terminal publication.
    fn publication_handle(&self) -> Option<Arc<dyn CoreExecutorPublicationHandle>> {
        None
    }

    /// Whether `MeerkatMachine` should retain and fence this attachment's exact
    /// post-stop service cleanup authority.
    ///
    /// Opted-in executors expose a cloneable attachment-local cleanup handle.
    /// The machine fences it by the attachment incarnation it created, so a
    /// stale cleanup cannot remove replacement state. Ordinary runtime stop
    /// cleans the service incarnation while preserving the registered
    /// `Stopped` machine state; explicit unregister owns the later `Draining`
    /// transition and registration removal.
    ///
    /// Returning `false` is also an ownership declaration: the executor has no
    /// process-local actor or surface sidecar whose cleanup is required before
    /// a persistent registration can be cold-recovered. Such executors need no
    /// durability-reload capability because dropping their executor handoff is
    /// the complete process-local cleanup.
    fn machine_managed_post_stop_unregister(&self) -> bool {
        false
    }

    /// Cloneable service/surface cleanup authority for machine-managed
    /// post-stop unregister.
    fn post_stop_cleanup_handle(&self) -> Option<Arc<dyn CoreExecutorPostStopCleanupHandle>> {
        None
    }

    /// Stable boundary shared with direct and non-turn session mutations.
    fn turn_finalization_boundary_handle(
        &self,
    ) -> Option<Arc<dyn CoreExecutorTurnFinalizationBoundaryHandle>> {
        None
    }

    /// Optional endpoint for realizing committed cross-run handoffs before the
    /// next input is dequeued.
    ///
    /// Returning `None` declares that this executor has no durable cross-run
    /// handoff host. This includes explicit standalone executors and the
    /// canonical browser runtime's in-memory executor. Such an executor also
    /// never advertises the tool that stages the handoff, so there is nothing
    /// committed for it to miss. Runtime bindings alone do not supply durable
    /// handoff realization.
    fn pre_dequeue_handle(&self) -> Option<Arc<dyn CoreExecutorPreDequeueHandle>> {
        None
    }

    /// Optional endpoint recording typed system notices in the durable
    /// transcript without a turn (see [`CoreExecutorTranscriptNoticeHandle`]).
    fn transcript_notice_handle(&self) -> Option<Arc<dyn CoreExecutorTranscriptNoticeHandle>> {
        None
    }

    /// Apply a run primitive to the conversation.
    ///
    /// Returns a receipt proving the application, including a digest of the
    /// conversation state after mutation.
    async fn apply(
        &mut self,
        run_id: RunId,
        primitive: RunPrimitive,
    ) -> Result<CoreApplyOutput, CoreExecutorError>;

    /// Persist or project the committed session snapshot after the runtime
    /// control plane has durably committed the machine boundary.
    ///
    /// RuntimeStore remains the authority for runtime-backed turns; this hook
    /// is for compatibility projections such as `SessionStore` snapshots that
    /// must not be written before the machine commit succeeds. Recovery may
    /// invoke this with the authoritative RuntimeStore snapshot after outbox
    /// finalization so a stale compatibility snapshot cannot resurrect an
    /// already-finalized compaction intent.
    async fn checkpoint_committed_session_snapshot(
        &mut self,
        _session_snapshot: std::sync::Arc<Vec<u8>>,
    ) -> Result<(), CoreExecutorError> {
        Ok(())
    }

    /// Acknowledge the exact store-issued authority for a committed session
    /// boundary.
    ///
    /// The runtime validates this authority against the prepared boundary
    /// before invoking the executor. Durable implementations publish
    /// executor-owned post-commit effects and advance actor-local fencing from
    /// this bounded carrier; ordinary finalization must not reload or compare
    /// the accumulated document.
    ///
    /// Generic/ephemeral executors retain a rejecting default because they
    /// never receive store authority. In particular, WholeBlob is not a silent
    /// no-op: every store-backed executor must explicitly implement this one
    /// hook.
    async fn acknowledge_committed_session_boundary(
        &mut self,
        _authority: &CommittedSessionBoundaryAuthority,
    ) -> Result<(), CoreExecutorError> {
        Err(CoreExecutorError::Internal(
            "executor cannot acknowledge a store-owned session boundary".to_string(),
        ))
    }

    /// Adopt the runtime's HeadCanonical compaction-outbox finalization on the
    /// live actor.
    ///
    /// After a compacting run's boundary, the runtime finalizes the committed
    /// compaction projection intents in a store-owned, metadata-only head
    /// mutation (`authority` names the resulting committed head). The live
    /// actor removed the same intents from its own session when it reconciled
    /// them, so its HeadCanonical metadata baseline must adopt that commit;
    /// otherwise its next boundary preparation names a predecessor the store
    /// no longer holds and is refused. The runtime asks only for a
    /// HeadCanonical store, after every intent finalized. Every store-backed
    /// executor that reconciles committed compaction projections should
    /// implement this hook. The default refuses, typed; the runtime logs a
    /// refusal and carries on, leaving the unadopted actor to the store's
    /// refusal of its next preparation and the resync that follows.
    async fn acknowledge_compaction_finalization(
        &mut self,
        _authority: &CommittedSessionBoundaryAuthority,
    ) -> Result<(), CoreExecutorError> {
        Err(CoreExecutorError::Internal(
            "executor cannot adopt a HeadCanonical compaction finalization".to_string(),
        ))
    }

    /// Reconcile and finalize semantic-memory compaction stages named by the
    /// exact RuntimeStore atomic outbox. The empty slice is authoritative: a
    /// durable implementation must use it to abort any invisible stage left by
    /// a crash before the runtime boundary committed.
    async fn reconcile_committed_compaction_projections(
        &mut self,
        intents: &[crate::memory::CompactionProjectionIntent],
    ) -> Result<(), CoreExecutorError> {
        if intents.is_empty() {
            Ok(())
        } else {
            Err(CoreExecutorError::Internal(
                "executor cannot reconcile committed compaction projections".to_string(),
            ))
        }
    }

    /// Roll back and abort any invisible compaction stage after the runtime
    /// boundary commit was rejected and the authoritative outbox was observed
    /// empty. This is deliberately separate from committed reconciliation so
    /// an empty post-error observation can never be mistaken for commit
    /// authority.
    async fn abort_uncommitted_compaction_projections(&mut self) -> Result<(), CoreExecutorError> {
        Ok(())
    }

    /// Abort every executor-owned projection staged by a run whose atomic
    /// runtime boundary was rejected.
    ///
    /// The default preserves compatibility with executors that can stage only
    /// compaction. Runtime-backed session executors override this to also
    /// remove any uncommitted live transcript and context-event projections.
    /// Implementations must be cancellation-safe and retry-idempotent: once an
    /// attempt observes one sub-projection aborted, cancellation before the
    /// whole cleanup returns must leave enough mechanical progress to continue
    /// without requiring an already-discarded live carrier.
    async fn abort_rejected_run_projections(&mut self) -> Result<(), CoreExecutorError> {
        self.abort_uncommitted_compaction_projections().await
    }

    /// Durably publish exact per-input Interaction terminal events after
    /// generated runtime completion authority has observed finalization.
    /// Implementations must make replay idempotent by interaction ID and
    /// reject a mismatching existing payload.
    async fn publish_interaction_terminals(
        &mut self,
        events: &[AgentEvent],
    ) -> Result<Vec<CoreInteractionTerminalPublicationReceipt>, CoreExecutorError> {
        if events.is_empty() {
            return Ok(Vec::new());
        }
        Err(CoreExecutorError::Internal(
            "exact interaction terminal publication is unsupported by this executor".to_string(),
        ))
    }

    /// Publish the existing durable-join owner's exact discarded applications.
    ///
    /// Called only after any required requeue persistence succeeds. This is
    /// a projection fact, not an interaction terminal or a new input decision.
    /// Implementations must publish through the original live actor witness;
    /// they must never resolve a predecessor SessionId to a successor actor.
    async fn publish_boundary_appends_discarded(
        &mut self,
        _discarded: &crate::event::BoundaryAppendsDiscarded,
    ) -> Result<(), CoreExecutorError> {
        Err(CoreExecutorError::Internal(
            "exact boundary discard publication is unsupported by this executor".to_string(),
        ))
    }

    /// Request cancellation at the next cooperative boundary.
    ///
    /// This executor-wide cancel serves a boundary cancel taken while no run
    /// was current: the runtime loop applies it between runs, never while
    /// [`Self::apply`] runs. A cancel bound to a run reaches that run only
    /// through [`Self::boundary_handle`]. With no run active this is a no-op
    /// that returns `Ok`, never an error: an error here stops the runtime loop
    /// and the session with it. An implementation that forwards to
    /// `SessionService::cancel_after_boundary` maps
    /// `SessionError::NotRunning` to `Ok`.
    async fn cancel_after_boundary(&mut self, reason: String) -> Result<(), CoreExecutorError>;

    /// Ask this runtime executor to stop accepting work.
    async fn stop_runtime_executor(&mut self, reason: String) -> Result<(), CoreExecutorError>;

    /// Cleanup of executor-owned external/session material that is safe only
    /// after the runtime control plane has durably terminalized the stop.
    ///
    /// This hook must not unregister the runtime session. The machine-owned
    /// runtime-loop cleanup coordinator invokes it; ordinary stop preserves
    /// the registered `Stopped` session, while explicit or executor-required
    /// unregister separately owns registration removal. Recursive unregister
    /// from this hook is rejected fail-closed.
    async fn cleanup_after_runtime_stop_terminalized(&mut self) -> Result<(), CoreExecutorError> {
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::panic)]
mod tests {
    use super::*;

    // Verify CoreExecutor is object-safe
    fn _assert_object_safe(_: &dyn CoreExecutor) {}

    #[test]
    fn a_settled_runs_terminal_is_a_cancelled_run_failed_under_the_runs_identity() {
        let session_id = SessionId::new();
        let run_id = RunId::new();
        let interaction = InteractionId(uuid::Uuid::now_v7());
        let identity = crate::types::TranscriptMessageIdentity {
            interaction_id: Some(interaction),
            ..Default::default()
        };
        for cause in [
            SettledRunCause::RequeueExpired,
            SettledRunCause::ResumeRefused,
            SettledRunCause::Cancelled,
        ] {
            let settled = SettledRunTerminal::new(
                session_id.clone(),
                run_id.clone(),
                identity.clone(),
                cause,
            );
            let AgentEvent::RunFailed {
                session_id: failed_session,
                identity: failed_identity,
                error_report,
                terminal_cause_kind,
            } = settled.run_failed_event()
            else {
                panic!("a settled run's terminal is a RunFailed");
            };
            assert_eq!(failed_session, session_id);
            assert_eq!(failed_identity.run_id.as_ref(), Some(&run_id));
            assert_eq!(failed_identity.interaction_id, Some(interaction));
            assert_eq!(error_report.class, crate::event::AgentErrorClass::Cancelled);
            assert_eq!(error_report.reason, None);
            assert!(!error_report.message.is_empty());
            assert_eq!(terminal_cause_kind, None);
        }
    }

    #[test]
    fn prepared_session_boundary_serializes_exactly_once_across_clones() {
        let Ok(commit) = BoundSessionCommit::sealed(std::sync::Arc::new(crate::Session::new()))
        else {
            panic!("sealing a typed boundary no longer serializes and cannot fail");
        };
        let cloned = commit.clone();

        assert_eq!(commit.whole_blob_encode_count(), 0);
        assert!(commit.whole_blob_bytes().is_ok());
        assert!(cloned.whole_blob_bytes().is_ok());
        assert_eq!(commit.whole_blob_encode_count(), 1);
        assert_eq!(cloned.whole_blob_encode_count(), 1);
    }

    #[test]
    #[allow(clippy::expect_used)]
    fn prepared_serialized_artifact_is_retained_without_copy_or_rehash() {
        let artifact = std::sync::Arc::new(crate::SerializedSessionArtifact::from_raw_bytes(
            br#"{"exact":"artifact"}"#.to_vec(),
        ));
        let commit = BoundSessionCommit::from_serialized_artifact(std::sync::Arc::clone(&artifact));
        let retained = commit
            .whole_blob_artifact()
            .expect("pre-serialized artifact remains immediately available");

        assert!(std::ptr::eq(retained, artifact.as_ref()));
        assert_eq!(commit.whole_blob_encode_count(), 0);
        assert!(commit.session().is_none());
    }

    #[test]
    fn core_executor_error_display() {
        let err = CoreExecutorError::ApplyFailed {
            cause: CoreApplyFailureCause::runtime_turn("bad input"),
        };
        assert_eq!(err.to_string(), "Apply failed: bad input");

        let err = CoreExecutorError::ControlFailed {
            cause: CoreControlFailureCause::runtime_control("not running"),
        };
        assert_eq!(err.to_string(), "Control failed: not running");

        let err = CoreExecutorError::Stopped;
        assert_eq!(err.to_string(), "Executor is stopped");

        let err = CoreExecutorError::Cancelled;
        assert_eq!(err.to_string(), "Run was cancelled");

        let err = CoreExecutorError::Internal("oops".into());
        assert_eq!(err.to_string(), "Internal error: oops");
    }

    #[test]
    fn apply_failed_carries_typed_cause() {
        let err = CoreExecutorError::ApplyFailed {
            cause: CoreApplyFailureCause::runtime_context_apply("context write failed"),
        };

        match err {
            CoreExecutorError::ApplyFailed { cause } => {
                assert_eq!(cause.kind, CoreApplyFailureCauseKind::RuntimeContextApply);
                assert_eq!(cause.message(), "context write failed");
            }
            other => panic!("expected typed apply failure, got {other:?}"),
        }
    }

    #[test]
    fn cancelled_session_error_remains_typed_at_runtime_executor_boundary() {
        let err = CoreExecutorError::apply_failed_from_session_error(SessionError::Agent(
            AgentError::Cancelled,
        ));

        assert!(err.is_cancelled());
        assert_eq!(
            err.apply_failure_cause().kind,
            CoreApplyFailureCauseKind::RuntimeTurn
        );
    }

    /// A run suspended by a stop that keeps the session's queued work stays
    /// typed at the executor boundary, with its run id: it is neither a
    /// cancellation, which realizes `RunCancelled` and abandons the inputs,
    /// nor an apply failure, which requeues them.
    #[test]
    fn suspended_session_error_remains_typed_at_runtime_executor_boundary() {
        let run_id = RunId::new();
        let err = CoreExecutorError::apply_failed_from_session_error(SessionError::Agent(
            AgentError::RunSuspended {
                run_id: run_id.clone(),
            },
        ));

        assert_eq!(err.suspended_run_id(), Some(&run_id));
        assert!(!err.is_cancelled(), "a suspension is not a cancellation");
        assert!(!err.requires_runtime_teardown());
        assert!(
            !matches!(err, CoreExecutorError::ApplyFailed { .. }),
            "a suspension is not an apply failure: {err:?}"
        );
        assert_eq!(CoreExecutorError::Cancelled.suspended_run_id(), None);
    }

    #[test]
    fn corrupted_live_session_signal_stops_instead_of_retrying_apply() {
        let err = CoreExecutorError::apply_failed_from_session_error(
            SessionError::runtime_executor_stopped("terminal witness mismatch"),
        );

        assert!(matches!(err, CoreExecutorError::Stopped));
    }

    #[test]
    fn durable_projection_authority_unknown_requests_canonical_runtime_teardown() {
        let err = CoreExecutorError::apply_failed_from_session_error(SessionError::Agent(
            AgentError::session_durable_projection_authority_unknown(
                "durable transcript projection split",
            ),
        ));

        assert!(err.requires_runtime_teardown());
        assert_eq!(
            CoreExecutorTeardownReason::DurableProjectionAuthorityUnknown.as_str(),
            "DurableProjectionAuthorityUnknown"
        );
        assert_eq!(
            CoreExecutorTeardownReason::from_wire_str("DurableProjectionAuthorityUnknown"),
            Some(CoreExecutorTeardownReason::DurableProjectionAuthorityUnknown)
        );
        assert!(matches!(
            err,
            CoreExecutorError::TeardownRequired {
                reason: CoreExecutorTeardownReason::DurableProjectionAuthorityUnknown,
                ..
            }
        ));
    }

    #[test]
    fn the_request_refused_kind_has_a_text_form_and_reads_back_from_it() {
        let err = CoreExecutorError::apply_failed_request_refused("refused before it ran");
        let cause = err.apply_failure_cause();

        assert_eq!(cause.kind, CoreApplyFailureCauseKind::RequestRefused);
        assert_eq!(cause.kind.as_str(), "RequestRefused");
        assert_eq!(
            CoreApplyFailureCauseKind::from_wire_str("RequestRefused"),
            Some(CoreApplyFailureCauseKind::RequestRefused)
        );
        assert!(cause.reason().is_none());
        assert!(!err.requires_runtime_teardown());
    }

    #[test]
    fn hook_denial_agent_error_maps_to_typed_apply_failure_cause() {
        let error = AgentError::HookDenied {
            hook_id: crate::hooks::HookId::new("guard"),
            point: crate::hooks::HookPoint::PreToolExecution,
            reason_code: crate::hooks::HookReasonCode::PolicyViolation,
            message: "blocked by hook".to_string(),
            payload: None,
        };

        let cause = CoreApplyFailureCause::from_agent_error(&error);
        assert_eq!(cause.kind, CoreApplyFailureCauseKind::HookDenied);
        assert!(cause.message().contains("blocked by hook"));
    }

    #[test]
    fn hook_runtime_agent_error_maps_to_typed_apply_failure_cause() {
        let error = AgentError::HookExecutionFailed {
            hook_id: crate::hooks::HookId::new("guard"),
            reason: "missing runtime".to_string(),
        };

        let cause = CoreApplyFailureCause::from_agent_error(&error);
        assert_eq!(cause.kind, CoreApplyFailureCauseKind::HookRuntimeFailure);
        assert!(cause.message().contains("missing runtime"));
    }

    /// A scoped tool grant gate the session's build refused keeps its typed
    /// refusal at the executor boundary, as the apply failure's reason the
    /// failed turn's error carries. An apply failure of any other cause
    /// carries no typed reason.
    #[test]
    fn refused_grant_gate_keeps_its_typed_reason_at_runtime_executor_boundary() {
        let refusal = crate::tool_grant::GrantGateRefusal::UnknownFamily {
            family: "shel".to_string(),
        };
        let err = CoreExecutorError::apply_failed_from_session_error(SessionError::Agent(
            AgentError::ToolGrantGateRefused(Box::new(refusal.clone())),
        ));

        let cause = err.apply_failure_cause();
        assert_eq!(cause.kind, CoreApplyFailureCauseKind::RuntimeTurn);
        assert_eq!(
            cause.reason(),
            Some(&crate::event::AgentErrorReason::ToolGrantGateRefused { refusal })
        );
        assert_eq!(
            CoreApplyFailureCause::from_agent_error(&AgentError::InternalError(
                "store fault".to_string()
            ))
            .reason(),
            None
        );
        assert_eq!(
            CoreApplyFailureCause::runtime_turn("loop-minted").reason(),
            None
        );
    }

    /// A build that provider authentication prevented crosses the executor
    /// boundary as an ordinary apply failure of the turn: the cause carries
    /// the failure's sentence as its message and no typed reason, so the
    /// failed turn's error is what a released process writes for it.
    #[test]
    #[allow(clippy::unwrap_used)]
    fn a_provider_auth_failure_crosses_the_executor_boundary_without_a_typed_reason() {
        let failure = crate::service::SessionProviderAuthFailure {
            kind: crate::AuthErrorKind::UserReauthRequired,
            provider: crate::Provider::OpenAI,
            realm_id: Some(crate::RealmId::parse("global").unwrap()),
            binding_id: Some(crate::BindingId::parse("copilot_openai").unwrap()),
        };
        let session_error = SessionError::provider_auth_failure(failure);
        let sentence = session_error.to_string();
        let err = CoreExecutorError::apply_failed_from_session_error(session_error);
        let cause = err.apply_failure_cause();
        assert_eq!(
            cause,
            CoreApplyFailureCause::runtime_turn(sentence),
            "the cause is the plain apply failure over the failure's sentence"
        );
        assert_eq!(cause.reason(), None);
    }
}
