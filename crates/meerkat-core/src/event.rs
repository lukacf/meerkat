//! Agent events for streaming output
//!
//! These events form the streaming API for consumers.

use crate::error::{
    AgentError, LlmFailureReason, LlmProviderError, LlmProviderErrorKind,
    LlmProviderErrorRetryability,
};
use crate::hooks::{HookFailureReason, HookId, HookPoint, HookReasonCode};
use crate::interaction::InteractionId;
use crate::ops_lifecycle::OperationTerminalOutcome;
use crate::retry::LlmRetrySchedule;
use crate::session::{TranscriptRewriteAuditReceiptBatch, TranscriptRewriteRecord};
use crate::skills::{CapabilityId, SkillError, SkillKey};
use crate::time_compat::SystemTime;
use crate::turn_execution_authority::{TurnTerminalCauseKind, TurnTerminalOutcome};
use crate::types::{
    ContentBlock, CumulativeUsage, RunInput, ServerToolKind, SessionId, StopReason,
};
use serde::de::{self, DeserializeOwned};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use serde_json::value::RawValue;
use std::cmp::Ordering;
use std::fmt;

/// Canonical typed source identity for streamed agent events.
///
/// Callers that need source semantics read this typed identity; there is no
/// string projection of the source on the envelope.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EventSourceIdentity {
    Session { session_id: SessionId },
    Runtime { runtime_id: String },
    Interaction { interaction_id: InteractionId },
    Callback,
    External { source_id: String },
}

impl EventSourceIdentity {
    #[must_use]
    pub fn session(session_id: SessionId) -> Self {
        Self::Session { session_id }
    }

    #[must_use]
    pub fn runtime(runtime_id: impl Into<String>) -> Self {
        Self::Runtime {
            runtime_id: runtime_id.into(),
        }
    }

    #[must_use]
    pub fn interaction(interaction_id: InteractionId) -> Self {
        Self::Interaction { interaction_id }
    }

    #[must_use]
    pub fn callback() -> Self {
        Self::Callback
    }

    #[must_use]
    pub fn external(source_id: impl Into<String>) -> Self {
        Self::External {
            source_id: source_id.into(),
        }
    }

    #[must_use]
    pub fn session_id(&self) -> Option<&SessionId> {
        match self {
            Self::Session { session_id } => Some(session_id),
            Self::Runtime { .. }
            | Self::Interaction { .. }
            | Self::Callback
            | Self::External { .. } => None,
        }
    }

    fn canonical_sort_key(&self) -> String {
        match self {
            Self::Session { session_id } => format!("session:{session_id}"),
            Self::Runtime { runtime_id } => format!("runtime:{runtime_id}"),
            Self::Interaction { interaction_id } => format!("interaction:{interaction_id}"),
            Self::Callback => "callback".to_string(),
            Self::External { source_id } => format!("external:{source_id}"),
        }
    }
}

/// Canonical event envelope for stream transport and ordering.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventEnvelope<T> {
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub event_id: uuid::Uuid,
    pub source: EventSourceIdentity,
    pub seq: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mob_id: Option<String>,
    pub timestamp_ms: u64,
    pub payload: T,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentErrorClass {
    Llm,
    OperationRefused,
    Store,
    Tool,
    PolicyIndeterminate,
    Mcp,
    SessionNotFound,
    Budget,
    MaxTokens,
    ContentFiltered,
    MaxTurns,
    Cancelled,
    InvalidState,
    OperationNotFound,
    DepthLimit,
    ConcurrencyLimit,
    Config,
    Internal,
    Build,
    Auth,
    CallbackPending,
    Skill,
    StructuredOutput,
    InvalidOutputSchema,
    Hook,
    Terminal,
    NoPendingBoundary,
}

/// Typed cause of a committed live channel close.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum LiveChannelCloseReason {
    /// A caller asked to close the channel (`live/close`, a member host
    /// close, or the client's own close request on the channel transport).
    ClientRequested,
    /// The client's transport went away (socket or peer connection lost).
    ClientDisconnected,
    /// The provider ended the session.
    ProviderClosed,
    /// A terminal adapter, provider or transport protocol error (including a
    /// configuration the provider rejected).
    Error,
    /// The channel's first assistant output had a non-empty transcript but
    /// the client decoded no audible audio for it.
    MediaFault,
    /// The runtime retired the channel for a replacement (context or result
    /// recovery reopens the session on a fresh channel).
    Replaced,
    /// The channel's open was abandoned before it activated.
    OpenAbandoned,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackgroundJobTerminalStatus {
    Completed,
    Failed,
    Aborted,
    Cancelled,
    Retired,
    Terminated,
}

impl BackgroundJobTerminalStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Aborted => "aborted",
            Self::Cancelled => "cancelled",
            Self::Retired => "retired",
            Self::Terminated => "terminated",
        }
    }

    pub fn from_terminal_outcome(outcome: &OperationTerminalOutcome) -> Self {
        match outcome {
            OperationTerminalOutcome::Completed(_) => Self::Completed,
            OperationTerminalOutcome::Failed { .. } => Self::Failed,
            OperationTerminalOutcome::Aborted { .. } => Self::Aborted,
            OperationTerminalOutcome::Cancelled { .. } => Self::Cancelled,
            OperationTerminalOutcome::Retired => Self::Retired,
            OperationTerminalOutcome::Terminated { .. } => Self::Terminated,
        }
    }
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(transparent)]
pub struct ToolCallArguments(
    #[cfg_attr(
        feature = "schema",
        schemars(with = "std::collections::BTreeMap<String, serde_json::Value>")
    )]
    Value,
);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolCallArgumentsError {
    message: String,
}

impl ToolCallArgumentsError {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for ToolCallArgumentsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.message.fmt(f)
    }
}

impl std::error::Error for ToolCallArgumentsError {}

impl ToolCallArguments {
    /// The canonical empty argument object (`{}`).
    pub fn empty() -> Self {
        Self(Value::Object(serde_json::Map::new()))
    }

    pub fn from_value(value: Value) -> Result<Self, ToolCallArgumentsError> {
        if value.is_object() {
            Ok(Self(value))
        } else {
            Err(ToolCallArgumentsError::new(format!(
                "tool call arguments must be a JSON object, got {}",
                value_kind(&value)
            )))
        }
    }

    pub fn from_raw_json(raw: &RawValue) -> Result<Self, ToolCallArgumentsError> {
        let value = serde_json::from_str(raw.get()).map_err(|error| {
            ToolCallArgumentsError::new(format!("tool call arguments must be valid JSON: {error}"))
        })?;
        Self::from_value(value)
    }

    pub fn as_value(&self) -> &Value {
        &self.0
    }

    pub fn into_value(self) -> Value {
        self.0
    }
}

impl<'de> Deserialize<'de> for ToolCallArguments {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        Self::from_value(Value::deserialize(deserializer)?).map_err(de::Error::custom)
    }
}

impl TryFrom<Value> for ToolCallArguments {
    type Error = ToolCallArgumentsError;

    fn try_from(value: Value) -> Result<Self, Self::Error> {
        Self::from_value(value)
    }
}

fn value_kind(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reason_type", rename_all = "snake_case")]
pub enum AgentErrorReason {
    LlmRateLimited {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        retry_after_ms: Option<u64>,
    },
    LlmContextExceeded {
        /// The context limit the failure reported, in tokens: the model's
        /// window or input ceiling, or 0 when a provider error named none.
        max: u32,
        /// The token count the failure reported. A refusal before dispatch
        /// reports the request's estimate, above `max`. After dispatch it is
        /// the provider's count and can be at or below `max`: a response the
        /// provider stopped because the window filled reports the call's own
        /// tokens. Do not compute an overflow from `max` and `requested`.
        requested: u32,
    },
    LlmAuthError,
    LlmInvalidModel {
        model: String,
    },
    LlmProviderError {
        provider_error_kind: LlmProviderErrorKind,
        provider_error_retryability: LlmProviderErrorRetryability,
        provider_error: Value,
    },
    LlmNetworkTimeout {
        duration_ms: u64,
    },
    LlmCallTimeout {
        duration_ms: u64,
    },
    HookDenied {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hook_id: Option<HookId>,
        point: HookPoint,
        reason_code: HookReasonCode,
    },
    HookTimeout {
        hook_id: HookId,
        timeout_ms: u64,
    },
    HookExecutionFailed {
        hook_id: HookId,
        reason: String,
    },
    HookConfigInvalid {
        reason: String,
    },
    StructuredOutputValidationFailed {
        attempts: u32,
        reason: String,
    },
    InvalidOutputSchema {
        reason: String,
    },
    AuthReauthRequired {
        binding_key: String,
        message: String,
    },
    CallbackPending {
        /// Empty on pre-durable-callback (v0.8.7) event-log lines, which
        /// predate the field; live producers always populate it.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        tool_use_id: String,
        tool_name: String,
        args: Value,
    },
    TurnTerminalCause {
        outcome: TurnTerminalOutcome,
        cause_kind: TurnTerminalCauseKind,
    },
    ModelFallbackResumeHeld {
        provider: crate::Provider,
        model: String,
        reason: crate::model_fallback::ModelFallbackSkipReason,
    },
    HookLaunchRefused {
        hook_id: HookId,
        reason: HookFailureReason,
    },
    /// The provider refused or filtered the response: every
    /// [`AgentError::ContentFiltered`] failure, with the provider's own
    /// account when it gave one.
    ContentFiltered {
        /// Which refusing stop the provider ended the response with.
        stop: crate::types::ContentFilteredStop,
        /// The provider's tagged evidence, absent when it sent none. An
        /// unknown provider or a malformed detail decodes as absent.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::types::deserialize_lenient_provider_stop_detail"
        )]
        detail: Option<crate::types::ProviderStopDetail>,
    },
    /// The session's build refused its scoped tool grant gate
    /// ([`AgentError::ToolGrantGateRefused`]): no grant could honour it. A
    /// turn whose build was refused carries it, so a surface answers the
    /// turn with the refusal it answers the session error with.
    ToolGrantGateRefused {
        refusal: crate::tool_grant::GrantGateRefusal,
    },
    // The requested `reasoning_effort` level was refused for the model and
    // route (`AgentError::ReasoningEffortRefused`): at a build, at a
    // reconfiguration or before a provider request. A turn that failed for
    // it carries the refusal, so a surface answers the turn with the
    // refusal it answers the session error with. Boxed to keep the reason,
    // and every error that carries one, small; the wire form is the
    // refusal's own.
    ReasoningEffortRefused {
        refusal: Box<crate::ReasoningEffortRefusal>,
    },
}

impl AgentErrorReason {
    fn from_llm_reason(reason: &LlmFailureReason) -> Self {
        match reason {
            LlmFailureReason::RateLimited { retry_after } => Self::LlmRateLimited {
                retry_after_ms: retry_after
                    .as_ref()
                    .map(|duration| duration.as_millis() as u64),
            },
            LlmFailureReason::ContextExceeded { max, requested } => Self::LlmContextExceeded {
                max: *max,
                requested: *requested,
            },
            LlmFailureReason::AuthError => Self::LlmAuthError,
            LlmFailureReason::InvalidModel(model) => Self::LlmInvalidModel {
                model: model.clone(),
            },
            LlmFailureReason::ProviderError(provider_error) => Self::LlmProviderError {
                provider_error_kind: provider_error.kind,
                provider_error_retryability: if provider_error.is_retryable() {
                    LlmProviderErrorRetryability::Retryable
                } else {
                    LlmProviderErrorRetryability::NonRetryable
                },
                provider_error: provider_error.details.clone(),
            },
            LlmFailureReason::NetworkTimeout { duration_ms } => Self::LlmNetworkTimeout {
                duration_ms: *duration_ms,
            },
            LlmFailureReason::CallTimeout { duration_ms } => Self::LlmCallTimeout {
                duration_ms: *duration_ms,
            },
            // Wire projection reuses the call-timeout reason: both are
            // agent-loop-owned deadlines on one provider call. A dedicated
            // `llm_stream_stalled` wire variant requires schema/SDK regen.
            LlmFailureReason::StreamStalled { inactivity_ms } => Self::LlmCallTimeout {
                duration_ms: *inactivity_ms,
            },
        }
    }

    pub fn from_agent_error(error: &AgentError) -> Option<Self> {
        match error.primary_error() {
            AgentError::HookLaunchRefused { hook_id, reason } => Some(Self::HookLaunchRefused {
                hook_id: hook_id.clone(),
                reason: reason.clone(),
            }),
            AgentError::ModelFallbackResumeHeld { target } => Some(Self::ModelFallbackResumeHeld {
                provider: target.identity.provider,
                model: target.identity.model.clone(),
                reason: target.reason,
            }),
            AgentError::Llm { reason, .. } => Some(Self::from_llm_reason(reason)),
            AgentError::HookDenied {
                hook_id,
                point,
                reason_code,
                ..
            } => Some(Self::HookDenied {
                hook_id: Some(hook_id.clone()),
                point: *point,
                reason_code: *reason_code,
            }),
            AgentError::HookTimeout {
                hook_id,
                timeout_ms,
            } => Some(Self::HookTimeout {
                hook_id: hook_id.clone(),
                timeout_ms: *timeout_ms,
            }),
            AgentError::HookExecutionFailed { hook_id, reason } => {
                Some(Self::HookExecutionFailed {
                    hook_id: hook_id.clone(),
                    reason: reason.clone(),
                })
            }
            AgentError::HookConfigInvalid { reason } => Some(Self::HookConfigInvalid {
                reason: reason.clone(),
            }),
            AgentError::StructuredOutputValidationFailed {
                attempts, reason, ..
            } => Some(Self::StructuredOutputValidationFailed {
                attempts: *attempts,
                reason: reason.clone(),
            }),
            AgentError::InvalidOutputSchema(reason) => Some(Self::InvalidOutputSchema {
                reason: reason.clone(),
            }),
            AgentError::AuthReauthRequired {
                binding_key,
                message,
            } => Some(Self::AuthReauthRequired {
                binding_key: binding_key.clone(),
                message: message.clone(),
            }),
            AgentError::CallbackPending {
                tool_use_id,
                tool_name,
                args,
                ..
            } => Some(Self::CallbackPending {
                tool_use_id: tool_use_id.clone(),
                tool_name: tool_name.clone(),
                args: args.clone(),
            }),
            AgentError::TerminalFailure {
                outcome,
                cause_kind,
                ..
            } => cause_kind
                .is_specific_failure_cause()
                .then_some(Self::TurnTerminalCause {
                    outcome: *outcome,
                    cause_kind: *cause_kind,
                }),
            AgentError::ContentFiltered { stop, detail, .. } => Some(Self::ContentFiltered {
                stop: *stop,
                detail: detail.as_deref().cloned(),
            }),
            AgentError::ToolGrantGateRefused(refusal) => Some(Self::ToolGrantGateRefused {
                refusal: (**refusal).clone(),
            }),
            AgentError::ReasoningEffortRefused(refusal) => Some(Self::ReasoningEffortRefused {
                refusal: refusal.clone(),
            }),
            _ => None,
        }
    }
}

impl From<&AgentError> for AgentErrorClass {
    fn from(error: &AgentError) -> Self {
        match error {
            AgentError::WithSettlementFailures { error, .. }
            | AgentError::EmptyProviderResponse { error } => Self::from(error.primary_error()),
            AgentError::Llm { .. } => Self::Llm,
            AgentError::OperationRefused { .. } => Self::OperationRefused,
            AgentError::StoreError(_) => Self::Store,
            AgentError::Tool { .. } => Self::Tool,
            AgentError::PolicyIndeterminate { .. } => Self::PolicyIndeterminate,
            AgentError::McpError(_) => Self::Mcp,
            AgentError::SessionNotFound(_) => Self::SessionNotFound,
            AgentError::TokenBudgetExceeded { .. }
            | AgentError::TimeBudgetExceeded { .. }
            | AgentError::ToolCallBudgetExceeded { .. } => Self::Budget,
            AgentError::MaxTokensReached { .. } => Self::MaxTokens,
            AgentError::ContentFiltered { .. } => Self::ContentFiltered,
            AgentError::MaxTurnsReached { .. } => Self::MaxTurns,
            // A suspended run publishes no terminal; a caller that reports
            // the error anyway sees the class of a stopped run.
            AgentError::Cancelled | AgentError::RunSuspended { .. } => Self::Cancelled,
            AgentError::InvalidStateTransition { .. } => Self::InvalidState,
            AgentError::OperationNotFound(_) => Self::OperationNotFound,
            AgentError::DepthLimitExceeded { .. } => Self::DepthLimit,
            AgentError::ConcurrencyLimitExceeded => Self::ConcurrencyLimit,
            AgentError::ConfigError(_) => Self::Config,
            AgentError::InvalidToolAccess { .. } => Self::Tool,
            AgentError::SkillResolutionFailed { .. } => Self::Skill,
            AgentError::InternalError(_) => Self::Internal,
            // The typed variant is preserved through SessionError/CoreExecutor
            // for teardown. Generic event taxonomies have no teardown class,
            // so they must treat an unprovable authority outcome as internal
            // rather than misclassifying it as a provider/config failure.
            AgentError::StickyModelFallbackAuthorityUnknown { .. }
            | AgentError::SessionDurableProjectionAuthorityUnknown { .. } => Self::Internal,
            AgentError::BuildError(_)
            | AgentError::SessionIdentityInUse(_)
            | AgentError::DeclaredToolUnknown(_)
            | AgentError::ToolArtifactRefused(_)
            | AgentError::ToolGrantGateRefused(_) => Self::Build,
            AgentError::AuthReauthRequired { .. } => Self::Auth,
            AgentError::CallbackPending { .. } | AgentError::CallbackBatchPending { .. } => {
                Self::CallbackPending
            }
            AgentError::StructuredOutputValidationFailed { .. } => Self::StructuredOutput,
            AgentError::InvalidOutputSchema(_) => Self::InvalidOutputSchema,
            AgentError::HookDenied { .. }
            | AgentError::HookTimeout { .. }
            | AgentError::HookExecutionFailed { .. }
            | AgentError::HookConfigInvalid { .. }
            | AgentError::HookLaunchRefused { .. } => Self::Hook,
            AgentError::TerminalFailure { cause_kind, .. } => {
                if cause_kind.is_specific_failure_cause() {
                    cause_kind.agent_error_class()
                } else {
                    Self::Internal
                }
            }
            AgentError::NoPendingBoundary => Self::NoPendingBoundary,
            // Capability-unsupported sync; classified like the config-class it
            // was previously represented as (a `ConfigError`).
            AgentError::DurableSnapshotSyncUnsupported
            | AgentError::ModelFallbackResumeHeld { .. }
            | AgentError::ControlAppendBlockedByCallbackBatch
            | AgentError::ClientModelChangeRequiresHotSwap { .. }
            // A turn refused by instruction activation history keeps the
            // config class of its previous `ConfigError` representation.
            | AgentError::InstructionActivation(_)
            // A directed turn refused while a staged prompt is pending is a
            // precondition refusal of the same class.
            | AgentError::StagedPromptDirectedTurnRefused
            // A refused `reasoning_effort` level is the request's own
            // configuration, refused before any provider request.
            | AgentError::ReasoningEffortRefused(_) => Self::Config,
        }
    }
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentErrorReport {
    pub class: AgentErrorClass,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<AgentErrorReason>,
    pub message: String,
}

impl AgentErrorReport {
    pub fn from_agent_error(error: &AgentError) -> Self {
        Self {
            class: AgentErrorClass::from(error),
            reason: AgentErrorReason::from_agent_error(error),
            message: error.to_string(),
        }
    }
}

/// Stable machine-readable metadata for a turn failure.
///
/// Human-readable diagnostics remain in `detail`; consumers should key
/// behavior off `kind`/`terminal` instead of parsing display strings.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnErrorMetadata {
    /// Closed failure classifier, serialized as `llm_failure`,
    /// `runtime_apply_failure`, etc.
    pub kind: TurnTerminalCauseKind,
    /// Whether this error terminated the turn/runtime boundary.
    #[serde(default)]
    pub terminal: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<TurnTerminalOutcome>,
    /// Original operator-facing diagnostic text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retryable: Option<bool>,
    /// Exact typed failure reason retained from the terminal producer.
    /// Health and recovery projections consume this instead of parsing
    /// `detail` or re-observing an ephemeral actor failure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<AgentErrorReason>,
}

impl TurnErrorMetadata {
    /// The last provider attempt's known cause, when the producer recorded
    /// one. A cut stream and an older record without a code do not report
    /// [`crate::error::LlmProviderErrorCause::EmptyProviderResponse`].
    pub fn provider_error_cause(&self) -> Option<crate::error::LlmProviderErrorCause> {
        let AgentErrorReason::LlmProviderError {
            provider_error_kind,
            provider_error,
            ..
        } = self.reason.as_ref()?
        else {
            return None;
        };
        crate::error::LlmProviderErrorCause::from_details(*provider_error_kind, provider_error)
    }

    pub fn terminal(
        kind: TurnTerminalCauseKind,
        outcome: TurnTerminalOutcome,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            kind,
            terminal: true,
            outcome: Some(outcome),
            detail: Some(detail.into()),
            provider: None,
            model: None,
            retryable: None,
            reason: None,
        }
    }

    pub fn runtime_apply_failure(detail: impl Into<String>) -> Self {
        Self::terminal(
            TurnTerminalCauseKind::RuntimeApplyFailure,
            TurnTerminalOutcome::Failed,
            detail,
        )
    }

    pub fn from_agent_error(error: &AgentError) -> Option<Self> {
        match error.primary_error() {
            AgentError::Llm {
                provider,
                reason,
                message,
            } => {
                let mut metadata = Self::terminal(
                    TurnTerminalCauseKind::LlmFailure,
                    TurnTerminalOutcome::Failed,
                    message.clone(),
                );
                metadata.provider = Some((*provider).to_string());
                metadata.retryable = Some(error.is_recoverable());
                metadata.reason = Some(AgentErrorReason::from_llm_reason(reason));
                if let LlmFailureReason::InvalidModel(model) = reason {
                    metadata.model = Some(model.clone());
                }
                Some(metadata)
            }
            AgentError::TerminalFailure {
                outcome,
                cause_kind,
                message,
            } if cause_kind.is_specific_failure_cause() => {
                Some(Self::terminal(*cause_kind, *outcome, message.clone()))
            }
            _ => None,
        }
    }

    /// The diagnostic facts of a turn whose LLM failure outlasted the retry
    /// budget: the `retry_exhausted` cause with the provider and the typed
    /// reason of `error`, the failure that ended the retries, in the fields
    /// [`Self::from_agent_error`] fills for a failure that is not retried.
    ///
    /// `retryable` is `true`: it names the class of the failure, one the
    /// retry policy retries, which can succeed on a later attempt. It does
    /// not say that this failure will. It is advice for the caller; nothing
    /// in the agent loop reads it, and the retries a run makes are decided
    /// before this is built.
    ///
    /// `None` unless `error` is an LLM failure of a retried class
    /// ([`crate::retry::LlmRetryFailure::from_agent_error`]). The kind is
    /// always `retry_exhausted`: the terminal witness publishes these facts
    /// only beside a generated terminal of that cause.
    pub(crate) fn retry_exhausted_from_llm_error(error: &AgentError) -> Option<Self> {
        crate::retry::LlmRetryFailure::from_agent_error(error)?;
        let AgentError::Llm {
            provider,
            reason,
            message,
        } = error.primary_error()
        else {
            return None;
        };
        let mut metadata = Self::terminal(
            TurnTerminalCauseKind::RetryExhausted,
            TurnTerminalOutcome::Failed,
            message.clone(),
        );
        metadata.provider = Some((*provider).to_string());
        metadata.retryable = Some(true);
        metadata.reason = Some(AgentErrorReason::from_llm_reason(reason));
        Some(metadata)
    }

    pub fn from_agent_error_report(
        report: &AgentErrorReport,
        detail: impl Into<String>,
    ) -> Option<Self> {
        let detail = detail.into();
        match &report.reason {
            Some(AgentErrorReason::TurnTerminalCause {
                outcome,
                cause_kind,
            }) => Some(Self::terminal(*cause_kind, *outcome, detail)),
            Some(reason) if report.class == AgentErrorClass::Llm => {
                let mut metadata = Self::terminal(
                    TurnTerminalCauseKind::LlmFailure,
                    TurnTerminalOutcome::Failed,
                    detail,
                );
                let mut reason = reason.clone();
                match &mut reason {
                    AgentErrorReason::LlmRateLimited { .. }
                    | AgentErrorReason::LlmNetworkTimeout { .. }
                    | AgentErrorReason::LlmCallTimeout { .. } => {
                        metadata.retryable = Some(true);
                    }
                    AgentErrorReason::LlmProviderError {
                        provider_error_kind,
                        provider_error_retryability,
                        ..
                    } => {
                        // Apply the same classifier as live retry decisions, including
                        // when a decoded report contains contradictory retry metadata.
                        let retryable = LlmProviderError::new(
                            *provider_error_kind,
                            *provider_error_retryability,
                            Value::Null,
                        )
                        .is_retryable();
                        *provider_error_retryability = if retryable {
                            LlmProviderErrorRetryability::Retryable
                        } else {
                            LlmProviderErrorRetryability::NonRetryable
                        };
                        metadata.retryable = Some(retryable);
                    }
                    AgentErrorReason::LlmContextExceeded { .. }
                    | AgentErrorReason::LlmAuthError => {
                        metadata.retryable = Some(false);
                    }
                    AgentErrorReason::LlmInvalidModel { model } => {
                        metadata.retryable = Some(false);
                        metadata.model = Some(model.clone());
                    }
                    _ => {}
                }
                metadata.reason = Some(reason);
                Some(metadata)
            }
            _ => None,
        }
    }
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "reason_type", rename_all = "snake_case")]
pub enum SkillResolutionFailureReason {
    NotFound {
        key: SkillKey,
    },
    CapabilityUnavailable {
        key: SkillKey,
        capability: CapabilityId,
    },
    Load {
        message: String,
    },
    Parse {
        message: String,
    },
    SourceUuidCollision {
        source_uuid: String,
        existing_fingerprint: String,
        new_fingerprint: String,
    },
    SourceUuidMutationWithoutLineage {
        fingerprint: String,
        existing_source_uuid: String,
        mutated_source_uuid: String,
    },
    MissingSkillRemaps {
        event_id: String,
        event_kind: String,
    },
    RemapWithoutLineage {
        from_source_uuid: String,
        from_skill_name: String,
        to_source_uuid: String,
        to_skill_name: String,
    },
    UnknownSkillAlias {
        alias: String,
    },
    RemapCycle {
        source_uuid: String,
        skill_name: String,
    },
    /// The turn carried an explicit, nonempty skill selection but the agent
    /// was built without a skill engine, so the selection cannot resolve.
    /// The turn fails before any provider call instead of silently running
    /// as an ordinary turn without the selected skills.
    NoSkillEngine {
        requested: Vec<SkillKey>,
    },
    Unknown {
        message: String,
    },
}

fn deserialize_skill_resolution_field<T, E>(value: &Value, field: &'static str) -> Result<T, E>
where
    T: DeserializeOwned,
    E: de::Error,
{
    let field_value = value
        .get(field)
        .cloned()
        .ok_or_else(|| E::missing_field(field))?;
    serde_json::from_value(field_value).map_err(E::custom)
}

impl<'de> Deserialize<'de> for SkillResolutionFailureReason {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        let reason_type = value
            .get("reason_type")
            .and_then(Value::as_str)
            .ok_or_else(|| de::Error::missing_field("reason_type"))?;

        match reason_type {
            "not_found" => Ok(Self::NotFound {
                key: deserialize_skill_resolution_field(&value, "key")?,
            }),
            "capability_unavailable" => Ok(Self::CapabilityUnavailable {
                key: deserialize_skill_resolution_field(&value, "key")?,
                capability: deserialize_skill_resolution_field(&value, "capability")?,
            }),
            "load" => Ok(Self::Load {
                message: deserialize_skill_resolution_field(&value, "message")?,
            }),
            "parse" => Ok(Self::Parse {
                message: deserialize_skill_resolution_field(&value, "message")?,
            }),
            "source_uuid_collision" => Ok(Self::SourceUuidCollision {
                source_uuid: deserialize_skill_resolution_field(&value, "source_uuid")?,
                existing_fingerprint: deserialize_skill_resolution_field(
                    &value,
                    "existing_fingerprint",
                )?,
                new_fingerprint: deserialize_skill_resolution_field(&value, "new_fingerprint")?,
            }),
            "source_uuid_mutation_without_lineage" => Ok(Self::SourceUuidMutationWithoutLineage {
                fingerprint: deserialize_skill_resolution_field(&value, "fingerprint")?,
                existing_source_uuid: deserialize_skill_resolution_field(
                    &value,
                    "existing_source_uuid",
                )?,
                mutated_source_uuid: deserialize_skill_resolution_field(
                    &value,
                    "mutated_source_uuid",
                )?,
            }),
            "missing_skill_remaps" => Ok(Self::MissingSkillRemaps {
                event_id: deserialize_skill_resolution_field(&value, "event_id")?,
                event_kind: deserialize_skill_resolution_field(&value, "event_kind")?,
            }),
            "remap_without_lineage" => Ok(Self::RemapWithoutLineage {
                from_source_uuid: deserialize_skill_resolution_field(&value, "from_source_uuid")?,
                from_skill_name: deserialize_skill_resolution_field(&value, "from_skill_name")?,
                to_source_uuid: deserialize_skill_resolution_field(&value, "to_source_uuid")?,
                to_skill_name: deserialize_skill_resolution_field(&value, "to_skill_name")?,
            }),
            "unknown_skill_alias" => Ok(Self::UnknownSkillAlias {
                alias: deserialize_skill_resolution_field(&value, "alias")?,
            }),
            "remap_cycle" => Ok(Self::RemapCycle {
                source_uuid: deserialize_skill_resolution_field(&value, "source_uuid")?,
                skill_name: deserialize_skill_resolution_field(&value, "skill_name")?,
            }),
            "no_skill_engine" => Ok(Self::NoSkillEngine {
                requested: deserialize_skill_resolution_field(&value, "requested")?,
            }),
            "unknown" => Ok(Self::Unknown {
                message: value
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
            }),
            _ => Ok(Self::Unknown {
                message: value
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
            }),
        }
    }
}

impl SkillResolutionFailureReason {
    pub fn from_skill_error(error: &SkillError) -> Self {
        match error {
            SkillError::NotFound { key } => Self::NotFound { key: key.clone() },
            SkillError::CapabilityUnavailable { key, capability } => Self::CapabilityUnavailable {
                key: key.clone(),
                capability: capability.clone(),
            },
            SkillError::Load(message) => Self::Load {
                message: message.to_string(),
            },
            SkillError::Parse(message) => Self::Parse {
                message: message.to_string(),
            },
            SkillError::SourceUuidCollision {
                source_uuid,
                existing_fingerprint,
                new_fingerprint,
            } => Self::SourceUuidCollision {
                source_uuid: source_uuid.clone(),
                existing_fingerprint: existing_fingerprint.clone(),
                new_fingerprint: new_fingerprint.clone(),
            },
            SkillError::SourceUuidMutationWithoutLineage {
                fingerprint,
                existing_source_uuid,
                mutated_source_uuid,
            } => Self::SourceUuidMutationWithoutLineage {
                fingerprint: fingerprint.clone(),
                existing_source_uuid: existing_source_uuid.clone(),
                mutated_source_uuid: mutated_source_uuid.clone(),
            },
            SkillError::MissingSkillRemaps {
                event_id,
                event_kind,
            } => Self::MissingSkillRemaps {
                event_id: event_id.clone(),
                event_kind: (*event_kind).to_string(),
            },
            SkillError::RemapWithoutLineage {
                from_source_uuid,
                from_skill_name,
                to_source_uuid,
                to_skill_name,
            } => Self::RemapWithoutLineage {
                from_source_uuid: from_source_uuid.clone(),
                from_skill_name: from_skill_name.clone(),
                to_source_uuid: to_source_uuid.clone(),
                to_skill_name: to_skill_name.clone(),
            },
            SkillError::UnknownSkillAlias { alias } => Self::UnknownSkillAlias {
                alias: alias.clone(),
            },
            SkillError::RemapCycle {
                source_uuid,
                skill_name,
            } => Self::RemapCycle {
                source_uuid: source_uuid.clone(),
                skill_name: skill_name.clone(),
            },
            // Registry-build configuration faults (duplicate remap/alias) are
            // raised at `SourceIdentityRegistry::build` time, not at
            // resolution time, so they do not need a dedicated wire variant in
            // the resolution-failure mirror. Carry the structured message via
            // `Unknown` rather than expanding the wire surface.
            other @ (SkillError::DuplicateRemap { .. } | SkillError::DuplicateAlias { .. }) => {
                Self::Unknown {
                    message: other.to_string(),
                }
            }
        }
    }
}

