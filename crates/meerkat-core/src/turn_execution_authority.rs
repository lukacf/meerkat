//! Shared typed turn-execution shapes.
//!
//! This module intentionally does not define or export a handwritten
//! authority/state-machine surface. It holds the stable enums and transition
//! payloads shared by core unit-test adapters and runtime-backed handles.

use crate::budget::{BudgetDimension, BudgetExceeded};
use crate::error::AgentError;
use crate::event::AgentErrorClass;
use crate::lifecycle::RunId;
use crate::ops::{AsyncOpRef, OperationId};
use crate::retry::{LlmRetryFailureKind, LlmRetrySchedule};
use serde::{Deserialize, Serialize};

/// P0 Dogma Invariant 1: machine-owned LLM-failure recovery verdict, mirrored
/// across the turn-execution boundary. The agent loop drives
/// `TurnExecutionInput::ClassifyLlmFailureRecovery` and mirrors this verdict
/// emitted by MeerkatMachine's `ClassifyLlmFailureRecovery` classifier: the
/// machine — not the shell `RetryPolicy` — owns whether an LLM failure may
/// `Recover`, is `Exhausted`, or is `Fatal`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LlmFailureRecoveryKind {
    Recover,
    Exhausted,
    Fatal,
}

/// Canonical phases for turn execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnPhase {
    Ready,
    ApplyingPrimitive,
    CallingLlm,
    WaitingForOps,
    DrainingBoundary,
    Extracting,
    ErrorRecovery,
    Cancelling,
    Completed,
    Failed,
    Cancelled,
}

impl TurnPhase {
    pub fn is_extracting(self) -> bool {
        matches!(self, Self::Extracting)
    }
}

impl std::fmt::Display for TurnPhase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = match self {
            Self::Ready => "Ready",
            Self::ApplyingPrimitive => "ApplyingPrimitive",
            Self::CallingLlm => "CallingLlm",
            Self::WaitingForOps => "WaitingForOps",
            Self::DrainingBoundary => "DrainingBoundary",
            Self::Extracting => "Extracting",
            Self::ErrorRecovery => "ErrorRecovery",
            Self::Cancelling => "Cancelling",
            Self::Completed => "Completed",
            Self::Failed => "Failed",
            Self::Cancelled => "Cancelled",
        };
        f.write_str(s)
    }
}

/// What kind of primitive is currently in flight.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnPrimitiveKind {
    None,
    ConversationTurn,
    ImmediateAppend,
}

/// Terminal outcome of a turn.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnTerminalOutcome {
    None,
    Completed,
    Failed,
    Cancelled,
    BudgetExhausted,
    TimeBudgetExceeded,
    StructuredOutputValidationFailed,
}

/// Closed machine-owned classifier for why a turn reached a terminal failure.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnTerminalCauseKind {
    Unknown,
    HookDenied,
    HookFailure,
    LlmFailure,
    ToolFailure,
    StructuredOutputValidationFailed,
    BudgetExhausted,
    TimeBudgetExceeded,
    RetryExhausted,
    TurnLimitReached,
    RuntimeApplyFailure,
    FatalFailure,
}

impl TurnTerminalCauseKind {
    pub fn agent_error_class(self) -> AgentErrorClass {
        match self {
            Self::HookDenied | Self::HookFailure => AgentErrorClass::Hook,
            Self::LlmFailure => AgentErrorClass::Llm,
            Self::ToolFailure => AgentErrorClass::Tool,
            Self::StructuredOutputValidationFailed => AgentErrorClass::StructuredOutput,
            Self::BudgetExhausted | Self::TimeBudgetExceeded => AgentErrorClass::Budget,
            Self::RetryExhausted => AgentErrorClass::Llm,
            Self::TurnLimitReached => AgentErrorClass::MaxTurns,
            Self::RuntimeApplyFailure | Self::Unknown => AgentErrorClass::Internal,
            Self::FatalFailure => AgentErrorClass::Terminal,
        }
    }

    pub fn is_specific_failure_cause(self) -> bool {
        !matches!(self, Self::Unknown)
    }