impl std::fmt::Display for SkillResolutionFailureReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound { key } => write!(f, "skill not found: {key}"),
            Self::CapabilityUnavailable { key, capability } => {
                write!(
                    f,
                    "skill '{key}' requires unavailable capability: {capability}"
                )
            }
            Self::Load { message } => write!(f, "skill loading failed: {message}"),
            Self::Parse { message } => write!(f, "skill parse failed: {message}"),
            Self::SourceUuidCollision {
                source_uuid,
                existing_fingerprint,
                new_fingerprint,
            } => write!(
                f,
                "source UUID collision for {source_uuid}: existing fingerprint '{existing_fingerprint}' conflicts with '{new_fingerprint}'"
            ),
            Self::SourceUuidMutationWithoutLineage {
                fingerprint,
                existing_source_uuid,
                mutated_source_uuid,
            } => write!(
                f,
                "source UUID mutation rejected for fingerprint '{fingerprint}': {existing_source_uuid} -> {mutated_source_uuid} without lineage"
            ),
            Self::MissingSkillRemaps {
                event_id,
                event_kind,
            } => write!(
                f,
                "lineage event '{event_id}' ({event_kind}) requires explicit per-skill remap entries"
            ),
            Self::RemapWithoutLineage {
                from_source_uuid,
                from_skill_name,
                to_source_uuid,
                to_skill_name,
            } => write!(
                f,
                "skill remap from {from_source_uuid}/{from_skill_name} to {to_source_uuid}/{to_skill_name} is not allowed by lineage"
            ),
            Self::UnknownSkillAlias { alias } => write!(f, "unknown skill alias '{alias}'"),
            Self::RemapCycle {
                source_uuid,
                skill_name,
            } => write!(
                f,
                "skill remap cycle detected for {source_uuid}/{skill_name}"
            ),
            Self::NoSkillEngine { requested } => {
                f.write_str("skills were explicitly selected but the agent has no skill engine:")?;
                for key in requested {
                    write!(f, " {key}")?;
                }
                Ok(())
            }
            Self::Unknown { message } if message.is_empty() => {
                f.write_str("unknown skill resolution failure")
            }
            Self::Unknown { message } => f.write_str(message),
        }
    }
}

impl From<&SkillError> for SkillResolutionFailureReason {
    fn from(error: &SkillError) -> Self {
        Self::from_skill_error(error)
    }
}

/// A skill that was asked for and did not resolve: the two members of
/// [`AgentEvent::SkillResolutionFailed`] as one value.
///
/// A session's build that leaves a preloaded skill out reports it with the
/// event; this is the same fact for a caller that reads an answer and not
/// the event stream.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct SkillResolutionFailure {
    /// The skill that was asked for, when the resolution had one.
    pub skill_key: Option<SkillKey>,
    /// Why it did not resolve.
    pub reason: SkillResolutionFailureReason,
}

impl SkillResolutionFailure {
    /// The failure of `skill_key` for `reason`.
    pub fn new(skill_key: Option<SkillKey>, reason: SkillResolutionFailureReason) -> Self {
        Self { skill_key, reason }
    }

    /// The failure `event` reports, if it is a skill resolution failure.
    pub fn of_event(event: &AgentEvent) -> Option<Self> {
        match event {
            AgentEvent::SkillResolutionFailed { skill_key, reason } => {
                Some(Self::new(skill_key.clone(), reason.clone()))
            }
            _ => None,
        }
    }
}

impl<T> EventEnvelope<T> {
    /// Create a new envelope with a UUIDv7 id and current wall-clock timestamp.
    pub fn new(source_id: impl Into<String>, seq: u64, mob_id: Option<String>, payload: T) -> Self {
        Self::new_with_source(
            EventSourceIdentity::external(source_id),
            seq,
            mob_id,
            payload,
        )
    }

    /// Create a new envelope from a typed source identity.
    pub fn new_with_source(
        source: EventSourceIdentity,
        seq: u64,
        mob_id: Option<String>,
        payload: T,
    ) -> Self {
        let timestamp_ms = match SystemTime::now().duration_since(SystemTime::UNIX_EPOCH) {
            Ok(duration) => duration.as_millis() as u64,
            Err(_) => u64::MAX,
        };
        Self {
            event_id: crate::time_compat::new_uuid_v7(),
            source,
            seq,
            mob_id,
            timestamp_ms,
            payload,
        }
    }

    /// Create a new session-scoped envelope.
    pub fn new_session(
        session_id: SessionId,
        seq: u64,
        mob_id: Option<String>,
        payload: T,
    ) -> Self {
        Self::new_with_source(
            EventSourceIdentity::session(session_id),
            seq,
            mob_id,
            payload,
        )
    }

    /// Typed session source, when this event is session-scoped.
    #[must_use]
    pub fn source_session_id(&self) -> Option<&SessionId> {
        self.source.session_id()
    }
}

/// Canonical serialized event kind for SSE/RPC discriminators.
///
/// Intentionally exhaustive: when a new `AgentEvent` variant is added, this
/// match should fail to compile until that variant gets an explicit wire name.
pub fn agent_event_type(event: &AgentEvent) -> &'static str {
    match event {
        AgentEvent::RunStarted { .. } => "run_started",
        AgentEvent::RunCompleted { .. } => "run_completed",
        AgentEvent::ExtractionSucceeded { .. } => "extraction_succeeded",
        AgentEvent::ExtractionFailed { .. } => "extraction_failed",
        AgentEvent::RunFailed { .. } => "run_failed",
        AgentEvent::HookStarted { .. } => "hook_started",
        AgentEvent::HookCompleted { .. } => "hook_completed",
        AgentEvent::HookFailed { .. } => "hook_failed",
        AgentEvent::HookLaunchRefused { .. } => "hook_launch_refused",
        AgentEvent::RequestReasoningLowered { .. } => "request_reasoning_lowered",
        AgentEvent::HookDenied { .. } => "hook_denied",
        AgentEvent::TurnStarted { .. } => "turn_started",
        AgentEvent::ReasoningDelta { .. } => "reasoning_delta",
        AgentEvent::ReasoningComplete { .. } => "reasoning_complete",
        AgentEvent::TextDelta { .. } => "text_delta",
        AgentEvent::TextComplete { .. } => "text_complete",
        AgentEvent::ServerToolContent { .. } => "server_tool_content",
        AgentEvent::AssistantImageAppended { .. } => "assistant_image_appended",
        AgentEvent::ToolCallRequested { .. } => "tool_call_requested",
        AgentEvent::ToolResultReceived { .. } => "tool_result_received",
        AgentEvent::TurnCompleted { .. } => "turn_completed",
        AgentEvent::ToolExecutionStarted { .. } => "tool_execution_started",
        AgentEvent::ToolExecutionCompleted { .. } => "tool_execution_completed",
        AgentEvent::ToolExecutionTimedOut { .. } => "tool_execution_timed_out",
        AgentEvent::CompactionStarted { .. } => "compaction_started",
        AgentEvent::CompactionCompleted { .. } => "compaction_completed",
        AgentEvent::CompactionFailed { .. } => "compaction_failed",
        AgentEvent::BudgetWarning { .. } => "budget_warning",
        AgentEvent::OperationObservationFailed { .. } => "operation_observation_failed",
        AgentEvent::Retrying { .. } => "retrying",
        AgentEvent::ModelFallbackSkipped { .. } => "model_fallback_skipped",
        AgentEvent::ModelFallbackStaged { .. } => "model_fallback_staged",
        AgentEvent::ModelFallbackCommitted { .. } => "model_fallback_committed",
        AgentEvent::ModelFallbackTargetFailed { .. } => "model_fallback_target_failed",
        AgentEvent::SkillsResolved { .. } => "skills_resolved",
        AgentEvent::SkillResolutionFailed { .. } => "skill_resolution_failed",
        AgentEvent::InteractionComplete { .. } => "interaction_complete",
        AgentEvent::InteractionCallbackPending { .. } => "interaction_callback_pending",
        AgentEvent::InteractionFailed { .. } => "interaction_failed",
        AgentEvent::StreamTruncated { .. } => "stream_truncated",
        AgentEvent::ToolConfigChanged { .. } => "tool_config_changed",
        AgentEvent::BackgroundJobCompleted { .. } => "background_job_completed",
        AgentEvent::LiveChannelClosed { .. } => "live_channel_closed",
        AgentEvent::TranscriptRewriteCommitted { .. } => TRANSCRIPT_REWRITE_COMMITTED_EVENT_TYPE,
        AgentEvent::TranscriptRewriteAuditReceiptCommitted { .. } => {
            TRANSCRIPT_REWRITE_AUDIT_RECEIPT_COMMITTED_EVENT_TYPE
        }
        AgentEvent::PeerContentIngested { .. } => "peer_content_ingested",
        AgentEvent::BoundaryAppendApplied { .. } => "boundary_append_applied",
        AgentEvent::BoundaryAppendsDiscarded(_) => "boundary_appends_discarded",
        AgentEvent::ProviderCacheBreakpointsDiscarded { .. } => {
            "provider_cache_breakpoints_discarded"
        }
        AgentEvent::TurnUsageAccountingUnmeasured { .. } => "turn_usage_accounting_unmeasured",
        AgentEvent::TurnUsageAccountingIdentityDisputed { .. } => {
            "turn_usage_accounting_identity_disputed"
        }
        AgentEvent::RunResumed { .. } => "run_resumed",
        AgentEvent::ToolResultsBoundedForRequest { .. } => "tool_results_bounded_for_request",
        AgentEvent::RequestedCompactionSkipped { .. } => "requested_compaction_skipped",
        AgentEvent::OperatorInstructionsApplied { .. } => "operator_instructions_applied",
        AgentEvent::RequestReasoningEffortResolved { .. } => "request_reasoning_effort_resolved",
    }
}

/// Wire discriminator of [`AgentEvent::TranscriptRewriteCommitted`].
///
/// Named because [`transcript_rewrite_commits_from_payload`] matches on it
/// without going through the typed enum; one spelling means the partial
/// decoder cannot drift from [`agent_event_type`].
pub const TRANSCRIPT_REWRITE_COMMITTED_EVENT_TYPE: &str = "transcript_rewrite_committed";

/// Wire discriminator of
/// [`AgentEvent::TranscriptRewriteAuditReceiptCommitted`].
pub const TRANSCRIPT_REWRITE_AUDIT_RECEIPT_COMMITTED_EVENT_TYPE: &str =
    "transcript_rewrite_audit_receipt_committed";

/// The rewrite commits carried by one durable event payload, read WITHOUT
/// materializing the full transcript bodies carried by a released 0.8.10
/// singleton record.
///
/// A replay's coverage decision — which commits does the log hold that this
/// session's graph does not — reads commit identity and nothing else, and the
/// audit verifier reads the same. Deserializing the payload to reach it
/// materializes two complete `Vec<Message>` transcripts per record, which on a
/// session with a long rewrite history is the dominant cost of an
/// authoritative load. Here the tag, the session id, and the commit are
/// decoded; every other field, both bodies included, is lexed past and
/// discarded.
///
/// New receipt rows yield every ordered commit in the batch under the row's
/// one log sequence. Released 0.8.10 rows yield their singleton commit.
/// `Ok(None)` means the payload is some other event kind. A payload that is
/// either rewrite kind but does not carry a well-formed commit/receipt is an
/// error, never a silent skip.
///
/// This reads a commit; it does not verify a record. Bodies that no
/// authoritative load materializes are also bodies no authoritative load
/// checks — see the caller's own account of what that costs.
pub fn transcript_rewrite_commits_from_payload(
    payload: &serde_json::value::RawValue,
) -> Result<Option<(SessionId, Vec<crate::TranscriptRewriteCommit>)>, serde_json::Error> {
    #[derive(Deserialize)]
    struct TypeOnly<'a> {
        #[serde(rename = "type", borrow)]
        event_type: std::borrow::Cow<'a, str>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "snake_case")]
    struct CommitOnly {
        session_id: SessionId,
        record: RecordCommitOnly,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "snake_case")]
    struct RecordCommitOnly {
        #[serde(deserialize_with = "deserialize_released_rewrite_commit")]
        commit: crate::TranscriptRewriteCommit,
    }

    fn deserialize_released_rewrite_commit<'de, D>(
        deserializer: D,
    ) -> Result<crate::TranscriptRewriteCommit, D::Error>
    where
        D: Deserializer<'de>,
    {
        let commit = crate::TranscriptRewriteCommit::deserialize(deserializer)?;
        if commit.rewrite_generation != 0 {
            return Err(serde::de::Error::custom(format!(
                "full-body transcript rewrite rows are accepted only as released 0.8.10 generation-0 compatibility evidence, found generation {}",
                commit.rewrite_generation
            )));
        }
        Ok(commit)
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "snake_case")]
    struct ReceiptOnly {
        session_id: SessionId,
        receipt: TranscriptRewriteAuditReceiptBatch,
    }

    let tagged: TypeOnly<'_> = serde_json::from_str(payload.get())?;
    match tagged.event_type.as_ref() {
        TRANSCRIPT_REWRITE_COMMITTED_EVENT_TYPE => {
            let decoded: CommitOnly = serde_json::from_str(payload.get())?;
            Ok(Some((decoded.session_id, vec![decoded.record.commit])))
        }
        TRANSCRIPT_REWRITE_AUDIT_RECEIPT_COMMITTED_EVENT_TYPE => {
            let decoded: ReceiptOnly = serde_json::from_str(payload.get())?;
            Ok(Some((decoded.session_id, decoded.receipt.into_commits())))
        }
        _ => Ok(None),
    }
}

/// Decode only a receipt-only rewrite event's compact fields.
///
/// Released singleton body rows return `Ok(None)` and their bodies are never
/// materialized by this helper.
pub fn transcript_rewrite_audit_receipt_from_payload(
    payload: &serde_json::value::RawValue,
) -> Result<
    Option<(
        SessionId,
        TranscriptRewriteAuditReceiptBatch,
        Option<String>,
    )>,
    serde_json::Error,
> {
    #[derive(Deserialize)]
    struct TypeOnly<'a> {
        #[serde(rename = "type", borrow)]
        event_type: std::borrow::Cow<'a, str>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "snake_case")]
    struct ReceiptOnly {
        session_id: SessionId,
        receipt: TranscriptRewriteAuditReceiptBatch,
        final_assistant_text: Option<String>,
    }

    let tagged: TypeOnly<'_> = serde_json::from_str(payload.get())?;
    if tagged.event_type != TRANSCRIPT_REWRITE_AUDIT_RECEIPT_COMMITTED_EVENT_TYPE {
        return Ok(None);
    }
    let decoded: ReceiptOnly = serde_json::from_str(payload.get())?;
    Ok(Some((
        decoded.session_id,
        decoded.receipt,
        decoded.final_assistant_text,
    )))
}

/// Project a committed renderable into [`AgentEvent::PeerContentIngested`]
/// events — one per incoming comms block.
///
/// This is the single projection owner for the peer-ingestion observe fact:
/// both transcript-append (queued delivery) and request-local User injection
/// (steer delivery) commit sites call it on the typed renderable they commit,
/// so the event is structurally incapable of diverging from the transcript
/// carrier. Outgoing-direction blocks project nothing — the observe fact is
/// inbound ingestion only.
pub fn peer_content_ingested_events(
    content: &crate::lifecycle::run_primitive::CoreRenderable,
) -> Vec<AgentEvent> {
    let crate::lifecycle::run_primitive::CoreRenderable::SystemNotice { blocks, .. } = content
    else {
        return Vec::new();
    };
    blocks
        .iter()
        .filter_map(|block| match block {
            crate::types::SystemNoticeBlock::Comms {
                kind,
                direction: crate::types::SystemNoticeDirection::Incoming,
                peer,
                request_id,
                sender_taint,
                delivery_id,
                ..
            } => Some(AgentEvent::PeerContentIngested {
                kind: kind.clone(),
                peer: peer.clone(),
                request_id: request_id.clone(),
                sender_taint: *sender_taint,
                delivery_id: *delivery_id,
            }),
            _ => None,
        })
        .collect()
}

/// Typed public event payload for a canonical assistant image block appended to history.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssistantImageEvent {
    pub image_id: crate::AssistantImageId,
    pub blob_ref: crate::BlobRef,
    pub media_type: crate::MediaType,
    pub width: u32,
    pub height: u32,
    pub revised_prompt: crate::RevisedPromptDisposition,
    pub meta: crate::ProviderImageMetadata,
}

impl AssistantImageEvent {
    #[must_use]
    pub fn from_assistant_block(block: &crate::types::AssistantBlock) -> Option<Self> {
        match block {
            crate::types::AssistantBlock::Image {
                image_id,
                blob_ref,
                media_type,
                width,
                height,
                revised_prompt,
                meta,
            } => Some(Self {
                image_id: *image_id,
                blob_ref: blob_ref.clone(),
                media_type: media_type.clone(),
                width: *width,
                height: *height,
                revised_prompt: revised_prompt.clone(),
                meta: meta.clone(),
            }),
            _ => None,
        }
    }
}

/// Deterministic total ordering comparator for event envelopes.
pub fn compare_event_envelopes<T>(a: &EventEnvelope<T>, b: &EventEnvelope<T>) -> Ordering {
    a.timestamp_ms
        .cmp(&b.timestamp_ms)
        .then_with(|| {
            a.source
                .canonical_sort_key()
                .cmp(&b.source.canonical_sort_key())
        })
        .then_with(|| a.seq.cmp(&b.seq))
        .then_with(|| a.event_id.cmp(&b.event_id))
}

/// The lifecycle bit of a tool-config notice as a row stores it: its key and
/// its value.
///
/// A payload or `mcp` block built by 0.9.4 and later is written with
/// `settled`. Rows written by 0.9.3 and earlier carry the same bit as
/// `persisted`, `false` for boundary changes that had already applied. A
/// transcript's head revision and every save and rewrite check digest the
/// re-serialized rows, so a decoded row keeps the key and value it was stored
/// with and serializes back to exactly those bytes. Readers never use the
/// stored value: [`ToolConfigChangedPayload::settled`] derives the lifecycle
/// fact from the status, and [`crate::types::SystemNoticeBlock::lifecycle_settled`]
/// derives an `mcp` block's from its phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolConfigLifecycleBit {
    /// Written as `settled` (0.9.4 and later).
    Settled(bool),
    /// Stored as `persisted` by 0.9.3 and earlier.
    Persisted(bool),
    /// Stored without a lifecycle bit.
    Absent,
}

impl ToolConfigLifecycleBit {
    /// The bit a decoded row stored: `settled` when present, else 0.9.3's
    /// `persisted`. No release writes both.
    #[must_use]
    pub fn from_stored(settled: Option<bool>, persisted: Option<bool>) -> Self {
        match (settled, persisted) {
            (Some(value), _) => Self::Settled(value),
            (None, Some(value)) => Self::Persisted(value),
            (None, None) => Self::Absent,
        }
    }

    /// The stored value, `false` when no bit was stored (the default 0.9.3
    /// decoded a missing `mcp` block bit to).
    #[must_use]
    pub fn stored_value(self) -> bool {
        match self {
            Self::Settled(value) | Self::Persisted(value) => value,
            Self::Absent => false,
        }
    }
}

/// Serialized flattened into its payload or block, at the position the bit
/// has always had: one `settled` or `persisted` entry, or none.
impl Serialize for ToolConfigLifecycleBit {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        use serde::ser::SerializeStruct as _;
        match *self {
            Self::Settled(value) => {
                let mut bit = serializer.serialize_struct("ToolConfigLifecycleBit", 1)?;
                bit.serialize_field("settled", &value)?;
                bit.end()
            }
            Self::Persisted(value) => {
                let mut bit = serializer.serialize_struct("ToolConfigLifecycleBit", 1)?;
                bit.serialize_field("persisted", &value)?;
                bit.end()
            }
            Self::Absent => serializer
                .serialize_struct("ToolConfigLifecycleBit", 0)?
                .end(),
        }
    }
}

// Schema of the lifecycle bit: a payload this version builds carries
// `settled`; one stored by 0.9.3 and earlier is served back with the
// `persisted` it was stored with.
#[cfg(feature = "schema")]
#[derive(schemars::JsonSchema)]
#[allow(dead_code)]
struct ToolConfigChangedPayloadLifecycleBitSchema {
    /// Whether the change is settled (not pending or draining), derived from
    /// `status_info`. Every payload built by 0.9.4 and later carries it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "bool")]
    settled: Option<bool>,
    /// The bit a payload stored by 0.9.3 and earlier carries instead of
    /// `settled`, served back unchanged. It was `false` for some changes that
    /// had already applied, so derive the fact from `status_info` instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "bool")]
    persisted: Option<bool>,
}

/// Payload for tool configuration change notifications.
///
/// The typed `status_info` is the sole owner of the change status; display
/// text is derived at read time via [`ToolConfigChangedPayload::status_text`].
/// The lifecycle fact is derived from it too ([`Self::settled`],
/// [`ToolConfigChangeStatus::is_settled`]). A payload built here is written
/// with that value as `settled`; a decoded payload keeps the bit it was stored
/// with ([`ToolConfigLifecycleBit`]), so rows written by 0.9.3 and earlier,
/// which carry `persisted`, serialize back unchanged.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ToolConfigChangedPayload {
    pub operation: ToolConfigChangeOperation,
    pub target: String,
    status_info: ToolConfigChangeStatus,
    // The bit as written, for byte fidelity; readers use `settled()`.
    #[serde(flatten)]
    #[cfg_attr(
        feature = "schema",
        schemars(with = "ToolConfigChangedPayloadLifecycleBitSchema")
    )]
    lifecycle_bit: ToolConfigLifecycleBit,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applied_at_turn: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain: Option<ToolConfigChangeDomain>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deferred_catalog_delta: Option<DeferredCatalogDelta>,
}

impl<'de> Deserialize<'de> for ToolConfigChangedPayload {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        /// The stored shape. The lifecycle bit is kept as stored, for byte
        /// fidelity only; the status decides [`ToolConfigChangedPayload::settled`].
        #[derive(Deserialize)]
        struct Stored {
            operation: ToolConfigChangeOperation,
            target: String,
            status_info: ToolConfigChangeStatus,
            #[serde(default)]
            settled: Option<bool>,
            #[serde(default)]
            persisted: Option<bool>,
            #[serde(default)]
            applied_at_turn: Option<u32>,
            #[serde(default)]
            domain: Option<ToolConfigChangeDomain>,
            #[serde(default)]
            deferred_catalog_delta: Option<DeferredCatalogDelta>,
        }
        let stored = Stored::deserialize(deserializer)?;
        let mut payload = Self::new(stored.operation, stored.target, stored.status_info)
            .with_applied_at_turn(stored.applied_at_turn)
            .with_domain(stored.domain)
            .with_deferred_catalog_delta(stored.deferred_catalog_delta);
        payload.lifecycle_bit =
            ToolConfigLifecycleBit::from_stored(stored.settled, stored.persisted);
        Ok(payload)
    }
}

impl ToolConfigChangedPayload {
    #[must_use]
    pub fn new(
        operation: ToolConfigChangeOperation,
        target: impl Into<String>,
        status_info: ToolConfigChangeStatus,
    ) -> Self {
        let lifecycle_bit = ToolConfigLifecycleBit::Settled(status_info.is_settled());
        Self {
            operation,
            target: target.into(),
            status_info,
            lifecycle_bit,
            applied_at_turn: None,
            domain: None,
            deferred_catalog_delta: None,
        }
    }

    #[must_use]
    pub fn status_info(&self) -> &ToolConfigChangeStatus {
        &self.status_info
    }

    /// Whether the change is a settled lifecycle fact rather than a pending
    /// or draining step, derived from the status for every payload, decoded
    /// or built. It says nothing about configuration: whether a change was
    /// written there is the `mcp/add` / `mcp/remove` response's `persisted`,
    /// and the realm configuration itself.
    #[must_use]
    pub fn settled(&self) -> bool {
        self.status_info.is_settled()
    }

    /// The lifecycle bit as this payload is written: `settled` for a payload
    /// built here, or the bit a decoded row stored. Kept for byte fidelity;
    /// use [`Self::settled`] for the lifecycle fact.
    #[must_use]
    pub fn lifecycle_bit(&self) -> ToolConfigLifecycleBit {
        self.lifecycle_bit
    }

    #[must_use]
    pub fn status_text(&self) -> String {
        self.status_info.status_text()
    }

    #[must_use]
    pub fn with_applied_at_turn(mut self, applied_at_turn: Option<u32>) -> Self {
        self.applied_at_turn = applied_at_turn;
        self
    }

    #[must_use]
    pub fn with_domain(mut self, domain: Option<ToolConfigChangeDomain>) -> Self {
        self.domain = domain;
        self
    }

    #[must_use]
    pub fn with_deferred_catalog_delta(
        mut self,
        deferred_catalog_delta: Option<DeferredCatalogDelta>,
    ) -> Self {
        self.deferred_catalog_delta = deferred_catalog_delta;
        self
    }
}

/// Optional typed domain for tool-configuration change payloads.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ToolConfigChangeDomain {
    ToolScope,
    DeferredCatalog,
}

/// Additive hidden-catalog delta metadata for runtime notices.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeferredCatalogDelta {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub added_hidden_names: Vec<crate::types::ToolName>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub removed_hidden_names: Vec<crate::types::ToolName>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_sources: Vec<String>,
}

/// Operation kind for live tool configuration changes.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ToolConfigChangeOperation {
    Add,
    Remove,
    Reload,
}

/// Canonical lifecycle phase for external-tool boundary deltas.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ExternalToolDeltaPhase {
    Pending,
    Applied,
    Draining,
    Forced,
    Failed,
}

impl ExternalToolDeltaPhase {
    /// Whether a delta in this phase is a settled lifecycle fact: every phase
    /// except `Pending` and `Draining`.
    #[must_use]
    pub fn is_settled(self) -> bool {
        match self {
            Self::Pending | Self::Draining => false,
            Self::Applied | Self::Forced | Self::Failed => true,
        }
    }

    #[must_use]
    pub fn as_status(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Applied => "applied",
            Self::Draining => "draining",
            Self::Forced => "forced",
            Self::Failed => "failed",
        }
    }
}

/// Structured status data for live tool configuration change notifications.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ToolConfigChangeStatus {
    BoundaryApplied {
        base_changed: bool,
        visible_changed: bool,
        revision: u64,
    },
    DeferredCatalogDelta {
        added_hidden_count: usize,
        removed_hidden_count: usize,
        pending_source_count: usize,
    },
    WarningFailedClosed {
        error: String,
    },
    ExternalToolDelta {
        phase: ExternalToolDeltaPhase,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
        /// Historical setup refusal, separate from the lifecycle phase.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        confinement_refusal: Option<crate::confinement::ConfinementRefusal>,
        /// Restore outcome of a resumed session's recorded attachment.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        restore: Option<crate::mcp_session_intent::McpAttachmentRestoreWireOutcome>,
    },
}

impl ToolConfigChangeStatus {
    #[must_use]
    pub fn boundary_applied(base_changed: bool, visible_changed: bool, revision: u64) -> Self {
        Self::BoundaryApplied {
            base_changed,
            visible_changed,
            revision,
        }
    }

    #[must_use]
    pub fn deferred_catalog_delta(
        added_hidden_count: usize,
        removed_hidden_count: usize,
        pending_source_count: usize,
    ) -> Self {
        Self::DeferredCatalogDelta {
            added_hidden_count,
            removed_hidden_count,
            pending_source_count,
        }
    }

    #[must_use]
    pub fn warning_failed_closed(error: impl Into<String>) -> Self {
        Self::WarningFailedClosed {
            error: error.into(),
        }
    }

    #[must_use]
    pub fn external_tool_delta(phase: ExternalToolDeltaPhase, detail: Option<String>) -> Self {
        Self::ExternalToolDelta {
            phase,
            detail,
            confinement_refusal: None,
            restore: None,
        }
    }

    /// Whether this status reports a settled lifecycle fact. A tool-scope
    /// boundary, a deferred-catalog delta and a failed-closed warning report
    /// changes that have already applied or closed; an external tool delta is
    /// settled unless it is still pending or draining.
    #[must_use]
    pub fn is_settled(&self) -> bool {
        match self {
            Self::BoundaryApplied { .. }
            | Self::DeferredCatalogDelta { .. }
            | Self::WarningFailedClosed { .. } => true,
            Self::ExternalToolDelta { phase, .. } => phase.is_settled(),
        }
    }

    #[must_use]
    pub fn status_text(&self) -> String {
        match self {
            Self::BoundaryApplied {
                base_changed,
                visible_changed,
                revision,
            } => format!(
                "boundary_applied(base_changed={base_changed},visible_changed={visible_changed},revision={revision})"
            ),
            Self::DeferredCatalogDelta {
                added_hidden_count,
                removed_hidden_count,
                pending_source_count,
            } => format!(
                "deferred_catalog_delta(added_hidden={added_hidden_count},removed_hidden={removed_hidden_count},pending_sources={pending_source_count})"
            ),
            Self::WarningFailedClosed { error } => {
                format!("warning_failed_closed({error})")
            }
            Self::ExternalToolDelta { phase, detail, .. } => {
                let mut status = phase.as_status().to_string();
                if *phase == ExternalToolDeltaPhase::Failed
                    && let Some(detail) = detail
                {
                    status = format!("{status}: {detail}");
                }
                status
            }
        }
    }
}

/// Canonical outward lifecycle delta for external-tool surface changes.
///
/// Whether the delta is settled is derived from its phase
/// ([`Self::settled`]); it is not stored, and a stored `persisted` from 0.9.3
/// and earlier is ignored on decode.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExternalToolDelta {
    pub target: String,
    pub operation: ToolConfigChangeOperation,
    pub phase: ExternalToolDeltaPhase,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub applied_at_turn: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_count: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// The exact bounded refusal returned by setup, after its completion was
    /// accepted by the lifecycle owner. This observation grants no permission.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confinement_refusal: Option<crate::confinement::ConfinementRefusal>,
    /// The restore outcome of a resumed session's recorded attachment, when
    /// restore did not re-stage it. An observation, never permission.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restore: Option<crate::mcp_session_intent::McpAttachmentRestoreWireOutcome>,
}

impl ExternalToolDelta {
    /// Audience-safe model feedback for a completed server setup failure.
    ///
    /// The lifecycle owner supplies the typed operation and phase. Diagnostic
    /// detail is deliberately excluded: it may contain host paths, transport
    /// headers or process output. This projection does not classify those
    /// strings as permission, nor does it terminate the run. A typed setup
    /// refusal contributes only its bounded enum text and structured reason.
    #[must_use]
    pub fn model_setup_failure_notice(&self) -> Option<crate::types::Message> {
        if self.phase != ExternalToolDeltaPhase::Failed
            || !matches!(
                self.operation,
                ToolConfigChangeOperation::Add | ToolConfigChangeOperation::Reload
            )
        {
            return None;
        }
        let detail = match self.confinement_refusal {
            Some(refusal) => format!(
                "An MCP server could not be started or reloaded: {refusal}. Continue with the tools that are currently available."
            ),
            None => "An MCP server could not be started or reloaded. Continue with the tools that are currently available.".to_string(),
        };
        Some(crate::types::Message::SystemNotice(
            crate::types::SystemNoticeMessage::with_block(
                crate::types::SystemNoticeKind::Mcp,
                Some(detail.clone()),
                crate::types::SystemNoticeBlock::Mcp {
                    server_id: Some(self.target.clone()),
                    operation: Some(self.operation.clone()),
                    phase: Some(self.phase),
                    lifecycle_bit: ToolConfigLifecycleBit::Settled(self.settled()),
                    detail: Some(detail),
                    confinement_refusal: self.confinement_refusal,
                    pending_sources: Vec::new(),
                },
            ),
        ))
    }

    #[must_use]
    pub fn new(
        target: impl Into<String>,
        operation: ToolConfigChangeOperation,
        phase: ExternalToolDeltaPhase,
    ) -> Self {
        Self {
            target: target.into(),
            operation,
            phase,
            applied_at_turn: None,
            tool_count: None,
            detail: None,
            confinement_refusal: None,
            restore: None,
        }
    }

    #[must_use]
    pub fn with_tool_count(mut self, tool_count: Option<usize>) -> Self {
        self.tool_count = tool_count;
        self
    }

    #[must_use]
    pub fn with_detail(mut self, detail: Option<String>) -> Self {
        self.detail = detail;
        self
    }

    #[must_use]
    pub fn with_confinement_refusal(
        mut self,
        refusal: Option<crate::confinement::ConfinementRefusal>,
    ) -> Self {
        self.confinement_refusal = refusal;
        self
    }

    #[must_use]
    pub fn with_restore(
        mut self,
        restore: Option<crate::mcp_session_intent::McpAttachmentRestoreWireOutcome>,
    ) -> Self {
        self.restore = restore;
        self
    }

    /// Whether the delta is a settled lifecycle fact: its phase is neither
    /// `Pending` nor `Draining`.
    #[must_use]
    pub fn settled(&self) -> bool {
        self.phase.is_settled()
    }

    #[must_use]
    pub fn status_text(&self) -> String {
        ToolConfigChangeStatus::external_tool_delta(self.phase, self.detail.clone()).status_text()
    }

    #[must_use]
    pub fn to_tool_config_changed_payload(&self) -> ToolConfigChangedPayload {
        let status_info = ToolConfigChangeStatus::ExternalToolDelta {
            phase: self.phase,
            detail: self.detail.clone(),
            confinement_refusal: self.confinement_refusal,
            restore: self.restore,
        };
        ToolConfigChangedPayload::new(self.operation.clone(), self.target.clone(), status_info)
            .with_applied_at_turn(self.applied_at_turn)
    }
}

/// Scope of the token-axis evidence offered to
/// [`CompactionPreservedHistoryFit::classify`].
///
/// The two scopes are not interchangeable, which is why the scope is carried
/// in the type rather than left to the caller's discipline: a budget measured
/// over the preserved transcript alone omits the visible tool set and the
/// output reserve that ride the very same request, so it is a floor. It can
/// prove an excess and never a fit.
///
/// Not a wire type: this is the classifier's input vocabulary, and only the
/// resulting [`CompactionPreservedHistoryFit`] crosses the event boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompactionFitTokenEvidence {
    /// Budget of the exact composed provider request the boundary measured:
    /// request messages, the visible tool definitions, and the effective
    /// output reserve. Decisive in both directions.
    ComposedRequest(crate::ContextBudgetState),
    /// Budget measured over the preserved history alone, with no tools and no
    /// output reserve. A floor on the composed request, so `Within` proves
    /// nothing.
    PreservedHistoryFloor(crate::ContextBudgetState),
}

/// Byte-axis evidence offered to
/// [`CompactionPreservedHistoryFit::classify`].
///
/// Both variants report the same measurement: the exact provider-lowered body
/// of the composed request, compared against the effective request-byte cap
/// (the compactor's cap, else the provider witness's own). The comparison is
/// carried in the type for the same reason the token scope is: its absence is
/// not a third outcome of it. No lowered-body witness and no cap in force are
/// both "this axis measured nothing", and an axis that measured nothing cannot
/// supply the half of a fit that only it can measure.
///
/// Not a wire type: this is the classifier's input vocabulary, and only the
/// resulting [`CompactionPreservedHistoryFit`] crosses the event boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompactionFitByteEvidence {
    /// The exact lowered body is within the effective request-byte cap.
    LoweredBodyWithinCap,
    /// The exact lowered body exceeds the effective request-byte cap.
    /// Decisive on its own: the next turn's body can only be larger.
    LoweredBodyOverCap,
}

/// Whether the history a failed compaction preserved can still be sent.
///
/// This is the severity discriminator for compaction-persistence failures: the
/// same refusal is a log line on a session that still fits its window and a
/// hard wedge on one that does not (every subsequent turn is refused, and the
/// only path out is a compaction that persists). Classification reuses the
/// pre-dispatch authorities rather than a second limit table:
/// [`ContextBudgetState`](crate::ContextBudgetState) over the active model
/// profile's window, and the compactor's effective request-byte cap over the
/// exact provider-lowered body size.
///
/// Both authorities are read at composed-request scope, which is the scope the
/// question is asked at: the transcript is not what crosses the provider
/// boundary, the request built from it is. A transcript-only token measure
/// under-reports every request by the tool schemas that ride it, which is the
/// exact shape that used to be reported as [`Self::StillFits`] while every
/// turn died on the provider's context limit.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CompactionPreservedHistoryFit {
    /// Nothing proved an excess, and no axis established a fit at
    /// composed-request scope: the active model declares no context window,
    /// the provider exposed no lowered-body witness or no request-byte cap is
    /// in force, or the only token evidence available was a preserved-history
    /// floor that did not cross. One measured axis is not a fit either, so a
    /// composed request within the window with no cap comparison behind it
    /// lands here. Absence of evidence is reported as such rather than as a
    /// fit.
    Unclassified,
    /// The composed request the preserved history produces remains within the
    /// active context window and under the effective request-byte cap. Both
    /// axes measured and both fit; an axis that measured nothing yields
    /// [`Self::Unclassified`] instead. The run continues normally; the failed
    /// persistence costs a summary call and a retry, not progress.
    StillFits,
    /// The composed request the preserved history produces already exceeds the
    /// active context window, or the preserved history alone does, or the
    /// exact lowered body exceeds the effective request-byte cap. The session
    /// cannot make progress until a compaction persists.
    OverWindow,
}

impl CompactionPreservedHistoryFit {
    /// Classify from the byte-axis and token-axis evidence the compaction
    /// boundary could measure.
    ///
    /// Either axis is `None` when that authority measured nothing:
    /// `byte_evidence` when no provider lowered-body witness exists or no
    /// effective request-byte cap is in force, `token_evidence` when the
    /// active model profile declares no context window.
    ///
    /// The two directions are deliberately asymmetric. Either axis proving an
    /// excess is decisive on its own, because one crossed limit already wedges
    /// the session. A fit is the conjunction [`Self::StillFits`] states, so it
    /// requires both halves to have been measured: an exact lowered body
    /// within the cap AND [`CompactionFitTokenEvidence::ComposedRequest`]
    /// within the window. Neither axis can stand in for the other - the byte
    /// axis says nothing about tokens, the token axis says nothing about
    /// bytes, and a preserved-history floor says nothing about the tools and
    /// reserve the same request carries.
    #[must_use]
    pub fn classify(
        byte_evidence: Option<CompactionFitByteEvidence>,
        token_evidence: Option<CompactionFitTokenEvidence>,
    ) -> Self {
        if byte_evidence == Some(CompactionFitByteEvidence::LoweredBodyOverCap) {
            return Self::OverWindow;
        }
        match token_evidence {
            // Forecast and exact evidence are both decisive here: unlike
            // pre-dispatch refusal (which may only act on an exact
            // provider-issued count), this fact routes host severity and must
            // not stay silent while a forecast-visible strand wedges. A floor
            // that already crosses is decisive for the same reason: the
            // composed request can only be larger.
            Some(
                CompactionFitTokenEvidence::ComposedRequest(
                    crate::ContextBudgetState::Exceeded
                    | crate::ContextBudgetState::ForecastExceeded,
                )
                | CompactionFitTokenEvidence::PreservedHistoryFloor(
                    crate::ContextBudgetState::Exceeded
                    | crate::ContextBudgetState::ForecastExceeded,
                ),
            ) => Self::OverWindow,
            // The fit direction is a conjunction over both axes, and only the
            // byte axis can measure its half. Reaching here with no cap
            // comparison behind the request is one measured axis, not a fit:
            // `AgentLlmClient::request_pressure` defaults to no witness, so
            // every host client that does not override it arrives with the
            // byte axis unmeasured, and claiming a byte fit for it is the same
            // over-report on the byte axis that transcript-only token
            // accounting was on the token axis.
            Some(CompactionFitTokenEvidence::ComposedRequest(
                crate::ContextBudgetState::Within,
            )) => {
                if byte_evidence == Some(CompactionFitByteEvidence::LoweredBodyWithinCap) {
                    Self::StillFits
                } else {
                    Self::Unclassified
                }
            }
            // A floor that stays within the window measured less than the
            // request the next turn sends, so it cannot answer the question
            // this fact is asked. Reporting the scope it did measure means
            // reporting no verdict.
            Some(CompactionFitTokenEvidence::PreservedHistoryFloor(
                crate::ContextBudgetState::Within,
            ))
            | None => Self::Unclassified,
        }
    }
}

/// Typed, serializable cause of a non-fatal compaction failure.
///
/// Compaction is best-effort: when it fails the agent continues with the
/// uncompacted history. This enum is the wire-stable projection of the
/// in-flight [`crate::agent::compact::CompactionError`] plus the post-summary
/// commit failures (memory indexing, transcript rewrite) surfaced from the
/// agent loop. Each variant carries the typed cause; the [`Display`] impl
/// renders the human-facing message consumers used to read off the old
/// `error: String` field.
///
/// [`Display`]: std::fmt::Display
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum CompactionFailureReason {
    /// The LLM call summarizing the history failed.
    LlmFailed {
        /// Typed classification of the underlying agent error.
        error_class: AgentErrorClass,
        /// Display projection of the underlying agent error.
        message: String,
    },
    /// The LLM returned an empty summary, so there was nothing to commit.
    EmptySummary,
    /// The host-supplied compaction curator failed to produce a summary, so
    /// there was nothing to commit (there is no LLM fallback).
    CuratorFailed {
        /// Display projection of the curator error.
        message: String,
    },
    /// Token estimation over the history failed before summarization.
    EstimationFailed {
        /// Display projection of the serialization error.
        message: String,
    },
    /// The memory store rejected indexing the discarded history, so the
    /// original (uncompacted) transcript was preserved.
    MemoryIndexingFailed {
        /// Number of discard entries that were attempted.
        attempted_entries: usize,
        /// Display projection of the rejection error.
        message: String,
    },
    /// Committing the post-summary transcript rewrite failed, so the original
    /// history was preserved.
    TranscriptRewriteFailed {
        /// Display projection of the commit error.
        message: String,
    },
    /// The runtime refused to authorize the durable transcript+memory handoff,
    /// so the original (uncompacted) history was preserved.
    ///
    /// Distinct from [`Self::MemoryIndexingFailed`]: the memory store never saw
    /// the batch. The refusal is a runtime-authority fact, and
    /// `preserved_history` says whether the session can still make progress
    /// while it persists: a wedged member needs paging, a fitting one needs a
    /// log line. When no authority could answer that at composed-request
    /// scope, it says so
    /// ([`CompactionPreservedHistoryFit::Unclassified`]) rather than guessing.
    ProjectionHandoffRefused {
        /// Typed cause of the runtime refusal.
        refusal: crate::memory::CompactionHandoffRefusal,
        /// Whether the request the preserved history composes can still be
        /// sent to the provider.
        preserved_history: CompactionPreservedHistoryFit,
        /// Number of discard entries that would have been projected.
        attempted_entries: usize,
        /// Display projection of the refusal's exact facts.
        message: String,
    },
}

impl CompactionFailureReason {
    /// Typed LLM failure carrying the agent error's class and display message.
    #[must_use]
    pub fn llm_failed(error: &crate::error::AgentError) -> Self {
        Self::LlmFailed {
            error_class: AgentErrorClass::from(error),
            message: error.to_string(),
        }
    }

    /// Curator failure carrying the display message.
    #[must_use]
    pub fn curator_failed(message: impl Into<String>) -> Self {
        Self::CuratorFailed {
            message: message.into(),
        }
    }

    /// Memory-indexing rejection failure.
    #[must_use]
    pub fn memory_indexing_failed(attempted_entries: usize, message: impl Into<String>) -> Self {
        Self::MemoryIndexingFailed {
            attempted_entries,
            message: message.into(),
        }
    }

    /// Transcript-rewrite commit failure.
    #[must_use]
    pub fn transcript_rewrite_failed(message: impl Into<String>) -> Self {
        Self::TranscriptRewriteFailed {
            message: message.into(),
        }
    }

    /// Runtime refusal of the durable projection handoff, carrying the typed
    /// cause and the fit of the history the refusal preserved.
    #[must_use]
    pub fn projection_handoff_refused(
        error: &crate::memory::CompactionCommitCoordinationError,
        preserved_history: CompactionPreservedHistoryFit,
        attempted_entries: usize,
    ) -> Self {
        Self::ProjectionHandoffRefused {
            refusal: error.refusal(),
            preserved_history,
            attempted_entries,
            message: error.to_string(),
        }
    }
}

impl std::fmt::Display for CompactionFailureReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::LlmFailed { message, .. } => write!(f, "compaction LLM call failed: {message}"),
            Self::EmptySummary => write!(f, "LLM returned empty summary"),
            Self::CuratorFailed { message } => {
                write!(f, "compaction curator failed: {message}")
            }
            Self::EstimationFailed { message } => write!(f, "token estimation failed: {message}"),
            Self::MemoryIndexingFailed {
                attempted_entries,
                message,
            } => write!(
                f,
                "memory indexing failed after compaction ({attempted_entries} entries attempted): {message}"
            ),
            Self::TranscriptRewriteFailed { message } => {
                write!(
                    f,
                    "failed to commit compaction transcript rewrite: {message}"
                )
            }
            Self::ProjectionHandoffRefused {
                refusal,
                preserved_history,
                attempted_entries,
                message,
            } => write!(
                f,
                "runtime refused the durable compaction projection handoff \
                 ({refusal:?}, {attempted_entries} entries attempted, preserved history \
                 {preserved_history:?}): {message}"
            ),
        }
    }
}

/// Typed reason a best-effort event stream dropped frames.
///
/// The variant is the typed owner of the truncation cause; the human-readable
/// string is a [`Display`](std::fmt::Display) derivation, never a
/// separately-carried field. `StreamTruncated` is a UI hint — the terminal
/// event remains authoritative.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum StreamTruncationReason {
    /// The per-interaction tap channel was full; streaming frames dropped.
    ChannelFull,
    /// A broadcast event stream lagged and skipped events.
    StreamLagged {
        /// Number of events skipped by the lagging receiver.
        dropped: u64,
    },
    /// A live transport failed to deliver queued output-audio packets
    /// (e.g. WebRTC RTP pacing-queue backpressure). K16: delivery
    /// degradation is a typed, session-observable fact — never a
    /// transport-local counter.
    OutputAudioDegraded {
        /// Cumulative count of output-audio packets dropped on this
        /// session's live channel.
        dropped: u64,
    },
    /// A remote member's retained event window advanced beyond the
    /// controlling-side durable cursor. The pump resumes immediately after
    /// `watermark`; subscribers receive this marker before later events.
    RemoteCursorOverrun { watermark: u64 },
    /// One immutable durable event row could not cross the bounded member
    /// bridge reply. The pump skips exactly this row and resumes at the next
    /// durable sequence; the omission is visible rather than log-only.
    OversizedRemoteEvent {
        durable_seq: u64,
        encoded_bytes: u64,
        max_bytes: u64,
    },
}

impl std::fmt::Display for StreamTruncationReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ChannelFull => write!(f, "channel full"),
            Self::StreamLagged { dropped } => write!(
                f,
                "event stream lagged; {dropped} events dropped (terminal event remains authoritative)"
            ),
            Self::RemoteCursorOverrun { watermark } => write!(
                f,
                "remote event cursor overran retained history; resumed after durable watermark {watermark}"
            ),
            Self::OversizedRemoteEvent {
                durable_seq,
                encoded_bytes,
                max_bytes,
            } => write!(
                f,
                "remote durable event {durable_seq} omitted: encoded row was {encoded_bytes} bytes, exceeding the {max_bytes}-byte bridge limit"
            ),
            Self::OutputAudioDegraded { dropped } => write!(
                f,
                "live output-audio delivery degraded; {dropped} packets dropped"
            ),
        }
    }
}

/// Typed reason an interaction-scoped run failed (terminal event for tap
/// subscribers).
///
/// Mirrors [`CompactionFailureReason`]: the variant is the typed owner of the
/// failure cause; the human-readable string is a [`Display`] derivation,
/// never a separately-carried field.
///
/// [`Display`]: std::fmt::Display
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum InteractionFailureReason {
    /// The interaction was cancelled before completing.
    Cancelled,
    /// The interaction was abandoned (runtime terminated, dropped, or abandoned
    /// with an error) before completing.
    Abandoned {
        /// Display projection of the abandonment detail.
        detail: String,
    },
    /// The machine-owned interaction stream terminal rejected or could not
    /// deliver the peer response. Unlike generic runtime abandonment, the
    /// typed reason is preserved for stream consumers.
    InteractionStreamAbandoned {
        reason: crate::InteractionStreamAbandonReason,
    },
    /// The interaction's main run completed but turn finalization failed.
    FinalizationFailed {
        /// Display projection of the finalization error.
        detail: String,
    },
    /// The main interaction run completed, but structured-output extraction
    /// failed. Keeping the extraction facts typed lets journal consumers
    /// preserve the extraction terminal class even though the exact
    /// per-input carrier is an `InteractionFailed` event.
    ExtractionFailed {
        /// The committed main-turn output extraction attempted to transform.
        last_output: String,
        /// Number of extraction attempts made before failure.
        attempts: u32,
        /// Human-readable extraction failure reason.
        reason: String,
    },
    /// A run consumed the interaction's input at a boundary that a recovery
    /// committed without the input's receipt, and a later settlement of the
    /// session answered it: what the run did for this interaction is not
    /// known. It is not a completion, and the interaction must not be
    /// resubmitted because of it, since its run may have acted on it.
    OutcomeUnknown,
}

impl InteractionFailureReason {
    /// Abandonment failure carrying the display detail.
    pub fn abandoned(detail: impl Into<String>) -> Self {
        Self::Abandoned {
            detail: detail.into(),
        }
    }

    /// Finalization failure carrying the display detail.
    pub fn finalization_failed(detail: impl Into<String>) -> Self {
        Self::FinalizationFailed {
            detail: detail.into(),
        }
    }
}

impl std::fmt::Display for InteractionFailureReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => write!(f, "cancelled"),
            Self::ExtractionFailed {
                last_output,
                attempts,
                reason,
            } => write!(
                f,
                "structured output extraction failed after {attempts} attempt(s): {reason}; last_output={last_output:?}"
            ),
            Self::Abandoned { detail } => write!(f, "{detail}"),
            Self::InteractionStreamAbandoned { reason } => reason.fmt(f),
            Self::FinalizationFailed { detail } => write!(f, "{detail}"),
            Self::OutcomeUnknown => write!(
                f,
                "outcome unknown: the run that consumed the input committed no receipt for it"
            ),
        }
    }
}

/// Which request produced a run's structured output.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StructuredOutputOrigin {
    /// A dedicated extraction request after the main run.
    #[default]
    ExtractionRequest,
    /// The run's final reply already validated against the output schema
    /// (validate-first), so no extraction request was sent.
    FinalReply,
}

impl StructuredOutputOrigin {
    /// Whether the structured output came from an extraction request.
    pub fn is_extraction_request(&self) -> bool {
        matches!(self, Self::ExtractionRequest)
    }
}