    pub fn default_message(self, _outcome: TurnTerminalOutcome) -> &'static str {
        match self {
            Self::HookDenied => "hook denied terminal turn",
            Self::HookFailure => "hook failure terminal turn",
            Self::LlmFailure => "LLM failure terminal turn",
            Self::ToolFailure => "tool failure terminal turn",
            Self::StructuredOutputValidationFailed => "structured output validation failed",
            Self::BudgetExhausted => "budget exhausted",
            Self::TimeBudgetExceeded => "time budget exceeded",
            Self::RetryExhausted => "retry exhausted",
            Self::TurnLimitReached => "turn limit reached",
            Self::RuntimeApplyFailure => "runtime apply failure",
            Self::FatalFailure => "fatal turn failure",
            Self::Unknown => "unknown terminal cause",
        }
    }
}

/// Raw failure source fact reported to generated turn authority.
///
/// This is not a terminal cause or grouped terminal class. The variant names
/// mirror the failure source that observed the error; MeerkatMachine owns the
/// mapping from these source facts to terminal outcome/cause and emits the
/// authorized [`TurnTerminalCauseKind`] on `TurnRunFailed`.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnFailureSourceKind {
    Unknown,
    Llm,
    StoreError,
    ToolError,
    McpError,
    SessionNotFound,
    TokenBudgetExceeded,
    TimeBudgetExceeded,
    ToolCallBudgetExceeded,
    MaxTokensReached,
    ContentFiltered,
    MaxTurnsReached,
    Cancelled,
    InvalidStateTransition,
    OperationNotFound,
    DepthLimitExceeded,
    ConcurrencyLimitExceeded,
    ConfigError,
    InvalidToolAccess,
    SkillResolutionFailed,
    InternalError,
    BuildError,
    AuthReauthRequired,
    CallbackPending,
    StructuredOutputValidationFailed,
    InvalidOutputSchema,
    HookDenied,
    HookTimeout,
    HookExecutionFailed,
    HookConfigInvalid,
    TerminalFailure,
    NoPendingBoundary,
    LlmRetryExhausted,
}

impl TurnFailureSourceKind {
    /// Refused operations have no terminal failure source. The caller must
    /// return their feedback through the admitted controller route.
    pub fn from_agent_error(error: &AgentError) -> Result<Self, crate::OperationRefused> {
        if let Some(refusal) = error.operation_refusal() {
            return Err(refusal);
        }
        Ok(match error {
            AgentError::WithSettlementFailures { error, .. } => {
                return Self::from_agent_error(error);
            }
            AgentError::OperationRefused { refusal } => return Err(*refusal),
            AgentError::Llm { .. } => Self::Llm,
            AgentError::StoreError(_) => Self::StoreError,
            AgentError::Tool { .. } => Self::ToolError,
            AgentError::PolicyIndeterminate { .. } => Self::TerminalFailure,
            AgentError::McpError(_) => Self::McpError,
            AgentError::SessionNotFound(_) => Self::SessionNotFound,
            AgentError::TokenBudgetExceeded { .. } => Self::TokenBudgetExceeded,
            AgentError::TimeBudgetExceeded { .. } => Self::TimeBudgetExceeded,
            AgentError::ToolCallBudgetExceeded { .. } => Self::ToolCallBudgetExceeded,
            AgentError::MaxTokensReached { .. } => Self::MaxTokensReached,
            AgentError::ContentFiltered { .. } => Self::ContentFiltered,
            AgentError::MaxTurnsReached { .. } => Self::MaxTurnsReached,
            AgentError::Cancelled | AgentError::RunSuspended { .. } => Self::Cancelled,
            AgentError::InvalidStateTransition { .. } => Self::InvalidStateTransition,
            AgentError::OperationNotFound(_) => Self::OperationNotFound,
            AgentError::DepthLimitExceeded { .. } => Self::DepthLimitExceeded,
            AgentError::ConcurrencyLimitExceeded => Self::ConcurrencyLimitExceeded,
            AgentError::ConfigError(_) => Self::ConfigError,
            AgentError::InvalidToolAccess { .. } => Self::InvalidToolAccess,
            AgentError::SkillResolutionFailed { .. } => Self::SkillResolutionFailed,
            AgentError::InternalError(_) => Self::InternalError,
            // This variant normally bypasses ordinary turn terminalization and
            // becomes CoreExecutor teardown. Keep this total classifier
            // fail-closed if a diagnostic caller asks for a turn source.
            AgentError::StickyModelFallbackAuthorityUnknown { .. }
            | AgentError::SessionDurableProjectionAuthorityUnknown { .. } => Self::InternalError,
            AgentError::BuildError(_)
            | AgentError::SessionIdentityInUse(_)
            | AgentError::DeclaredToolUnknown(_)
            | AgentError::ToolArtifactRefused(_)
            | AgentError::ToolGrantGateRefused(_) => Self::BuildError,
            AgentError::AuthReauthRequired { .. } => Self::AuthReauthRequired,
            AgentError::CallbackPending { .. } | AgentError::CallbackBatchPending { .. } => {
                Self::CallbackPending
            }
            AgentError::StructuredOutputValidationFailed { .. } => {
                Self::StructuredOutputValidationFailed
            }
            AgentError::InvalidOutputSchema(_) => Self::InvalidOutputSchema,
            AgentError::HookDenied { .. } => Self::HookDenied,
            AgentError::HookTimeout { .. } => Self::HookTimeout,
            // Non-PreTool points retain their existing fatal disposition until
            // their operation owners define local recovery. This classifier
            // preserves the hook fault category, not a claim of target entry.
            AgentError::HookExecutionFailed { .. } | AgentError::HookLaunchRefused { .. } => {
                Self::HookExecutionFailed
            }
            AgentError::HookConfigInvalid { .. } => Self::HookConfigInvalid,
            AgentError::TerminalFailure { .. } => Self::TerminalFailure,
            AgentError::NoPendingBoundary => Self::NoPendingBoundary,
            // Capability-unsupported sync; classified like the config-class it
            // was previously represented as (a `ConfigError`).
            // A control-append refusal (never a turn failure) keeps the
            // config class its previous `ConfigError` representation had.
            AgentError::DurableSnapshotSyncUnsupported
            | AgentError::ModelFallbackResumeHeld { .. }
            | AgentError::ControlAppendBlockedByCallbackBatch
            | AgentError::ClientModelChangeRequiresHotSwap { .. }
            | AgentError::InstructionActivation(_)
            | AgentError::StagedPromptDirectedTurnRefused
            // A refused `reasoning_effort` level fails the run as the
            // configuration refusal it is; no provider request was made.
            | AgentError::ReasoningEffortRefused(_) => Self::ConfigError,
        })
    }