/// Events emitted during agent execution
///
/// These events form the streaming API for consumers.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum AgentEvent {
    // === Session Lifecycle ===
    /// Agent run started.
    ///
    /// A durable run that a store fence gap suspended before its first round
    /// commit starts again from its inputs, under the same run id, once the
    /// fence is back, and publishes `run_started` again with no terminal in
    /// between. An observer reads a repeated `run_started` for a run id that
    /// has no terminal yet as that run starting over, and drops what it
    /// received for the run id before.
    RunStarted {
        session_id: SessionId,
        /// Runtime-owned transcript lineage. Older events may omit it; an
        /// absent run id never authorizes association with the current run.
        #[serde(
            default,
            skip_serializing_if = "crate::types::TranscriptMessageIdentity::is_empty"
        )]
        identity: crate::types::TranscriptMessageIdentity,
        /// Typed run input: caller content, or the pending tool-results
        /// continuation variant (no fabricated empty prompt).
        input: RunInput,
        /// The reasoning-effort preference this run's batch requested, when
        /// it carries one. This is the request only: what each provider
        /// attempt actually sent is reported per attempt by
        /// `request_reasoning_lowered`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_reasoning: Option<crate::lifecycle::run_primitive::ReasoningBatchDisposition>,
        /// The session's provider-neutral `reasoning_effort` level as it
        /// resolves on the session's route when the run starts, before any
        /// provider request; absent when the session sets no level. What
        /// each request was sent with is reported per request by
        /// `request_reasoning_effort_resolved`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reasoning_effort: Option<crate::ReasoningEffortResolution>,
    },

    /// Agent run completed successfully
    RunCompleted {
        session_id: SessionId,
        /// Runtime-owned transcript lineage. Older events may omit it; an
        /// absent run id never authorizes association with the current run.
        #[serde(
            default,
            skip_serializing_if = "crate::types::TranscriptMessageIdentity::is_empty"
        )]
        identity: crate::types::TranscriptMessageIdentity,
        result: String,
        /// Structured output from the completed run, when schema extraction
        /// produced a typed value.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::types::deserialize_present_json_value"
        )]
        structured_output: Option<Value>,
        /// Whether a separate extraction terminal event is expected after this
        /// completed main run.
        #[serde(default)]
        extraction_required: bool,
        usage: CumulativeUsage,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        terminal_cause_kind: Option<TurnTerminalCauseKind>,
        /// The committed assistant message whose text `result` repeats, so a
        /// consumer can bind the result to its history row without comparing
        /// text. It may name a message committed by an earlier run (a run that
        /// completed without committing a new text-bearing message repeats the
        /// latest one). Absent when no such message carries an id.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        assistant_message_id: Option<crate::types::AssistantMessageId>,
    },

    /// Structured-output extraction succeeded after a completed main run.
    ExtractionSucceeded {
        session_id: SessionId,
        structured_output: Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        schema_warnings: Option<Vec<crate::schema::SchemaWarning>>,
        /// One row per measured provider request of this extraction phase, in
        /// order: the first attempt and each retry. Extraction publishes no
        /// `turn_completed`, so these rows are the only per-call accounting
        /// for it on the event stream. An attempt whose provider sent no
        /// accounting publishes no row (its absence is reported by
        /// `turn_usage_accounting_unmeasured`), so this is never padded with
        /// zeros.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        request_usage: Vec<crate::types::TurnUsage>,
        /// Which request produced `structured_output`. `final_reply` means the
        /// run's final reply already validated against the schema, so no
        /// extraction request was sent and `request_usage` is empty. Absent
        /// means `extraction_request`, which is also what every event written
        /// before this field existed means.
        #[serde(
            default,
            skip_serializing_if = "StructuredOutputOrigin::is_extraction_request"
        )]
        origin: StructuredOutputOrigin,
    },

    /// Structured-output extraction failed after a completed main run.
    ExtractionFailed {
        session_id: SessionId,
        last_output: String,
        attempts: u32,
        reason: String,
        /// One row per measured provider request this extraction phase made
        /// before it failed, with the same meaning as on
        /// [`AgentEvent::ExtractionSucceeded`]. Empty when the phase failed
        /// before any extraction request was answered.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        request_usage: Vec<crate::types::TurnUsage>,
    },

    /// Agent run failed
    RunFailed {
        session_id: SessionId,
        /// Runtime-owned transcript lineage. Older events may omit it; an
        /// absent run id never authorizes association with the current run.
        #[serde(
            default,
            skip_serializing_if = "crate::types::TranscriptMessageIdentity::is_empty"
        )]
        identity: crate::types::TranscriptMessageIdentity,
        /// Typed failure fact (class + reason + display message). This is the
        /// single owner of the failure truth on the run boundary; there is no
        /// separately-carried `error` string or `error_class` mirror — wire
        /// consumers read `error_report.class` / `error_report.message`.
        error_report: AgentErrorReport,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        terminal_cause_kind: Option<TurnTerminalCauseKind>,
    },

    // === Hook Lifecycle ===
    /// Hook invocation started.
    HookStarted { hook_id: HookId, point: HookPoint },

    /// Hook invocation completed.
    HookCompleted {
        hook_id: HookId,
        point: HookPoint,
        duration_ms: u64,
    },

    /// Hook invocation failed.
    HookFailed {
        hook_id: HookId,
        point: HookPoint,
        /// Typed failure cause. The human-readable string is the `Display`
        /// projection of this reason, never a separately-carried field.
        reason: HookFailureReason,
    },

    /// Hook denied an action.
    HookDenied {
        hook_id: HookId,
        point: HookPoint,
        reason_code: HookReasonCode,
        message: String,
        #[serde(
            default,
            deserialize_with = "crate::hooks::deserialize_present_hook_payload",
            skip_serializing_if = "Option::is_none"
        )]
        payload: Option<Value>,
    },

    // === LLM Interaction ===
    /// New turn started (calling LLM).
    ///
    /// `assistant_message_id` is minted here, before any delta, and names the
    /// assistant message this provider turn commits if it commits one. A
    /// repeated `turn_started` for an id that is still open (a re-poll after
    /// compaction) restarts that message's live buffer.
    ///
    /// Commit is a history fact: the message is committed exactly when a
    /// history row carries the id. The matching `turn_completed` is only the
    /// live signal that the provider turn finished; it proves neither commit
    /// nor durability. It can precede the turn's boundary work (turn-boundary
    /// hooks and the comms drain after a tool-use turn), the run-completed
    /// hooks of a structured-output run, and the session save, any of which
    /// can still fail the run. It is absent when the run fails after the row
    /// was pushed but before it was published (for example a terminal-turn
    /// boundary or run-completed hook denial). Reconcile every id against
    /// history read after the run ends.
    TurnStarted {
        turn_number: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        assistant_message_id: Option<crate::types::AssistantMessageId>,
    },

    /// Streaming reasoning/thinking from the model.
    ///
    /// `assistant_message_id` names the message this delta belongs to. It is
    /// absent on deltas that are not transcript assistant output (for example
    /// the compaction summary call) and on clients that do not route through
    /// the request-attempt path.
    ReasoningDelta {
        delta: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        assistant_message_id: Option<crate::types::AssistantMessageId>,
    },

    /// Reasoning/thinking complete for this block
    ReasoningComplete {
        content: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        assistant_message_id: Option<crate::types::AssistantMessageId>,
    },

    /// Streaming text from the model.
    ///
    /// `assistant_message_id` has the same meaning as on
    /// [`AgentEvent::ReasoningDelta`].
    TextDelta {
        delta: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        assistant_message_id: Option<crate::types::AssistantMessageId>,
    },

    /// Text generation complete for this turn
    TextComplete {
        content: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        assistant_message_id: Option<crate::types::AssistantMessageId>,
    },

    /// Provider-executed tool content surfaced during a model turn.
    ServerToolContent {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        /// Typed provider server-tool kind, carried as a nested tagged object
        /// (`{"kind":"web_search"}`, or `{"kind":"provider_native","name":...}`
        /// for the verbatim escape hatch). Nested (not flattened) so SDK
        /// codegen emits a typed `kind` field instead of an inlined enum.
        kind: ServerToolKind,
        content: Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        assistant_message_id: Option<crate::types::AssistantMessageId>,
    },

    /// Canonical assistant image block appended to transcript history.
    ///
    /// `assistant_message_id` names the committed assistant message that
    /// carries the image: the provider turn's message, or the separate message
    /// a tool effect appended (which has no `turn_started`).
    AssistantImageAppended {
        image: AssistantImageEvent,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        assistant_message_id: Option<crate::types::AssistantMessageId>,
    },

    /// Model requested a tool call
    ToolCallRequested {
        id: String,
        name: String,
        args: ToolCallArguments,
    },

    /// Tool result received (injected into conversation).
    ///
    /// The conversation-level fact for a tool call: this result entered the
    /// transcript. It is the only event that carries the result body
    /// (`content`). [`AgentEvent::ToolExecutionCompleted`] is the paired
    /// execution-level fact for the same `id`: whether the call failed and
    /// how long it took. Join the two on `id`.
    ToolResultReceived {
        id: String,
        name: String,
        content: Vec<ContentBlock>,
        is_error: bool,
    },

    /// Turn completed.
    ///
    /// Published once per agent-loop provider request that pushed its
    /// assistant message row: each tool-loop call (`stop_reason: tool_use`)
    /// and the call that closes the run, each after the row is pushed, so it
    /// pairs with the [`AgentEvent::TurnStarted`] of the same request. It is
    /// a live "turn finished" signal, not the commit: see
    /// [`AgentEvent::TurnStarted`] for why history is the only commit fact. Structured-output
    /// extraction requests publish their accounting on the extraction outcome
    /// event instead (`request_usage`).
    ///
    /// # Why `usage` is optional
    ///
    /// This event states one semantic fact - a model turn reached its
    /// terminal - and carries one accounting
    /// fact beside it. The two have different owners and different failure
    /// modes: a provider stream that ends without ever sending a usage event
    /// has said nothing about tokens while having said everything about the
    /// answer. Absence is therefore representable here, because the only
    /// alternatives are to fabricate counters no provider issued or to
    /// suppress the completion of a turn the caller has already read.
    ///
    /// `usage: None` means exactly "no accounting exists for this turn": no
    /// counter advanced, and no per-call row should be reconciled for it. The
    /// paired [`AgentEvent::TurnUsageAccountingUnmeasured`] carries the
    /// explanation (which provider and model went unaccounted); this field
    /// owns only the number's presence or absence. Consumers must skip an
    /// absent row, never treat it as zero.
    TurnCompleted {
        stop_reason: StopReason,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        usage: Option<crate::types::TurnUsage>,
        /// The assistant message this turn closes: the id its
        /// [`AgentEvent::TurnStarted`] opened, or, for a row a live
        /// display-text drain committed (no `turn_started`), the id core
        /// minted for that row. Absent when the turn pushed no row, and also
        /// on turns the realtime transcript materializer committed: those
        /// rows carry no assistant message id and pair with the live
        /// transport's realtime observations through their
        /// `realtime_origin.provider_item_ids`. Presence proves neither
        /// commit nor durability; history does.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        assistant_message_id: Option<crate::types::AssistantMessageId>,
    },

    // === Tool Execution ===
    /// Starting tool execution
    ToolExecutionStarted { id: String, name: String },

    /// Tool execution completed.
    ///
    /// The execution-level fact for a tool call: the call finished, whether
    /// it failed, and how long it took. It carries no result body. The body
    /// is on [`AgentEvent::ToolResultReceived`] for the same `id`, the
    /// conversation-level fact, so a consumer that keeps both events stores
    /// each body once and joins the two on `id`.
    ///
    /// Before 0.9.5 this event also carried a copy of the body in `content`.
    /// A stored event that still has the field decodes, and the field is
    /// ignored.
    ToolExecutionCompleted {
        id: String,
        name: String,
        is_error: bool,
        duration_ms: u64,
    },

    /// Tool execution timed out
    ToolExecutionTimedOut {
        id: String,
        name: String,
        timeout_ms: u64,
    },

    // === Compaction ===
    /// Context compaction started.
    CompactionStarted {
        /// Input tokens from the last LLM call that triggered compaction.
        input_tokens: u64,
        /// Estimated total history tokens before compaction.
        estimated_history_tokens: u64,
        /// Number of messages before compaction.
        message_count: usize,
    },

    /// Context compaction completed successfully.
    CompactionCompleted {
        /// Tokens consumed by the summary.
        summary_tokens: u64,
        /// Messages before compaction.
        messages_before: usize,
        /// Messages after compaction.
        messages_after: usize,
        /// Who wrote the summary, and for a provider call how much of the
        /// history its source carried. `None` only for a completion an
        /// earlier version recorded before it reported the source.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        summary_source: Option<crate::agent::compact::CompactionSummarySource>,
        /// Estimated history tokens the rewrite left, in the unit of
        /// `CompactionStarted::estimated_history_tokens`; comparing the two
        /// shows how much the compaction recovered. `None` for a completion
        /// recorded before 0.9.4, or when the rewritten history could not be
        /// measured.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        estimated_history_tokens_after: Option<u64>,
    },

    /// Context compaction failed (non-fatal — agent continues with uncompacted history).
    CompactionFailed { reason: CompactionFailureReason },

    // === Budget ===
    /// Budget warning (approaching limits)
    BudgetWarning {
        budget_type: BudgetType,
        used: u64,
        limit: u64,
        percent: f32,
    },

    // === Retry Events ===
    /// Retrying after a recoverable LLM failure.
    ///
    /// The typed schedule is the single owner of the retry facts (failure
    /// kind/provider/diagnostic and plan attempt/delay); display strings are
    /// derived from it, never carried beside it.
    ///
    /// `assistant_message_id` names the provider turn being retried. Retries
    /// reuse the id, so a consumer discards the live buffer it holds for that
    /// id and renders the retry's deltas in its place.
    Retrying {
        retry: LlmRetrySchedule,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        assistant_message_id: Option<crate::types::AssistantMessageId>,
    },

    // === Skill Events ===
    /// Skills resolved for this turn.
    SkillsResolved {
        skills: Vec<SkillKey>,
        injection_bytes: usize,
    },

    /// A skill reference could not be resolved.
    SkillResolutionFailed {
        /// Canonical structured skill identity/reference, when resolution had one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        skill_key: Option<SkillKey>,
        /// Structured reason for the failure. Display text is the `Display`
        /// projection of this typed reason, never a separately-carried field.
        reason: SkillResolutionFailureReason,
    },

    // === Interaction-Scoped Streaming ===
    /// An interaction completed successfully (terminal event for tap subscribers).
    InteractionComplete {
        interaction_id: crate::interaction::InteractionId,
        result: String,
        /// Structured output from the completed interaction, when schema
        /// extraction produced a typed value.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::types::deserialize_present_json_value"
        )]
        structured_output: Option<Value>,
    },

    /// An interaction reached an external callback boundary and is waiting for
    /// tool results before the session can continue.
    InteractionCallbackPending {
        interaction_id: crate::interaction::InteractionId,
        tool_name: String,
        args: Value,
        /// Complete pending callback set. Empty on legacy/single-call event
        /// producers; canonical runtime producers always populate it.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pending_tool_calls: Vec<crate::error::PendingCallbackToolCall>,
    },

    /// An interaction failed (terminal event for tap subscribers).
    InteractionFailed {
        interaction_id: crate::interaction::InteractionId,
        /// Typed failure cause. The human-readable string is the `Display`
        /// projection of this reason, never a separately-carried field.
        reason: InteractionFailureReason,
    },

    /// Some streaming events were dropped due to channel backpressure.
    /// Best-effort marker — the terminal event is authoritative.
    StreamTruncated { reason: StreamTruncationReason },

    /// Live tool configuration changed for this session.
    ToolConfigChanged { payload: ToolConfigChangedPayload },

    /// A background shell job completed (or failed/cancelled/timed out).
    BackgroundJobCompleted {
        job_id: String,
        display_name: String,
        terminal_status: BackgroundJobTerminalStatus,
        detail: String,
    },

    /// Released 0.8.10 generation-zero full-body compatibility row.
    ///
    /// Current writers must never emit this variant. It is decoded only by the
    /// one-time compatibility reconciliation path; receipt batches supersede
    /// the redundant body copy.
    TranscriptRewriteCommitted {
        session_id: SessionId,
        record: TranscriptRewriteRecord,
    },

    /// Receipt-only evidence for one non-empty ordered rewrite suffix.
    ///
    /// The sealed Session graph remains the singular body authority. The
    /// optional terminal assistant text is a delta-sized derived projection
    /// used to rebuild `summary.txt`; `None` explicitly removes a stale
    /// summary when the retained successor has no assistant text.
    TranscriptRewriteAuditReceiptCommitted {
        session_id: SessionId,
        receipt: TranscriptRewriteAuditReceiptBatch,
        final_assistant_text: Option<String>,
    },

    /// Provider-authored cache breakpoints were discarded at a turn commit.
    ///
    /// A cache breakpoint is an optimization artifact anchored to one exact
    /// committed transcript prefix. Ordinary transcript motion unbinds it, and
    /// dropping it costs caching for the turn - never the turn itself. This
    /// event is the host-observable record of that cost, so a degraded turn is
    /// a routed fact rather than a log line: the same turn still completes.
    ///
    /// `origin` on each discard separates inherited poison (persisted by an
    /// earlier turn) from this turn's own lowering disagreeing with the
    /// committed transcript. Those have different root causes and are
    /// indistinguishable without it.
    ProviderCacheBreakpointsDiscarded {
        session_id: SessionId,
        /// Proofs that still bind and remain durable evidence. A non-zero
        /// value means caching was weakened, not lost.
        retained: usize,
        /// Non-empty whenever this event is emitted.
        discarded: Vec<crate::provider_evidence::DiscardedCacheBreakpoint>,
    },

    /// Inbound peer content was committed into this session's context.
    ///
    /// Emitted as a pure projection of the typed transcript carrier
    /// ([`crate::types::SystemNoticeBlock::Comms`] with incoming direction)
    /// at the moment the agent commits it: a delivery appended to the
    /// transcript at run assembly, or a steer written into the running turn's
    /// transcript at a model boundary. One event per committed comms block, so
    /// a host taint tracker classifies peer ingestion from typed facts
    /// (canonical peer identity + the sender's signed content-taint
    /// declaration) instead of parsing rendered projection text.
    ///
    /// The event stream is best-effort observability (see `event_tap`); the
    /// transcript block remains the durable owner of these facts.
    PeerContentIngested {
        /// Typed comms notice kind (message, request, response progress or
        /// terminal, lifecycle).
        kind: crate::types::CommsNoticeKind,
        /// Canonical peer identity of the sender, when classification
        /// resolved one (`None` for carriers that hold no peer fact, e.g.
        /// machine-echoed terminal intents).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        peer: Option<crate::types::SystemNoticePeer>,
        /// Correlation id for request/response conventions.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        /// The sender's signed content-taint declaration, verbatim from the
        /// envelope. `None` means the sender made no declaration — a real
        /// third state that consumers must never coalesce into `Clean`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sender_taint: Option<crate::comms::SenderContentTaint>,
        /// The delivery id of an incoming peer message (the sender's envelope
        /// id, which `reply_to_peer` takes as `reply_to`), read from the same
        /// transcript block. `None` for other kinds and for deliveries that
        /// carry no id.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        delivery_id: Option<crate::interaction::InteractionId>,
    },

    /// One model turn's provider token accounting was absent.
    ///
    /// The routed form of the `unmeasured:turn_usage_accounting` marker. It
    /// states exactly one thing: the provider stream for this turn carried no
    /// normalized accounting, so no accounting axis advanced for it - no
    /// budget charge, no session usage, no presented-token update.
    ///
    /// It deliberately does NOT claim the turn completed. This is published at
    /// the model boundary, before the boundary effects and terminal hooks that
    /// can still fail the turn on their own (unrelated) grounds, and the
    /// absence of accounting is true either way. Whether the turn completed is
    /// owned by [`AgentEvent::TurnCompleted`] - whose `usage` is `None` on the
    /// turns this marker names - and a turn that fails afterwards publishes
    /// its own terminal fact.
    ///
    /// What this is not is a cause of failure. A number nobody has cannot
    /// invalidate an answer the user has already read; see
    /// [`crate::UnmeasuredTurnUsageAccounting`].
    TurnUsageAccountingUnmeasured {
        session_id: SessionId,
        unmeasured: crate::provider_evidence::UnmeasuredTurnUsageAccounting,
    },

    /// One model turn's accounting named a provider/model other than the
    /// request it answered.
    ///
    /// The routed form of the `disputed:turn_usage_accounting_identity`
    /// marker. Unlike [`AgentEvent::TurnUsageAccountingUnmeasured`] the
    /// counters exist and are internally consistent, so the token axis still
    /// advances on them; what is in dispute is attribution. The reported
    /// identity is published exactly as the adapter minted it and is never
    /// rewritten to the active identity.
    TurnUsageAccountingIdentityDisputed {
        session_id: SessionId,
        dispute: crate::provider_evidence::DisputedTurnUsageAccountingIdentity,
    },

    // Append new variants to preserve released implicit discriminants.
    ModelFallbackSkipped {
        retry: LlmRetrySchedule,
        target: crate::model_fallback::ModelFallbackSkippedTarget,
    },
    ModelFallbackStaged {
        retry: LlmRetrySchedule,
        previous: crate::SessionLlmIdentity,
        target: crate::SessionLlmIdentity,
    },
    ModelFallbackCommitted {
        retry: LlmRetrySchedule,
        previous: crate::SessionLlmIdentity,
        target: crate::SessionLlmIdentity,
    },
    ModelFallbackTargetFailed {
        previous: crate::SessionLlmIdentity,
        target: crate::SessionLlmIdentity,
        error: AgentErrorReport,
    },

    /// A durable runtime input joined the running turn at a cooperative model
    /// boundary: its typed conversation appends (for example a background
    /// job's persisted system notice delivered as a Steer) were written into
    /// the session transcript before the next model request of the same run.
    ///
    /// Emitted once, after the append is applied, so live streams and consoles
    /// see a mid-turn append without waiting for history. The appends commit
    /// with the run like tool results. If the image that carried them is later
    /// discarded (an uncommitted persistent run, or a compaction rollback),
    /// the runtime redelivers the input in exactly one follow-up turn, so
    /// consumers should reconcile against exact discard facts and canonical
    /// transcript history. A run terminal alone is not proof of discard.
    /// Request-only steers never emit it.
    BoundaryAppendApplied {
        /// The running turn the appends joined.
        run_id: crate::lifecycle::RunId,
        /// The runtime input that carried the appends.
        input_id: crate::lifecycle::InputId,
        /// Model projection of the appended transcript rows.
        content: crate::types::ContentInput,
        /// Number of transcript rows appended.
        append_count: u32,
        /// Exact canonical notice rows, in order within the applied append list.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        notices: Vec<crate::types::SystemNoticeMessage>,
        /// First appended row's offset in the image at application time.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        transcript_start: Option<u64>,
    },
    /// Existing durable-join authority resolved these applications as discarded.
    /// Published only after any required requeue persistence succeeds.
    BoundaryAppendsDiscarded(BoundaryAppendsDiscarded),
    /// The runtime closed one of this session's live channels for a typed
    /// cause (a media fault on its first assistant output). Published on the
    /// session event stream after the close commits, so every observer
    /// learns the cause and whether the session may reopen the channel with
    /// its retained context, without polling `live/status`.
    ///
    /// Appended after every released variant: declaration order is the
    /// implicit discriminant (the xtask `released_enum_ordinals` test).
    LiveChannelClosed {
        session_id: SessionId,
        channel_id: String,
        reason: LiveChannelCloseReason,
        reopen_recommended: bool,
    },

    /// A real operation returned, but its protected audit outcome could not
    /// be retained. This safe diagnostic is nonterminal and grants no retry.
    OperationObservationFailed {
        operation_id: crate::OperationId,
        phase: crate::authorization::OperationObservationPhase,
    },
    /// A hook prerequisite was refused before target code entered.
    HookLaunchRefused {
        hook_id: HookId,
        point: HookPoint,
        reason: HookFailureReason,
        /// Exact attempted tool call, when this hook belongs to one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool_use_id: Option<String>,
    },
    /// One provider attempt of a turn that carries a reasoning-effort
    /// preference: what the batch requested, what the attempt's baseline
    /// request already said, and the level judged for the attempt. Emitted
    /// per prepared request, so a turn whose attempts differ reports each
    /// one; never a turn-level claim. A model-fallback attempt is reported
    /// once its fallback is committed and is judged as every request on the
    /// target is, on the route the target's client observes; an attempt
    /// that is skipped before its request reports nothing.
    /// `RequestReasoningEffortResolved` is the authoritative record of what
    /// a request was sent with.
    RequestReasoningLowered {
        /// The provider turn this attempt belongs to; absent for a
        /// model-fallback attempt (see `fallback_attempt`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turn_number: Option<u32>,
        /// The failed attempt this model-fallback attempt replaces.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fallback_attempt: Option<u32>,
        /// The selected model's provider, when the registry knows it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        provider: Option<crate::Provider>,
        /// The selected model, when the registry knows it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        /// The batch's resolved preference.
        requested: crate::lifecycle::run_primitive::ReasoningBatchDisposition,
        /// What the baseline request said about effort.
        baseline: crate::lifecycle::run_primitive::ReasoningLoweringBaseline,
        /// What this attempt sent; absent when the batch applies no level.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        outcome: Option<crate::lifecycle::run_primitive::ReasoningLoweringOutcome>,
    },
    /// A durable run resumed from its run cursor, in place of `run_started`:
    /// after a restart, or in the same process once a store fence gap that
    /// suspended it ended. The same run continues under its run id, and its
    /// terminal follows as for any run.
    ///
    /// At `tools_pending` the run takes the round's staged assistant message
    /// as the model's response and dispatches its tool calls again under
    /// their call ids; nothing is published again for the staged message (no
    /// `tool_call_requested`, no `turn_completed`). At `awaiting_model` the
    /// run continues with its next model call, after the last committed
    /// round.
    RunResumed {
        session_id: SessionId,
        run_id: crate::lifecycle::RunId,
        /// The cursor's round: at `tools_pending` the round whose calls are
        /// dispatched again, at `awaiting_model` the last committed round.
        round: u64,
        resume_point: RunResumePointKind,
        /// The session's provider-neutral `reasoning_effort` level as it
        /// resolves on the session's route when the run resumes; absent
        /// when the session sets no level (see `run_started`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reasoning_effort: Option<crate::ReasoningEffortResolution>,
    },
    /// One model request of a run carried some of the run's own tool results
    /// shortened, for that request only: with them whole the request was over
    /// the provider's request-body cap, or its forecast was over the model's
    /// context window, and no compaction made room (a compaction inside a run
    /// keeps the run's request and newest round).
    ///
    /// Each named result kept the head of its text, media as placeholders,
    /// with a marker naming the call that the model reads. The stored
    /// transcript keeps every result whole. With the default compactor the
    /// next run's first check then compacts the whole transcript once; with
    /// compaction off the request is still bounded and nothing is recorded.
    /// Published before the request is sent, once for each request that
    /// carries a bound.
    ToolResultsBoundedForRequest {
        /// The run whose request carried the results shortened.
        run_id: crate::lifecycle::RunId,
        /// The results the request carried shortened, in request order.
        results: Vec<BoundedToolResult>,
        /// The limit that set how much of each result the request kept.
        axis: ToolResultBoundAxis,
    },
    /// The compaction check that consumed a host's compaction request
    /// (`MeerkatMachine::request_compaction`: JSON-RPC `session/compact` and
    /// `mob/compact_member`) compacted nothing.
    ///
    /// A check that compacts at the request publishes the ordinary
    /// `compaction_started`, then `compaction_completed` or
    /// `compaction_failed`. When the check has nothing to compact, it
    /// publishes this event instead, so the host can tell that the request
    /// was consumed and that nothing was compacted. Published at that check,
    /// before its model request is sent. A check that consumed no request
    /// publishes nothing new.
    RequestedCompactionSkipped {
        /// The run whose compaction check consumed the request.
        run_id: crate::lifecycle::RunId,
        /// Why the check compacted nothing.
        reason: RequestedCompactionSkipReason,
    },

    /// An operator-instruction entry of this session was applied. It reports
    /// the instructions now in effect for the live session, not their
    /// durability: the delta entry a fresh run start appended is published
    /// once the run whose start appended it starts, and the snapshot entry a
    /// compaction folded the session's entry rows into once that compaction
    /// commits (for a staged memory projection, when the runtime commits it,
    /// right after its `CompactionCompleted`; a compaction rolled back before
    /// its commit is never observed, and its entry sequence goes to the next
    /// entry). A restart before the entry is durable (the run's first
    /// checkpoint, or the projection's commit) applies the changes again at
    /// the next fresh run start and publishes this event again.
    ///
    /// An observation only, projected from the entry row's typed identity:
    /// the session's operator-instruction status read is the authority on
    /// what is in effect. A run that never starts takes its entry back, so
    /// the changes stay pending and a later run start applies them again.
    ///
    /// Appended after every released variant: declaration order is the
    /// implicit discriminant (the xtask `released_enum_ordinals` test).
    OperatorInstructionsApplied {
        session_id: SessionId,
        /// Strictly increasing per session, across deltas and snapshots.
        entry_sequence: u64,
        kind: crate::InstructionEntryKind,
        /// The run whose start applied the entry; none for a snapshot of
        /// what was already in effect.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run_id: Option<crate::lifecycle::RunId>,
        /// The whole active set after the entry, sorted by slot.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        active: Vec<crate::InstructionActiveRef>,
        /// A delta's changes, sorted by slot; empty for a snapshot.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        changes: Vec<crate::InstructionChange>,
    },
    /// One provider request was sent with the session's provider-neutral
    /// `reasoning_effort` level: the level the request named, the level
    /// sent, the model, the route and the provider fields it was written
    /// to. Published once for each request that was handed to the provider
    /// (a turn's request, an extraction request, a compaction summary
    /// request, a controller request, a model-fallback attempt), after the
    /// request settled; a request refused before it was sent reports
    /// nothing. Requests of a session that sets no level report nothing.
    /// The event states what was sent, never what was planned: a request
    /// that is prepared again (after a route change, say) reports the
    /// resolution of the preparation that was sent.
    ///
    /// Appended after every released variant: declaration order is the
    /// implicit discriminant (the xtask `released_enum_ordinals` test).
    RequestReasoningEffortResolved {
        /// The provider turn the request belongs to; absent for a request
        /// outside a turn (a compaction summary).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turn_number: Option<u32>,
        /// Set when the request is a model-fallback attempt: the failed
        /// attempt it replaces.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fallback_attempt: Option<u32>,
        /// What the request was sent with.
        resolution: crate::ReasoningEffortResolution,
    },
}

/// One tool result a model request carried shortened, as
/// [`AgentEvent::ToolResultsBoundedForRequest`] names it.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoundedToolResult {
    /// The call the result answers.
    pub tool_use_id: String,
    /// The tool the call named.
    pub tool_name: String,
    /// Bytes of the result's text the request carried: its head.
    pub kept_bytes: u64,
    /// Bytes of the result's whole text, media as placeholders. The stored
    /// transcript keeps the result whole.
    pub total_bytes: u64,
}

/// The limit a model request was over with the run's own tool results
/// whole, as [`AgentEvent::ToolResultsBoundedForRequest`] reports it.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ToolResultBoundAxis {
    /// The provider's request-body byte cap.
    RequestBytes,
    /// The model's context window less the request's output reserve, or the
    /// model's input ceiling.
    ContextWindow,
}

/// Where a resumed run continues, as [`AgentEvent::RunResumed`] reports it.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum RunResumePointKind {
    /// The round's first commit staged its assistant message; its tool calls
    /// are dispatched again.
    ToolsPending,
    /// The round's second commit landed; the run continues with its next
    /// model call.
    AwaitingModel,
}

impl From<&crate::session::RunResumePoint> for RunResumePointKind {
    fn from(point: &crate::session::RunResumePoint) -> Self {
        match point {
            crate::session::RunResumePoint::ToolsPending { .. }
            | crate::session::RunResumePoint::ToolsPendingWithRefusals(_) => Self::ToolsPending,
            crate::session::RunResumePoint::AwaitingModel => Self::AwaitingModel,
        }
    }
}

/// Why the compaction check that consumed a host's compaction request
/// compacted nothing, as [`AgentEvent::RequestedCompactionSkipped`] reports
/// it. The vocabulary may grow.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum RequestedCompactionSkipReason {
    /// The check came before the session's first model request, when the
    /// session has nothing to compact yet.
    FirstModelRequest,
    /// A run in flight keeps its request and its newest round, and nothing
    /// else was left to fold.
    NothingToFold,
}

/// Exact negative application fact projected from durable boundary join resolution.
///
/// This does not terminalize an input or invalidate a later application in a
/// different run. A canonical retained history row remains authoritative.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoundaryAppendsDiscarded {
    pub session_id: SessionId,
    pub run_id: crate::lifecycle::RunId,
    pub input_ids: Vec<crate::lifecycle::InputId>,
}

impl AgentEvent {
    /// The observation of an applied operator-instruction entry
    /// ([`AgentEvent::OperatorInstructionsApplied`]), projected from the
    /// entry row's typed identity.
    pub(crate) fn operator_instructions_applied(
        session_id: SessionId,
        entry: &crate::InstructionEntryIdentity,
    ) -> Self {
        Self::OperatorInstructionsApplied {
            session_id,
            entry_sequence: entry.entry_sequence(),
            kind: entry.kind(),
            run_id: entry.run_id().cloned(),
            active: entry.active().to_vec(),
            changes: entry.changes().to_vec(),
        }
    }

    /// The assistant message this event belongs to or references, when the
    /// event carries one.
    ///
    /// Message-scoped live events (`turn_started`, `reasoning_delta`,
    /// `reasoning_complete`, `text_delta`, `text_complete`,
    /// `server_tool_content`, `assistant_image_appended`, `turn_completed`,
    /// `retrying`) name the message they stream or close; `run_completed`
    /// names the message whose text its `result` repeats. Every other event,
    /// and every event written before 0.8.45, returns `None`.
    #[must_use]
    pub fn assistant_message_id(&self) -> Option<crate::types::AssistantMessageId> {
        match self {
            Self::TurnStarted {
                assistant_message_id,
                ..
            }
            | Self::ReasoningDelta {
                assistant_message_id,
                ..
            }
            | Self::ReasoningComplete {
                assistant_message_id,
                ..
            }
            | Self::TextDelta {
                assistant_message_id,
                ..
            }
            | Self::TextComplete {
                assistant_message_id,
                ..
            }
            | Self::ServerToolContent {
                assistant_message_id,
                ..
            }
            | Self::AssistantImageAppended {
                assistant_message_id,
                ..
            }
            | Self::TurnCompleted {
                assistant_message_id,
                ..
            }
            | Self::Retrying {
                assistant_message_id,
                ..
            }
            | Self::RunCompleted {
                assistant_message_id,
                ..
            } => *assistant_message_id,
            _ => None,
        }
    }

    pub fn background_job_completed(
        job_id: impl Into<String>,
        display_name: impl Into<String>,
        terminal_status: BackgroundJobTerminalStatus,
        detail: impl Into<String>,
    ) -> Self {
        Self::BackgroundJobCompleted {
            job_id: job_id.into(),
            display_name: display_name.into(),
            terminal_status,
            detail: detail.into(),
        }
    }
}

/// Scope attribution frame for multi-agent streaming.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "scope", rename_all = "snake_case")]
#[non_exhaustive]
pub enum StreamScopeFrame {
    /// Top-level primary session scope.
    Primary { session_id: String },
    /// Mob member scope for flow dispatch turns.
    MobMember {
        flow_run_id: String,
        agent_identity: String,
        #[cfg_attr(feature = "schema", schemars(skip))]
        #[serde(default, skip_serializing)]
        agent_runtime_id: Option<String>,
        #[cfg_attr(feature = "schema", schemars(skip))]
        #[serde(default, skip_serializing)]
        fence_token: Option<u64>,
        #[cfg_attr(feature = "schema", schemars(skip))]
        #[serde(default, skip_serializing)]
        generation: Option<u64>,
    },
}

/// Attributed stream event wrapper for multi-agent streaming.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScopedAgentEvent {
    pub scope_id: String,
    pub scope_path: Vec<StreamScopeFrame>,
    pub event: AgentEvent,
}

impl ScopedAgentEvent {
    /// Build a scoped event from a scope path and payload event.
    pub fn new(scope_path: Vec<StreamScopeFrame>, event: AgentEvent) -> Self {
        let scope_id = Self::scope_id_from_path(&scope_path);
        Self {
            scope_id,
            scope_path,
            event,
        }
    }

    /// Build a primary-scoped event for a top-level session event.
    pub fn primary(session_id: impl Into<String>, event: AgentEvent) -> Self {
        Self::new(
            vec![StreamScopeFrame::Primary {
                session_id: session_id.into(),
            }],
            event,
        )
    }

    /// Append one scope frame and recompute scope_id deterministically.
    pub fn append_scope(mut self, frame: StreamScopeFrame) -> Self {
        self.scope_path.push(frame);
        self.scope_id = Self::scope_id_from_path(&self.scope_path);
        self
    }

    /// Deterministic canonical selector from scope path.
    ///
    /// Formats:
    /// - `primary`
    /// - `mob:<agent_identity>`
    pub fn scope_id_from_path(path: &[StreamScopeFrame]) -> String {
        if path.is_empty() {
            return "primary".to_string();
        }
        let mut segments: Vec<String> = Vec::with_capacity(path.len());
        for frame in path {
            match frame {
                StreamScopeFrame::Primary { .. } => segments.push("primary".to_string()),
                StreamScopeFrame::MobMember { agent_identity, .. } => {
                    segments.push(format!("mob:{agent_identity}"));
                }
            }
        }
        segments.join("/")
    }
}

/// Type of budget being tracked
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BudgetType {
    Tokens,
    Time,
    ToolCalls,
}

/// Configuration for formatting verbose event output.
#[derive(Debug, Clone, Copy)]
pub struct VerboseEventConfig {
    pub max_tool_args_bytes: usize,
    pub max_tool_result_bytes: usize,
    pub max_text_bytes: usize,
}

impl Default for VerboseEventConfig {
    fn default() -> Self {
        Self {
            max_tool_args_bytes: 100,
            max_tool_result_bytes: 200,
            max_text_bytes: 500,
        }
    }
}

/// Format an agent event using default verbose formatting rules.
pub fn format_verbose_event(event: &AgentEvent) -> Option<String> {
    format_verbose_event_with_config(event, &VerboseEventConfig::default())
}

/// Format an agent event using custom verbose formatting rules.
pub fn format_verbose_event_with_config(
    event: &AgentEvent,
    config: &VerboseEventConfig,
) -> Option<String> {
    match event {
        AgentEvent::TurnStarted { turn_number, .. } => {
            Some(format!("\n━━━ Turn {} ━━━", turn_number + 1))
        }
        AgentEvent::ToolCallRequested { name, args, .. } => {
            let args_str = serde_json::to_string(args).unwrap_or_default();
            let args_preview = truncate_preview(&args_str, config.max_tool_args_bytes);
            Some(format!("  → Calling tool: {name} {args_preview}"))
        }
        AgentEvent::ToolExecutionCompleted {
            name,
            is_error,
            duration_ms,
            ..
        } => {
            let status = if *is_error { "✗" } else { "✓" };
            Some(format!("  {status} {name} ({duration_ms}ms)"))
        }
        AgentEvent::ToolResultReceived { content, .. } => {
            let result_text = crate::types::text_content(content);
            (!result_text.is_empty()).then(|| {
                format!(
                    "    {}",
                    truncate_preview(&result_text, config.max_tool_result_bytes)
                )
            })
        }
        AgentEvent::TurnCompleted {
            stop_reason, usage, ..
        } => Some(match usage {
            Some(usage) => format!(
                "  ── Turn complete: {stop_reason:?}, {}",
                turn_usage_summary(usage)
            ),
            // Absent accounting must read as absent. Rendering `0 in / 0 out`
            // would turn "no answer" into a wrong answer that looks right.
            None => format!("  ── Turn complete: {stop_reason:?} (tokens unmeasured)"),
        }),
        AgentEvent::ExtractionSucceeded {
            request_usage,
            origin: StructuredOutputOrigin::FinalReply,
            ..
        } => Some(extraction_verbose_lines(
            "  ✓ Structured output validated from the final reply (no extraction request)"
                .to_string(),
            request_usage,
        )),
        AgentEvent::ExtractionSucceeded { request_usage, .. } => Some(extraction_verbose_lines(
            "  ✓ Extraction succeeded".to_string(),
            request_usage,
        )),
        AgentEvent::ExtractionFailed {
            reason,
            request_usage,
            ..
        } => Some(extraction_verbose_lines(
            format!(
                "  ✗ Extraction failed: {}",
                truncate_preview(reason, config.max_text_bytes)
            ),
            request_usage,
        )),
        AgentEvent::TextComplete { content, .. } => {
            if content.is_empty() {
                None
            } else {
                let preview = truncate_preview(content, config.max_text_bytes);
                Some(format!("  💬 Response: {preview}"))
            }
        }
        AgentEvent::ReasoningComplete { content, .. } => {
            if content.is_empty() {
                None
            } else {
                let preview = truncate_preview(content, config.max_text_bytes);
                Some(format!("  💭 Thinking: {preview}"))
            }
        }
        AgentEvent::Retrying { retry, .. } => Some(format!(
            "  ⟳ Retry {}/{}: {} (waiting {}ms)",
            retry.plan.attempt,
            retry.plan.max_retries,
            retry.failure.message,
            retry.plan.selected_delay_ms
        )),
        AgentEvent::OperationObservationFailed {
            operation_id,
            phase,
        } => Some(format!(
            "  Operation {operation_id} audit {phase:?} was not retained; physical result unchanged"
        )),
        AgentEvent::BudgetWarning {
            budget_type,
            used,
            limit,
            percent,
        } => Some(format!(
            "  ⚠ Budget warning: {:?} at {:.0}% ({}/{})",
            budget_type,
            percent * 100.0,
            used,
            limit
        )),
        AgentEvent::CompactionStarted {
            input_tokens,
            estimated_history_tokens,
            message_count,
        } => Some(format!(
            "  ⟳ Compaction started: {input_tokens} input tokens, ~{estimated_history_tokens} history tokens, {message_count} messages"
        )),
        AgentEvent::CompactionCompleted {
            summary_tokens,
            messages_before,
            messages_after,
            summary_source,
            estimated_history_tokens_after,
        } => {
            let source = match summary_source {
                Some(crate::agent::compact::CompactionSummarySource::ProviderCall {
                    source_bound: crate::compact::SummarizationSourceBound::Trimmed { .. },
                }) => ", from a trimmed source".to_string(),
                Some(crate::agent::compact::CompactionSummarySource::ProviderCall {
                    source_bound:
                        crate::compact::SummarizationSourceBound::RequestsOnly { kept, of },
                }) => format!(", from the newest {kept} of {of} user requests"),
                _ => String::new(),
            };
            let left = estimated_history_tokens_after
                .map(|tokens| format!(", ~{tokens} history tokens left"))
                .unwrap_or_default();
            Some(format!(
                "  ✓ Compaction complete: {messages_before} → {messages_after} messages, {summary_tokens} summary tokens{source}{left}"
            ))
        }
        AgentEvent::CompactionFailed { reason } => {
            Some(format!("  ✗ Compaction failed (continuing): {reason}"))
        }
        AgentEvent::BackgroundJobCompleted {
            job_id,
            display_name,
            terminal_status,
            detail,
            ..
        } => {
            let status = terminal_status.as_str();
            Some(format!(
                "  BG job {job_id} ({display_name}) {status}: {detail}"
            ))
        }
        AgentEvent::TranscriptRewriteCommitted { session_id, record } => Some(format!(
            "  transcript rewrite committed for {session_id}: {} -> {} ({})",
            record.commit.parent_revision, record.commit.revision, record.commit.reason.kind
        )),
        AgentEvent::TranscriptRewriteAuditReceiptCommitted {
            session_id,
            receipt,
            ..
        } => Some(format!(
            "  transcript rewrite receipt committed for {session_id}: {} ordered occurrence(s)",
            receipt.commits().len()
        )),
        AgentEvent::InteractionCallbackPending {
            tool_name, args, ..
        } => Some(format!(
            "  ⧖ Callback pending: {tool_name} {}",
            truncate_preview(&args.to_string(), config.max_tool_args_bytes)
        )),
        AgentEvent::ProviderCacheBreakpointsDiscarded {
            retained,
            discarded,
            ..
        } => Some(format!(
            "  ⚠ Cache breakpoints discarded (continuing): {} dropped, {retained} still binding",
            discarded.len()
        )),
        AgentEvent::TurnUsageAccountingUnmeasured { unmeasured, .. } => Some(format!(
            "  ⚠ Turn usage accounting unmeasured (turn committed): {unmeasured}"
        )),
        AgentEvent::TurnUsageAccountingIdentityDisputed { dispute, .. } => Some(format!(
            "  ⚠ Turn usage accounting identity disputed (counters kept as reported): {dispute}"
        )),
        AgentEvent::ToolResultsBoundedForRequest { results, axis, .. } => {
            let limit = match axis {
                ToolResultBoundAxis::RequestBytes => "the provider's request cap",
                ToolResultBoundAxis::ContextWindow => "the model's context window",
            };
            let shortened = results
                .iter()
                .map(|result| {
                    format!(
                        "{} ({}) {} of {} bytes",
                        result.tool_name, result.tool_use_id, result.kept_bytes, result.total_bytes
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            Some(format!(
                "  Tool results shortened for this request to fit {limit}, kept whole in the \
                 session: {shortened}"
            ))
        }
        AgentEvent::RequestedCompactionSkipped { reason, .. } => {
            let why = match reason {
                RequestedCompactionSkipReason::FirstModelRequest => {
                    "the session had made no model request yet"
                }
                RequestedCompactionSkipReason::NothingToFold => {
                    "nothing to fold outside the open run's request and newest round"
                }
            };
            Some(format!(
                "  Requested compaction consumed, nothing compacted: {why}"
            ))
        }
        // A model fallback: which target was selected, which one was not
        // used and why, and which one the run goes on with.
        AgentEvent::ModelFallbackStaged {
            previous, target, ..
        } => Some(format!(
            "  ↪ Model fallback staged: {}:{} → {}:{}",
            previous.provider.as_str(),
            previous.model,
            target.provider.as_str(),
            target.model
        )),
        AgentEvent::ModelFallbackSkipped { target, .. } => Some(format!(
            "  ↪ Model fallback skipped: {}:{} ({})",
            target.identity.provider.as_str(),
            target.identity.model,
            target.reason.as_str()
        )),
        AgentEvent::ModelFallbackCommitted {
            previous, target, ..
        } => Some(format!(
            "  ↪ Model fallback committed: {}:{} → {}:{}",
            previous.provider.as_str(),
            previous.model,
            target.provider.as_str(),
            target.model
        )),
        AgentEvent::ModelFallbackTargetFailed { target, error, .. } => Some(format!(
            "  ↪ Model fallback target failed: {}:{}: {}",
            target.provider.as_str(),
            target.model,
            truncate_preview(&error.message, config.max_text_bytes)
        )),
        _ => None,
    }
}

/// One-line token summary of a normalized usage total, such as a run's
/// `run_usage`: `1234 tokens (1200 in / 34 out, 900 cached, 12 reasoning)`.
///
/// The input component is read as-is, so it must already be on the
/// presented-input denominator ([`crate::types::CumulativeUsage`]); for one
/// provider call use [`turn_usage_summary`]. The cached and reasoning parts
/// appear only when a call reported them, and cache writes only when there
/// were some (Anthropic reports a zero on every call that wrote nothing).
pub fn usage_summary(usage: &crate::types::Usage) -> String {
    let mut details = format!("{} in / {} out", usage.input_tokens, usage.output_tokens);
    if let Some(cached) = usage.cache_read_tokens {
        details.push_str(&format!(", {cached} cached"));
    }
    if let Some(written) = usage.cache_creation_tokens.filter(|written| *written > 0) {
        details.push_str(&format!(", {written} cache write"));
    }
    if let Some(reasoning) = usage.reasoning_tokens {
        details.push_str(&format!(", {reasoning} reasoning"));
    }
    format!("{} tokens ({details})", usage.total_tokens())
}

/// [`usage_summary`] for one provider call, on the presented-input
/// denominator the run total uses, so the per-call lines of a run add up to
/// its total on every provider (a raw Anthropic `input_tokens` would not).
pub fn turn_usage_summary(usage: &crate::types::TurnUsage) -> String {
    let mut normalized = crate::types::CumulativeUsage::default();
    normalized.add_turn(usage);
    usage_summary(normalized.as_usage())
}

fn extraction_verbose_lines(status: String, request_usage: &[crate::types::TurnUsage]) -> String {
    let mut lines = status;
    for (index, usage) in request_usage.iter().enumerate() {
        lines.push_str(&format!(
            "\n  ── Extraction request {}: {}",
            index + 1,
            turn_usage_summary(usage)
        ));
    }
    lines
}

fn truncate_preview(input: &str, max_bytes: usize) -> String {
    if input.len() <= max_bytes {
        return input.to_string();
    }
    format!("{}...", truncate_str(input, max_bytes))
}

fn truncate_str(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let truncate_at = s
        .char_indices()
        .take_while(|(i, _)| *i < max_bytes)
        .last()
        .map_or(0, |(i, c)| i + c.len_utf8());
    &s[..truncate_at]
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn empty_provider_response_reader_requires_the_explicit_code_and_kind() {
        use crate::error::LlmProviderErrorCause::EmptyProviderResponse;

        let error = AgentError::llm_empty_response("mock");
        let metadata = TurnErrorMetadata::retry_exhausted_from_llm_error(&error).unwrap();
        let wire = serde_json::to_value(metadata).unwrap();
        let read = |wire| {
            serde_json::from_value::<TurnErrorMetadata>(wire)
                .unwrap()
                .provider_error_cause()
        };
        assert_eq!(read(wire.clone()), Some(EmptyProviderResponse));
        let mut other_kind = wire.clone();
        other_kind["reason"]["provider_error_kind"] = serde_json::json!("server_error");
        assert_eq!(read(other_kind), None);
        for details in [
            serde_json::json!({"reason": "provider completed without user-visible text, images, or tool calls"}),
            serde_json::json!({"cause": "a_future_code"}),
            serde_json::json!({"cause": {"empty_provider_response": null}}),
        ] {
            let mut wire = wire.clone();
            wire["reason"]["provider_error"] = details;
            assert_eq!(read(wire), None);
        }
    }

    /// A resumed run's announcement carries its run, its cursor's round and
    /// where it continues, under its own wire name, and reads back unchanged.
    #[test]
    fn run_resumed_has_its_own_wire_name_and_round_trips() {
        let run_id = crate::lifecycle::RunId::new();
        let event = AgentEvent::RunResumed {
            reasoning_effort: None,
            session_id: SessionId::new(),
            run_id: run_id.clone(),
            round: 2,
            resume_point: RunResumePointKind::ToolsPending,
        };
        assert_eq!(agent_event_type(&event), "run_resumed");
        let wire = serde_json::to_value(&event).unwrap();
        assert_eq!(wire["type"], "run_resumed");
        assert_eq!(wire["round"], 2);
        assert_eq!(wire["resume_point"], "tools_pending");
        let parsed: AgentEvent = serde_json::from_value(wire).unwrap();
        assert!(matches!(
            parsed,
            AgentEvent::RunResumed {
                run_id: parsed_run,
                round: 2,
                resume_point: RunResumePointKind::ToolsPending,
                ..
            } if parsed_run == run_id
        ));
        assert_eq!(
            serde_json::to_value(RunResumePointKind::AwaitingModel).unwrap(),
            "awaiting_model"
        );
    }

    /// A request that carried its run's own results shortened is announced
    /// under its own wire name, naming each call, both sizes and the limit,
    /// and reads back unchanged.
    #[test]
    fn tool_results_bounded_for_request_has_its_own_wire_name_and_round_trips() {
        let run_id = crate::lifecycle::RunId::new();
        let bounded = BoundedToolResult {
            tool_use_id: "tc_1".to_string(),
            tool_name: "list_records".to_string(),
            kept_bytes: 4_096,
            total_bytes: 400_000,
        };
        let event = AgentEvent::ToolResultsBoundedForRequest {
            run_id: run_id.clone(),
            results: vec![bounded.clone()],
            axis: ToolResultBoundAxis::ContextWindow,
        };
        assert_eq!(agent_event_type(&event), "tool_results_bounded_for_request");
        let wire = serde_json::to_value(&event).unwrap();
        assert_eq!(
            wire,
            serde_json::json!({
                "type": "tool_results_bounded_for_request",
                "run_id": run_id,
                "results": [{
                    "tool_use_id": "tc_1",
                    "tool_name": "list_records",
                    "kept_bytes": 4_096,
                    "total_bytes": 400_000,
                }],
                "axis": "context_window",
            })
        );
        let AgentEvent::ToolResultsBoundedForRequest {
            run_id: parsed_run,
            results,
            axis,
        } = serde_json::from_value::<AgentEvent>(wire).unwrap()
        else {
            panic!("the notice reads back as itself");
        };
        assert_eq!(parsed_run, run_id);
        assert_eq!(results, vec![bounded]);
        assert_eq!(axis, ToolResultBoundAxis::ContextWindow);
        assert_eq!(
            serde_json::to_value(ToolResultBoundAxis::RequestBytes).unwrap(),
            "request_bytes"
        );
    }

    /// A check that consumed a host's compaction request and compacted
    /// nothing says so under its own wire name, with the run and the reason,
    /// and reads back unchanged.
    #[test]
    fn requested_compaction_skipped_has_its_own_wire_name_and_round_trips() {
        let run_id = crate::lifecycle::RunId::new();
        let event = AgentEvent::RequestedCompactionSkipped {
            run_id: run_id.clone(),
            reason: RequestedCompactionSkipReason::FirstModelRequest,
        };
        assert_eq!(agent_event_type(&event), "requested_compaction_skipped");
        let wire = serde_json::to_value(&event).unwrap();
        assert_eq!(
            wire,
            serde_json::json!({
                "type": "requested_compaction_skipped",
                "run_id": run_id,
                "reason": "first_model_request",
            })
        );
        let AgentEvent::RequestedCompactionSkipped {
            run_id: parsed_run,
            reason,
        } = serde_json::from_value::<AgentEvent>(wire).unwrap()
        else {
            panic!("the event reads back as itself");
        };
        assert_eq!(parsed_run, run_id);
        assert_eq!(reason, RequestedCompactionSkipReason::FirstModelRequest);
        assert_eq!(
            serde_json::to_value(RequestedCompactionSkipReason::NothingToFold).unwrap(),
            "nothing_to_fold"
        );
    }

    /// The applied-instructions observation has its own wire name, carries
    /// the entry's identity fields and reads back as itself; a snapshot with
    /// nothing in effect omits its empty sets and run.
    #[test]
    fn operator_instructions_applied_has_its_own_wire_name_and_round_trips() {
        let session_id = SessionId::new();
        let run_id = crate::lifecycle::RunId::new();
        let namespace = crate::InstructionNamespace::new("host").unwrap();
        let key = crate::InstructionKey::new("tone").unwrap();
        let revision = crate::InstructionRevision::new(2).unwrap();
        let digest = crate::InstructionContentDigest::for_body("Be brief.");
        let event = AgentEvent::OperatorInstructionsApplied {
            session_id: session_id.clone(),
            entry_sequence: 3,
            kind: crate::InstructionEntryKind::Delta,
            run_id: Some(run_id.clone()),
            active: vec![crate::InstructionActiveRef {
                namespace: namespace.clone(),
                key: key.clone(),
                revision,
                content_sha256: digest.clone(),
                body_bytes: 9,
            }],
            changes: vec![crate::InstructionChange::Activate {
                namespace,
                key,
                revision,
                supersedes: None,
                content_sha256: digest,
                body_bytes: 9,
            }],
        };
        assert_eq!(agent_event_type(&event), "operator_instructions_applied");
        let wire = serde_json::to_value(&event).unwrap();
        assert_eq!(wire["type"], "operator_instructions_applied");
        assert_eq!(wire["entry_sequence"], 3);
        assert_eq!(wire["kind"], "delta");
        assert_eq!(wire["run_id"], serde_json::to_value(&run_id).unwrap());
        assert_eq!(wire["changes"][0]["change"], "activate");
        assert_eq!(wire["active"][0]["revision"], 2);
        let parsed: AgentEvent = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(serde_json::to_value(&parsed).unwrap(), wire);

        let empty_snapshot = AgentEvent::OperatorInstructionsApplied {
            session_id: session_id.clone(),
            entry_sequence: 4,
            kind: crate::InstructionEntryKind::Snapshot,
            run_id: None,
            active: Vec::new(),
            changes: Vec::new(),
        };
        assert_eq!(
            serde_json::to_value(&empty_snapshot).unwrap(),
            serde_json::json!({
                "type": "operator_instructions_applied",
                "session_id": session_id,
                "entry_sequence": 4,
                "kind": "snapshot",
            })
        );
    }

    /// A completion recorded before the summary source existed still reads,
    /// with no source, and writes back to the same bytes; a current one
    /// carries the typed source on the wire.
    #[test]
    fn compaction_completed_summary_source_is_typed_and_backward_compatible() {
        let legacy = serde_json::json!({
            "type": "compaction_completed",
            "summary_tokens": 5,
            "messages_before": 9,
            "messages_after": 2,
        });
        let parsed: AgentEvent = serde_json::from_value(legacy.clone()).unwrap();
        assert!(matches!(
            parsed,
            AgentEvent::CompactionCompleted {
                summary_source: None,
                estimated_history_tokens_after: None,
                ..
            }
        ));
        assert_eq!(serde_json::to_value(&parsed).unwrap(), legacy);

        let current = AgentEvent::CompactionCompleted {
            summary_tokens: 5,
            messages_before: 9,
            messages_after: 2,
            summary_source: Some(
                crate::agent::compact::CompactionSummarySource::ProviderCall {
                    source_bound: crate::compact::SummarizationSourceBound::RequestsOnly {
                        kept: 3,
                        of: 40,
                    },
                },
            ),
            estimated_history_tokens_after: Some(61_234),
        };
        assert_eq!(
            serde_json::to_value(&current).unwrap(),
            serde_json::json!({
                "type": "compaction_completed",
                "summary_tokens": 5,
                "messages_before": 9,
                "messages_after": 2,
                "summary_source": {
                    "kind": "provider_call",
                    "source_bound": {"kind": "requests_only", "kept": 3, "of": 40},
                },
                "estimated_history_tokens_after": 61234,
            })
        );
        assert!(matches!(
            serde_json::from_value::<AgentEvent>(serde_json::to_value(&current).unwrap()).unwrap(),
            AgentEvent::CompactionCompleted {
                estimated_history_tokens_after: Some(61_234),
                ..
            }
        ));
        assert_eq!(
            serde_json::to_value(
                crate::agent::compact::CompactionSummarySource::ProviderCall {
                    source_bound: crate::compact::SummarizationSourceBound::Trimmed {
                        through: crate::compact::SummarizationTrimStage::UserRequests,
                    },
                }
            )
            .unwrap(),
            serde_json::json!({
                "kind": "provider_call",
                "source_bound": {"kind": "trimmed", "through": "user_requests"},
            })
        );
        assert_eq!(
            serde_json::to_value(crate::agent::compact::CompactionSummarySource::HostCurator)
                .unwrap(),
            serde_json::json!({"kind": "host_curator"})
        );
    }

    #[test]
    fn message_scoped_events_are_backward_compatible_and_carry_the_id() {
        // 0.8.44 payloads carry no identity; they parse to `None` and
        // re-serialize to the exact same bytes.
        for legacy in [
            r#"{"type":"turn_started","turn_number":3}"#,
            r#"{"type":"text_delta","delta":"he"}"#,
            r#"{"type":"text_complete","content":"hello"}"#,
            r#"{"type":"reasoning_delta","delta":"hm"}"#,
            r#"{"type":"reasoning_complete","content":"hm"}"#,
            r#"{"type":"turn_completed","stop_reason":"end_turn"}"#,
        ] {
            let event: AgentEvent = serde_json::from_str(legacy).expect(legacy);
            assert_eq!(event.assistant_message_id(), None, "{legacy}");
            assert_eq!(serde_json::to_string(&event).unwrap(), legacy);
        }

        let id = crate::types::AssistantMessageId::mint();
        let stamped = AgentEvent::TextDelta {
            delta: "he".to_string(),
            assistant_message_id: Some(id),
        };
        let encoded = serde_json::to_value(&stamped).unwrap();
        assert_eq!(
            encoded,
            serde_json::json!({
                "type": "text_delta",
                "delta": "he",
                "assistant_message_id": id.to_string(),
            })
        );
        let decoded: AgentEvent = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded.assistant_message_id(), Some(id));

        assert_eq!(
            AgentEvent::ToolExecutionStarted {
                id: "call-1".to_string(),
                name: "lookup".to_string(),
            }
            .assistant_message_id(),
            None,
            "events outside a message never report one"
        );
    }
    use crate::retry::{LlmRetryFailure, LlmRetryFailureKind, LlmRetryPlan, LlmRetrySchedule};
    use crate::skills::SkillName;
    use crate::types::{ContentBlock, Usage};

    #[test]
    fn boundary_appends_discarded_has_flat_exact_source_wire_shape() {
        let discarded = BoundaryAppendsDiscarded {
            session_id: SessionId::new(),
            run_id: crate::lifecycle::RunId::new(),
            input_ids: vec![
                crate::lifecycle::InputId::new(),
                crate::lifecycle::InputId::new(),
            ],
        };
        let event = AgentEvent::BoundaryAppendsDiscarded(discarded.clone());
        assert_eq!(agent_event_type(&event), "boundary_appends_discarded");
        let wire = serde_json::to_value(&event).unwrap();
        assert_eq!(
            wire,
            serde_json::json!({
                "type": "boundary_appends_discarded",
                "session_id": discarded.session_id,
                "run_id": discarded.run_id,
                "input_ids": discarded.input_ids,
            })
        );
        let decoded: AgentEvent = serde_json::from_value(wire).unwrap();
        let AgentEvent::BoundaryAppendsDiscarded(decoded) = decoded else {
            panic!("exact discard event");
        };
        assert_eq!(decoded, discarded);
    }

    /// A fit is a conjunction over both axes and either axis alone can prove
    /// an excess. Absence on either axis is reported as absence, never as a
    /// fit - a false "still fits" on a wedged session is the failure this
    /// discriminator exists to prevent.
    #[test]
    fn preserved_history_fit_never_claims_a_fit_without_a_window_authority() {
        use crate::ContextBudgetState as Budget;
        use CompactionFitByteEvidence as Bytes;
        use CompactionFitTokenEvidence as Evidence;
        use CompactionPreservedHistoryFit as Fit;

        assert_eq!(Fit::classify(None, None), Fit::Unclassified);
        assert_eq!(
            Fit::classify(Some(Bytes::LoweredBodyWithinCap), None),
            Fit::Unclassified
        );
        assert_eq!(
            Fit::classify(
                Some(Bytes::LoweredBodyWithinCap),
                Some(Evidence::ComposedRequest(Budget::Within))
            ),
            Fit::StillFits
        );
        assert_eq!(
            Fit::classify(None, Some(Evidence::ComposedRequest(Budget::Within))),
            Fit::Unclassified,
            "a composed request within the window with no cap comparison behind it is one \
             measured axis, not the two-axis fit `StillFits` states"
        );
        assert_eq!(
            Fit::classify(
                Some(Bytes::LoweredBodyOverCap),
                Some(Evidence::ComposedRequest(Budget::Within))
            ),
            Fit::OverWindow,
            "an exact byte excess is decisive even when the token axis fits"
        );
        assert_eq!(
            Fit::classify(
                None,
                Some(Evidence::ComposedRequest(Budget::ForecastExceeded))
            ),
            Fit::OverWindow,
            "severity routing must not wait for an exact provider token count"
        );
        assert_eq!(
            Fit::classify(None, Some(Evidence::ComposedRequest(Budget::Exceeded))),
            Fit::OverWindow
        );
    }

    /// The scope rule, which is the whole reason the evidence carries its own
    /// scope: a transcript-only measure omits the tool schemas and the output
    /// reserve that ride the same request, so it may only ever prove an excess.
    /// This is the exact shape of a session whose transcript fits its window
    /// while every composed turn dies on the provider's context limit.
    #[test]
    fn a_preserved_history_floor_can_prove_an_excess_but_never_a_fit() {
        use crate::ContextBudgetState as Budget;
        use CompactionFitByteEvidence as Bytes;
        use CompactionFitTokenEvidence as Evidence;
        use CompactionPreservedHistoryFit as Fit;

        assert_eq!(
            Fit::classify(None, Some(Evidence::PreservedHistoryFloor(Budget::Within))),
            Fit::Unclassified,
            "history alone staying within the window says nothing about the request built from it"
        );
        assert_eq!(
            Fit::classify(
                Some(Bytes::LoweredBodyWithinCap),
                Some(Evidence::PreservedHistoryFloor(Budget::Within))
            ),
            Fit::Unclassified,
            "a body under the byte cap does not upgrade a floor into a fit"
        );
        assert_eq!(
            Fit::classify(
                None,
                Some(Evidence::PreservedHistoryFloor(Budget::ForecastExceeded))
            ),
            Fit::OverWindow,
            "a floor that already crosses is decisive: the composed request is only larger"
        );
        assert_eq!(
            Fit::classify(
                None,
                Some(Evidence::PreservedHistoryFloor(Budget::Exceeded))
            ),
            Fit::OverWindow
        );
        assert_eq!(
            Fit::classify(
                Some(Bytes::LoweredBodyOverCap),
                Some(Evidence::PreservedHistoryFloor(Budget::Within))
            ),
            Fit::OverWindow,
            "the byte axis remains decisive on its own scope"
        );
    }

    #[test]
    fn projection_handoff_refusal_carries_the_coordinators_typed_cause() {
        let error = crate::memory::CompactionCommitCoordinationError::refused(
            crate::memory::CompactionHandoffRefusal::RuntimeEpochRotated,
            "runtime epoch changed",
        );
        let reason = CompactionFailureReason::projection_handoff_refused(
            &error,
            CompactionPreservedHistoryFit::OverWindow,
            7,
        );
        match &reason {
            CompactionFailureReason::ProjectionHandoffRefused {
                refusal,
                preserved_history,
                attempted_entries,
                message,
            } => {
                assert_eq!(
                    *refusal,
                    crate::memory::CompactionHandoffRefusal::RuntimeEpochRotated
                );
                assert_eq!(
                    *preserved_history,
                    CompactionPreservedHistoryFit::OverWindow
                );
                assert_eq!(*attempted_entries, 7);
                assert!(message.contains("runtime epoch changed"));
            }
            other => panic!("unexpected reason: {other:?}"),
        }
        let round_trip: CompactionFailureReason =
            serde_json::from_str(&serde_json::to_string(&reason).expect("serialize reason"))
                .expect("the new reason must round-trip on the wire");
        assert_eq!(round_trip, reason);
        assert!(
            reason.to_string().contains("RuntimeEpochRotated"),
            "the display projection must name the typed cause: {reason}"
        );
    }

    mod peer_content_ingested_projection {
        use super::super::{AgentEvent, peer_content_ingested_events};
        use crate::comms::SenderContentTaint;
        use crate::lifecycle::run_primitive::CoreRenderable;
        use crate::types::{
            CommsNoticeKind, SystemNoticeBlock, SystemNoticeDirection, SystemNoticeKind,
            SystemNoticePeer,
        };

        fn comms_block(
            direction: SystemNoticeDirection,
            sender_taint: Option<SenderContentTaint>,
        ) -> SystemNoticeBlock {
            SystemNoticeBlock::Comms {
                kind: CommsNoticeKind::Message,
                direction,
                peer: Some(SystemNoticePeer {
                    id: crate::comms::PeerId::new(),
                    display_name: Some("mob/roles/worker".to_string()),
                }),
                sender_taint,
                request_id: Some("req-1".to_string()),
                intent: None,
                status: None,
                summary: None,
                payload: None,
                content: Vec::new(),
                delivery_id: None,
                in_reply_to: None,
            }
        }

        fn notice(blocks: Vec<SystemNoticeBlock>) -> CoreRenderable {
            CoreRenderable::SystemNotice {
                kind: SystemNoticeKind::Comms,
                body: None,
                blocks,
            }
        }

        #[test]
        fn incoming_comms_block_projects_taint_peer_and_kind() {
            let events = peer_content_ingested_events(&notice(vec![comms_block(
                SystemNoticeDirection::Incoming,
                Some(SenderContentTaint::Tainted),
            )]));
            assert_eq!(events.len(), 1);
            match &events[0] {
                AgentEvent::PeerContentIngested {
                    kind,
                    peer,
                    request_id,
                    sender_taint,
                    delivery_id,
                } => {
                    assert_eq!(*kind, CommsNoticeKind::Message);
                    assert_eq!(*delivery_id, None, "no delivery id on the block");
                    assert!(peer.is_some(), "peer identity must project");
                    assert_eq!(request_id.as_deref(), Some("req-1"));
                    assert_eq!(*sender_taint, Some(SenderContentTaint::Tainted));
                }
                other => panic!("expected PeerContentIngested, got {other:?}"),
            }
        }

        #[test]
        fn absent_declaration_projects_as_none_not_clean() {
            let events = peer_content_ingested_events(&notice(vec![comms_block(
                SystemNoticeDirection::Incoming,
                None,
            )]));
            match &events[0] {
                AgentEvent::PeerContentIngested { sender_taint, .. } => {
                    assert_eq!(
                        *sender_taint, None,
                        "no declaration must stay None — never coalesced into Clean"
                    );
                }
                other => panic!("expected PeerContentIngested, got {other:?}"),
            }
        }

        #[test]
        fn outgoing_comms_blocks_project_nothing() {
            let events = peer_content_ingested_events(&notice(vec![comms_block(
                SystemNoticeDirection::Outgoing,
                Some(SenderContentTaint::Tainted),
            )]));
            assert!(events.is_empty(), "outbound blocks are not ingestion");
        }

        #[test]
        fn non_comms_blocks_and_non_notice_renderables_project_nothing() {
            let runtime_notice = notice(vec![SystemNoticeBlock::RuntimeNotice {
                category: "flow_step".to_string(),
                detail: None,
                payload: None,
                content: Vec::new(),
            }]);
            assert!(peer_content_ingested_events(&runtime_notice).is_empty());
            assert!(
                peer_content_ingested_events(&CoreRenderable::text("plain".to_string())).is_empty()
            );
        }

        #[test]
        fn one_event_per_incoming_block() {
            let events = peer_content_ingested_events(&notice(vec![
                comms_block(
                    SystemNoticeDirection::Incoming,
                    Some(SenderContentTaint::Clean),
                ),
                comms_block(SystemNoticeDirection::Outgoing, None),
                comms_block(SystemNoticeDirection::Incoming, None),
            ]));
            assert_eq!(events.len(), 2);
        }

        #[test]
        fn wire_discriminator_is_catalogued() {
            let event = peer_content_ingested_events(&notice(vec![comms_block(
                SystemNoticeDirection::Incoming,
                None,
            )]))
            .remove(0);
            assert_eq!(
                super::super::agent_event_type(&event),
                "peer_content_ingested"
            );
        }
    }

    fn text_block(text: &str) -> ContentBlock {
        ContentBlock::Text {
            text: text.to_string(),
        }
    }

    fn image_block(media_type: &str, data: &str) -> ContentBlock {
        ContentBlock::Image {
            media_type: media_type.to_string(),
            data: data.into(),
        }
    }

    fn tool_args(value: Value) -> ToolCallArguments {
        ToolCallArguments::from_value(value).expect("test tool args must be an object")
    }

    fn rewrite_record_fixture() -> crate::TranscriptRewriteRecord {
        let parent_messages = vec![crate::types::Message::User(
            crate::types::UserMessage::with_blocks(vec![ContentBlock::Text {
                text: "before rewrite".to_string(),
            }]),
        )];
        let revision_messages = vec![crate::types::Message::User(
            crate::types::UserMessage::with_blocks(vec![ContentBlock::Text {
                text: "after rewrite".to_string(),
            }]),
        )];
        let parent_revision =
            crate::transcript_messages_digest(&parent_messages).expect("parent digest");
        let revision = crate::transcript_messages_digest(&revision_messages).expect("digest");
        crate::TranscriptRewriteRecord::new(
            crate::TranscriptRewriteCommit {
                rewrite_generation: 1,
                parent_revision: parent_revision.clone(),
                revision: revision.clone(),
                selection: crate::TranscriptRewriteSelection::MessageRange { start: 0, end: 1 },
                original_span_digest: crate::transcript_messages_digest(&parent_messages)
                    .expect("original digest"),
                replacement_digest: crate::transcript_messages_digest(&revision_messages)
                    .expect("replacement digest"),
                messages_before: 1,
                messages_after: 1,
                reason: crate::TranscriptRewriteReason::new("compaction"),
                actor: Some("test".to_string()),
                committed_at: crate::time_compat::SystemTime::now(),
            },
            crate::TranscriptRevisionBody {
                revision: parent_revision,
                parent_revision: None,
                messages: parent_messages,
                created_at: crate::time_compat::SystemTime::now(),
            },
            crate::TranscriptRevisionBody {
                revision,
                parent_revision: None,
                messages: revision_messages,
                created_at: crate::time_compat::SystemTime::now(),
            },
        )
        .expect("rewrite record should validate")
    }

    /// The whole point of the partial decoder: reach the commit without
    /// building the two `Vec<Message>` transcripts the record carries.
    #[test]
    fn transcript_rewrite_commit_reads_the_commit_without_building_the_bodies() {
        let session_id = SessionId::new();
        let record = rewrite_record_fixture();
        let mut payload = serde_json::to_value(&AgentEvent::TranscriptRewriteCommitted {
            session_id: session_id.clone(),
            record: record.clone(),
        })
        .expect("payload serializes");
        payload["record"]["commit"]
            .as_object_mut()
            .expect("commit is an object")
            .remove("rewrite_generation");
        let payload = serde_json::to_string(&payload).expect("released payload serializes");
        let payload = serde_json::value::RawValue::from_string(payload).expect("payload is json");

        // Thread-scoped: the process-wide count moves whenever a parallel
        // test decodes a record body, which is not what this asserts.
        let before = crate::digest_observability::rewrite_record_body_decodes_on_this_thread();
        let decoded = transcript_rewrite_commits_from_payload(&payload)
            .expect("payload decodes")
            .expect("payload is a transcript rewrite");
        assert_eq!(
            crate::digest_observability::rewrite_record_body_decodes_on_this_thread(),
            before,
            "reading a commit must not materialize either transcript body"
        );
        assert_eq!(decoded.0, session_id);
        let mut released_commit = record.commit;
        released_commit.rewrite_generation = 0;
        assert_eq!(decoded.1, vec![released_commit]);
    }

    #[test]
    fn transcript_rewrite_commit_ignores_other_event_kinds() {
        let payload = serde_json::to_string(&AgentEvent::TurnStarted {
            turn_number: 1,
            assistant_message_id: None,
        })
        .expect("payload serializes");
        let payload = serde_json::value::RawValue::from_string(payload).expect("payload is json");
        assert!(
            transcript_rewrite_commits_from_payload(&payload)
                .expect("payload decodes")
                .is_none(),
            "only the rewrite variant carries a commit"
        );
    }

    /// A payload that IS a rewrite but does not carry a well-formed commit is
    /// an error. Reporting it as "no commit here" would let a malformed audit
    /// row read as an absent one, and the coverage decision downstream treats
    /// absence as "the log holds nothing I lack".
    #[test]
    fn transcript_rewrite_commit_rejects_a_malformed_rewrite_payload() {
        let payload = serde_json::json!({
            "type": TRANSCRIPT_REWRITE_COMMITTED_EVENT_TYPE,
            "session_id": SessionId::new(),
            "record": {"commit": {"parent_revision": "sha256:only"}},
        })
        .to_string();
        let payload = serde_json::value::RawValue::from_string(payload).expect("payload is json");
        transcript_rewrite_commits_from_payload(&payload)
            .expect_err("a rewrite payload with an unreadable commit must not read as absent");
    }

    #[test]
    fn tool_call_arguments_reject_string_projection() {
        let err = ToolCallArguments::from_value(serde_json::json!("{\"path\":"))
            .expect_err("provider argument strings must not become semantic tool-call args");

        assert!(
            err.to_string().contains("JSON object, got string"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn tool_call_requested_rejects_string_args_on_deserialize() {
        let value = serde_json::json!({
            "type": "tool_call_requested",
            "id": "tc_1",
            "name": "search",
            "args": "{\"query\":"
        });

        let err = serde_json::from_value::<AgentEvent>(value)
            .expect_err("event surface must reject string-success tool args");
        assert!(
            err.to_string().contains("JSON object, got string"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn tool_config_change_status_text_derives_from_typed_status() {
        assert_eq!(
            ToolConfigChangeStatus::boundary_applied(true, false, 7).status_text(),
            "boundary_applied(base_changed=true,visible_changed=false,revision=7)"
        );
        assert_eq!(
            ToolConfigChangeStatus::deferred_catalog_delta(2, 1, 3).status_text(),
            "deferred_catalog_delta(added_hidden=2,removed_hidden=1,pending_sources=3)"
        );
        assert_eq!(
            ToolConfigChangeStatus::warning_failed_closed("injected failure").status_text(),
            "warning_failed_closed(injected failure)"
        );
        assert_eq!(
            ToolConfigChangeStatus::external_tool_delta(
                ExternalToolDeltaPhase::Failed,
                Some("exit 1".to_string()),
            )
            .status_text(),
            "failed: exit 1"
        );
    }

    #[test]
    fn tool_result_events_carry_text_only_content_blocks() {
        let content = vec![text_block("plain output")];
        let completed = AgentEvent::ToolExecutionCompleted {
            id: "tc_text".to_string(),
            name: "text_tool".to_string(),
            is_error: false,
            duration_ms: 12,
        };
        let received = AgentEvent::ToolResultReceived {
            id: "tc_text".to_string(),
            name: "text_tool".to_string(),
            content,
            is_error: false,
        };

        let completed_json = serde_json::to_value(&completed).expect("serialize completed event");
        assert!(
            completed_json.get("content").is_none(),
            "the execution fact carries no result body: {completed_json}"
        );

        let received_json = serde_json::to_value(&received).expect("serialize received event");
        assert_eq!(
            received_json["content"],
            serde_json::json!([{"type": "text", "text": "plain output"}])
        );
        assert!(
            received_json.get("has_images").is_none(),
            "typed content blocks should replace image side flags on event surfaces"
        );
    }

    #[test]
    fn tool_result_events_carry_image_only_content_blocks() {
        let content = vec![image_block("image/png", "AAAA")];
        let completed = AgentEvent::ToolExecutionCompleted {
            id: "tc_image".to_string(),
            name: "view_image".to_string(),
            is_error: false,
            duration_ms: 12,
        };
        let received = AgentEvent::ToolResultReceived {
            id: "tc_image".to_string(),
            name: "view_image".to_string(),
            content,
            is_error: false,
        };

        // One copy of the image: on the conversation fact only.
        let completed_json = serde_json::to_value(&completed).expect("serialize completed event");
        assert!(
            !completed_json.to_string().contains("AAAA"),
            "the execution fact carries no copy of the image: {completed_json}"
        );

        let received_json = serde_json::to_value(&received).expect("serialize received event");
        assert_eq!(
            received_json["content"],
            serde_json::json!([{
                "type": "image",
                "media_type": "image/png",
                "source": "inline",
                "data": "AAAA"
            }])
        );
        assert!(
            received_json.get("has_images").is_none(),
            "typed content blocks should replace image side flags on event surfaces"
        );
    }

    #[test]
    fn tool_result_events_carry_mixed_content_blocks_in_order() {
        let content = vec![
            text_block("before"),
            image_block("image/png", "AAAA"),
            text_block("after"),
        ];
        let received = AgentEvent::ToolResultReceived {
            id: "tc_mixed".to_string(),
            name: "mixed_tool".to_string(),
            content: content.clone(),
            is_error: false,
        };

        let received_json = serde_json::to_value(&received).expect("serialize received event");
        assert_eq!(
            received_json["content"],
            serde_json::json!([
                {"type": "text", "text": "before"},
                {
                    "type": "image",
                    "media_type": "image/png",
                    "source": "inline",
                    "data": "AAAA"
                },
                {"type": "text", "text": "after"}
            ])
        );

        let roundtrip: AgentEvent = serde_json::from_value(received_json).unwrap();
        match roundtrip {
            AgentEvent::ToolResultReceived {
                content: roundtrip_content,
                ..
            } => assert_eq!(roundtrip_content, content),
            other => unreachable!("unexpected event: {other:?}"),
        }
    }

    /// A tool_execution_completed event stored before the body moved to
    /// tool_result_received still carries `content`: it decodes, the field is
    /// ignored, and it serializes again without it.
    #[test]
    fn a_stored_tool_execution_completed_with_content_still_decodes() {
        let stored = serde_json::json!({
            "type": "tool_execution_completed",
            "id": "tc_stored",
            "name": "view_image",
            "content": [
                {"type": "text", "text": "before"},
                {
                    "type": "image",
                    "media_type": "image/png",
                    "source": "inline",
                    "data": "AAAA"
                }
            ],
            "is_error": false,
            "duration_ms": 7
        });
        let decoded: AgentEvent =
            serde_json::from_value(stored).expect("a stored completion with content decodes");
        match &decoded {
            AgentEvent::ToolExecutionCompleted {
                id,
                name,
                is_error,
                duration_ms,
            } => {
                assert_eq!(
                    (id.as_str(), name.as_str(), *is_error, *duration_ms),
                    ("tc_stored", "view_image", false, 7)
                );
            }
            other => unreachable!("unexpected event: {other:?}"),
        }
        let reencoded = serde_json::to_value(&decoded).expect("serialize the decoded event");
        assert!(
            reencoded.get("content").is_none(),
            "the decoded event carries no body: {reencoded}"
        );
    }

    #[test]
    fn content_less_tool_result_event_payloads_fail_closed() {
        // Typed `content` blocks are the sole owner of tool-result content,
        // and tool_result_received is the only event that carries them: a
        // result payload without them must be rejected, not folded to empty.
        let received = serde_json::from_value::<AgentEvent>(serde_json::json!({
            "type": "tool_result_received",
            "id": "tc_legacy",
            "name": "legacy_tool",
            "is_error": false
        }));
        assert!(
            received.is_err(),
            "tool_result_received without typed content must fail closed"
        );
    }

    #[test]
    fn tool_config_changed_payload_serializes_typed_status_only() {
        let status = ToolConfigChangeStatus::boundary_applied(true, false, 9);
        let event = AgentEvent::ToolConfigChanged {
            payload: ToolConfigChangedPayload::new(
                ToolConfigChangeOperation::Reload,
                "tool_scope",
                status.clone(),
            )
            .with_applied_at_turn(Some(4))
            .with_domain(Some(ToolConfigChangeDomain::ToolScope)),
        };

        let json = serde_json::to_value(event).unwrap();
        assert!(
            json["payload"].get("status").is_none(),
            "derived status text must not be serialized beside typed status_info"
        );
        assert_eq!(json["payload"]["settled"], true);
        assert!(
            json["payload"].get("persisted").is_none(),
            "the lifecycle bit is written as settled, never as persisted"
        );
        assert_eq!(json["payload"]["status_info"]["kind"], "boundary_applied");
        assert_eq!(json["payload"]["status_info"]["base_changed"], true);
        assert_eq!(json["payload"]["status_info"]["visible_changed"], false);
        assert_eq!(json["payload"]["status_info"]["revision"], 9);

        let event: AgentEvent = serde_json::from_value(json).unwrap();
        if let AgentEvent::ToolConfigChanged { payload } = event {
            assert_eq!(payload.status_info(), &status);
            assert_eq!(
                payload.status_text(),
                "boundary_applied(base_changed=true,visible_changed=false,revision=9)"
            );
        } else {
            panic!("expected tool_config_changed event");
        }
    }

    /// A tool-scope boundary, a deferred-catalog delta and a failed-closed
    /// warning report changes that have already applied or closed, so the
    /// agent's payloads for them are settled; an external tool delta is
    /// settled unless pending or draining.
    #[test]
    fn agent_boundary_payloads_are_settled() {
        for status in [
            ToolConfigChangeStatus::boundary_applied(true, false, 3),
            ToolConfigChangeStatus::deferred_catalog_delta(1, 0, 0),
            ToolConfigChangeStatus::warning_failed_closed("denied"),
        ] {
            let payload = ToolConfigChangedPayload::new(
                ToolConfigChangeOperation::Reload,
                "tool_scope",
                status,
            );
            assert!(payload.settled(), "{:?}", payload.status_info());
        }
        for (phase, settled) in [
            (ExternalToolDeltaPhase::Pending, false),
            (ExternalToolDeltaPhase::Draining, false),
            (ExternalToolDeltaPhase::Applied, true),
            (ExternalToolDeltaPhase::Forced, true),
            (ExternalToolDeltaPhase::Failed, true),
        ] {
            let delta = ExternalToolDelta::new("server", ToolConfigChangeOperation::Add, phase);
            assert_eq!(delta.settled(), settled, "{phase:?}");
            assert_eq!(
                delta.to_tool_config_changed_payload().settled(),
                settled,
                "{phase:?}"
            );
        }
    }

    /// 0.9.3 wrote `persisted`, `false` for the three agent-boundary
    /// statuses although those changes had applied. `settled()` derives the
    /// fact from the status and never reads the stored bit, while the payload
    /// writes the stored key and value back unchanged (its transcript digest
    /// covers those bytes).
    #[test]
    fn tool_config_changed_payload_derives_settled_from_status_on_decode() {
        let stored_093 = |status_info: serde_json::Value, persisted: bool| {
            serde_json::json!({
                "operation": "reload",
                "target": "tool_scope",
                "status_info": status_info,
                "persisted": persisted,
            })
        };
        for (status_info, settled) in [
            (
                serde_json::json!({
                    "kind": "boundary_applied",
                    "base_changed": true,
                    "visible_changed": false,
                    "revision": 2
                }),
                true,
            ),
            (
                serde_json::json!({
                    "kind": "deferred_catalog_delta",
                    "added_hidden_count": 1,
                    "removed_hidden_count": 0,
                    "pending_source_count": 0
                }),
                true,
            ),
            (
                serde_json::json!({"kind": "warning_failed_closed", "error": "denied"}),
                true,
            ),
            (
                serde_json::json!({"kind": "external_tool_delta", "phase": "applied"}),
                true,
            ),
            (
                serde_json::json!({"kind": "external_tool_delta", "phase": "pending"}),
                false,
            ),
            (
                serde_json::json!({"kind": "external_tool_delta", "phase": "draining"}),
                false,
            ),
        ] {
            for stored in [true, false] {
                let payload: ToolConfigChangedPayload =
                    serde_json::from_value(stored_093(status_info.clone(), stored)).unwrap();
                assert_eq!(
                    payload.settled(),
                    settled,
                    "{status_info} stored persisted={stored}"
                );
                assert_eq!(
                    payload.lifecycle_bit(),
                    ToolConfigLifecycleBit::Persisted(stored)
                );
                assert_eq!(
                    serde_json::to_value(&payload).unwrap(),
                    stored_093(status_info.clone(), stored),
                    "the stored row is written back unchanged"
                );
            }
        }
        let mut current = stored_093(
            serde_json::json!({"kind": "external_tool_delta", "phase": "pending"}),
            false,
        );
        let object = current.as_object_mut().unwrap();
        object.remove("persisted");
        object.insert("settled".into(), serde_json::json!(true));
        let payload: ToolConfigChangedPayload = serde_json::from_value(current.clone()).unwrap();
        assert!(
            !payload.settled(),
            "a stored settled is not read back either"
        );
        assert_eq!(
            serde_json::to_value(&payload).unwrap(),
            current,
            "but it is written back as stored"
        );
        let mut bare = current;
        bare.as_object_mut().unwrap().remove("settled");
        let payload: ToolConfigChangedPayload = serde_json::from_value(bare.clone()).unwrap();
        assert_eq!(payload.lifecycle_bit(), ToolConfigLifecycleBit::Absent);
        assert_eq!(serde_json::to_value(&payload).unwrap(), bare);
    }

    #[test]
    fn tool_config_changed_payload_requires_typed_status() {
        let err = serde_json::from_value::<AgentEvent>(serde_json::json!({
            "type": "tool_config_changed",
            "payload": {
                "operation": "reload",
                "target": "tool_scope",
                "persisted": false,
                "applied_at_turn": 3,
                "domain": "tool_scope"
            }
        }))
        .expect_err("payload without typed status_info must fail closed");
        assert!(
            err.to_string().contains("status_info"),
            "missing typed status_info should be the failure reason: {err}"
        );
    }

    #[cfg(feature = "schema")]
    #[test]
    fn tool_config_changed_payload_schema_requires_typed_status_authority() {
        let schema = crate::schema::tool_input_schema_for::<ToolConfigChangedPayload>();
        let required = schema["required"].as_array().expect("required array");

        assert!(
            !required.iter().any(|field| field == "status"),
            "legacy status mirror must not appear in the schema"
        );
        assert!(
            schema["properties"].get("status").is_none(),
            "legacy status mirror must not appear in the schema properties"
        );
        assert!(
            required.iter().any(|field| field == "status_info"),
            "typed status_info is required"
        );
        assert!(
            schema["properties"]["status_info"].is_object(),
            "typed status_info remains part of the schema"
        );
    }

    #[cfg(feature = "schema")]
    #[test]
    fn run_boundary_schema_exposes_optional_canonical_lineage() {
        fn find_variant<'a>(
            value: &'a serde_json::Value,
            kind: &str,
        ) -> Option<&'a serde_json::Value> {
            let discriminator = &value["properties"]["type"];
            if discriminator["const"] == kind
                || discriminator["enum"]
                    .as_array()
                    .is_some_and(|values| values.iter().any(|value| value == kind))
            {
                return Some(value);
            }
            match value {
                serde_json::Value::Object(fields) => {
                    fields.values().find_map(|value| find_variant(value, kind))
                }
                serde_json::Value::Array(values) => {
                    values.iter().find_map(|value| find_variant(value, kind))
                }
                _ => None,
            }
        }
        let schema = serde_json::to_value(schemars::schema_for!(AgentEvent)).unwrap();
        for kind in ["run_started", "run_completed", "run_failed"] {
            let variant = find_variant(&schema, kind).expect("existing run boundary schema");
            assert!(variant["properties"].get("identity").is_some());
            assert!(
                !variant["required"]
                    .as_array()
                    .is_some_and(|fields| fields.iter().any(|field| field == "identity"))
            );
        }
        let identity = serde_json::to_value(schemars::schema_for!(
            crate::types::TranscriptMessageIdentity
        ))
        .unwrap();
        for field in [
            "interaction_id",
            "run_id",
            "objective_id",
            "realtime_origin",
        ] {
            assert!(
                identity["properties"].get(field).is_some(),
                "canonical field {field} remains in the schema"
            );
        }
    }

    #[test]
    fn old_run_boundary_without_identity_round_trips_without_invented_lineage() {
        let old = serde_json::json!({
            "type": "run_started",
            "session_id": SessionId::new(),
            "input": {"kind": "content", "content": "same text"},
        });
        let parsed: AgentEvent = serde_json::from_value(old.clone()).unwrap();
        let AgentEvent::RunStarted { identity, .. } = &parsed else {
            panic!("run start");
        };
        assert!(identity.is_empty());
        assert_eq!(serde_json::to_value(parsed).unwrap(), old);
    }

    #[test]
    fn test_agent_event_json_schema() {
        // Test all event variants serialize correctly
        let events = vec![
            AgentEvent::RunStarted {
                reasoning_effort: None,
                request_reasoning: None,
                identity: Default::default(),
                session_id: SessionId::new(),
                input: RunInput::Content {
                    content: crate::types::ContentInput::Text("Hello".to_string()),
                },
            },
            AgentEvent::TextDelta {
                delta: "chunk".to_string(),
                assistant_message_id: None,
            },
            AgentEvent::TurnStarted {
                turn_number: 1,
                assistant_message_id: None,
            },
            AgentEvent::TurnCompleted {
                stop_reason: StopReason::EndTurn,
                usage: Some(crate::types::TurnUsage::host_declared(
                    crate::Provider::Other,
                    "event-test",
                    Usage::default(),
                )),
                assistant_message_id: None,
            },
            AgentEvent::ToolCallRequested {
                id: "tc_1".to_string(),
                name: "read_file".to_string(),
                args: tool_args(serde_json::json!({"path": "/tmp/test"})),
            },
            AgentEvent::ToolResultReceived {
                id: "tc_1".to_string(),
                name: "read_file".to_string(),
                content: ContentBlock::text_vec("ok".to_string()),
                is_error: false,
            },
            AgentEvent::OperationObservationFailed {
                operation_id: crate::OperationId::new(),
                phase: crate::authorization::OperationObservationPhase::Outcome,
            },
            AgentEvent::BudgetWarning {
                budget_type: BudgetType::Tokens,
                used: 8000,
                limit: 10000,
                percent: 0.8,
            },
            AgentEvent::Retrying {
                retry: LlmRetrySchedule {
                    failure: crate::retry::LlmRetryFailure {
                        provider: "anthropic".to_string(),
                        kind: crate::retry::LlmRetryFailureKind::RateLimited,
                        retry_after_ms: Some(1000),
                        duration_ms: None,
                        message: "Rate limited".to_string(),
                    },
                    plan: crate::retry::LlmRetryPlan {
                        attempt: 1,
                        max_retries: 3,
                        computed_delay_ms: 1000,
                        selected_delay_ms: 1000,
                        retry_after_hint_ms: Some(1000),
                        rate_limit_floor_applied: false,
                        budget_capped: false,
                    },
                },
                assistant_message_id: None,
            },
            AgentEvent::RunCompleted {
                identity: Default::default(),
                session_id: SessionId::new(),
                result: "Done".to_string(),
                structured_output: None,
                extraction_required: false,
                usage: Usage {
                    input_tokens: 100,
                    output_tokens: 50,
                    cache_creation_tokens: None,
                    cache_read_tokens: None,
                    reasoning_tokens: None,
                    provider_accounting: None,
                }
                .into(),
                terminal_cause_kind: None,
                assistant_message_id: None,
            },
            AgentEvent::RunFailed {
                identity: Default::default(),
                session_id: SessionId::new(),
                error_report: AgentErrorReport {
                    class: AgentErrorClass::Budget,
                    reason: None,
                    message: "Budget exceeded".to_string(),
                },
                terminal_cause_kind: None,
            },
            AgentEvent::CompactionStarted {
                input_tokens: 120_000,
                estimated_history_tokens: 150_000,
                message_count: 42,
            },
            AgentEvent::CompactionCompleted {
                summary_tokens: 2048,
                messages_before: 42,
                messages_after: 8,
                summary_source: Some(
                    crate::agent::compact::CompactionSummarySource::ProviderCall {
                        source_bound: crate::compact::SummarizationSourceBound::RequestsOnly {
                            kept: 3,
                            of: 40,
                        },
                    },
                ),
                estimated_history_tokens_after: Some(30_000),
            },
            AgentEvent::CompactionFailed {
                reason: CompactionFailureReason::LlmFailed {
                    error_class: AgentErrorClass::Llm,
                    message: "LLM request failed".to_string(),
                },
            },
            AgentEvent::InteractionComplete {
                interaction_id: crate::interaction::InteractionId(uuid::Uuid::new_v4()),
                result: "agent response".to_string(),
                structured_output: None,
            },
            AgentEvent::InteractionCallbackPending {
                interaction_id: crate::interaction::InteractionId(uuid::Uuid::new_v4()),
                tool_name: "external_mock".to_string(),
                args: serde_json::json!({"value": "browser"}),
                pending_tool_calls: Vec::new(),
            },
            AgentEvent::InteractionFailed {
                interaction_id: crate::interaction::InteractionId(uuid::Uuid::new_v4()),
                reason: InteractionFailureReason::abandoned("LLM failure"),
            },
            AgentEvent::StreamTruncated {
                reason: StreamTruncationReason::ChannelFull,
            },
            AgentEvent::ToolConfigChanged {
                payload: ToolConfigChangedPayload::new(
                    ToolConfigChangeOperation::Remove,
                    "filesystem",
                    ToolConfigChangeStatus::external_tool_delta(
                        ExternalToolDeltaPhase::Pending,
                        None,
                    ),
                )
                .with_applied_at_turn(Some(12)),
            },
            AgentEvent::background_job_completed(
                "j_123",
                "sleep 2",
                BackgroundJobTerminalStatus::Completed,
                "exit_code: 0",
            ),
            AgentEvent::TranscriptRewriteCommitted {
                session_id: SessionId::new(),
                record: rewrite_record_fixture(),
            },
        ];

        for event in events {
            let json = serde_json::to_value(&event).unwrap();

            // All events should have a "type" field
            assert!(
                json.get("type").is_some(),
                "Event missing type field: {event:?}"
            );

            // Should roundtrip
            let roundtrip: AgentEvent = serde_json::from_value(json.clone()).unwrap();
            let json2 = serde_json::to_value(&roundtrip).unwrap();
            assert_eq!(json, json2);
        }
    }

    #[test]
    fn background_job_completed_carries_typed_terminal_status() {
        let event = AgentEvent::background_job_completed(
            "j_123",
            "sleep 2",
            BackgroundJobTerminalStatus::Failed,
            "exit_code: 1",
        );

        let json = serde_json::to_value(&event).unwrap();
        assert_eq!(json["type"], "background_job_completed");
        assert!(
            json.get("status").is_none(),
            "legacy string status mirror must not be serialized"
        );
        assert_eq!(json["terminal_status"], "failed");

        let roundtrip: AgentEvent = serde_json::from_value(json).unwrap();
        match roundtrip {
            AgentEvent::BackgroundJobCompleted {
                terminal_status, ..
            } => {
                assert_eq!(terminal_status, BackgroundJobTerminalStatus::Failed);
            }
            other => unreachable!("unexpected event: {other:?}"),
        }
    }

    #[test]
    fn background_job_completed_requires_typed_terminal_status() {
        let string_only_json = serde_json::json!({
            "type": "background_job_completed",
            "job_id": "j_123",
            "display_name": "sleep 2",
            "status": "completed",
            "detail": "exit_code: 1"
        });
        assert!(
            serde_json::from_value::<AgentEvent>(string_only_json).is_err(),
            "legacy status-only payload must not decode as completed"
        );

        let malformed_status_only_json = serde_json::json!({
            "type": "background_job_completed",
            "job_id": "j_123",
            "display_name": "sleep 2",
            "status": "success",
            "detail": "exit_code: 0"
        });
        assert!(
            serde_json::from_value::<AgentEvent>(malformed_status_only_json).is_err(),
            "unknown legacy status string must not become success"
        );

        let unknown_typed_json = serde_json::json!({
            "type": "background_job_completed",
            "job_id": "j_123",
            "display_name": "sleep 2",
            "status": "completed",
            "terminal_status": "success",
            "detail": "exit_code: 0"
        });
        assert!(
            serde_json::from_value::<AgentEvent>(unknown_typed_json).is_err(),
            "unknown typed terminal status must fail closed"
        );

        let typed_json = serde_json::json!({
            "type": "background_job_completed",
            "job_id": "j_123",
            "display_name": "sleep 2",
            "terminal_status": "failed",
            "detail": "exit_code: 1"
        });
        let event: AgentEvent = serde_json::from_value(typed_json).unwrap();
        match event {
            AgentEvent::BackgroundJobCompleted {
                job_id,
                display_name,
                terminal_status,
                detail,
            } => {
                assert_eq!(job_id, "j_123");
                assert_eq!(display_name, "sleep 2");
                assert_eq!(terminal_status, BackgroundJobTerminalStatus::Failed);
                assert_eq!(detail, "exit_code: 1");
            }
            other => unreachable!("unexpected event: {other:?}"),
        }

        // A stray legacy `status` mirror is ignored; the typed terminal status
        // is authoritative and the event no longer carries any string status.
        let stale_status_mirror_json = serde_json::json!({
            "type": "background_job_completed",
            "job_id": "j_123",
            "display_name": "sleep 2",
            "status": "completed",
            "terminal_status": "failed",
            "detail": "exit_code: 1"
        });
        let event: AgentEvent = serde_json::from_value(stale_status_mirror_json).unwrap();
        match event {
            AgentEvent::BackgroundJobCompleted {
                job_id,
                display_name,
                terminal_status,
                detail,
            } => {
                assert_eq!(job_id, "j_123");
                assert_eq!(display_name, "sleep 2");
                assert_eq!(terminal_status, BackgroundJobTerminalStatus::Failed);
                assert_eq!(detail, "exit_code: 1");
            }
            other => unreachable!("unexpected event: {other:?}"),
        }
    }

    #[test]
    fn background_job_terminal_status_maps_operation_truth() {
        use crate::ops::{OperationId, OperationResult};
        use crate::ops_lifecycle::OperationTerminalOutcome;

        let result = OperationResult {
            id: OperationId(uuid::Uuid::new_v4()),
            content: String::new(),
            is_error: false,
            duration_ms: 0,
            tokens_used: 0,
        };

        assert_eq!(
            BackgroundJobTerminalStatus::from_terminal_outcome(
                &OperationTerminalOutcome::Completed(result)
            ),
            BackgroundJobTerminalStatus::Completed
        );
        assert_eq!(
            BackgroundJobTerminalStatus::from_terminal_outcome(&OperationTerminalOutcome::Failed {
                error: "boom".to_string(),
            }),
            BackgroundJobTerminalStatus::Failed
        );
        assert_eq!(
            BackgroundJobTerminalStatus::from_terminal_outcome(
                &OperationTerminalOutcome::Aborted { reason: None }
            ),
            BackgroundJobTerminalStatus::Aborted
        );
        assert_eq!(
            BackgroundJobTerminalStatus::from_terminal_outcome(
                &OperationTerminalOutcome::Cancelled {
                    reason: Some("user".to_string()),
                }
            ),
            BackgroundJobTerminalStatus::Cancelled
        );
        assert_eq!(
            BackgroundJobTerminalStatus::from_terminal_outcome(&OperationTerminalOutcome::Retired),
            BackgroundJobTerminalStatus::Retired
        );
        assert_eq!(
            BackgroundJobTerminalStatus::from_terminal_outcome(
                &OperationTerminalOutcome::Terminated {
                    reason: "channel closed".to_string(),
                }
            ),
            BackgroundJobTerminalStatus::Terminated
        );
    }

    #[test]
    fn retry_event_carries_typed_schedule() {
        let schedule = LlmRetrySchedule {
            failure: LlmRetryFailure {
                provider: "test".to_string(),
                kind: LlmRetryFailureKind::RateLimited,
                retry_after_ms: Some(30_000),
                duration_ms: None,
                message: "rate limited".to_string(),
            },
            plan: LlmRetryPlan {
                attempt: 1,
                max_retries: 3,
                computed_delay_ms: 500,
                selected_delay_ms: 30_000,
                retry_after_hint_ms: Some(30_000),
                rate_limit_floor_applied: true,
                budget_capped: false,
            },
        };
        let event = AgentEvent::Retrying {
            retry: schedule,
            assistant_message_id: None,
        };

        let value = serde_json::to_value(&event).unwrap();
        assert_eq!(value["retry"]["failure"]["kind"], "rate_limited");
        assert_eq!(value["retry"]["plan"]["attempt"], 1);
        assert_eq!(value["retry"]["plan"]["selected_delay_ms"], 30_000);
        // No string mirrors travel beside the typed schedule.
        assert!(value.get("attempt").is_none());
        assert!(value.get("error").is_none());
        assert!(value.get("delay_ms").is_none());
    }

    /// K3 invariant: `RunFailed` carries the typed `AgentErrorReport` as its
    /// only failure truth — no bare `error` string or `error_class` mirror
    /// travels beside it on the wire.
    #[test]
    fn run_failed_carries_typed_report_without_string_mirrors() {
        let event = AgentEvent::RunFailed {
            identity: Default::default(),
            session_id: SessionId::new(),
            error_report: AgentErrorReport {
                class: AgentErrorClass::Llm,
                reason: None,
                message: "typed failure".to_string(),
            },
            terminal_cause_kind: None,
        };
        let value = serde_json::to_value(&event).unwrap();
        assert_eq!(value["error_report"]["class"], "llm");
        assert_eq!(value["error_report"]["message"], "typed failure");
        assert!(value.get("error").is_none(), "no error string mirror");
        assert!(
            value.get("error_class").is_none(),
            "no error_class mirror beside the typed report"
        );
    }

    /// K3 invariant: `RunStarted` for a pending-continuation run serializes
    /// the typed variant, never an empty-string prompt.
    #[test]
    fn run_started_pending_tail_serializes_typed_variant() {
        let event = AgentEvent::RunStarted {
            reasoning_effort: None,
            request_reasoning: None,
            identity: Default::default(),
            session_id: SessionId::new(),
            input: RunInput::PendingToolResults,
        };
        let value = serde_json::to_value(&event).unwrap();
        assert_eq!(value["input"]["kind"], "pending_tool_results");
        assert!(value.get("prompt").is_none(), "no fabricated prompt field");
    }

    #[test]
    fn skill_resolution_failed_carries_typed_key_and_reason() {
        let key = SkillKey::builtin(SkillName::parse("test-skill").unwrap());
        let error = SkillError::NotFound { key: key.clone() };
        let reason = SkillResolutionFailureReason::from_skill_error(&error);
        let event = AgentEvent::SkillResolutionFailed {
            skill_key: Some(key.clone()),
            reason,
        };

        let value = serde_json::to_value(&event).unwrap();
        assert_eq!(
            value["skill_key"]["source_uuid"],
            key.source_uuid.to_string()
        );
        assert_eq!(value["skill_key"]["skill_name"], key.skill_name.as_str());
        assert_eq!(value["reason"]["reason_type"], "not_found");
        assert_eq!(
            value["reason"]["key"]["source_uuid"],
            key.source_uuid.to_string()
        );
        assert_eq!(
            value["reason"]["key"]["skill_name"],
            key.skill_name.as_str()
        );
        assert!(
            value.get("reference").is_none(),
            "legacy display mirror `reference` must not be serialized"
        );
        assert!(
            value.get("error").is_none(),
            "legacy display mirror `error` must not be serialized"
        );

        let roundtrip: AgentEvent = serde_json::from_value(value).unwrap();
        match roundtrip {
            AgentEvent::SkillResolutionFailed { skill_key, reason } => {
                assert_eq!(skill_key, Some(key.clone()));
                assert_eq!(reason, SkillResolutionFailureReason::NotFound { key });
            }
            other => unreachable!("unexpected event: {other:?}"),
        }
    }

    #[test]
    fn no_skill_engine_reason_roundtrips_with_every_requested_key() {
        let first = SkillKey::builtin(SkillName::parse("first-skill").unwrap());
        let second = SkillKey::builtin(SkillName::parse("second-skill").unwrap());
        let reason = SkillResolutionFailureReason::NoSkillEngine {
            requested: vec![first.clone(), second.clone()],
        };
        let event = AgentEvent::SkillResolutionFailed {
            skill_key: Some(first.clone()),
            reason: reason.clone(),
        };

        let value = serde_json::to_value(&event).unwrap();
        assert_eq!(value["reason"]["reason_type"], "no_skill_engine");
        assert_eq!(
            value["reason"]["requested"][1]["skill_name"],
            second.skill_name.as_str()
        );

        let roundtrip: AgentEvent = serde_json::from_value(value).unwrap();
        match roundtrip {
            AgentEvent::SkillResolutionFailed {
                skill_key,
                reason: decoded,
            } => {
                assert_eq!(skill_key, Some(first));
                assert_eq!(decoded, reason);
            }
            other => unreachable!("unexpected event: {other:?}"),
        }
    }

    #[test]
    fn skill_resolution_failed_payload_without_typed_reason_fails_closed() {
        // The typed reason is the sole owner of the failure cause; payloads
        // without it (the pre-typed `reference`/`error` mirror shape) must be
        // rejected, not folded to `unknown`.
        let value = serde_json::json!({
            "type": "skill_resolution_failed",
            "reference": "legacy/ref",
            "error": "missing",
        });

        assert!(
            serde_json::from_value::<AgentEvent>(value).is_err(),
            "skill_resolution_failed without typed reason must fail closed"
        );
    }

    #[test]
    fn unknown_skill_resolution_failed_reason_type_deserializes_as_unknown() {
        let value = serde_json::json!({
            "type": "skill_resolution_failed",
            "reason": {
                "reason_type": "future_reason",
                "message": "future reason details"
            },
        });

        let event: AgentEvent = serde_json::from_value(value).unwrap();
        match event {
            AgentEvent::SkillResolutionFailed { reason, .. } => {
                assert_eq!(
                    reason,
                    SkillResolutionFailureReason::Unknown {
                        message: "future reason details".to_string()
                    }
                );
                assert_eq!(reason.to_string(), "future reason details");
            }
            other => unreachable!("unexpected event: {other:?}"),
        }
    }

    #[test]
    fn agent_error_report_carries_typed_hook_reason() {
        let hook_id = HookId::new("guard-pre-tool");
        let error = crate::error::AgentError::HookDenied {
            hook_id: hook_id.clone(),
            point: HookPoint::RunStarted,
            reason_code: HookReasonCode::PolicyViolation,
            message: "blocked".to_string(),
            payload: None,
        };
        let report = AgentErrorReport::from_agent_error(&error);
        assert_eq!(report.class, AgentErrorClass::Hook);
        assert_eq!(
            report.reason,
            Some(AgentErrorReason::HookDenied {
                hook_id: Some(hook_id),
                point: HookPoint::RunStarted,
                reason_code: HookReasonCode::PolicyViolation,
            })
        );
        assert_eq!(report.message, error.to_string());
    }

    #[test]
    fn agent_error_report_carries_typed_provider_error_reason() {
        let error = crate::error::AgentError::llm(
            "anthropic",
            LlmFailureReason::ProviderError(crate::error::LlmProviderError::retryable(
                LlmProviderErrorKind::ServerOverloaded,
                serde_json::json!({
                    "message": "provider overloaded"
                }),
            )),
            "provider overloaded",
        );

        let report = AgentErrorReport::from_agent_error(&error);

        assert_eq!(report.class, AgentErrorClass::Llm);
        assert_eq!(
            report.reason,
            Some(AgentErrorReason::LlmProviderError {
                provider_error_kind: LlmProviderErrorKind::ServerOverloaded,
                provider_error_retryability: LlmProviderErrorRetryability::Retryable,
                provider_error: serde_json::json!({
                    "message": "provider overloaded"
                }),
            })
        );
    }

    /// #1888: every content-filtered failure reports its typed stop,
    /// with the provider's detail when it sent one. The detail is only
    /// carried: class, Display, the turn failure source and the session
    /// error code are the same with and without it.
    #[test]
    fn content_filtered_report_carries_its_stop_with_or_without_detail() {
        use crate::types::{ContentFilteredStop, ProviderStopDetail};
        let detail = ProviderStopDetail::anthropic(
            Some("cyber".to_string()),
            Some("This request was declined.".to_string()),
        );
        let with_detail = crate::error::AgentError::ContentFiltered {
            turn: 2,
            stop: ContentFilteredStop::Refusal,
            detail: Some(Box::new(detail.clone())),
        };
        let without_detail = crate::error::AgentError::ContentFiltered {
            turn: 2,
            stop: ContentFilteredStop::Refusal,
            detail: None,
        };

        let report_with = AgentErrorReport::from_agent_error(&with_detail);
        let report_without = AgentErrorReport::from_agent_error(&without_detail);
        assert_eq!(report_with.class, AgentErrorClass::ContentFiltered);
        assert_eq!(report_without.class, AgentErrorClass::ContentFiltered);
        assert_eq!(with_detail.to_string(), without_detail.to_string());
        assert_eq!(report_with.message, report_without.message);
        assert_eq!(
            crate::turn_execution_authority::TurnFailureSourceKind::from_agent_error(&with_detail)
                .ok(),
            crate::turn_execution_authority::TurnFailureSourceKind::from_agent_error(
                &without_detail
            )
            .ok(),
        );
        assert_eq!(
            report_with.reason,
            Some(AgentErrorReason::ContentFiltered {
                stop: ContentFilteredStop::Refusal,
                detail: Some(detail),
            })
        );
        assert_eq!(
            report_without.reason,
            Some(AgentErrorReason::ContentFiltered {
                stop: ContentFilteredStop::Refusal,
                detail: None,
            })
        );

        let wire_with = serde_json::to_value(&report_with).expect("serialize");
        assert_eq!(wire_with["reason"]["reason_type"], "content_filtered");
        assert_eq!(wire_with["reason"]["stop"], "refusal");
        assert_eq!(wire_with["reason"]["detail"]["provider"], "anthropic");
        assert_eq!(wire_with["reason"]["detail"]["category"], "cyber");
        let wire_without = serde_json::to_value(&report_without).expect("serialize");
        assert_eq!(wire_without["reason"]["reason_type"], "content_filtered");
        assert_eq!(wire_without["reason"]["stop"], "refusal");
        assert!(wire_without["reason"].get("detail").is_none());

        assert_eq!(
            crate::service::SessionError::Agent(with_detail).code(),
            crate::service::SessionError::Agent(without_detail).code(),
        );
    }

    /// #1888: provider evidence never makes a record undecodable. An
    /// unknown provider tag or a malformed detail decodes as absent, and the
    /// typed stop survives.
    #[test]
    fn content_filtered_reason_decodes_unknown_or_malformed_detail_as_absent() {
        use crate::types::{ContentFilteredStop, GeminiStopStage, ProviderStopDetail};
        for raw in [
            r#"{"reason_type":"content_filtered","stop":"content_filter","detail":{"provider":"future_provider","code":7}}"#,
            r#"{"reason_type":"content_filtered","stop":"content_filter","detail":{"provider":"gemini","stage":"nowhere","reason":"SAFETY"}}"#,
            r#"{"reason_type":"content_filtered","stop":"content_filter","detail":"not an object"}"#,
            r#"{"reason_type":"content_filtered","stop":"content_filter","detail":null}"#,
            r#"{"reason_type":"content_filtered","stop":"content_filter"}"#,
        ] {
            let reason: AgentErrorReason = serde_json::from_str(raw).expect(raw);
            assert_eq!(
                reason,
                AgentErrorReason::ContentFiltered {
                    stop: ContentFilteredStop::ContentFilter,
                    detail: None,
                },
                "{raw}"
            );
        }
        let known: AgentErrorReason = serde_json::from_str(
            r#"{"reason_type":"content_filtered","stop":"content_filter","detail":{"provider":"gemini","stage":"prompt","reason":"BLOCKLIST"}}"#,
        )
        .expect("known detail");
        assert_eq!(
            known,
            AgentErrorReason::ContentFiltered {
                stop: ContentFilteredStop::ContentFilter,
                detail: Some(ProviderStopDetail::gemini(
                    GeminiStopStage::Prompt,
                    "BLOCKLIST",
                    Vec::new(),
                )),
            }
        );
    }

    // Copies of the released v0.9.19 failure reason and turn error metadata
    // (tag v0.9.19, crates/meerkat-core/src/event.rs, lines 296-411 and
    // 638-667, re-indented): the types a 0.9.19 process decodes a failed
    // turn's error with. The types they name are this tree's.
    #[allow(dead_code)]
    mod released_v0_9_19_turn_error {
        use crate::error::{LlmProviderErrorKind, LlmProviderErrorRetryability};
        use crate::hooks::{HookFailureReason, HookId, HookPoint, HookReasonCode};
        use crate::turn_execution_authority::{TurnTerminalCauseKind, TurnTerminalOutcome};
        use serde::{Deserialize, Serialize};
        use serde_json::Value;

        #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
        #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(tag = "reason_type", rename_all = "snake_case")]
        pub enum AgentErrorReason {
            LlmRateLimited {
                #[serde(default, skip_serializing_if = "Option::is_none")]
                retry_after_ms: Option<u64>,
            },
            LlmContextExceeded {
                /// The context limit the failure reported, in tokens: the model's
                /// window or input ceiling, or 0 when a provider error named none.
                max: u32,
                /// The token count the failure reported. A refusal before dispatch
                /// reports the request's estimate, above `max`. After dispatch it is
                /// the provider's count and can be at or below `max`: a response the
                /// provider stopped because the window filled reports the call's own
                /// tokens. Do not compute an overflow from `max` and `requested`.
                requested: u32,
            },
            LlmAuthError,
            LlmInvalidModel {
                model: String,
            },
            LlmProviderError {
                provider_error_kind: LlmProviderErrorKind,
                provider_error_retryability: LlmProviderErrorRetryability,
                provider_error: Value,
            },
            LlmNetworkTimeout {
                duration_ms: u64,
            },
            LlmCallTimeout {
                duration_ms: u64,
            },
            HookDenied {
                #[serde(default, skip_serializing_if = "Option::is_none")]
                hook_id: Option<HookId>,
                point: HookPoint,
                reason_code: HookReasonCode,
            },
            HookTimeout {
                hook_id: HookId,
                timeout_ms: u64,
            },
            HookExecutionFailed {
                hook_id: HookId,
                reason: String,
            },
            HookConfigInvalid {
                reason: String,
            },
            StructuredOutputValidationFailed {
                attempts: u32,
                reason: String,
            },
            InvalidOutputSchema {
                reason: String,
            },
            AuthReauthRequired {
                binding_key: String,
                message: String,
            },
            CallbackPending {
                /// Empty on pre-durable-callback (v0.8.7) event-log lines, which
                /// predate the field; live producers always populate it.
                #[serde(default, skip_serializing_if = "String::is_empty")]
                tool_use_id: String,
                tool_name: String,
                args: Value,
            },
            TurnTerminalCause {
                outcome: TurnTerminalOutcome,
                cause_kind: TurnTerminalCauseKind,
            },
            ModelFallbackResumeHeld {
                provider: crate::Provider,
                model: String,
                reason: crate::model_fallback::ModelFallbackSkipReason,
            },
            HookLaunchRefused {
                hook_id: HookId,
                reason: HookFailureReason,
            },
            /// The provider refused or filtered the response: every
            /// [`AgentError::ContentFiltered`] failure, with the provider's own
            /// account when it gave one.
            ContentFiltered {
                /// Which refusing stop the provider ended the response with.
                stop: crate::types::ContentFilteredStop,
                /// The provider's tagged evidence, absent when it sent none. An
                /// unknown provider or a malformed detail decodes as absent.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::types::deserialize_lenient_provider_stop_detail"
                )]
                detail: Option<crate::types::ProviderStopDetail>,
            },
            /// The session's build refused its scoped tool grant gate
            /// ([`AgentError::ToolGrantGateRefused`]): no grant could honour it. A
            /// turn whose build was refused carries it, so a surface answers the
            /// turn with the refusal it answers the session error with.
            ToolGrantGateRefused {
                refusal: crate::tool_grant::GrantGateRefusal,
            },
            // The requested `reasoning_effort` level was refused for the model and
            // route (`AgentError::ReasoningEffortRefused`): at a build, at a
            // reconfiguration or before a provider request. A turn that failed for
            // it carries the refusal, so a surface answers the turn with the
            // refusal it answers the session error with. Boxed to keep the reason,
            // and every error that carries one, small; the wire form is the
            // refusal's own.
            ReasoningEffortRefused {
                refusal: Box<crate::ReasoningEffortRefusal>,
            },
        }

        /// Stable machine-readable metadata for a turn failure.
        ///
        /// Human-readable diagnostics remain in `detail`; consumers should key
        /// behavior off `kind`/`terminal` instead of parsing display strings.
        #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
        #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
        pub struct TurnErrorMetadata {
            /// Closed failure classifier, serialized as `llm_failure`,
            /// `runtime_apply_failure`, etc.
            pub kind: TurnTerminalCauseKind,
            /// Whether this error terminated the turn/runtime boundary.
            #[serde(default)]
            pub terminal: bool,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            pub outcome: Option<TurnTerminalOutcome>,
            /// Original operator-facing diagnostic text.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            pub detail: Option<String>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            pub provider: Option<String>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            pub model: Option<String>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            pub retryable: Option<bool>,
            /// Exact typed failure reason retained from the terminal producer.
            /// Health and recovery projections consume this instead of parsing
            /// `detail` or re-observing an ephemeral actor failure.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            pub reason: Option<AgentErrorReason>,
        }
    }

    /// The error of a turn whose apply failed for `cause`, as the runtime
    /// stages it on the failed run: the runtime apply failure over the
    /// cause's message, with the typed reason the cause keeps.
    fn failed_turn_error_of(cause: &crate::lifecycle::CoreApplyFailureCause) -> TurnErrorMetadata {
        let mut error = TurnErrorMetadata::runtime_apply_failure(cause.message());
        error.reason = cause.reason().cloned();
        error
    }

    /// Whether `value` holds `part` anywhere under it.
    fn holds_value(value: &Value, part: &Value) -> bool {
        value == part
            || match value {
                Value::Object(members) => members.values().any(|member| holds_value(member, part)),
                Value::Array(items) => items.iter().any(|item| holds_value(item, part)),
                _ => false,
            }
    }

    /// The error of a turn whose build provider authentication prevented is
    /// read by a process of the previous release: a 0.9.19 process that
    /// receives it (a reply across mixed versions, a stored value after a
    /// step back) decodes it with its own types. It must decode there, with
    /// no typed reason, which is what 0.9.19 itself wrote for this failure,
    /// and with every member 0.9.19 knows unchanged. The error as this
    /// release writes it is byte for byte what the released type writes: it
    /// holds no member the released type lacks, and the typed failure is
    /// not in it.
    #[test]
    fn a_provider_auth_failed_turns_error_decodes_with_the_released_v0_9_19_types() {
        use released_v0_9_19_turn_error as released;

        let failure = crate::service::SessionProviderAuthFailure {
            kind: crate::AuthErrorKind::UserReauthRequired,
            provider: crate::Provider::OpenAI,
            realm_id: Some(crate::RealmId::parse("global").expect("a realm id")),
            binding_id: Some(crate::BindingId::parse("copilot_openai").expect("a binding id")),
        };
        let cause = crate::lifecycle::CoreApplyFailureCause::from_session_error(
            &crate::service::SessionError::provider_auth_failure(failure.clone()),
        );
        let error = failed_turn_error_of(&cause);
        let wire = serde_json::to_string(&error).expect("serialize");
        let written: Value = serde_json::from_str(&wire).expect("the error is JSON");
        assert!(
            !holds_value(
                &written,
                &serde_json::to_value(&failure).expect("the failure encodes")
            ),
            "the turn's error does not hold the typed failure: {wire}"
        );

        let decoded: released::TurnErrorMetadata = serde_json::from_str(&wire)
            .unwrap_or_else(|error| panic!("the released types decode the error: {error}: {wire}"));
        assert_eq!(
            serde_json::to_string(&decoded).expect("the released value encodes"),
            wire,
            "the error as written is byte for byte what the released type writes"
        );
        let released::TurnErrorMetadata {
            kind,
            terminal,
            outcome,
            detail,
            provider,
            model,
            retryable,
            reason,
        } = decoded.clone();
        assert_eq!(
            reason, None,
            "0.9.19 wrote no typed reason for this failure"
        );
        assert_eq!(
            (kind, terminal, outcome, detail, provider, model, retryable),
            (
                error.kind,
                error.terminal,
                error.outcome,
                error.detail.clone(),
                error.provider.clone(),
                error.model.clone(),
                error.retryable,
            ),
            "every member the released type knows is unchanged"
        );
        // What the released process holds is what 0.9.19 wrote for this
        // failure: the runtime apply failure over the message, nothing more.
        assert_eq!(
            serde_json::to_value(&decoded).expect("the released value encodes"),
            serde_json::to_value(TurnErrorMetadata::runtime_apply_failure(cause.message()))
                .expect("the error encodes"),
        );
    }

    /// A refused scoped tool grant gate is a typed reason: the agent error's
    /// report carries it, and its wire form is the refusal under the
    /// `tool_grant_gate_refused` tag, which reads back to the same reason.
    #[test]
    fn refused_grant_gate_reason_is_typed_on_the_wire() {
        let refusal = crate::tool_grant::GrantGateRefusal::UnknownFamily {
            family: "shel".to_string(),
        };
        let error = crate::error::AgentError::ToolGrantGateRefused(Box::new(refusal.clone()));
        let reason = AgentErrorReason::ToolGrantGateRefused { refusal };
        let report = AgentErrorReport::from_agent_error(&error);
        assert_eq!(report.class, AgentErrorClass::Build);
        assert_eq!(report.reason, Some(reason.clone()));

        let wire = serde_json::to_value(&reason).expect("serialize");
        assert_eq!(
            wire,
            serde_json::json!({
                "reason_type": "tool_grant_gate_refused",
                "refusal": {"kind": "unknown_family", "family": "shel"},
            })
        );
        let decoded: AgentErrorReason = serde_json::from_value(wire).expect("decode");
        assert_eq!(decoded, reason);
    }

    /// A refused reasoning effort level is a typed reason whose refusal is
    /// boxed, so the reason and every error that carries one stay small. The
    /// box changes nothing on the wire or in the schema: the reason
    /// serializes as the refusal's own document under the
    /// `reasoning_effort_refused` tag and reads back, and a boxed refusal has
    /// the refusal's schema.
    #[test]
    fn refused_reasoning_effort_reason_is_boxed_and_unchanged_on_the_wire() {
        let document = serde_json::json!({
            "requested": "max", "provider": "anthropic", "model": "test-anthropic-default",
            "route": {"backend": "anthropic_api", "api": "messages"},
            "reason": "unsupported_level", "supported": ["low", "medium", "high"],
            "facts": "catalog",
        });
        let refusal: crate::ReasoningEffortRefusal =
            serde_json::from_value(document.clone()).expect("a refusal document reads");
        let error = crate::error::AgentError::ReasoningEffortRefused(Box::new(refusal.clone()));
        let reason = AgentErrorReason::ReasoningEffortRefused {
            refusal: Box::new(refusal),
        };
        assert_eq!(
            AgentErrorReason::from_agent_error(&error),
            Some(reason.clone())
        );

        let wire = serde_json::to_value(&reason).expect("serialize");
        assert_eq!(
            wire,
            serde_json::json!({"reason_type": "reasoning_effort_refused", "refusal": document})
        );
        let decoded: AgentErrorReason = serde_json::from_value(wire).expect("decode");
        assert_eq!(decoded, reason);

        #[cfg(feature = "schema")]
        {
            let boxed = schemars::schema_for!(Box<crate::ReasoningEffortRefusal>);
            let plain = schemars::schema_for!(crate::ReasoningEffortRefusal);
            assert_eq!(
                serde_json::to_string(&boxed).expect("schema serializes"),
                serde_json::to_string(&plain).expect("schema serializes"),
                "a boxed refusal has the refusal's schema"
            );
        }
    }

    #[test]
    fn provider_error_projection_uses_canonical_retryability() {
        for (kind, raw_retryability, expected_retryable) in [
            (
                LlmProviderErrorKind::OperationObservationUnavailable,
                LlmProviderErrorRetryability::Retryable,
                false,
            ),
            (
                LlmProviderErrorKind::OperationObservationUnavailable,
                LlmProviderErrorRetryability::NonRetryable,
                false,
            ),
            (
                LlmProviderErrorKind::ServerOverloaded,
                LlmProviderErrorRetryability::Retryable,
                true,
            ),
            (
                LlmProviderErrorKind::ServerOverloaded,
                LlmProviderErrorRetryability::NonRetryable,
                false,
            ),
        ] {
            let details = serde_json::json!({"provider_code": "retained"});
            let error = AgentError::llm(
                "anthropic",
                LlmFailureReason::ProviderError(crate::error::LlmProviderError::new(
                    kind,
                    raw_retryability,
                    details.clone(),
                )),
                "provider diagnostic",
            );
            assert_eq!(error.is_recoverable(), expected_retryable);
            let expected_reason = AgentErrorReason::LlmProviderError {
                provider_error_kind: kind,
                provider_error_retryability: if expected_retryable {
                    LlmProviderErrorRetryability::Retryable
                } else {
                    LlmProviderErrorRetryability::NonRetryable
                },
                provider_error: details,
            };
            let report = AgentErrorReport::from_agent_error(&error);
            assert_eq!(report.class, AgentErrorClass::Llm);
            assert_eq!(report.reason, Some(expected_reason.clone()));
            let metadata = TurnErrorMetadata::from_agent_error(&error).unwrap();
            assert_eq!(metadata.retryable, Some(expected_retryable));
            assert_eq!(metadata.reason, Some(expected_reason.clone()));
            let projected = TurnErrorMetadata::from_agent_error_report(&report, "detail").unwrap();
            assert_eq!(projected.retryable, Some(expected_retryable));
            assert_eq!(projected.reason, Some(expected_reason));
        }
    }

    #[test]
    fn decoded_provider_report_normalizes_retryability_without_losing_details() {
        for (kind, raw_retryability, expected_retryable) in [
            ("operation_observation_unavailable", "retryable", false),
            ("operation_observation_unavailable", "non_retryable", false),
            ("server_overloaded", "retryable", true),
            ("server_overloaded", "non_retryable", false),
        ] {
            let wire = serde_json::json!({
                "class": "llm",
                "message": "provider diagnostic",
                "reason": {
                    "reason_type": "llm_provider_error",
                    "provider_error_kind": kind,
                    "provider_error_retryability": raw_retryability,
                    "provider_error": {"provider_code": "retained"}
                }
            });
            let report: AgentErrorReport = serde_json::from_value(wire.clone()).unwrap();
            let metadata = TurnErrorMetadata::from_agent_error_report(&report, "detail").unwrap();
            assert_eq!(metadata.retryable, Some(expected_retryable));
            let mut expected_reason = wire["reason"].clone();
            expected_reason["provider_error_retryability"] =
                serde_json::json!(if expected_retryable {
                    "retryable"
                } else {
                    "non_retryable"
                });
            let projected = serde_json::to_value(&metadata).unwrap();
            assert_eq!(projected["reason"], expected_reason);
            assert_eq!(
                projected["retryable"],
                serde_json::json!(expected_retryable)
            );
            assert_eq!(metadata.detail.as_deref(), Some("detail"));
            assert_eq!(metadata.kind, TurnTerminalCauseKind::LlmFailure);
            assert_eq!(metadata.outcome, Some(TurnTerminalOutcome::Failed));
            assert!(metadata.terminal);
            assert_eq!(serde_json::to_value(&report).unwrap(), wire);
            let restored: TurnErrorMetadata = serde_json::from_value(projected).unwrap();
            assert_eq!(restored, metadata);
        }
    }

    /// A stored retry-exhausted turn error reads in both forms: the record
    /// an earlier release wrote, which carries no provider facts, and the
    /// record that carries them. Both use only the fields a stored
    /// `llm_failure` turn error already fills, so a release that wrote the
    /// first form reads the second, and each form is written back unchanged.
    #[test]
    fn stored_retry_exhausted_turn_error_reads_with_and_without_provider_facts() {
        let without_facts = serde_json::json!({
            "kind": "retry_exhausted",
            "terminal": true,
            "outcome": "failed",
            "detail": "Terminal failure: Failed (RetryExhausted): retry exhausted: \
                       LLM error (self_hosted): Server overloaded (503)",
        });
        let decoded: TurnErrorMetadata = serde_json::from_value(without_facts.clone()).unwrap();
        assert_eq!(decoded.kind, TurnTerminalCauseKind::RetryExhausted);
        assert_eq!(decoded.outcome, Some(TurnTerminalOutcome::Failed));
        assert!(decoded.terminal);
        assert_eq!(decoded.provider, None);
        assert_eq!(decoded.model, None);
        assert_eq!(decoded.retryable, None);
        assert_eq!(decoded.reason, None);
        assert_eq!(serde_json::to_value(&decoded).unwrap(), without_facts);

        let with_facts = serde_json::json!({
            "kind": "retry_exhausted",
            "terminal": true,
            "outcome": "failed",
            "detail": "Terminal failure: Failed (RetryExhausted): retry exhausted: \
                       LLM error (self_hosted): Server overloaded (503)",
            "provider": "self_hosted",
            "retryable": true,
            "reason": {
                "reason_type": "llm_provider_error",
                "provider_error_kind": "server_overloaded",
                "provider_error_retryability": "retryable",
                "provider_error": { "message": "Server overloaded (503)" },
            },
        });
        let decoded: TurnErrorMetadata = serde_json::from_value(with_facts.clone()).unwrap();
        assert_eq!(decoded.kind, TurnTerminalCauseKind::RetryExhausted);
        assert_eq!(decoded.provider.as_deref(), Some("self_hosted"));
        assert_eq!(decoded.retryable, Some(true));
        assert_eq!(
            decoded.reason,
            Some(AgentErrorReason::LlmProviderError {
                provider_error_kind: LlmProviderErrorKind::ServerOverloaded,
                provider_error_retryability: LlmProviderErrorRetryability::Retryable,
                provider_error: serde_json::json!({ "message": "Server overloaded (503)" }),
            })
        );
        assert_eq!(serde_json::to_value(&decoded).unwrap(), with_facts);
    }

    /// The retry-exhausted facts are built only from an LLM failure of a
    /// retried class, always under the `retry_exhausted` cause and with
    /// `retryable: true`; every retried class keeps its own typed reason.
    ///
    /// `retryable` is written as a constant, so the row also holds the two
    /// classifiers together: every class the retry policy retries
    /// ([`crate::retry::LlmRetryFailure::from_agent_error`], the guard of
    /// these facts) is one [`AgentError::is_recoverable`] accepts, and no
    /// class outside it is.
    #[test]
    fn retry_exhausted_facts_keep_the_typed_reason_of_each_retried_class() {
        let details = serde_json::json!({ "status": 503 });
        let mut retried_classes = vec![
            (
                LlmFailureReason::RateLimited {
                    retry_after: Some(std::time::Duration::from_secs(7)),
                },
                AgentErrorReason::LlmRateLimited {
                    retry_after_ms: Some(7_000),
                },
            ),
            (
                LlmFailureReason::RateLimited { retry_after: None },
                AgentErrorReason::LlmRateLimited {
                    retry_after_ms: None,
                },
            ),
            (
                LlmFailureReason::NetworkTimeout { duration_ms: 30 },
                AgentErrorReason::LlmNetworkTimeout { duration_ms: 30 },
            ),
            (
                LlmFailureReason::CallTimeout { duration_ms: 40 },
                AgentErrorReason::LlmCallTimeout { duration_ms: 40 },
            ),
            (
                LlmFailureReason::StreamStalled { inactivity_ms: 50 },
                AgentErrorReason::LlmCallTimeout { duration_ms: 50 },
            ),
            (
                LlmFailureReason::ProviderError(crate::error::LlmProviderError::retryable(
                    LlmProviderErrorKind::ServerOverloaded,
                    details.clone(),
                )),
                AgentErrorReason::LlmProviderError {
                    provider_error_kind: LlmProviderErrorKind::ServerOverloaded,
                    provider_error_retryability: LlmProviderErrorRetryability::Retryable,
                    provider_error: details.clone(),
                },
            ),
        ];
        // The other provider error kinds a provider client reports as
        // retryable.
        for kind in [
            LlmProviderErrorKind::ServerError,
            LlmProviderErrorKind::ConnectionReset,
            LlmProviderErrorKind::Unknown,
            LlmProviderErrorKind::IncompleteResponse,
            LlmProviderErrorKind::AuthorizationRouteChanged,
        ] {
            retried_classes.push((
                LlmFailureReason::ProviderError(crate::error::LlmProviderError::retryable(
                    kind,
                    details.clone(),
                )),
                AgentErrorReason::LlmProviderError {
                    provider_error_kind: kind,
                    provider_error_retryability: LlmProviderErrorRetryability::Retryable,
                    provider_error: details.clone(),
                },
            ));
        }
        assert_eq!(retried_classes.len(), 11);
        for (reason, expected_reason) in retried_classes {
            let error = AgentError::llm("self_hosted", reason, "provider diagnostic");
            assert!(error.is_recoverable(), "{error}");
            let metadata = TurnErrorMetadata::retry_exhausted_from_llm_error(&error)
                .expect("a retried class has retry-exhausted facts");
            assert_eq!(metadata.kind, TurnTerminalCauseKind::RetryExhausted);
            assert_eq!(metadata.outcome, Some(TurnTerminalOutcome::Failed));
            assert!(metadata.terminal);
            assert_eq!(metadata.detail.as_deref(), Some("provider diagnostic"));
            assert_eq!(metadata.provider.as_deref(), Some("self_hosted"));
            assert_eq!(metadata.model, None);
            assert_eq!(metadata.retryable, Some(true));
            assert_eq!(metadata.reason, Some(expected_reason));

            // A failure that carries settlement failures of its dispatch is
            // classified by the failure itself.
            let wrapped = AgentError::WithSettlementFailures {
                error: Box::new(error),
                failures: Vec::new(),
            };
            assert_eq!(
                TurnErrorMetadata::retry_exhausted_from_llm_error(&wrapped),
                Some(metadata),
                "{wrapped}"
            );
        }

        // A failure that is not retried has no retry-exhausted facts: it
        // keeps the `llm_failure` form, and an error that is not an LLM
        // failure has neither.
        for reason in [
            LlmFailureReason::ProviderError(crate::error::LlmProviderError::non_retryable(
                LlmProviderErrorKind::InvalidRequest,
                serde_json::json!({ "status": 400 }),
            )),
            LlmFailureReason::AuthError,
            LlmFailureReason::InvalidModel("retired-model".to_string()),
            LlmFailureReason::ContextExceeded {
                max: 10,
                requested: 20,
            },
        ] {
            let error = AgentError::llm("self_hosted", reason, "provider diagnostic");
            assert!(!error.is_recoverable(), "{error}");
            assert_eq!(
                TurnErrorMetadata::retry_exhausted_from_llm_error(&error),
                None,
                "{error}"
            );
            assert_eq!(
                TurnErrorMetadata::from_agent_error(&error).map(|metadata| metadata.kind),
                Some(TurnTerminalCauseKind::LlmFailure),
                "{error}"
            );
        }
        assert_eq!(
            TurnErrorMetadata::retry_exhausted_from_llm_error(&AgentError::InternalError(
                "not an LLM failure".to_string()
            )),
            None
        );
        assert_eq!(
            TurnErrorMetadata::retry_exhausted_from_llm_error(&AgentError::TerminalFailure {
                outcome: TurnTerminalOutcome::Failed,
                cause_kind: TurnTerminalCauseKind::RetryExhausted,
                message: "retry exhausted".to_string(),
            }),
            None
        );
    }

    #[test]
    fn agent_error_report_fails_closed_for_unknown_terminal_cause() {
        let error = crate::error::AgentError::TerminalFailure {
            outcome: TurnTerminalOutcome::Failed,
            cause_kind: TurnTerminalCauseKind::Unknown,
            message: "display text must not publish terminal cause".to_string(),
        };

        let report = AgentErrorReport::from_agent_error(&error);

        assert_eq!(report.class, AgentErrorClass::Internal);
        assert_eq!(report.reason, None);
        assert_eq!(report.message, error.to_string());
    }

    #[test]
    fn durable_projection_authority_unknown_reports_internal_without_turn_terminal_cause() {
        let error = crate::error::AgentError::session_durable_projection_authority_unknown(
            "durable transcript and live projection diverged",
        );

        let report = AgentErrorReport::from_agent_error(&error);

        assert_eq!(report.class, AgentErrorClass::Internal);
        assert_eq!(report.reason, None);
        assert_eq!(TurnErrorMetadata::from_agent_error(&error), None);
    }

    #[test]
    fn operation_observation_diagnostic_contains_only_safe_correlation() {
        let operation_id = crate::OperationId::new();
        let event = AgentEvent::OperationObservationFailed {
            operation_id: operation_id.clone(),
            phase: crate::authorization::OperationObservationPhase::Outcome,
        };
        assert_eq!(
            serde_json::to_value(event).unwrap(),
            serde_json::json!({
                "type": "operation_observation_failed",
                "operation_id": operation_id,
                "phase": "outcome",
            })
        );
    }

    #[test]
    fn test_agent_event_type_mapping_is_total_for_all_variants() {
        let events = vec![
            AgentEvent::RunStarted {
                reasoning_effort: None,
                request_reasoning: None,
                identity: Default::default(),
                session_id: SessionId::new(),
                input: RunInput::Content {
                    content: crate::types::ContentInput::Text("Hello".to_string()),
                },
            },
            AgentEvent::RunCompleted {
                identity: Default::default(),
                session_id: SessionId::new(),
                result: "Done".to_string(),
                structured_output: None,
                extraction_required: false,
                usage: Usage::default().into(),
                terminal_cause_kind: None,
                assistant_message_id: None,
            },
            AgentEvent::RunFailed {
                identity: Default::default(),
                session_id: SessionId::new(),
                error_report: AgentErrorReport {
                    class: AgentErrorClass::Internal,
                    reason: None,
                    message: "failed".to_string(),
                },
                terminal_cause_kind: None,
            },
            AgentEvent::HookStarted {
                hook_id: HookId::new("hook-1"),
                point: HookPoint::RunStarted,
            },
            AgentEvent::HookCompleted {
                hook_id: HookId::new("hook-1"),
                point: HookPoint::RunStarted,
                duration_ms: 1,
            },
            AgentEvent::HookFailed {
                hook_id: HookId::new("hook-1"),
                point: HookPoint::RunStarted,
                reason: HookFailureReason::execution_failed("failed"),
            },
            AgentEvent::HookLaunchRefused {
                hook_id: HookId::new("refused-hook"),
                point: HookPoint::PreToolExecution,
                reason: HookFailureReason::ConfinementRefused {
                    refusal: crate::confinement::ConfinementRefusal::UnsupportedRequirement,
                },
                tool_use_id: Some("call-refused".to_string()),
            },
            AgentEvent::HookDenied {
                hook_id: HookId::new("hook-1"),
                point: HookPoint::RunStarted,
                reason_code: HookReasonCode::PolicyViolation,
                message: "nope".to_string(),
                payload: None,
            },
            AgentEvent::TurnStarted {
                turn_number: 1,
                assistant_message_id: None,
            },
            AgentEvent::ReasoningDelta {
                delta: "think".to_string(),
                assistant_message_id: None,
            },
            AgentEvent::ReasoningComplete {
                content: "done".to_string(),
                assistant_message_id: None,
            },
            AgentEvent::TextDelta {
                delta: "chunk".to_string(),
                assistant_message_id: None,
            },
            AgentEvent::TextComplete {
                content: "done".to_string(),
                assistant_message_id: None,
            },
            AgentEvent::AssistantImageAppended {
                image: AssistantImageEvent {
                    image_id: crate::AssistantImageId::new(uuid::Uuid::new_v4()),
                    blob_ref: crate::BlobRef {
                        blob_id: crate::BlobId::new("image-1"),
                        media_type: "image/png".to_string(),
                    },
                    media_type: crate::MediaType::new("image/png"),
                    width: 1024,
                    height: 1024,
                    revised_prompt: crate::RevisedPromptDisposition::NotRequested,
                    meta: crate::ProviderImageMetadata::NotEmitted,
                },
                assistant_message_id: None,
            },
            AgentEvent::ToolCallRequested {
                id: "tool-1".to_string(),
                name: "search".to_string(),
                args: tool_args(serde_json::json!({})),
            },
            AgentEvent::ToolResultReceived {
                id: "tool-1".to_string(),
                name: "search".to_string(),
                content: ContentBlock::text_vec("ok".to_string()),
                is_error: false,
            },
            AgentEvent::TurnCompleted {
                stop_reason: StopReason::EndTurn,
                usage: Some(crate::types::TurnUsage::host_declared(
                    crate::Provider::Other,
                    "event-test",
                    Usage::default(),
                )),
                assistant_message_id: None,
            },
            AgentEvent::ToolExecutionStarted {
                id: "tool-1".to_string(),
                name: "search".to_string(),
            },
            AgentEvent::ToolExecutionCompleted {
                id: "tool-1".to_string(),
                name: "search".to_string(),
                is_error: false,
                duration_ms: 1,
            },
            AgentEvent::ToolExecutionTimedOut {
                id: "tool-1".to_string(),
                name: "search".to_string(),
                timeout_ms: 1000,
            },
            AgentEvent::CompactionStarted {
                input_tokens: 1,
                estimated_history_tokens: 2,
                message_count: 3,
            },
            AgentEvent::CompactionCompleted {
                summary_tokens: 1,
                messages_before: 3,
                messages_after: 1,
                summary_source: Some(
                    crate::agent::compact::CompactionSummarySource::MechanicalFallback,
                ),
                estimated_history_tokens_after: None,
            },
            AgentEvent::CompactionFailed {
                reason: CompactionFailureReason::EmptySummary,
            },
            AgentEvent::OperationObservationFailed {
                operation_id: crate::OperationId::new(),
                phase: crate::authorization::OperationObservationPhase::Outcome,
            },
            AgentEvent::BudgetWarning {
                budget_type: BudgetType::Time,
                used: 1,
                limit: 2,
                percent: 50.0,
            },
            AgentEvent::Retrying {
                retry: LlmRetrySchedule {
                    failure: crate::retry::LlmRetryFailure {
                        provider: "anthropic".to_string(),
                        kind: crate::retry::LlmRetryFailureKind::NetworkTimeout,
                        retry_after_ms: None,
                        duration_ms: Some(100),
                        message: "retry".to_string(),
                    },
                    plan: crate::retry::LlmRetryPlan {
                        attempt: 1,
                        max_retries: 2,
                        computed_delay_ms: 100,
                        selected_delay_ms: 100,
                        retry_after_hint_ms: None,
                        rate_limit_floor_applied: false,
                        budget_capped: false,
                    },
                },
                assistant_message_id: None,
            },
            AgentEvent::SkillsResolved {
                skills: vec![],
                injection_bytes: 0,
            },
            AgentEvent::SkillResolutionFailed {
                skill_key: None,
                reason: SkillResolutionFailureReason::Unknown {
                    message: "missing".to_string(),
                },
            },
            AgentEvent::InteractionComplete {
                interaction_id: crate::interaction::InteractionId(uuid::Uuid::new_v4()),
                result: "ok".to_string(),
                structured_output: None,
            },
            AgentEvent::InteractionCallbackPending {
                interaction_id: crate::interaction::InteractionId(uuid::Uuid::new_v4()),
                tool_name: "external_mock".to_string(),
                args: serde_json::json!({"value": "browser"}),
                pending_tool_calls: Vec::new(),
            },
            AgentEvent::InteractionFailed {
                interaction_id: crate::interaction::InteractionId(uuid::Uuid::new_v4()),
                reason: InteractionFailureReason::abandoned("failed"),
            },
            AgentEvent::StreamTruncated {
                reason: StreamTruncationReason::StreamLagged { dropped: 3 },
            },
            AgentEvent::ToolConfigChanged {
                payload: ToolConfigChangedPayload::new(
                    ToolConfigChangeOperation::Reload,
                    "external",
                    ToolConfigChangeStatus::external_tool_delta(
                        ExternalToolDeltaPhase::Applied,
                        None,
                    ),
                )
                .with_applied_at_turn(Some(1)),
            },
            AgentEvent::background_job_completed(
                "j_123",
                "sleep 2",
                BackgroundJobTerminalStatus::Completed,
                "exit_code: 0",
            ),
            AgentEvent::TranscriptRewriteCommitted {
                session_id: SessionId::new(),
                record: rewrite_record_fixture(),
            },
            AgentEvent::ToolResultsBoundedForRequest {
                run_id: crate::lifecycle::RunId::new(),
                results: vec![BoundedToolResult {
                    tool_use_id: "tool-1".to_string(),
                    tool_name: "search".to_string(),
                    kept_bytes: 4_096,
                    total_bytes: 600_000,
                }],
                axis: ToolResultBoundAxis::RequestBytes,
            },
            AgentEvent::RequestedCompactionSkipped {
                run_id: crate::lifecycle::RunId::new(),
                reason: RequestedCompactionSkipReason::NothingToFold,
            },
            AgentEvent::OperatorInstructionsApplied {
                session_id: SessionId::new(),
                entry_sequence: 1,
                kind: crate::InstructionEntryKind::Snapshot,
                run_id: None,
                active: Vec::new(),
                changes: Vec::new(),
            },
        ];

        let expected_event_count = events.len();
        let mut kinds = std::collections::BTreeSet::new();
        for event in events {
            let kind = agent_event_type(&event);
            assert!(
                !kind.is_empty(),
                "event type mapping returned empty discriminator"
            );
            kinds.insert(kind);
        }
        assert_eq!(
            kinds.len(),
            expected_event_count,
            "expected one distinct discriminator per covered event variant"
        );
    }

    #[test]
    fn assistant_image_appended_event_serializes_typed_image_fact() {
        let event = AgentEvent::AssistantImageAppended {
            image: AssistantImageEvent {
                image_id: crate::AssistantImageId::new(uuid::Uuid::from_u128(42)),
                blob_ref: crate::BlobRef {
                    blob_id: crate::BlobId::new("generated-image"),
                    media_type: "image/png".to_string(),
                },
                media_type: crate::MediaType::new("image/png"),
                width: 1024,
                height: 1024,
                revised_prompt: crate::RevisedPromptDisposition::NotRequested,
                meta: crate::ProviderImageMetadata::NotEmitted,
            },
            assistant_message_id: None,
        };

        let json = serde_json::to_value(&event).unwrap();
        assert_eq!(json["type"], "assistant_image_appended");
        assert_eq!(json["image"]["blob_ref"]["blob_id"], "generated-image");
        assert_eq!(json["image"]["media_type"], "image/png");

        let roundtrip: AgentEvent = serde_json::from_value(json).unwrap();
        match roundtrip {
            AgentEvent::AssistantImageAppended { image, .. } => {
                assert_eq!(image.blob_ref.blob_id.as_str(), "generated-image");
                assert_eq!(image.width, 1024);
                assert_eq!(image.height, 1024);
            }
            other => panic!("expected assistant image event, got {other:?}"),
        }
    }

    #[test]
    fn test_budget_type_serialization() {
        assert_eq!(serde_json::to_value(BudgetType::Tokens).unwrap(), "tokens");
        assert_eq!(serde_json::to_value(BudgetType::Time).unwrap(), "time");
        assert_eq!(
            serde_json::to_value(BudgetType::ToolCalls).unwrap(),
            "tool_calls"
        );
    }

    #[test]
    fn test_scoped_agent_event_roundtrip() {
        let event = ScopedAgentEvent::new(
            vec![StreamScopeFrame::MobMember {
                flow_run_id: "run_123".to_string(),
                agent_identity: "writer".to_string(),
                agent_runtime_id: Some("writer:0".to_string()),
                fence_token: Some(1),
                generation: Some(0),
            }],
            AgentEvent::TextDelta {
                delta: "hello".to_string(),
                assistant_message_id: None,
            },
        );

        assert_eq!(event.scope_id, "mob:writer");

        let json = serde_json::to_value(&event).unwrap();
        let frame = &json["scope_path"][0];
        assert_eq!(frame["flow_run_id"], "run_123");
        assert_eq!(frame["agent_identity"], "writer");
        assert!(
            frame.get("agent_runtime_id").is_none(),
            "scoped stream frames must not serialize runtime incarnation ids"
        );
        assert!(
            frame.get("fence_token").is_none(),
            "scoped stream frames must not serialize fence tokens"
        );
        assert!(
            frame.get("generation").is_none(),
            "scoped stream frames must not serialize runtime generations"
        );
        let roundtrip: ScopedAgentEvent = serde_json::from_value(json).unwrap();
        assert_eq!(roundtrip.scope_id, "mob:writer");
        assert!(matches!(
            roundtrip.event,
            AgentEvent::TextDelta { ref delta, .. } if delta == "hello"
        ));
    }

    #[test]
    fn test_scope_id_from_path_formats() {
        let primary = vec![StreamScopeFrame::Primary {
            session_id: "sid_x".to_string(),
        }];
        assert_eq!(ScopedAgentEvent::scope_id_from_path(&primary), "primary");

        let mob = vec![StreamScopeFrame::MobMember {
            flow_run_id: "run_1".to_string(),
            agent_identity: "planner".to_string(),
            agent_runtime_id: Some("planner:2".to_string()),
            fence_token: Some(3),
            generation: Some(2),
        }];
        assert_eq!(ScopedAgentEvent::scope_id_from_path(&mob), "mob:planner");
    }

    #[test]
    fn test_event_envelope_roundtrip() {
        let session_id = SessionId::new();
        let envelope = EventEnvelope::new_session(
            session_id.clone(),
            7,
            Some("mob_1".to_string()),
            AgentEvent::TextDelta {
                delta: "hello".to_string(),
                assistant_message_id: None,
            },
        );
        let value = serde_json::to_value(&envelope).expect("serialize envelope");
        let parsed: EventEnvelope<AgentEvent> =
            serde_json::from_value(value).expect("deserialize envelope");
        assert_eq!(parsed.source_session_id(), Some(&session_id));
        assert_eq!(parsed.seq, 7);
        assert_eq!(parsed.mob_id.as_deref(), Some("mob_1"));
        assert!(parsed.timestamp_ms > 0);
        assert!(matches!(
            parsed.payload,
            AgentEvent::TextDelta { delta, .. } if delta == "hello"
        ));
    }

    #[test]
    fn event_envelope_requires_typed_source_identity() {
        let value = serde_json::json!({
            "event_id": uuid::Uuid::now_v7(),
            "source_id": "session:00000000-0000-4000-8000-000000000001",
            "seq": 7,
            "timestamp_ms": 1,
            "payload": {
                "type": "text_delta",
                "delta": "hello",
            },
        });

        let result = serde_json::from_value::<EventEnvelope<AgentEvent>>(value);

        assert!(
            result.is_err(),
            "source_id alone must not deserialize as canonical source identity"
        );
    }

    #[test]
    fn test_compare_event_envelopes_total_order() {
        let mut a = EventEnvelope::new(
            "a",
            1,
            None,
            AgentEvent::TurnStarted {
                turn_number: 1,
                assistant_message_id: None,
            },
        );
        let mut b = EventEnvelope::new(
            "a",
            2,
            None,
            AgentEvent::TurnStarted {
                turn_number: 2,
                assistant_message_id: None,
            },
        );
        a.timestamp_ms = 10;
        b.timestamp_ms = 10;
        assert_eq!(compare_event_envelopes(&a, &b), Ordering::Less);
        assert_eq!(compare_event_envelopes(&b, &a), Ordering::Greater);
    }

    /// The verbose per-call line counts presented input, so an Anthropic
    /// call's cached input is in it, and extraction outcomes print one line
    /// per extraction request.
    #[test]
    fn extraction_succeeded_origin_is_additive_on_the_wire() {
        let session_id = SessionId::new();
        let extraction = AgentEvent::ExtractionSucceeded {
            session_id: session_id.clone(),
            structured_output: serde_json::json!({"answer": 1}),
            schema_warnings: None,
            request_usage: Vec::new(),
            origin: StructuredOutputOrigin::ExtractionRequest,
        };
        let value = serde_json::to_value(&extraction).expect("serialize");
        assert!(
            value.get("origin").is_none(),
            "the extraction-request default is omitted: {value}"
        );
        let decoded: AgentEvent = serde_json::from_value(value).expect("an event without origin");
        assert!(matches!(
            decoded,
            AgentEvent::ExtractionSucceeded {
                origin: StructuredOutputOrigin::ExtractionRequest,
                ..
            }
        ));

        let final_reply = AgentEvent::ExtractionSucceeded {
            session_id,
            structured_output: serde_json::json!({"answer": 1}),
            schema_warnings: None,
            request_usage: Vec::new(),
            origin: StructuredOutputOrigin::FinalReply,
        };
        assert_eq!(
            format_verbose_event(&final_reply).as_deref(),
            Some("  ✓ Structured output validated from the final reply (no extraction request)")
        );
        let value = serde_json::to_value(&final_reply).expect("serialize");
        assert_eq!(value["origin"], "final_reply");
        let decoded: AgentEvent = serde_json::from_value(value).expect("deserialize");
        assert!(matches!(
            decoded,
            AgentEvent::ExtractionSucceeded {
                origin: StructuredOutputOrigin::FinalReply,
                ..
            }
        ));
    }

    #[test]
    fn setup_failure_model_projection_excludes_raw_diagnostics_and_nonfailures() {
        for operation in [
            ToolConfigChangeOperation::Add,
            ToolConfigChangeOperation::Reload,
        ] {
            let notice =
                ExternalToolDelta::new("local-server", operation, ExternalToolDeltaPhase::Failed)
                    .with_detail(Some("/private/host-path TOKEN=secret raw stderr".into()));
            let message = notice
                .model_setup_failure_notice()
                .expect("typed setup failure");
            let encoded = serde_json::to_string(&message).unwrap();
            assert!(encoded.contains("local-server"));
            assert!(!encoded.contains("/private/host-path"));
            assert!(!encoded.contains("TOKEN=secret"));
            assert!(!encoded.contains("raw stderr"));
        }
        for phase in [
            ExternalToolDeltaPhase::Pending,
            ExternalToolDeltaPhase::Applied,
            ExternalToolDeltaPhase::Draining,
            ExternalToolDeltaPhase::Forced,
        ] {
            assert!(
                ExternalToolDelta::new("local-server", ToolConfigChangeOperation::Add, phase)
                    .model_setup_failure_notice()
                    .is_none()
            );
        }
        assert!(
            ExternalToolDelta::new(
                "local-server",
                ToolConfigChangeOperation::Remove,
                ExternalToolDeltaPhase::Failed
            )
            .model_setup_failure_notice()
            .is_none()
        );
    }

    #[test]
    fn setup_confinement_refusal_survives_model_and_host_projection_without_diagnostics() {
        use crate::confinement::ConfinementRefusal;
        for operation in [
            ToolConfigChangeOperation::Add,
            ToolConfigChangeOperation::Reload,
        ] {
            for refusal in [
                ConfinementRefusal::InvalidRequirement,
                ConfinementRefusal::InvalidLaunch,
                ConfinementRefusal::UnsupportedRequirement,
                ConfinementRefusal::BackendUnavailable,
                ConfinementRefusal::PreparationFailed,
                ConfinementRefusal::UntrustedConfigurationSource,
            ] {
                // Exercise the outward wire carrier and the private notice
                // decoder as well as the in-memory projection.
                let mut wire = serde_json::to_value(
                    ExternalToolDelta::new(
                        "local-server",
                        operation.clone(),
                        ExternalToolDeltaPhase::Failed,
                    )
                    .with_detail(Some("/private/host-path TOKEN=secret raw stderr".into())),
                )
                .unwrap();
                wire["confinement_refusal"] = serde_json::to_value(refusal).unwrap();
                let delta: ExternalToolDelta = serde_json::from_value(wire).unwrap();
                let message = delta
                    .model_setup_failure_notice()
                    .expect("failed setup notice");
                let crate::types::Message::SystemNotice(notice) = &message else {
                    panic!("expected a system notice");
                };
                assert!(
                    notice
                        .model_projection_text()
                        .contains(&refusal.to_string())
                );
                assert!(
                    notice
                        .model_projection_text()
                        .contains("Continue with the tools")
                );
                let encoded = serde_json::to_value(&notice.blocks[0]).unwrap();
                assert_eq!(encoded["phase"], "failed");
                assert_eq!(
                    encoded["confinement_refusal"],
                    serde_json::to_value(refusal).unwrap()
                );
                let decoded: crate::types::SystemNoticeBlock =
                    serde_json::from_value(encoded.clone()).unwrap();
                assert_eq!(serde_json::to_value(decoded).unwrap(), encoded);
                let model_wire = serde_json::to_string(&message).unwrap();
                assert!(!model_wire.contains("/private/host-path"));
                assert!(!model_wire.contains("TOKEN=secret"));
                assert!(!model_wire.contains("raw stderr"));
                let host = serde_json::to_value(delta.to_tool_config_changed_payload()).unwrap();
                assert_eq!(host["status_info"]["phase"], "failed");
                assert_eq!(
                    host["status_info"]["confinement_refusal"],
                    serde_json::to_value(refusal).unwrap()
                );
            }
        }
    }

    #[test]
    fn legacy_setup_failure_and_text_lookalike_do_not_acquire_typed_refusal() {
        let delta = ExternalToolDelta::new(
            "local-server",
            ToolConfigChangeOperation::Add,
            ExternalToolDeltaPhase::Failed,
        )
        .with_detail(Some(
            crate::confinement::ConfinementRefusal::UnsupportedRequirement.to_string(),
        ));
        let legacy = serde_json::to_value(&delta).unwrap();
        assert!(legacy.get("confinement_refusal").is_none());
        let decoded: ExternalToolDelta = serde_json::from_value(legacy.clone()).unwrap();
        assert_eq!(serde_json::to_value(&decoded).unwrap(), legacy);
        let host = serde_json::to_value(decoded.to_tool_config_changed_payload()).unwrap();
        assert!(host["status_info"].get("confinement_refusal").is_none());
        let status: ToolConfigChangeStatus =
            serde_json::from_value(host["status_info"].clone()).unwrap();
        assert_eq!(serde_json::to_value(status).unwrap(), host["status_info"]);
        let crate::types::Message::SystemNotice(notice) =
            decoded.model_setup_failure_notice().unwrap()
        else {
            panic!("expected generic setup failure");
        };
        let block = serde_json::to_value(&notice.blocks[0]).unwrap();
        assert!(block.get("confinement_refusal").is_none());
        let decoded: crate::types::SystemNoticeBlock =
            serde_json::from_value(block.clone()).unwrap();
        assert_eq!(serde_json::to_value(decoded).unwrap(), block);
        assert!(
            !notice
                .model_projection_text()
                .contains("unsupported by this backend")
        );
    }

    /// Each model-fallback event is one verbose line that names the models,
    /// and a skip says why. The reason is printed by its wire name.
    #[test]
    fn verbose_lines_name_the_fallback_models_and_the_skip_reason() {
        use crate::model_fallback::{ModelFallbackSkipReason, ModelFallbackSkippedTarget};

        let identity = |provider: crate::Provider, model: &str| crate::SessionLlmIdentity {
            model: model.to_string(),
            provider,
            self_hosted_server_id: None,
            provider_params: None,
            auth_binding: None,
        };
        // Synthetic ids, the test catalog's: core holds no provider model
        // name, in its tests too.
        let previous = identity(crate::Provider::Anthropic, "test-anthropic-default");
        let target = identity(crate::Provider::OpenAI, "test-openai-default");
        let retry = LlmRetrySchedule {
            failure: crate::retry::LlmRetryFailure {
                provider: "anthropic".to_string(),
                kind: crate::retry::LlmRetryFailureKind::NetworkTimeout,
                retry_after_ms: None,
                duration_ms: Some(100),
                message: "retry".to_string(),
            },
            plan: crate::retry::LlmRetryPlan {
                attempt: 1,
                max_retries: 2,
                computed_delay_ms: 100,
                selected_delay_ms: 100,
                retry_after_hint_ms: None,
                rate_limit_floor_applied: false,
                budget_capped: false,
            },
        };

        assert_eq!(
            format_verbose_event(&AgentEvent::ModelFallbackStaged {
                retry: retry.clone(),
                previous: previous.clone(),
                target: target.clone(),
            })
            .as_deref(),
            Some(
                "  ↪ Model fallback staged: anthropic:test-anthropic-default → openai:test-openai-default"
            )
        );
        assert_eq!(
            format_verbose_event(&AgentEvent::ModelFallbackCommitted {
                retry: retry.clone(),
                previous: previous.clone(),
                target: target.clone(),
            })
            .as_deref(),
            Some(
                "  ↪ Model fallback committed: anthropic:test-anthropic-default → openai:test-openai-default"
            )
        );

        let every_reason = [
            ModelFallbackSkipReason::ProviderBoundary,
            ModelFallbackSkipReason::AuthUnavailable,
            ModelFallbackSkipReason::ContextFit,
            ModelFallbackSkipReason::ContextUnknown,
            ModelFallbackSkipReason::OutputBudget,
            ModelFallbackSkipReason::ToolParity,
            ModelFallbackSkipReason::ModalityParity,
            ModelFallbackSkipReason::RequestUnsupported,
            ModelFallbackSkipReason::AdmissionUnavailable,
            ModelFallbackSkipReason::ToolChoiceUnsupported,
            ModelFallbackSkipReason::ReasoningEffortUnsupported,
        ];
        for reason in every_reason {
            let wire = serde_json::to_value(reason).expect("a skip reason serializes");
            assert_eq!(
                wire,
                serde_json::Value::String(reason.as_str().to_string()),
                "the printed name is the wire name"
            );
            assert_eq!(
                format_verbose_event(&AgentEvent::ModelFallbackSkipped {
                    retry: retry.clone(),
                    target: ModelFallbackSkippedTarget::new(target.clone(), reason),
                }),
                Some(format!(
                    "  ↪ Model fallback skipped: openai:test-openai-default ({})",
                    reason.as_str()
                ))
            );
        }

        let error = AgentErrorReport::from_agent_error(&AgentError::ConfigError(
            "the target failed".to_string(),
        ));
        let line = format_verbose_event(&AgentEvent::ModelFallbackTargetFailed {
            previous,
            target,
            error: error.clone(),
        })
        .expect("a failed target is verbose");
        assert_eq!(
            line,
            format!(
                "  ↪ Model fallback target failed: openai:test-openai-default: {}",
                error.message
            )
        );
        assert!(line.contains("the target failed"), "{line}");
    }

    #[test]
    fn verbose_usage_lines_use_presented_input_and_cover_extraction_requests() {
        let anthropic = crate::types::TurnUsage::new(
            Usage {
                input_tokens: 120,
                output_tokens: 90,
                cache_creation_tokens: Some(0),
                cache_read_tokens: Some(4300),
                reasoning_tokens: None,
                provider_accounting: None,
            },
            crate::ProviderTokenAccounting::anthropic("claude-test", 120, 0, 4300),
        );
        assert_eq!(
            format_verbose_event(&AgentEvent::TurnCompleted {
                stop_reason: StopReason::ToolUse,
                usage: Some(anthropic.clone()),
                assistant_message_id: None,
            })
            .as_deref(),
            Some("  ── Turn complete: ToolUse, 4510 tokens (4420 in / 90 out, 4300 cached)")
        );
        let lines = format_verbose_event(&AgentEvent::ExtractionSucceeded {
            session_id: SessionId::new(),
            structured_output: serde_json::json!({"answer": 1}),
            schema_warnings: None,
            request_usage: vec![anthropic.clone(), anthropic],
            origin: StructuredOutputOrigin::ExtractionRequest,
        })
        .expect("extraction outcome is verbose");
        assert_eq!(
            lines,
            "  ✓ Extraction succeeded\n  ── Extraction request 1: 4510 tokens (4420 in / 90 out, 4300 cached)\n  ── Extraction request 2: 4510 tokens (4420 in / 90 out, 4300 cached)"
        );
        let with_reasoning = Usage {
            input_tokens: 10,
            output_tokens: 5,
            cache_creation_tokens: Some(3),
            cache_read_tokens: None,
            reasoning_tokens: Some(2),
            provider_accounting: None,
        };
        assert_eq!(
            usage_summary(&with_reasoning),
            "15 tokens (10 in / 5 out, 3 cache write, 2 reasoning)"
        );
    }

    /// The completion events whose structured output is JSON null read back
    /// as they were written: an explicit null is a value, not an absent
    /// field. The interaction-complete event is stored with a digest taken
    /// over it.
    #[test]
    fn completion_events_with_a_null_structured_output_read_back_as_present() {
        let events = [
            AgentEvent::RunCompleted {
                identity: Default::default(),
                session_id: SessionId::new(),
                result: "null".to_string(),
                structured_output: Some(Value::Null),
                extraction_required: false,
                usage: Usage::default().into(),
                terminal_cause_kind: None,
                assistant_message_id: None,
            },
            AgentEvent::InteractionComplete {
                interaction_id: crate::interaction::InteractionId(uuid::Uuid::new_v4()),
                result: "null".to_string(),
                structured_output: Some(Value::Null),
            },
        ];
        for event in events {
            let written = serde_json::to_vec(&event).unwrap();
            assert_eq!(
                serde_json::from_slice::<Value>(&written).unwrap()["structured_output"],
                Value::Null
            );
            let reread: AgentEvent = serde_json::from_slice(&written).unwrap();
            let structured_output = match &reread {
                AgentEvent::RunCompleted {
                    structured_output, ..
                }
                | AgentEvent::InteractionComplete {
                    structured_output, ..
                } => structured_output.clone(),
                other => panic!("unexpected event {other:?}"),
            };
            assert_eq!(structured_output, Some(Value::Null));
            assert_eq!(serde_json::to_vec(&reread).unwrap(), written);
        }

        // An absent field stays absent.
        let absent = AgentEvent::InteractionComplete {
            interaction_id: crate::interaction::InteractionId(uuid::Uuid::new_v4()),
            result: "done".to_string(),
            structured_output: None,
        };
        let written = serde_json::to_vec(&absent).unwrap();
        assert!(
            serde_json::from_slice::<Value>(&written)
                .unwrap()
                .get("structured_output")
                .is_none()
        );
        let AgentEvent::InteractionComplete {
            structured_output, ..
        } = serde_json::from_slice(&written).unwrap()
        else {
            panic!("an interaction-complete event reads back as one");
        };
        assert_eq!(structured_output, None);
    }
}