    pub fn is_known(self) -> bool {
        !matches!(self, Self::Unknown)
    }
}

/// Failure source accepted by the generated turn authority.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnFailureSource {
    pub source_kind: TurnFailureSourceKind,
    pub message: String,
}

impl TurnFailureSource {
    pub fn new(source_kind: TurnFailureSourceKind, message: impl Into<String>) -> Self {
        Self {
            source_kind,
            message: message.into(),
        }
    }

    pub fn from_agent_error(error: &AgentError) -> Result<Self, crate::OperationRefused> {
        Ok(Self::new(
            TurnFailureSourceKind::from_agent_error(error)?,
            error.to_string(),
        ))
    }

    pub fn llm_retry_exhausted(error: &AgentError) -> Self {
        Self::new(TurnFailureSourceKind::LlmRetryExhausted, error.to_string())
    }
}

/// Typed reason for a turn failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnFailureReason {
    pub class: AgentErrorClass,
    pub cause_kind: TurnTerminalCauseKind,
    pub message: String,
}

impl TurnFailureReason {
    pub fn with_cause(
        cause_kind: TurnTerminalCauseKind,
        class: AgentErrorClass,
        message: impl Into<String>,
    ) -> Self {
        Self {
            class,
            cause_kind,
            message: message.into(),
        }
    }
}

/// Content shape admitted by the turn primitive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ContentShape {
    Conversation,
    Empty,
    ImmediateAppend,
}

impl ContentShape {
    pub const SCHEMA_TYPE_NAME: &'static str = "ContentShape";

    pub const ALL: [Self; 3] = [Self::Conversation, Self::Empty, Self::ImmediateAppend];

    pub const SCHEMA_VARIANTS: [&'static str; 3] = [
        Self::Conversation.schema_variant(),
        Self::Empty.schema_variant(),
        Self::ImmediateAppend.schema_variant(),
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Conversation => "conversation",
            Self::Empty => "empty",
            Self::ImmediateAppend => "immediate_append",
        }
    }

    pub const fn schema_variant(self) -> &'static str {
        match self {
            Self::Conversation => "Conversation",
            Self::Empty => "Empty",
            Self::ImmediateAppend => "ImmediateAppend",
        }
    }

    pub fn from_schema_variant(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|shape| shape.schema_variant() == value)
    }
}

impl std::fmt::Display for ContentShape {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Pre-selected call-timeout source threaded into the MeerkatMachine
/// `ClassifyCallTimeout` classifier (#323).
///
/// Source selection stays shell-side (the agent loop knows which budget fired
/// before awaiting); the machine owns the verdict (retryable call timeout vs
/// terminal turn-budget). Maps 1:1 to the generated `CallTimeoutSource`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallTimeoutSource {
    /// Hard per-call timeout fired (override or profile default).
    CallBudget,
    /// Explicit whole-turn time budget fired.
    TurnBudget,
}

/// Typed inputs describing turn-execution events.
#[derive(Debug, Clone)]
pub enum TurnExecutionInput {
    StartConversationRun {
        run_id: RunId,
        primitive_kind: TurnPrimitiveKind,
        admitted_content_shape: ContentShape,
        vision_enabled: bool,
        image_tool_results_enabled: bool,
        max_extraction_retries: u64,
    },
    StartImmediateAppend {
        run_id: RunId,
    },
    PrimitiveApplied {
        run_id: RunId,
    },
    LlmReturnedToolCalls {
        run_id: RunId,
        tool_count: u32,
    },
    /// A dispatched tool requires an externally supplied callback result.
    ///
    /// The current core turn has durably reached a continuation boundary, so
    /// generated turn authority must close it before the public
    /// `CallbackPending` terminal is returned to the runtime.
    CallbackPending {
        run_id: RunId,
    },
    LlmReturnedTerminal {
        run_id: RunId,
    },
    RegisterPendingOps {
        run_id: RunId,
        op_refs: Vec<AsyncOpRef>,
        barrier_operation_ids: Vec<OperationId>,
        has_barrier_ops: bool,
    },
    ToolCallsResolved {
        run_id: RunId,
    },
    OpsBarrierSatisfied {
        run_id: RunId,
        operation_ids: Vec<OperationId>,
    },
    BoundaryContinue {
        run_id: RunId,
    },
    BoundaryComplete {
        run_id: RunId,
    },
    RecoverableFailure {
        run_id: RunId,
        retry: LlmRetrySchedule,
    },
    FatalFailure {
        run_id: RunId,
        failure: TurnFailureSource,
    },
    RetryRequested {
        run_id: RunId,
        retry_attempt: u32,
    },
    /// P0 Dogma Invariant 1: drive MeerkatMachine's LLM-failure recovery
    /// classifier. The agent loop extracts the typed `failure_kind` (absent
    /// when the `AgentError` yields no recoverable kind) and the one-based
    /// `retry_attempt` / `max_retries`, then mirrors the emitted
    /// `LlmFailureRecoveryClassified` verdict. Pure classification — no turn
    /// state mutation.
    ClassifyLlmFailureRecovery {
        failure_kind: Option<LlmRetryFailureKind>,
        retry_attempt: u32,
        max_retries: u32,
    },
    /// #128: drive MeerkatMachine's empty-assistant-output classifier. The
    /// agent loop computes `has_visible_or_actionable` (this turn's assistant
    /// message OR any prior visible/actionable output in the run) and mirrors
    /// the emitted `AssistantOutputClassified.empty_response_terminal` verdict
    /// into the existing `llm_empty_response` terminal path. Pure
    /// classification — no turn state mutation.
    ClassifyAssistantOutput {
        has_visible_or_actionable: bool,
    },
    /// #323: drive MeerkatMachine's call-timeout classifier. Source selection
    /// stays shell-side; the machine owns the verdict (retryable call timeout
    /// vs terminal turn-budget). The loop mirrors the emitted
    /// `CallTimeoutClassified.verdict`. Pure classification — no turn state
    /// mutation.
    ClassifyCallTimeout {
        source: CallTimeoutSource,
        timeout_ms: u64,
    },
    CancelNow {
        run_id: RunId,
    },
    CancelAfterBoundary {
        run_id: RunId,
    },
    CancellationObserved {
        run_id: RunId,
    },
    AcknowledgeTerminal {
        run_id: RunId,
    },
    TurnLimitReached {
        run_id: RunId,
        turn_count: u64,
        max_turns: u64,
    },
    BudgetExhausted {
        run_id: RunId,
    },
    TimeBudgetExceeded {
        run_id: RunId,
    },
    BudgetLimitExceeded {
        run_id: RunId,
        exceeded: BudgetExceeded,
    },
    EnterExtraction {
        run_id: RunId,
        max_retries: u32,
    },
    ExtractionValidationPassed {
        run_id: RunId,
    },
    ExtractionValidationFailed {
        run_id: RunId,
        error: String,
    },
    ExtractionFailed {
        run_id: RunId,
        error: String,
    },
    ExtractionStart {
        run_id: RunId,
    },
    ForceCancelNoRun,
    /// The agent declared that it takes no action. The machine records the
    /// reason on the open turn while the declaring tool batch is in flight,
    /// refuses to continue the turn past its next boundary, and keeps the
    /// reason beside the completed terminal.
    DeclareNoAction {
        run_id: RunId,
        reason: crate::no_action::KnownNoActionReason,
    },
    /// The run is resumed after a restart, and the round it committed last
    /// carried the agent's declaration of no action. The machine records the
    /// reason again and takes the turn from its model boundary to its turn
    /// boundary, without a model request; only the completed boundary leads
    /// on from there.
    ResumeDeclaredNoAction {
        run_id: RunId,
        reason: crate::no_action::KnownNoActionReason,
    },
}

/// Side effects emitted by turn transitions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnExecutionEffect {
    RunStarted {
        run_id: RunId,
    },
    BoundaryApplied {
        run_id: RunId,
        boundary_sequence: u64,
    },
    RunCompleted {
        run_id: RunId,
    },
    RunFailed {
        run_id: RunId,
        reason: TurnFailureReason,
    },
    RunCancelled {
        run_id: RunId,
    },
    CheckCompaction,
    /// P0 Dogma Invariant 1: machine-owned LLM-failure recovery verdict. The
    /// agent loop mirrors this verdict instead of deciding fatal/exhaustion
    /// itself.
    LlmFailureRecoveryClassified {
        recovery: LlmFailureRecoveryKind,
    },
    /// #128: machine-owned empty-assistant-output verdict. The agent loop
    /// mirrors `empty_response_terminal` into the existing `llm_empty_response`
    /// terminal path instead of branching locally.
    AssistantOutputClassified {
        empty_response_terminal: bool,
    },
    /// #323: machine-owned call-timeout verdict. The agent loop routes a
    /// `RetryableCallTimeout` into the existing CallTimeout retry path and a
    /// `TerminalTurnBudget` into the existing budget-exceeded terminal.
    CallTimeoutClassified {
        verdict: CallTimeoutVerdict,
        timeout_ms: u64,
    },
}

/// Machine-owned call-timeout verdict (#323). Mirror of the generated
/// `CallTimeoutVerdict`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallTimeoutVerdict {
    /// Per-call timeout — retryable as `LlmFailureReason::CallTimeout`.
    RetryableCallTimeout,
    /// Whole-turn time budget exhausted — terminal.
    TerminalTurnBudget,
}

/// Successful transition outcome for turn execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnExecutionTransition {
    pub prev_phase: TurnPhase,
    pub next_phase: TurnPhase,
    pub effects: Vec<TurnExecutionEffect>,
}

pub fn terminal_outcome_for_budget_exceeded(exceeded: BudgetExceeded) -> TurnTerminalOutcome {
    match exceeded.dimension {
        BudgetDimension::Time => TurnTerminalOutcome::TimeBudgetExceeded,
        BudgetDimension::Tokens | BudgetDimension::ToolCalls => {
            TurnTerminalOutcome::BudgetExhausted
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exceeded(dimension: BudgetDimension) -> BudgetExceeded {
        BudgetExceeded {
            dimension,
            used: 1,
            limit: 1,
        }
    }

    #[test]
    fn budget_terminal_classification_is_turn_authority_owned() {
        assert_eq!(
            terminal_outcome_for_budget_exceeded(exceeded(BudgetDimension::Tokens)),
            TurnTerminalOutcome::BudgetExhausted
        );
        assert_eq!(
            terminal_outcome_for_budget_exceeded(exceeded(BudgetDimension::ToolCalls)),
            TurnTerminalOutcome::BudgetExhausted
        );
        assert_eq!(
            terminal_outcome_for_budget_exceeded(exceeded(BudgetDimension::Time)),
            TurnTerminalOutcome::TimeBudgetExceeded
        );
    }

    #[test]
    fn budget_success_classification_requires_matching_machine_cause() {
        use crate::generated::terminal_surface_mapping::{SurfaceResultClass, classify_terminal};

        assert_eq!(
            classify_terminal(
                &TurnTerminalOutcome::BudgetExhausted,
                Some(TurnTerminalCauseKind::BudgetExhausted),
            ),
            SurfaceResultClass::Success
        );
        assert_eq!(
            classify_terminal(&TurnTerminalOutcome::BudgetExhausted, None),
            SurfaceResultClass::HardFailure
        );
        assert_eq!(
            classify_terminal(
                &TurnTerminalOutcome::BudgetExhausted,
                Some(TurnTerminalCauseKind::Unknown),
            ),
            SurfaceResultClass::HardFailure
        );
        assert_eq!(
            classify_terminal(
                &TurnTerminalOutcome::BudgetExhausted,
                Some(TurnTerminalCauseKind::RetryExhausted),
            ),
            SurfaceResultClass::HardFailure
        );
    }

    #[test]
    fn content_shape_is_closed_contract_with_stable_wire_labels() {
        let shapes = [
            (ContentShape::Conversation, "conversation"),
            (ContentShape::Empty, "empty"),
            (ContentShape::ImmediateAppend, "immediate_append"),
        ];

        for (shape, label) in shapes {
            assert_eq!(shape.as_str(), label);
            assert_eq!(shape.to_string(), label);
            assert_eq!(
                ContentShape::from_schema_variant(shape.schema_variant()),
                Some(shape)
            );
        }

        assert_eq!(
            ContentShape::SCHEMA_VARIANTS,
            ["Conversation", "Empty", "ImmediateAppend"]
        );
    }

    #[test]
    fn terminal_failure_source_ignores_display_message() {
        let first = TurnFailureSource::new(TurnFailureSourceKind::HookDenied, "display one");
        let second = TurnFailureSource::new(TurnFailureSourceKind::HookDenied, "display two");

        assert_eq!(first.source_kind, TurnFailureSourceKind::HookDenied);
        assert_eq!(second.source_kind, TurnFailureSourceKind::HookDenied);
        assert_ne!(first.message, second.message);
    }

    #[test]
    fn retry_exhaustion_source_is_not_llm_display() {
        let error = AgentError::llm(
            "mock",
            crate::error::LlmFailureReason::RateLimited { retry_after: None },
            "display text changed",
        );

        let failure = TurnFailureSource::llm_retry_exhausted(&error);

        assert_eq!(
            failure.source_kind,
            TurnFailureSourceKind::LlmRetryExhausted
        );
        assert_ne!(failure.source_kind, TurnFailureSourceKind::Llm);
        assert_eq!(failure.message, error.to_string());
    }

    #[test]
    fn durable_projection_authority_unknown_is_not_a_retryable_turn_source() {
        let error = AgentError::session_durable_projection_authority_unknown(
            "paired session projections diverged",
        );

        assert_eq!(
            TurnFailureSourceKind::from_agent_error(&error),
            Ok(TurnFailureSourceKind::InternalError)
        );
    }

    #[test]
    fn operation_refusal_cannot_become_a_terminal_failure_source() {
        let refusal = crate::OperationRefused::new(crate::OperationRefusalKind::Denied);
        let error = AgentError::OperationRefused { refusal };
        assert_eq!(
            TurnFailureSourceKind::from_agent_error(&error),
            Err(refusal)
        );
        assert_eq!(TurnFailureSource::from_agent_error(&error), Err(refusal));
        assert!(crate::retry::LlmRetryFailure::from_agent_error(&error).is_none());
        assert!(crate::model_fallback::model_fallback_trigger(&error).is_none());
    }

    #[test]
    fn projected_refusal_cannot_claim_provider_retryability_or_terminality() {
        use crate::error::{LlmFailureReason, LlmProviderError, LlmProviderErrorKind};
        for (details, expected) in [
            (
                serde_json::json!({"kind": "denied"}),
                crate::OperationRefusalKind::Denied,
            ),
            (
                serde_json::json!({}),
                crate::OperationRefusalKind::MalformedFacts,
            ),
        ] {
            let error = AgentError::llm(
                "adapter",
                LlmFailureReason::ProviderError(LlmProviderError::retryable(
                    LlmProviderErrorKind::OperationRefused,
                    details,
                )),
                "private provider diagnostic",
            );
            let refusal = crate::OperationRefused::new(expected);
            assert_eq!(
                TurnFailureSourceKind::from_agent_error(&error),
                Err(refusal)
            );
            assert_eq!(TurnFailureSource::from_agent_error(&error), Err(refusal));
            assert!(crate::retry::LlmRetryFailure::from_agent_error(&error).is_none());
            assert!(crate::model_fallback::model_fallback_trigger(&error).is_none());
        }
    }
}
