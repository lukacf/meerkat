"""Generated agent-event payload types for the Meerkat Python SDK.

Source: artifacts/schemas/events.json (named ``$defs`` of the event roots)

Every named payload definition in the event schema is emitted here so a
consumer can name the reason enums and payload records the runtime
publishes instead of mirroring them by hand. Coverage is asserted by
``scripts/verify_sdk_event_inventory.py``.
"""

from __future__ import annotations

import sys
from typing import Any, Literal, Optional

if sys.version_info >= (3, 11):
    from typing import NotRequired, Required, TypedDict
else:
    from typing_extensions import NotRequired, Required, TypedDict

from .types import (  # noqa: F401
    AssistantImageId,
    BackgroundJobTerminalStatus,
    BindingId,
    BlobId,
    CommsNoticeKind,
    ConfinementRefusal,
    ContentBlock,
    ContentInput,
    ExternalToolDeltaPhase,
    ForkNoticeKind,
    ForkNoticeSystemPrompt,
    ForkNoticeTools,
    ForkToolsNotComparedReason,
    InstructionContentDigest,
    InstructionEntryKind,
    InstructionKey,
    InstructionNamespace,
    InteractionId,
    InterruptedInputKind,
    InterruptedToolRunDisposition,
    LiveBridgeEffectKind,
    LiveBridgeEffectOutcome,
    LiveChannelId,
    McpAttachmentRestoreWireOutcome,
    MeerkatSchema,
    OperationId,
    PeerId,
    PrincipalId,
    PrincipalKind,
    PrincipalQualification,
    ProfileId,
    Provider,
    ProviderImageMetadata,
    RealmId,
    RevisedPromptDisposition,
    RevisedPromptSource,
    RunId,
    SchemaCompat,
    SchemaFormat,
    SenderContentTaint,
    SessionId,
    SkillName,
    SourceUuid,
    SystemNoticeBlock,
    SystemNoticeDirection,
    SystemNoticeKind,
    ToolConfigChangeDomain,
    ToolConfigChangeOperation,
    ToolConfigChangeStatus,
    ToolDispatchAdmissionSource,
    ToolDispatchTerminalErrorKind,
    ToolName,
    ToolProcessCessation,
    ToolProcessSpawner,
    TranscriptRewriteSelection,
    TrustDomainId,
)

Value = Any


AgentErrorClass = Literal['llm', 'operation_refused', 'store', 'tool', 'policy_indeterminate', 'mcp', 'session_not_found', 'budget', 'max_tokens', 'content_filtered', 'max_turns', 'cancelled', 'invalid_state', 'operation_not_found', 'depth_limit', 'concurrency_limit', 'config', 'internal', 'build', 'auth', 'callback_pending', 'skill', 'structured_output', 'invalid_output_schema', 'hook', 'terminal', 'no_pending_boundary']


# The refusing stop a content-filtered run ended on: the closed pair of
# [`StopReason`]s that fail a run as
# [`AgentError::ContentFiltered`](crate::error::AgentError::ContentFiltered).
ContentFilteredStop = Literal['refusal', 'content_filter']


class GrantGateRefusalUnknownFamily(TypedDict, total=False):
    """A gated family is not a built-in tool family.
    """
    family: Required[str]
    kind: Required[Literal['unknown_family']]


class GrantGateRefusalFamilyDisabled(TypedDict, total=False):
    """A gated family is disabled by this build; a gated family is mounted
    closed, never disabled.
    """
    family: Required[str]
    kind: Required[Literal['family_disabled']]


class GrantGateRefusalFamilyNotMounted(TypedDict, total=False):
    """A gated family none of whose names this build's final dispatcher
    mounts: no grant could ever open it.
    """
    family: Required[str]
    kind: Required[Literal['family_not_mounted']]


class GrantGateRefusalToolNotMounted(TypedDict, total=False):
    """A gated name a known tool source can provide, that this build's final
    dispatcher does not mount and no pending source could provide once it
    connects.
    """
    kind: Required[Literal['tool_not_mounted']]
    tool: Required[str]


class GrantGateRefusalUnknownTool(TypedDict, total=False):
    """A gated tool name that no tool source of this build provides, and no
    pending source could provide once it connects.
    """
    kind: Required[Literal['unknown_tool']]
    tool: Required[str]


class GrantGateRefusalPolicyRefused(TypedDict, total=False):
    """The build's tool policy refuses a gated name, so no grant could ever
    open it.
    """
    kind: Required[Literal['policy_refused']]
    tool: Required[str]


class GrantGateRefusalNoGrantService(TypedDict, total=False):
    """The build has no grant service: a gate needs the runtime's, carried
    on the session's runtime bindings.
    """
    kind: Required[Literal['no_grant_service']]


# Why a build's scoped tool grant gate was refused: a gate no grant could
# honour. The agent factory answers it, and a session service surfaces it as
# [`crate::error::AgentError::ToolGrantGateRefused`], whose wire form is an
# invalid-params error carrying this refusal, tagged by `kind`.
GrantGateRefusal = GrantGateRefusalUnknownFamily | GrantGateRefusalFamilyDisabled | GrantGateRefusalFamilyNotMounted | GrantGateRefusalToolNotMounted | GrantGateRefusalUnknownTool | GrantGateRefusalPolicyRefused | GrantGateRefusalNoGrantService


class HookFailureReasonTimeout(TypedDict, total=False):
    """The hook runtime did not complete within its configured timeout.
    """
    reason_code: Required[Literal['timeout']]
    timeout_ms: Required[int]


class HookFailureReasonExecutionFailed(TypedDict, total=False):
    """The invocation failed. Entry disposition is retained by its engine error.
    """
    message: Required[str]
    reason_code: Required[Literal['execution_failed']]


class HookFailureReasonConfigInvalid(TypedDict, total=False):
    """The hook configuration was rejected.
    """
    message: Required[str]
    reason_code: Required[Literal['config_invalid']]


class HookFailureReasonObserveOnlyViolation(TypedDict, total=False):
    """A background hook attempted a non-observe action, which is not
    permitted for observe-only background hooks at any hook point.
    """
    reason_code: Required[Literal['observe_only_violation']]


class HookFailureReasonConfinementRefused(TypedDict, total=False):
    """Mechanical requirements prevented the hook from entering.
    """
    reason_code: Required[Literal['confinement_refused']]
    refusal: Required[ConfinementRefusal]


# Typed reason a hook execution failed (engine-level fault, not a guardrail
# denial).
#
# Mirrors the [`HookReasonCode`] precedent: the variant is the typed owner of
# the failure cause; the human-readable string is a [`Display`] derivation,
# never a separately-stored field.
#
# [`Display`]: std::fmt::Display
HookFailureReason = HookFailureReasonTimeout | HookFailureReasonExecutionFailed | HookFailureReasonConfigInvalid | HookFailureReasonObserveOnlyViolation | HookFailureReasonConfinementRefused


# Stable identifier for a configured hook.
HookId = str


# Hook points available in V1.
HookPoint = Literal['run_started', 'run_completed', 'run_failed', 'pre_llm_request', 'post_llm_response', 'pre_tool_execution', 'post_tool_execution', 'turn_boundary', 'runtime_input_accepted', 'runtime_input_rejected', 'runtime_input_deduplicated', 'peer_ingress_committed', 'peer_egress_committed', 'interaction_completed']


# Typed reason codes for guardrail denials.
HookReasonCode = Literal['policy_violation', 'safety_violation', 'schema_violation', 'timeout', 'runtime_error']


LlmProviderErrorKind = Literal['invalid_request', 'content_filtered', 'server_error', 'server_overloaded', 'connection_reset', 'unknown', 'stream_parse_error', 'incomplete_response'] | Literal['operation_refused'] | Literal['operation_observation_unavailable'] | Literal['operation_authorization_unavailable'] | Literal['authorization_route_changed'] | Literal['request_too_large'] | Literal['quota_exhausted'] | Literal['policy_stop']


LlmProviderErrorRetryability = Literal['retryable', 'non_retryable']


ModelFallbackSkipReason = Literal['provider_boundary', 'auth_unavailable', 'context_fit', 'context_unknown', 'output_budget', 'tool_parity', 'modality_parity', 'request_unsupported', 'admission_unavailable'] | Literal['tool_choice_unsupported'] | Literal['reasoning_effort_unsupported']


# Where Gemini blocked a response.
GeminiStopStage = Literal['prompt', 'candidate']


class ProviderStopDetailAnthropic(TypedDict, total=False):
    """Anthropic `stop_details` of a `refusal` stop.
    """
    category: NotRequired[Optional[str]]
    explanation: NotRequired[Optional[str]]
    provider: Required[Literal['anthropic']]


class ProviderStopDetailOpenAi(TypedDict, total=False):
    """OpenAI: what refused or filtered the response.
    """
    provider: Required[Literal['open_ai']]
    reason: Required[str]
    refusal: NotRequired[Optional[str]]


class ProviderStopDetailGemini(TypedDict, total=False):
    """Gemini: the raw reason a prompt or a candidate was blocked.
    """
    blocked_categories: NotRequired[list[str]]
    provider: Required[Literal['gemini']]
    reason: Required[str]
    stage: Required[GeminiStopStage]


# A provider's own account of why it refused or filtered a response, held
# as tagged provider data.
#
# The meaning is the [`StopReason`] (and, for a failed run,
# [`ContentFilteredStop`]); this is evidence. Its fields are the provider's
# raw strings, tagged by provider, and nothing in the agent loop, retry,
# error classification or error codes reads them: provider crates build a
# detail with the constructors below and core only carries it to the
# caller. Each text field is capped at [`PROVIDER_STOP_DETAIL_TEXT_CAP`]
# bytes.
ProviderStopDetail = ProviderStopDetailAnthropic | ProviderStopDetailOpenAi | ProviderStopDetailGemini


# Reasoning/effort control level, the shared typed vocabulary behind both
# Anthropic `output_config.effort` and OpenAI `reasoning.effort`.
#
# The two providers expose effort in different request shapes but draw from
# the same level vocabulary; modeling it as a typed enum keeps the catalog
# value-domain compiler-checked instead of relying on raw string literals.
# Each catalog row declares its accepted subset via `effort_levels`.
EffortLevel = Literal['none', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max']


# Why a requested `reasoning_effort` level is refused.
#
# A closed set: every reader matches it exhaustively, so adding a variant
# is a breaking change. The variants serialize as the snake_case strings
# below and keep this order.
ReasoningEffortRefusalReason = Literal['unsupported_level', 'supported_levels_unknown', 'supported_levels_unavailable', 'conflicting_provider_effort', 'conflicting_thinking_budget', 'conflicting_thinking_type', 'conflicting_reasoning_body', 'conflicting_reasoning_mode']


# The source of the effort levels a route accepts for a model. Each
# backend kind names its own (`reasoning_levels_source()` on the
# provider-matrix kinds, [`ReasoningBackend::levels_source`]); a refusal
# and a resolution report it as `facts`.
ReasoningFactsSource = Literal['catalog', 'account', 'operator']


# The provider API a request is sent on.
ModelApi = Literal['responses', 'chat_completions', 'messages', 'generate_content', 'realtime']


class ReasoningRoute(TypedDict, total=False):
    """The route a request is served on, in its reported form:
    `{"backend": "<provider-matrix string>", "api": "<snake_case API>"}`.

    Built by [`ReasoningRoute::new`] from a typed backend, or read from that
    form, which refuses a backend that is not a provider-matrix backend
    string. Either way `backend` is always one. Displays as `backend/api`.
    """
    api: Required[ModelApi]
    backend: Required[str]


class ReasoningEffortRefusal(TypedDict, total=False):
    """A refused `reasoning_effort` level: what was requested, for which model
    and route, and why. Raised before any provider request is sent.

    `route`, `supported` and `facts` are always serialized, as `null` when
    absent (`facts` is absent exactly when `supported` is). The two
    `conflicting_*` fields are serialized only when present. The `Display`
    text is for people and is not a contract; read the fields.

    Non-exhaustive: a later release can add a field, so code outside this
    crate reads the fields and does not build the value with a struct
    literal (a value is read from its wire form).
    """
    conflicting_level: NotRequired[Optional[EffortLevel]]
    conflicting_param: NotRequired[Optional[str]]
    facts: Required[Optional[ReasoningFactsSource]]
    model: Required[str]
    provider: Required[Provider]
    reason: Required[ReasoningEffortRefusalReason]
    requested: Required[EffortLevel]
    route: Required[Optional[ReasoningRoute]]
    supported: Required[Optional[list[EffortLevel]]]


# Closed machine-owned classifier for why a turn reached a terminal failure.
TurnTerminalCauseKind = Literal['unknown', 'hook_denied', 'hook_failure', 'llm_failure', 'tool_failure', 'structured_output_validation_failed', 'budget_exhausted', 'time_budget_exceeded', 'retry_exhausted', 'turn_limit_reached', 'runtime_apply_failure', 'fatal_failure']


# Terminal outcome of a turn.
TurnTerminalOutcome = Literal['none', 'completed', 'failed', 'cancelled', 'budget_exhausted', 'time_budget_exceeded', 'structured_output_validation_failed']


class AgentErrorReasonLlmRateLimited(TypedDict, total=False):
    reason_type: Required[Literal['llm_rate_limited']]
    retry_after_ms: NotRequired[Optional[int]]


class AgentErrorReasonLlmContextExceeded(TypedDict, total=False):
    max: Required[int]
    reason_type: Required[Literal['llm_context_exceeded']]
    requested: Required[int]


class AgentErrorReasonLlmAuthError(TypedDict, total=False):
    reason_type: Required[Literal['llm_auth_error']]


class AgentErrorReasonLlmInvalidModel(TypedDict, total=False):
    model: Required[str]
    reason_type: Required[Literal['llm_invalid_model']]


class AgentErrorReasonLlmProviderError(TypedDict, total=False):
    provider_error: Required[Any]
    provider_error_kind: Required[LlmProviderErrorKind]
    provider_error_retryability: Required[LlmProviderErrorRetryability]
    reason_type: Required[Literal['llm_provider_error']]


class AgentErrorReasonLlmNetworkTimeout(TypedDict, total=False):
    duration_ms: Required[int]
    reason_type: Required[Literal['llm_network_timeout']]


class AgentErrorReasonLlmCallTimeout(TypedDict, total=False):
    duration_ms: Required[int]
    reason_type: Required[Literal['llm_call_timeout']]


class AgentErrorReasonHookDenied(TypedDict, total=False):
    hook_id: NotRequired[Optional[HookId]]
    point: Required[HookPoint]
    reason_code: Required[HookReasonCode]
    reason_type: Required[Literal['hook_denied']]


class AgentErrorReasonHookTimeout(TypedDict, total=False):
    hook_id: Required[HookId]
    reason_type: Required[Literal['hook_timeout']]
    timeout_ms: Required[int]


class AgentErrorReasonHookExecutionFailed(TypedDict, total=False):
    hook_id: Required[HookId]
    reason: Required[str]
    reason_type: Required[Literal['hook_execution_failed']]


class AgentErrorReasonHookConfigInvalid(TypedDict, total=False):
    reason: Required[str]
    reason_type: Required[Literal['hook_config_invalid']]


class AgentErrorReasonStructuredOutputValidationFailed(TypedDict, total=False):
    attempts: Required[int]
    reason: Required[str]
    reason_type: Required[Literal['structured_output_validation_failed']]


class AgentErrorReasonInvalidOutputSchema(TypedDict, total=False):
    reason: Required[str]
    reason_type: Required[Literal['invalid_output_schema']]


class AgentErrorReasonAuthReauthRequired(TypedDict, total=False):
    binding_key: Required[str]
    message: Required[str]
    reason_type: Required[Literal['auth_reauth_required']]


class AgentErrorReasonCallbackPending(TypedDict, total=False):
    args: Required[Any]
    reason_type: Required[Literal['callback_pending']]
    tool_name: Required[str]
    tool_use_id: NotRequired[str]


class AgentErrorReasonTurnTerminalCause(TypedDict, total=False):
    cause_kind: Required[TurnTerminalCauseKind]
    outcome: Required[TurnTerminalOutcome]
    reason_type: Required[Literal['turn_terminal_cause']]


class AgentErrorReasonModelFallbackResumeHeld(TypedDict, total=False):
    model: Required[str]
    provider: Required[Provider]
    reason: Required[ModelFallbackSkipReason]
    reason_type: Required[Literal['model_fallback_resume_held']]


class AgentErrorReasonHookLaunchRefused(TypedDict, total=False):
    hook_id: Required[HookId]
    reason: Required[HookFailureReason]
    reason_type: Required[Literal['hook_launch_refused']]


class AgentErrorReasonContentFiltered(TypedDict, total=False):
    """The provider refused or filtered the response: every
    [`AgentError::ContentFiltered`] failure, with the provider's own
    account when it gave one.
    """
    detail: NotRequired[Optional[ProviderStopDetail]]
    reason_type: Required[Literal['content_filtered']]
    stop: Required[ContentFilteredStop]


class AgentErrorReasonToolGrantGateRefused(TypedDict, total=False):
    """The session's build refused its scoped tool grant gate
    ([`AgentError::ToolGrantGateRefused`]): no grant could honour it. A
    turn whose build was refused carries it, so a surface answers the
    turn with the refusal it answers the session error with.
    """
    reason_type: Required[Literal['tool_grant_gate_refused']]
    refusal: Required[GrantGateRefusal]


class AgentErrorReasonReasoningEffortRefused(TypedDict, total=False):
    reason_type: Required[Literal['reasoning_effort_refused']]
    refusal: Required[ReasoningEffortRefusal]


AgentErrorReason = AgentErrorReasonLlmRateLimited | AgentErrorReasonLlmContextExceeded | AgentErrorReasonLlmAuthError | AgentErrorReasonLlmInvalidModel | AgentErrorReasonLlmProviderError | AgentErrorReasonLlmNetworkTimeout | AgentErrorReasonLlmCallTimeout | AgentErrorReasonHookDenied | AgentErrorReasonHookTimeout | AgentErrorReasonHookExecutionFailed | AgentErrorReasonHookConfigInvalid | AgentErrorReasonStructuredOutputValidationFailed | AgentErrorReasonInvalidOutputSchema | AgentErrorReasonAuthReauthRequired | AgentErrorReasonCallbackPending | AgentErrorReasonTurnTerminalCause | AgentErrorReasonModelFallbackResumeHeld | AgentErrorReasonHookLaunchRefused | AgentErrorReasonContentFiltered | AgentErrorReasonToolGrantGateRefused | AgentErrorReasonReasoningEffortRefused


class AgentErrorReport(TypedDict, total=False):
    class_: Required[AgentErrorClass]
    message: Required[str]
    reason: NotRequired[Optional[AgentErrorReason]]


class BlobRef(TypedDict, total=False):
    """Durable image reference owned by transcript/runtime state.
    """
    blob_id: Required[BlobId]
    media_type: Required[str]


class GeminiImageMetadata(TypedDict, total=False):
    continuity_ref: NotRequired[Optional[str]]
    response_id: NotRequired[Optional[str]]
    target_model: Required[str]


class OpenAiImageMetadata(TypedDict, total=False):
    image_generation_call_id: NotRequired[Optional[str]]
    response_id: NotRequired[Optional[str]]
    target_model: Required[str]


class PromptText(TypedDict, total=False):
    content: Required[str]


class AssistantImageEvent(TypedDict, total=False):
    """Typed public event payload for a canonical assistant image block appended to history.
    """
    blob_ref: Required[BlobRef]
    height: Required[int]
    image_id: Required[AssistantImageId]
    media_type: Required[str]
    meta: Required[ProviderImageMetadata]
    revised_prompt: Required[RevisedPromptDisposition]
    width: Required[int]


# Session-scoped identity of one committed assistant message occurrence.
#
# The agent loop mints this id when a provider turn starts, before any
# streamed delta, and stamps the same value on every live event for that
# message (`turn_started`, `text_delta`, `text_complete`, `reasoning_*`,
# `server_tool_content`, `assistant_image_appended`, `turn_completed`) and on
# the canonical [`BlockAssistantMessage`] it commits. A consumer joins live
# rows to history by this id alone; it never has to compare text or rank.
#
# The value is opaque. It is never derived from content, so two
# byte-identical answers always carry different ids, and it is not a
# timestamp: native builds happen to mint UUIDv7 while browser builds mint
# UUIDv4, so ordering by the id is meaningless. Only `meerkat-core` mints
# ids; other crates copy and compare them. Persisted and wire values
# round-trip verbatim through serde.
#
# Retries of the same provider turn (same-model, empty-output, stall,
# timeout, model fallback, and a re-poll after compaction) reuse the id, so
# an id is on at most one committed message. Rows a live display-text drain
# commits get their own id when committed. Messages written before this
# field existed, rows the realtime transcript materializer commits (they
# pair with the live transport's realtime observations through
# [`RealtimeMessageOrigin::provider_item_ids`]), and compaction summaries
# carry none.
AssistantMessageId = str


# Opaque identifier for an input accepted by the runtime layer.
#
# Core passes this through in `contributing_input_ids` on receipts and events
# but NEVER interprets it. The runtime layer creates and manages these.
InputId = str


class BoundaryAppendsDiscarded(TypedDict, total=False):
    """Exact negative application fact projected from durable boundary join resolution.

    This does not terminalize an input or invalidate a later application in a
    different run. A canonical retained history row remains authoritative.
    """
    input_ids: Required[list[InputId]]
    run_id: Required[RunId]
    session_id: Required[SessionId]


class BoundedToolResult(TypedDict, total=False):
    """One tool result a model request carried shortened, as
    [`AgentEvent::ToolResultsBoundedForRequest`] names it.
    """
    kept_bytes: Required[int]
    tool_name: Required[str]
    tool_use_id: Required[str]
    total_bytes: Required[int]


# Type of budget being tracked
BudgetType = Literal['tokens', 'time', 'tool_calls']


# Typed cause of a compaction projection-handoff refusal.
#
# The runtime coordinator refuses for structurally different reasons, and a
# host routing severity (page vs log) needs the cause, not a message
# substring. This is the wire-stable vocabulary carried by
# [`crate::event::CompactionFailureReason::ProjectionHandoffRefused`];
# [`CompactionCommitCoordinationError::refusal`] is its only producer.
CompactionHandoffRefusal = Literal['session_mismatch', 'runtime_epoch_rotated', 'runtime_epoch_retired', 'runtime_binding_rotated', 'runtime_binding_absent', 'durable_projection_unsupported', 'unclassified']


# Whether the history a failed compaction preserved can still be sent.
#
# This is the severity discriminator for compaction-persistence failures: the
# same refusal is a log line on a session that still fits its window and a
# hard wedge on one that does not (every subsequent turn is refused, and the
# only path out is a compaction that persists). Classification reuses the
# pre-dispatch authorities rather than a second limit table:
# [`ContextBudgetState`](crate::ContextBudgetState) over the active model
# profile's window, and the compactor's effective request-byte cap over the
# exact provider-lowered body size.
#
# Both authorities are read at composed-request scope, which is the scope the
# question is asked at: the transcript is not what crosses the provider
# boundary, the request built from it is. A transcript-only token measure
# under-reports every request by the tool schemas that ride it, which is the
# exact shape that used to be reported as [`Self::StillFits`] while every
# turn died on the provider's context limit.
CompactionPreservedHistoryFit = Literal['unclassified', 'still_fits', 'over_window']


class CompactionFailureReasonLlmFailed(TypedDict, total=False):
    """The LLM call summarizing the history failed.
    """
    error_class: Required[AgentErrorClass]
    kind: Required[Literal['llm_failed']]
    message: Required[str]


class CompactionFailureReasonEmptySummary(TypedDict, total=False):
    """The LLM returned an empty summary, so there was nothing to commit.
    """
    kind: Required[Literal['empty_summary']]


class CompactionFailureReasonCuratorFailed(TypedDict, total=False):
    """The host-supplied compaction curator failed to produce a summary, so
    there was nothing to commit (there is no LLM fallback).
    """
    kind: Required[Literal['curator_failed']]
    message: Required[str]


class CompactionFailureReasonEstimationFailed(TypedDict, total=False):
    """Token estimation over the history failed before summarization.
    """
    kind: Required[Literal['estimation_failed']]
    message: Required[str]


class CompactionFailureReasonMemoryIndexingFailed(TypedDict, total=False):
    """The memory store rejected indexing the discarded history, so the
    original (uncompacted) transcript was preserved.
    """
    attempted_entries: Required[int]
    kind: Required[Literal['memory_indexing_failed']]
    message: Required[str]


class CompactionFailureReasonTranscriptRewriteFailed(TypedDict, total=False):
    """Committing the post-summary transcript rewrite failed, so the original
    history was preserved.
    """
    kind: Required[Literal['transcript_rewrite_failed']]
    message: Required[str]


class CompactionFailureReasonProjectionHandoffRefused(TypedDict, total=False):
    """The runtime refused to authorize the durable transcript+memory handoff,
    so the original (uncompacted) history was preserved.

    Distinct from [`Self::MemoryIndexingFailed`]: the memory store never saw
    the batch. The refusal is a runtime-authority fact, and
    `preserved_history` says whether the session can still make progress
    while it persists: a wedged member needs paging, a fitting one needs a
    log line. When no authority could answer that at composed-request
    scope, it says so
    ([`CompactionPreservedHistoryFit::Unclassified`]) rather than guessing.
    """
    attempted_entries: Required[int]
    kind: Required[Literal['projection_handoff_refused']]
    message: Required[str]
    preserved_history: Required[CompactionPreservedHistoryFit]
    refusal: Required[CompactionHandoffRefusal]


# Typed, serializable cause of a non-fatal compaction failure.
#
# Compaction is best-effort: when it fails the agent continues with the
# uncompacted history. This enum is the wire-stable projection of the
# in-flight [`crate::agent::compact::CompactionError`] plus the post-summary
# commit failures (memory indexing, transcript rewrite) surfaced from the
# agent loop. Each variant carries the typed cause; the [`Display`] impl
# renders the human-facing message consumers used to read off the old
# `error: String` field.
#
# [`Display`]: std::fmt::Display
CompactionFailureReason = CompactionFailureReasonLlmFailed | CompactionFailureReasonEmptySummary | CompactionFailureReasonCuratorFailed | CompactionFailureReasonEstimationFailed | CompactionFailureReasonMemoryIndexingFailed | CompactionFailureReasonTranscriptRewriteFailed | CompactionFailureReasonProjectionHandoffRefused


# The kinds of text a summarization source is trimmed through, in order:
# tool results first, user requests last.
SummarizationTrimStage = Literal['tool_results', 'context', 'user_requests']


class SummarizationSourceBoundWhole(TypedDict, total=False):
    """Every message, nothing cut to fit the budget.
    """
    kind: Required[Literal['whole']]


class SummarizationSourceBoundTrimmed(TypedDict, total=False):
    """Every message, with the texts too large for the budget cut around an
    omission marker the summarizing model sees.
    """
    kind: Required[Literal['trimmed']]
    through: Required[SummarizationTrimStage]


class SummarizationSourceBoundRequestsOnly(TypedDict, total=False):
    """Only the newest `kept` of the history's `of` user requests; everything
    else is omitted.
    """
    kept: Required[int]
    kind: Required[Literal['requests_only']]
    of: Required[int]


# How much of the history being compacted a summarization source carries.
SummarizationSourceBound = SummarizationSourceBoundWhole | SummarizationSourceBoundTrimmed | SummarizationSourceBoundRequestsOnly


class CompactionSummarySourceProviderCall(TypedDict, total=False):
    """The summarization LLM call: a real provider request.
    """
    kind: Required[Literal['provider_call']]
    source_bound: Required[SummarizationSourceBound]


class CompactionSummarySourceHostCurator(TypedDict, total=False):
    """A configured host curator; no provider request was made.
    """
    kind: Required[Literal['host_curator']]


class CompactionSummarySourceMechanicalFallback(TypedDict, total=False):
    """The mechanical capacity fallback; no provider request backs the
    summary. When the provider answered first and stopped at the model
    context window, that call is still charged to the session, apart from
    this outcome.
    """
    kind: Required[Literal['mechanical_fallback']]


# Who produced a compaction summary.
CompactionSummarySource = CompactionSummarySourceProviderCall | CompactionSummarySourceHostCurator | CompactionSummarySourceMechanicalFallback


class SkillKey(TypedDict, total=False):
    """Canonical runtime identity for a skill.

    This is the single identity carried across every surface — the wire parses
    directly into this struct, tools receive this struct, the registry stores
    this struct. There is no slash-delimited string path form.
    """
    skill_name: Required[SkillName]
    source_uuid: Required[SourceUuid]


# Provider-native convention used to normalize tokens presented to a model.
PresentedTokenConvention = Literal['anthropic_disjoint_input_components', 'open_ai_input_includes_cached_subset', 'gemini_prompt_includes_cached_subset', 'open_ai_compatible_prompt_includes_cache_details', 'host_declared_inclusive_input_total']


# How the provider adapter obtained the normalized presented-token total.
TokenAggregationProvenance = Literal['sum_disjoint_provider_components', 'provider_inclusive_input_total']


class ProviderTokenAccounting(TypedDict, total=False):
    """One provider adapter's normalized accounting for a single model turn.
    """
    aggregation: Required[TokenAggregationProvenance]
    convention: Required[PresentedTokenConvention]
    model: Required[str]
    presented_tokens: Required[int]
    provider: Required[Provider]


class Usage(TypedDict, total=False):
    """Token usage statistics.

    # The same field names carry two different denominators

    This shape is reused for two semantically different accounts, and
    `input_tokens` does not mean the same thing in both:

    - **Per-call** ([`TurnUsage`], carried by `turn_completed.usage`): raw
      provider counters for exactly one provider request. For Anthropic
      `input_tokens` is the *uncached* input only, with cache-write and
      cache-read input reported separately in `cache_creation_tokens` and
      `cache_read_tokens`. The normalized presented-input total for that one
      call is [`TurnUsage::presented_tokens`].
    - **Cumulative** ([`CumulativeUsage`], carried by `run_completed.usage`): a
      running total over every provider call recorded on the *session*, not on
      one run. Its `input_tokens` is the saturating sum of each call's
      *presented* tokens (see [`CumulativeUsage::add_turn`]). Its cache detail
      fields and `reasoning_tokens` are provider-normalized sums: every
      provider's cache-read and cache-write counts are disjoint parts of that
      call's presented input, and reasoning is a subset of output, so on a
      cumulative value `cache_read_tokens + cache_creation_tokens <=
      input_tokens` and `reasoning_tokens <= output_tokens` on every provider.
      A field stays `None` until some call reports it.

    # What consumers must not sum

    - Never sum `run_completed.usage` with per-call usage, and never sum
      `run_completed.usage` across runs: each value is already the whole
      session's total to date, so adding two of them double-counts everything
      before the later one. Take the latest value.
    - Never sum per-call `input_tokens` and expect it to match
      `run_completed.usage.input_tokens`. On a cache-heavy Anthropic session the
      two use different denominators and will not agree. Sum
      `turn_completed.usage.accounting.presented_tokens` (that is,
      [`TurnUsage::presented_tokens`]) instead, which is exactly what
      [`CumulativeUsage::add_turn`] does.
    - Do not expect the per-call rows to reconcile with the cumulative account
      unconditionally. An agent-loop call publishes a `turn_completed` row
      when its turn completes and every extraction request a `request_usage`
      row on the extraction outcome event, but the compaction summary call and
      a call whose turn fails after the provider answered are charged to the
      cumulative account without a row. That includes a call whose assistant
      row was already committed when a later hook failed the run, so a
      committed row does not imply a `turn_completed`.

    The worked example lives in `docs/reference/usage-accounting.mdx`. Its
    numbers are pinned against the agent loop by
    `turn_rows_cover_every_call_while_the_run_total_is_session_cumulative`
    (`crates/meerkat-core/src/agent/usage_accounting_tests.rs`) and against this type's
    arithmetic by `cumulative_usage_matches_documented_aggregation_example`.
    """
    cache_creation_tokens: NotRequired[Optional[int]]
    cache_read_tokens: NotRequired[Optional[int]]
    input_tokens: Required[int]
    output_tokens: Required[int]
    provider_accounting: NotRequired[Optional[ProviderTokenAccounting]]
    reasoning_tokens: NotRequired[Optional[int]]


# Cumulative usage across committed turns. Cache detail counters and
# reasoning are aggregated as provider-normalized subsets: see
# [`CumulativeUsage::add_turn`].
#
# This value is **already a total**, and the total is session-scoped: on the
# event stream it is `Session::total_usage()`, which is persisted with the
# session and restored on resume, so `run_completed.usage` on the second run of
# a session already contains the first run's calls. Adding it to per-call
# usage, or summing the values observed on two runs, double-counts. It also
# intentionally carries no [`crate::ProviderTokenAccounting`], because one
# session may span providers and models and so cannot truthfully claim a
# single per-call convention; per-model attribution is read from the per-call
# rows (`turn_completed.usage` and the extraction events' `request_usage`).
CumulativeUsage = Usage


# Which side of a turn commit produced the discarded proof.
#
# Load-bearing for hosts: `PersistedEvidence` is inherited poison from an
# earlier turn, `AuthoredThisTurn` is this turn's own lowering disagreeing
# with the committed transcript. The two have different root causes and are
# otherwise indistinguishable from the outside.
CacheBreakpointDiscardOrigin = Literal['authored_this_turn', 'persisted_evidence']


class CacheBreakpointDiscardReasonBoundaryOutsideCommittedTranscript(TypedDict, total=False):
    """The anchored boundary is past the end of the committed transcript.
    """
    kind: Required[Literal['boundary_outside_committed_transcript']]
    message_count: Required[int]
    message_len: Required[int]


class CacheBreakpointDiscardReasonCanonicalPrefixMoved(TypedDict, total=False):
    """The committed transcript prefix at the anchored boundary is no longer
    the one the provider lowered.
    """
    kind: Required[Literal['canonical_prefix_moved']]


class CacheBreakpointDiscardReasonEvidenceUnusable(TypedDict, total=False):
    """The proof itself is not usable evidence, independently of any
    transcript: a malformed rendered identity, an incoherent
    provider/encoding pairing, or an undecodable persisted row.
    """
    detail: Required[str]
    kind: Required[Literal['evidence_unusable']]


class CacheBreakpointDiscardReasonProjectedBoundaryUnmappable(TypedDict, total=False):
    """Durable history retains superseded prompt versions, so the projected
    provider boundary has no raw-to-projected map to rebind through.
    """
    kind: Required[Literal['projected_boundary_unmappable']]


# Why one provider-authored cache breakpoint was discarded instead of
# retained as durable session evidence.
#
# A cache breakpoint is an optimization artifact anchored to the exact
# transcript head a provider lowered. Ordinary transcript motion - a
# synthetic-notice refresh, a compaction, a re-materialized prefix - moves
# that anchor without saying anything about the transcript's own integrity.
# Every variant here therefore describes the ARTIFACT. Faults that describe
# the committed TRANSCRIPT stay [`CacheBreakpointEvidenceError`].
CacheBreakpointDiscardReason = CacheBreakpointDiscardReasonBoundaryOutsideCommittedTranscript | CacheBreakpointDiscardReasonCanonicalPrefixMoved | CacheBreakpointDiscardReasonEvidenceUnusable | CacheBreakpointDiscardReasonProjectedBoundaryUnmappable


class CacheBreakpointBoundarySystemProfilePrefix(TypedDict, total=False):
    """Stable leading system/profile prefix. `message_count` is the exclusive
    canonical transcript boundary.
    """
    kind: Required[Literal['system_profile_prefix']]
    message_count: Required[int]


class CacheBreakpointBoundaryTranscriptAfter(TypedDict, total=False):
    """Explicit breakpoint after one canonical transcript message.
    """
    kind: Required[Literal['transcript_after']]
    message_count: Required[int]


# Stable provider-independent identity of an authored cache breakpoint.
CacheBreakpointBoundary = CacheBreakpointBoundarySystemProfilePrefix | CacheBreakpointBoundaryTranscriptAfter


class DiscardedCacheBreakpointIdentity(TypedDict, total=False):
    """Identity of a discarded proof, when the proof itself could be decoded.
    """
    boundary: Required[CacheBreakpointBoundary]
    model: Required[str]
    provider: Required[Provider]


class DiscardedCacheBreakpoint(TypedDict, total=False):
    """One provider-authored cache proof that could not be retained.
    """
    identity: NotRequired[Optional[DiscardedCacheBreakpointIdentity]]
    origin: Required[CacheBreakpointDiscardOrigin]
    reason: Required[CacheBreakpointDiscardReason]


class DisputedTurnUsageAccountingIdentity(TypedDict, total=False):
    """One turn's provider-authored accounting named a different provider/model
    than the request it answered.

    # Why this is not the same fault as absent accounting

    A mismatched identity still arrives with a complete, internally consistent
    measurement: the [`PresentedTokenConvention`] travels with the number, so
    the counters mean what they say regardless of which name is attached. The
    disputed fact is attribution alone, so the token axis still advances on the
    number the provider actually sent. Absent accounting has no number at all
    and therefore cannot advance anything. Collapsing the two would either kill
    correct work over a name or fabricate counters over silence.

    # Why the reported identity is preserved verbatim

    Rewriting `reported_*` to the active identity would publish an agreement
    that was never observed - a guess laundered as evidence. Both sides are
    carried so a host can see exactly who disagreed with whom.
    """
    active_model: Required[str]
    active_provider: Required[Provider]
    reported_model: Required[str]
    reported_provider: Required[Provider]


# A slot's revision: at least 1, strictly increasing per slot within the
# owner that mints it.
InstructionRevision = int


class InstructionActiveRef(TypedDict, total=False):
    """One slot of the active set an entry leaves in effect.
    """
    body_bytes: Required[int]
    content_sha256: Required[InstructionContentDigest]
    key: Required[InstructionKey]
    namespace: Required[InstructionNamespace]
    revision: Required[InstructionRevision]


class InstructionChangeActivate(TypedDict, total=False):
    """The body at `revision` applies from this entry on. `supersedes` is
    the revision that was in effect for the slot, if one was.
    """
    body_bytes: Required[int]
    change: Required[Literal['activate']]
    content_sha256: Required[InstructionContentDigest]
    key: Required[InstructionKey]
    namespace: Required[InstructionNamespace]
    revision: Required[InstructionRevision]
    supersedes: NotRequired[Optional[InstructionRevision]]


class InstructionChangeRevoke(TypedDict, total=False):
    """The slot's body stops applying: `revokes` is the revision that was in
    effect.
    """
    change: Required[Literal['revoke']]
    key: Required[InstructionKey]
    namespace: Required[InstructionNamespace]
    revision: Required[InstructionRevision]
    revokes: Required[InstructionRevision]


# One change a delta entry carries.
InstructionChange = InstructionChangeActivate | InstructionChangeRevoke


# Typed reason an interaction stream was abandoned before normal terminal
# delivery. This is intentionally distinct from [`InteractionStreamState::Expired`]:
# expiry proves that the attach TTL elapsed while the stream was still
# reserved, whereas abandonment records an observed failure.
InteractionStreamAbandonReason = Literal['send_failed', 'admission_rejected', 'response_rejected', 'terminal_delivery_failed']


class InteractionFailureReasonCancelled(TypedDict, total=False):
    """The interaction was cancelled before completing.
    """
    kind: Required[Literal['cancelled']]


class InteractionFailureReasonAbandoned(TypedDict, total=False):
    """The interaction was abandoned (runtime terminated, dropped, or abandoned
    with an error) before completing.
    """
    detail: Required[str]
    kind: Required[Literal['abandoned']]


class InteractionFailureReasonInteractionStreamAbandoned(TypedDict, total=False):
    """The machine-owned interaction stream terminal rejected or could not
    deliver the peer response. Unlike generic runtime abandonment, the
    typed reason is preserved for stream consumers.
    """
    kind: Required[Literal['interaction_stream_abandoned']]
    reason: Required[InteractionStreamAbandonReason]


class InteractionFailureReasonFinalizationFailed(TypedDict, total=False):
    """The interaction's main run completed but turn finalization failed.
    """
    detail: Required[str]
    kind: Required[Literal['finalization_failed']]


class InteractionFailureReasonExtractionFailed(TypedDict, total=False):
    """The main interaction run completed, but structured-output extraction
    failed. Keeping the extraction facts typed lets journal consumers
    preserve the extraction terminal class even though the exact
    per-input carrier is an `InteractionFailed` event.
    """
    attempts: Required[int]
    kind: Required[Literal['extraction_failed']]
    last_output: Required[str]
    reason: Required[str]


class InteractionFailureReasonOutcomeUnknown(TypedDict, total=False):
    """A run consumed the interaction's input at a boundary that a recovery
    committed without the input's receipt, and a later settlement of the
    session answered it: what the run did for this interaction is not
    known. It is not a completion, and the interaction must not be
    resubmitted because of it, since its run may have acted on it.
    """
    kind: Required[Literal['outcome_unknown']]


# Typed reason an interaction-scoped run failed (terminal event for tap
# subscribers).
#
# Mirrors [`CompactionFailureReason`]: the variant is the typed owner of the
# failure cause; the human-readable string is a [`Display`] derivation,
# never a separately-carried field.
#
# [`Display`]: std::fmt::Display
InteractionFailureReason = InteractionFailureReasonCancelled | InteractionFailureReasonAbandoned | InteractionFailureReasonInteractionStreamAbandoned | InteractionFailureReasonFinalizationFailed | InteractionFailureReasonExtractionFailed | InteractionFailureReasonOutcomeUnknown


# Typed cause of a committed live channel close.
LiveChannelCloseReason = Literal['client_requested', 'client_disconnected', 'provider_closed', 'error', 'media_fault', 'replaced', 'open_abandoned']


# Closed classifier for recoverable LLM failures.
LlmRetryFailureKind = Literal['rate_limited', 'network_timeout', 'call_timeout', 'retryable_provider_error']


class LlmRetryFailure(TypedDict, total=False):
    """Typed recoverable LLM failure carried through retry authority.
    """
    duration_ms: NotRequired[Optional[int]]
    kind: Required[LlmRetryFailureKind]
    message: Required[str]
    provider: Required[str]
    retry_after_ms: NotRequired[Optional[int]]


class LlmRetryPlan(TypedDict, total=False):
    """Typed retry delay plan selected for a recoverable LLM failure.
    """
    attempt: Required[int]
    budget_capped: Required[bool]
    computed_delay_ms: Required[int]
    max_retries: Required[int]
    rate_limit_floor_applied: Required[bool]
    retry_after_hint_ms: NotRequired[Optional[int]]
    selected_delay_ms: Required[int]


class LlmRetrySchedule(TypedDict, total=False):
    """Recoverable LLM retry lifecycle payload accepted by turn authority.
    """
    failure: Required[LlmRetryFailure]
    plan: Required[LlmRetryPlan]


# Provenance of the effective input-token value used for classification.
ContextBudgetEstimateProvenance = Literal['canonical_forecast', 'exact_provider_token_count']


# Typed pre-dispatch state of one exact request budget projection.
ContextBudgetState = Literal['within', 'forecast_exceeded', 'exceeded']


# Exact provider request encoding measured after all lowering.
LoweredRequestEncoding = Literal['anthropic_messages_json', 'open_ai_responses_json', 'open_ai_chat_completions_json', 'gemini_generate_content_json']


class LoweredRequestProvenance(TypedDict, total=False):
    """Identity of the fully lowered provider request body used for pressure and
    context evidence.
    """
    body_sha256: Required[list[int]]
    encoding: Required[LoweredRequestEncoding]
    provider: Required[Provider]


class ContextBudgetFact(TypedDict, total=False):
    """Deterministic budget evidence for a loaded durable session and one exact
    prospective provider request.

    This is a projection, not authority. The context window is copied only as
    evidence from the supplied registry-minted [`ModelProfileWitness`]; callers
    cannot provide an independent limit to this classifier.
    """
    context_window_tokens: Required[int]
    estimate_provenance: NotRequired[ContextBudgetEstimateProvenance]
    estimated_input_tokens: Required[int]
    estimated_tool_tokens: Required[int]
    estimated_total_tokens: Required[int]
    lowered_request_provenance: NotRequired[Optional[LoweredRequestProvenance]]
    max_input_tokens: NotRequired[Optional[int]]
    overage_tokens: Required[int]
    provider_issued_input_tokens: NotRequired[Optional[int]]
    provider_lowered_encoded_bytes: NotRequired[Optional[int]]
    remaining_tokens: Required[int]
    reserved_output_tokens: Required[int]
    state: Required[ContextBudgetState]


# Origin discriminant for an [`AuthBindingRef`].
#
# Distinguishes a binding that names a durable, config-resolvable identity
# (`Configured`) from the synthetic env-var fallback the resolver mints when
# no realm config exists but a well-known API-key env var is set
# (`SyntheticEnvDefault`). The synthetic origin is ephemeral: it must never be
# rehydrated as a durable identity nor publish a durable auth lease.
#
# This is the typed owner of the "is this the env-var default?" fact, replacing
# the prior recovery-by-magic-slug (`realm == "env_default"`,
# `binding == "default"`). Identity slugs (`RealmId`/`BindingId`) are pure
# opaque identity again; origin is carried explicitly.
BindingOrigin = Literal['configured', 'synthetic_env_default']


class AuthBindingRef(TypedDict, total=False):
    """Session-facing reference to a binding inside a realm.

    `AuthBindingRef` is purely structural — it does NOT carry a `"realm:binding"`
    string form. Wave-b deleted `parse` and `Display` so that no code path
    accidentally ferries the opaque join through the runtime. CLI input that
    arrives as `"realm:binding[:profile]"` must be split at the CLI boundary
    and constructed field-by-field.
    """
    binding: Required[BindingId]
    origin: NotRequired[BindingOrigin]
    profile: NotRequired[Optional[ProfileId]]
    realm: Required[RealmId]


# Typed shape of Anthropic's prompt-cache breakpoint policy.
AnthropicCacheControlPolicy = Literal['disabled', 'automatic', 'system_prefix', 'system_and_conversation']


# Anthropic prompt-cache TTL selected per agent/profile.
AnthropicCacheTtl = Literal['5m', '1h']


# Opaque provider-native JSON body carried verbatim from caller to
# provider. Used for pass-through sub-shapes (web search config,
# provider-native custom compaction edits, OpenAI-compatible
# `chat_template_kwargs`/`thinking`/`reasoning` forwards) where the
# exact wire shape varies across downstream providers (Anthropic /
# DeepSeek / OpenRouter / custom proxies) and the runtime deliberately
# does not parse the body — it simply forwards it.
OpaqueProviderBody = str


class AnthropicCompactionConfigAuto(TypedDict, total=False):
    """`"auto"` — provider picks trigger and instructions.
    """
    kind: Required[Literal['auto']]


class AnthropicCompactionConfigCustom(TypedDict, total=False):
    """Caller-provided edit body merged into the compact edit shape.
    Fields like `trigger` / `instructions` are preserved verbatim.
    """
    edit: Required[OpaqueProviderBody]
    kind: Required[Literal['custom']]


# Typed shape of Anthropic's automatic-compaction knob.
AnthropicCompactionConfig = AnthropicCompactionConfigAuto | AnthropicCompactionConfigCustom


# Typed shape of Anthropic's context-window opt-in.
AnthropicContextWindow = Literal['one_megabyte']


# Typed shape of Anthropic's response-effort knob.
# `XHigh` is the Opus 4.8 / 4.7 extended-high effort level.
AnthropicEffort = Literal['low', 'medium', 'high', 'max', 'x_high']


class AnthropicInferenceGeoUs(TypedDict, total=False):
    kind: Required[Literal['us']]


class AnthropicInferenceGeoGlobal(TypedDict, total=False):
    kind: Required[Literal['global']]


class AnthropicInferenceGeoOther(TypedDict, total=False):
    """Caller-provided region string — providers may accept region codes
    this typed variant does not yet enumerate.
    """
    kind: Required[Literal['other']]
    region: Required[str]


# Typed shape of Anthropic's data-residency knob.
AnthropicInferenceGeo = AnthropicInferenceGeoUs | AnthropicInferenceGeoGlobal | AnthropicInferenceGeoOther


class AnthropicThinkingConfigAdaptive(TypedDict, total=False):
    """Adaptive thinking — provider picks the budget.
    """
    type: Required[Literal['adaptive']]


class AnthropicThinkingConfigEnabled(TypedDict, total=False):
    """Explicit budget — model emits at most `budget_tokens` tokens of
    reasoning before the assistant text.
    """
    budget_tokens: Required[int]
    type: Required[Literal['enabled']]


class AnthropicThinkingConfigBetweenTools(TypedDict, total=False):
    """No up-front thinking: the model only writes short progress updates
    between tool calls. The lowest thinking setting on models whose
    catalog row admits it (Claude Sonnet 5.5), accepted at `high` effort
    or below; wire shape `{"type": "between_tools"}`.
    """
    type: Required[Literal['between_tools']]


class AnthropicThinkingConfigDisabled(TypedDict, total=False):
    """Thinking turned off: the model answers without thinking blocks.
    Accepted only on models whose catalog row admits it (its
    `anthropic_disabled_thinking`), on some of them only at `high`
    effort or below; wire shape `{"type": "disabled"}`.
    """
    type: Required[Literal['disabled']]


# Typed shape of Anthropic's extended-thinking knob.
AnthropicThinkingConfig = AnthropicThinkingConfigAdaptive | AnthropicThinkingConfigEnabled | AnthropicThinkingConfigBetweenTools | AnthropicThinkingConfigDisabled


# Gemini 3 reasoning levels accepted by the API.
GeminiThinkingLevel = Literal['minimal', 'low', 'medium', 'high']


class GeminiThinkingConfig(TypedDict, total=False):
    """Typed shape of Gemini's thinking knob.
    """
    include_thoughts: NotRequired[Optional[bool]]
    thinking_budget: NotRequired[Optional[int]]
    thinking_level: NotRequired[Optional[GeminiThinkingLevel]]


# Request-wide GPT-5.6 prompt-cache breakpoint policy.
OpenAiPromptCacheMode = Literal['implicit', 'explicit']


# Minimum lifetime for GPT-5.6 prompt-cache entries.
OpenAiPromptCacheTtl = Literal['30m', '12h']


class OpenAiPromptCacheOptions(TypedDict, total=False):
    """GPT-5.6 request-wide prompt-cache controls.
    """
    mode: NotRequired[Optional[OpenAiPromptCacheMode]]
    ttl: NotRequired[Optional[OpenAiPromptCacheTtl]]


# Typed shape of OpenAI's prompt-cache retention hint.
OpenAiPromptCacheRetention = Literal['in_memory', '24h']


# Which available reasoning items GPT-5.6 may render into the next sample.
OpenAiReasoningContext = Literal['auto', 'current_turn', 'all_turns']


# GPT-5.6 Responses execution mode.
OpenAiReasoningMode = Literal['standard', 'pro']


# Default level of detail for OpenAI text output.
OpenAiTextVerbosity = Literal['low', 'medium', 'high']


class OutputSchema(TypedDict, total=False):
    """Configuration for structured output extraction.

    When provided to an agent, the agent will perform an extraction turn after
    completing the agentic work, forcing the LLM to output validated JSON that
    conforms to the provided schema. [`RunResult::text`] remains the committed
    main-turn output; extraction populates [`RunResult::structured_output`] on
    success or [`RunResult::extraction_error`] on failure.
    """
    compat: NotRequired[SchemaCompat]
    format: NotRequired[SchemaFormat]
    name: NotRequired[Optional[str]]
    schema: Required[MeerkatSchema]
    strict: NotRequired[bool]


# Typed projection of OpenAI's reasoning-effort knob.
ReasoningEffort = Literal['none', 'low', 'medium', 'high', 'xhigh', 'max']


class StructuredProviderExtension(TypedDict, total=False):
    """Typed non-semantic opaque bag for per-turn provider knobs that cannot be
    fully typed without blocking a wave boundary. Explicitly marked
    non-semantic and RMAT-exempt.

    Use of this type is a deliberate boundary marker: content is passed
    through without interpretation. Any consumer that needs to interpret the
    content must promote the relevant structure into a proper typed variant
    in its own wave.

    Relocated from `meerkat_contracts::wire::runtime` into core so
    `ProviderTag::Unknown { bag }` can name the bag without a cross-crate
    cycle (adversarial review flaw 5). `meerkat-contracts` re-exports this
    type so the wire path is preserved.
    """
    body: NotRequired[str]
    key: Required[str]
    namespace: Required[str]


class ProviderTagAnthropic(TypedDict, total=False):
    """Per-turn Anthropic-specific knobs carried in `ProviderTag::Anthropic`.
    """
    cache_control: NotRequired[Optional[AnthropicCacheControlPolicy]]
    cache_ttl: NotRequired[Optional[AnthropicCacheTtl]]
    compaction: NotRequired[Optional[AnthropicCompactionConfig]]
    context: NotRequired[Optional[AnthropicContextWindow]]
    effort: NotRequired[Optional[AnthropicEffort]]
    inference_geo: NotRequired[Optional[AnthropicInferenceGeo]]
    provider: Required[Literal['anthropic']]
    structured_output: NotRequired[Optional[OutputSchema]]
    supports_temperature_override: NotRequired[Optional[bool]]
    thinking: NotRequired[Optional[AnthropicThinkingConfig]]
    thinking_budget_tokens: NotRequired[Optional[int]]
    top_k: NotRequired[Optional[int]]
    web_search: NotRequired[Optional[OpaqueProviderBody]]


class ProviderTagOpenAi(TypedDict, total=False):
    """Per-turn OpenAI-specific knobs carried in `ProviderTag::OpenAi`.
    """
    chat_template_kwargs: NotRequired[Optional[OpaqueProviderBody]]
    frequency_penalty: NotRequired[Optional[float]]
    presence_penalty: NotRequired[Optional[float]]
    prompt_cache_enabled: NotRequired[Optional[bool]]
    prompt_cache_key: NotRequired[Optional[str]]
    prompt_cache_options: NotRequired[Optional[OpenAiPromptCacheOptions]]
    prompt_cache_retention: NotRequired[Optional[OpenAiPromptCacheRetention]]
    provider: Required[Literal['open_ai']]
    reasoning: NotRequired[Optional[OpaqueProviderBody]]
    reasoning_context: NotRequired[Optional[OpenAiReasoningContext]]
    reasoning_effort: NotRequired[Optional[ReasoningEffort]]
    reasoning_mode: NotRequired[Optional[OpenAiReasoningMode]]
    seed: NotRequired[Optional[int]]
    store: NotRequired[Optional[bool]]
    structured_output: NotRequired[Optional[OutputSchema]]
    supports_reasoning_override: NotRequired[Optional[bool]]
    supports_temperature_override: NotRequired[Optional[bool]]
    text_verbosity: NotRequired[Optional[OpenAiTextVerbosity]]
    thinking: NotRequired[Optional[OpaqueProviderBody]]
    web_search: NotRequired[Optional[OpaqueProviderBody]]


class ProviderTagGemini(TypedDict, total=False):
    """Per-turn Gemini-specific knobs carried in `ProviderTag::Gemini`.
    """
    cached_content_name: NotRequired[Optional[str]]
    candidate_count: NotRequired[Optional[int]]
    google_search: NotRequired[Optional[OpaqueProviderBody]]
    provider: Required[Literal['gemini']]
    structured_output: NotRequired[Optional[OutputSchema]]
    thinking: NotRequired[Optional[GeminiThinkingConfig]]
    thinking_budget: NotRequired[Optional[int]]
    thinking_level: NotRequired[Optional[GeminiThinkingLevel]]
    top_k: NotRequired[Optional[int]]
    top_p: NotRequired[Optional[float]]


class ProviderTagUnknown(TypedDict, total=False):
    """Opaque pass-through for legacy-row knobs that don't (yet) map to a
    typed variant. Carries the namespaced bag so a later wave can
    promote the structure to a typed variant without losing data.
    """
    bag: Required[StructuredProviderExtension]
    provider: Required[Literal['unknown']]


# Provider-specific typed override payload carried on a single turn.
#
# Each provider family gets its own typed variant. Anything that does not
# fit a typed field belongs on the per-binding auth/backend profile, not
# on the per-turn override — the per-turn seam carries only scalars the
# runtime can route authoritatively.
#
# `Unknown { bag }` is the typed escape hatch for V3 legacy-row
# deserialize (see C-TM-V3): the untyped `serde_json::Value` thinking
# carrier from pre-wave rows projects into `StructuredProviderExtension`
# rather than being silently dropped (persistence-migration.md §3.1,
# adversarial review flaw 5).
ProviderTag = ProviderTagAnthropic | ProviderTagOpenAi | ProviderTagGemini | ProviderTagUnknown


# Typed mode for generalized reasoning emission.
ReasoningMode = Literal['emit', 'silent', 'off']


class ProviderParamsOverride(TypedDict, total=False):
    """Typed per-turn provider parameter overrides.

    Replaces the legacy untyped `serde_json::Value` bag. Every knob exposed
    by the runtime on a per-turn seam must have a typed field here. Anything
    provider-specific enough to not fit goes on [`ProviderTag`]; anything
    that is fundamentally per-binding (not per-turn) lives on the auth /
    backend profile and never traverses this seam.
    """
    max_output_tokens: NotRequired[Optional[int]]
    provider_tag: NotRequired[Optional[ProviderTag]]
    reasoning: NotRequired[Optional[ReasoningMode]]
    reasoning_effort: NotRequired[Optional[EffortLevel]]
    temperature: NotRequired[Optional[float]]
    thinking_budget_tokens: NotRequired[Optional[int]]
    top_p: NotRequired[Optional[float]]


class SessionLlmIdentity(TypedDict, total=False):
    """Canonical durable LLM identity for a session.
    """
    auth_binding: NotRequired[Optional[AuthBindingRef]]
    model: Required[str]
    provider: Required[Provider]
    provider_params: NotRequired[Optional[ProviderParamsOverride]]
    self_hosted_server_id: NotRequired[Optional[str]]


class ModelFallbackSkippedTarget(TypedDict, total=False):
    """Evidence attached even when every configured candidate is rejected.
    """
    context: NotRequired[Optional[ContextBudgetFact]]
    identity: Required[SessionLlmIdentity]
    reason: Required[ModelFallbackSkipReason]


# Why an agent declared that it takes no action. A closed set.
#
# The reason is what the agent declared, not a finding of the runtime: a
# turn that called other tools before it declared still carries the reason,
# and the run's tool-call count says what else ran.
NoActionReason = Literal['nothing_to_do', 'already_done', 'not_addressed_to_me', 'waiting_on_another', 'superseded']


class NoActionDeclaration(TypedDict, total=False):
    """The declaration a completed run carries when its agent ended the turn by
    declaring no action.

    It sits beside a completed terminal and never replaces it: a reader that
    does not know the member still reads a completion.
    """
    reason: Required[NoActionReason]


# Stage whose observation could not be retained after the real operation.
# A diagnostic never changes the operation's returned result or permits retry.
OperationObservationPhase = Literal['outcome']


class ToolCallDedupeKey(TypedDict, total=False):
    """Deduplication key a tool sees for one call of one round of one run.

    A resumed run dispatches the calls of a round whose results were not
    committed again, under the same key, so a tool with external effects can
    recognize a repeat. A round that had no committed model response is asked
    of the model again, and a provider may reuse a call id for a different
    call; the digest of the call's tool name and arguments keeps such calls
    apart, so a repeat is only a call with the same name and arguments.

    Build it with [`ToolCallDedupeKey::new`], which computes the digest, so
    every producer derives the same key for the same call.

    Every kind of tool receives it unchanged: an in-process tool from
    [`crate::ToolDispatchContext::tool_call_dedupe_key`], an MCP tool as the
    `tools/call` `_meta` entry [`crate::TOOL_CALL_DEDUPE_KEY_META_KEY`], and a
    callback tool as the `dedupe_key` of its request or pending call. A call
    outside an agent-loop round has no key.
    """
    call_digest: Required[str]
    call_id: Required[str]
    round: Required[int]
    run_id: Required[RunId]


class ToolDispatchSettlementFailure(TypedDict, total=False):
    """A diagnostic that accompanies, and never replaces, the physical result.

    This contains no error text, tool arguments, credentials or execution
    authority. The admission owner retains any exact internal failure and the
    selected physical outcome until its generated settlement succeeds.
    """
    admission_source: Required[ToolDispatchAdmissionSource]
    effect_kind: Required[LiveBridgeEffectKind]
    failure_kind: Required[ToolDispatchTerminalErrorKind]
    physical_outcome: Required[LiveBridgeEffectOutcome]


class PendingCallbackToolCall(TypedDict, total=False):
    """One externally routed callback tool call inside a suspended assistant
    tool-use batch.
    """
    args: Required[Any]
    dedupe_key: NotRequired[Optional[ToolCallDedupeKey]]
    settlement_failures: NotRequired[list[ToolDispatchSettlementFailure]]
    tool_name: Required[str]
    tool_use_id: Required[str]


class ReasoningBatchDispositionApply(TypedDict, total=False):
    """Every contributor that expressed one preferred this level, and no
    contributor set reasoning explicitly or went without a preference.
    """
    disposition: Required[Literal['apply']]
    level: Required[EffortLevel]


class ReasoningBatchDispositionSupersededByExplicit(TypedDict, total=False):
    """A contributor set a reasoning knob explicitly (or cleared its
    params): that setting wins over any preference.
    """
    disposition: Required[Literal['superseded_by_explicit']]


class ReasoningBatchDispositionConflicting(TypedDict, total=False):
    """Contributors preferred different levels.
    """
    disposition: Required[Literal['conflicting']]


class ReasoningBatchDispositionMixedWithUnpreferred(TypedDict, total=False):
    """Some contributors preferred a level and others expressed none.
    """
    disposition: Required[Literal['mixed_with_unpreferred']]


# How one runtime batch resolved its inputs' reasoning preferences. The
# fold is order-independent (set semantics over the batch); every outcome
# other than [`Self::Apply`] leaves the baseline request unchanged, and the
# batch always runs.
ReasoningBatchDisposition = ReasoningBatchDispositionApply | ReasoningBatchDispositionSupersededByExplicit | ReasoningBatchDispositionConflicting | ReasoningBatchDispositionMixedWithUnpreferred


# Who decided the level a request was sent with.
ReasoningEffortDecidedBy = Literal['request', 'preference']


class ReasoningEffortResolution(TypedDict, total=False):
    """A resolved `reasoning_effort` level: what one provider request is sent
    with, for which model and route.

    Non-exhaustive: a later release can add a field, so code outside this
    crate reads the fields and does not build the value with a struct
    literal (a value is read from its wire form).
    """
    decided_by: Required[ReasoningEffortDecidedBy]
    facts: Required[ReasoningFactsSource]
    fields: Required[list[str]]
    level: Required[EffortLevel]
    model: Required[str]
    provider: Required[Provider]
    requested: Required[EffortLevel]
    route: Required[ReasoningRoute]


class ReasoningLoweringBaselineExplicit(TypedDict, total=False):
    """The baseline carried this effort level explicitly.
    """
    kind: Required[Literal['explicit']]
    level: Required[EffortLevel]


class ReasoningLoweringBaselineProviderDefault(TypedDict, total=False):
    """The baseline carried none: the provider's own default applies.
    """
    kind: Required[Literal['provider_default']]


# What one provider attempt's baseline request already said about effort,
# before any preference was considered.
ReasoningLoweringBaseline = ReasoningLoweringBaselineExplicit | ReasoningLoweringBaselineProviderDefault


# Why a reasoning preference left one attempt's request unchanged.
ReasoningNotAppliedReason = Literal['no_catalog_fact', 'unsupported_level', 'unknown_supported_levels', 'budget_conflict', 'thinking_mode_conflict', 'opaque_reasoning_body', 'reasoning_disabled_by_baseline']


class ReasoningLoweringOutcomeApplied(TypedDict, total=False):
    """The request carries this level.
    """
    detail: Required[EffortLevel]
    kind: Required[Literal['applied']]


class ReasoningLoweringOutcomeNotApplied(TypedDict, total=False):
    """The request is the baseline, unchanged.
    """
    detail: Required[ReasoningNotAppliedReason]
    kind: Required[Literal['not_applied']]


# What one provider attempt did with the turn's reasoning preference.
ReasoningLoweringOutcome = ReasoningLoweringOutcomeApplied | ReasoningLoweringOutcomeNotApplied


# Why the compaction check that consumed a host's compaction request
# compacted nothing, as [`AgentEvent::RequestedCompactionSkipped`] reports
# it. The vocabulary may grow.
RequestedCompactionSkipReason = Literal['first_model_request', 'nothing_to_fold']


class RunInputContent(TypedDict, total=False):
    """The run starts from caller-provided content (text or blocks).
    """
    content: Required[ContentInput]
    kind: Required[Literal['content']]


class RunInputPendingToolResults(TypedDict, total=False):
    """The run resumes a pending continuation whose transcript tail is a
    staged tool-results message; there is no caller prompt.
    """
    kind: Required[Literal['pending_tool_results']]


# Typed input fact for a run boundary.
#
# A run either starts from caller-provided content or resumes from tool
# results already staged at the session's pending-continuation boundary.
# The pending-tail case is its own typed variant — run-boundary events and
# hooks never fabricate an empty-string prompt to stand in for it.
RunInput = RunInputContent | RunInputPendingToolResults


# Where a resumed run continues, as [`AgentEvent::RunResumed`] reports it.
RunResumePointKind = Literal['tools_pending', 'awaiting_model']


class SchemaWarning(TypedDict, total=False):
    """Warnings emitted during schema lowering.
    """
    message: Required[str]
    path: Required[str]
    provider: Required[Provider]


class ServerToolKindWebSearch(TypedDict, total=False):
    """Provider-hosted web search (Anthropic `web_search*`, OpenAI
    `web_search*`). Sub-event detail lives in the evidence `content`.
    """
    kind: Required[Literal['web_search']]


class ServerToolKindGoogleSearch(TypedDict, total=False):
    """Gemini grounding via Google Search (grounding metadata block).
    """
    kind: Required[Literal['google_search']]


class ServerToolKindProviderNative(TypedDict, total=False):
    """A provider-native server tool whose exact name must round-trip verbatim
    (Anthropic `server_tool_use` dynamic name and any unrecognized future
    server tool). The `name` is provider-owned and replayed unchanged.
    """
    kind: Required[Literal['provider_native']]
    name: Required[str]


# Typed semantic kind of a provider-executed (server-side) tool.
#
# This is the single typed owner of the server-tool identity. Each provider
# adapter parses its native discriminator into this enum once at the streaming
# boundary, so downstream consumers never re-classify by matching a
# `name: String`. Provider-native sub-event detail (e.g. OpenAI's
# `web_search_call` vs `web_search_result`) is preserved in the accompanying
# `content` JSON, not in this kind.
#
# `ProviderNative` is the verbatim escape hatch for dynamic provider tool
# names (Anthropic `server_tool_use` carries an arbitrary tool name that must
# round-trip exactly on replay). It is the only variant carrying a string,
# and that string IS the typed fact — not a re-derivable label.
ServerToolKind = ServerToolKindWebSearch | ServerToolKindGoogleSearch | ServerToolKindProviderNative


# Slug-validated capability identifier for skill requirements.
#
# Replaces the legacy `Vec<String>` capability lists with a typed
# namespace. Parsed at construction, so callers cannot smuggle invalid
# identifiers into descriptors or requirements.
CapabilityId = str


class SkillResolutionFailureReasonNotFound(TypedDict, total=False):
    key: Required[SkillKey]
    reason_type: Required[Literal['not_found']]


class SkillResolutionFailureReasonCapabilityUnavailable(TypedDict, total=False):
    capability: Required[CapabilityId]
    key: Required[SkillKey]
    reason_type: Required[Literal['capability_unavailable']]


class SkillResolutionFailureReasonLoad(TypedDict, total=False):
    message: Required[str]
    reason_type: Required[Literal['load']]


class SkillResolutionFailureReasonParse(TypedDict, total=False):
    message: Required[str]
    reason_type: Required[Literal['parse']]


class SkillResolutionFailureReasonSourceUuidCollision(TypedDict, total=False):
    existing_fingerprint: Required[str]
    new_fingerprint: Required[str]
    reason_type: Required[Literal['source_uuid_collision']]
    source_uuid: Required[str]


class SkillResolutionFailureReasonSourceUuidMutationWithoutLineage(TypedDict, total=False):
    existing_source_uuid: Required[str]
    fingerprint: Required[str]
    mutated_source_uuid: Required[str]
    reason_type: Required[Literal['source_uuid_mutation_without_lineage']]


class SkillResolutionFailureReasonMissingSkillRemaps(TypedDict, total=False):
    event_id: Required[str]
    event_kind: Required[str]
    reason_type: Required[Literal['missing_skill_remaps']]


class SkillResolutionFailureReasonRemapWithoutLineage(TypedDict, total=False):
    from_skill_name: Required[str]
    from_source_uuid: Required[str]
    reason_type: Required[Literal['remap_without_lineage']]
    to_skill_name: Required[str]
    to_source_uuid: Required[str]


class SkillResolutionFailureReasonUnknownSkillAlias(TypedDict, total=False):
    alias: Required[str]
    reason_type: Required[Literal['unknown_skill_alias']]


class SkillResolutionFailureReasonRemapCycle(TypedDict, total=False):
    reason_type: Required[Literal['remap_cycle']]
    skill_name: Required[str]
    source_uuid: Required[str]


class SkillResolutionFailureReasonNoSkillEngine(TypedDict, total=False):
    """The turn carried an explicit, nonempty skill selection but the agent
    was built without a skill engine, so the selection cannot resolve.
    The turn fails before any provider call instead of silently running
    as an ordinary turn without the selected skills.
    """
    reason_type: Required[Literal['no_skill_engine']]
    requested: Required[list[SkillKey]]


class SkillResolutionFailureReasonUnknown(TypedDict, total=False):
    message: Required[str]
    reason_type: Required[Literal['unknown']]


SkillResolutionFailureReason = SkillResolutionFailureReasonNotFound | SkillResolutionFailureReasonCapabilityUnavailable | SkillResolutionFailureReasonLoad | SkillResolutionFailureReasonParse | SkillResolutionFailureReasonSourceUuidCollision | SkillResolutionFailureReasonSourceUuidMutationWithoutLineage | SkillResolutionFailureReasonMissingSkillRemaps | SkillResolutionFailureReasonRemapWithoutLineage | SkillResolutionFailureReasonUnknownSkillAlias | SkillResolutionFailureReasonRemapCycle | SkillResolutionFailureReasonNoSkillEngine | SkillResolutionFailureReasonUnknown


# Why the model stopped generating
StopReason = Literal['end_turn', 'tool_use', 'max_tokens', 'stop_sequence', 'content_filter', 'cancelled', 'refusal', 'pause_turn', 'context_window_exceeded']


class StreamTruncationReasonChannelFull(TypedDict, total=False):
    """The per-interaction tap channel was full; streaming frames dropped.
    """
    kind: Required[Literal['channel_full']]


class StreamTruncationReasonStreamLagged(TypedDict, total=False):
    """A broadcast event stream lagged and skipped events.
    """
    dropped: Required[int]
    kind: Required[Literal['stream_lagged']]


class StreamTruncationReasonOutputAudioDegraded(TypedDict, total=False):
    """A live transport failed to deliver queued output-audio packets
    (e.g. WebRTC RTP pacing-queue backpressure). K16: delivery
    degradation is a typed, session-observable fact — never a
    transport-local counter.
    """
    dropped: Required[int]
    kind: Required[Literal['output_audio_degraded']]


class StreamTruncationReasonRemoteCursorOverrun(TypedDict, total=False):
    """A remote member's retained event window advanced beyond the
    controlling-side durable cursor. The pump resumes immediately after
    `watermark`; subscribers receive this marker before later events.
    """
    kind: Required[Literal['remote_cursor_overrun']]
    watermark: Required[int]


class StreamTruncationReasonOversizedRemoteEvent(TypedDict, total=False):
    """One immutable durable event row could not cross the bounded member
    bridge reply. The pump skips exactly this row and resumes at the next
    durable sequence; the omission is visible rather than log-only.
    """
    durable_seq: Required[int]
    encoded_bytes: Required[int]
    kind: Required[Literal['oversized_remote_event']]
    max_bytes: Required[int]


# Typed reason a best-effort event stream dropped frames.
#
# The variant is the typed owner of the truncation cause; the human-readable
# string is a [`Display`](std::fmt::Display) derivation, never a
# separately-carried field. `StreamTruncated` is a UI hint — the terminal
# event remains authoritative.
StreamTruncationReason = StreamTruncationReasonChannelFull | StreamTruncationReasonStreamLagged | StreamTruncationReasonOutputAudioDegraded | StreamTruncationReasonRemoteCursorOverrun | StreamTruncationReasonOversizedRemoteEvent


# Which request produced a run's structured output.
StructuredOutputOrigin = Literal['extraction_request', 'final_reply']


class RuntimeAppendOrigin(TypedDict, total=False):
    """Exact runtime application provenance for one canonical notice.

    Input and ordinal identify the logical append; session and run identify
    its application attempt. This record grants no execution or commit authority.
    """
    append_ordinal: Required[int]
    input_id: Required[InputId]
    run_id: Required[RunId]
    session_id: Required[SessionId]


class MobMemberBinding(TypedDict, total=False):
    """Durable, typed identity of a mob member, carried on
    [`SessionMetadata`](crate::session::SessionMetadata).

    This is the canonical owner of the `(mob_id, role, member)` identity fact
    that ownership routing (`owns_persisted_bridge_session`) and outbound
    peer-added payloads previously recovered by splitting the untyped
    `comms_name` string and re-deriving the realm by format convention.

    `comms_name`/`realm_id`/`peer_meta` remain on the metadata as the transport
    routing name and discovery metadata - identity and transport are separate
    facts. Old persisted rows written before this field existed deserialize as
    `None` (the field is `#[serde(default, skip_serializing_if)]` on the
    metadata), so back-read is safe.
    """
    member: Required[str]
    mob_id: Required[str]
    role: Required[str]


class ForkNoticeSource(TypedDict, total=False):
    """The source a fork notice names: the source member when a mob forked one
    of its members, and the source session when the forking side knows it.
    """
    member: NotRequired[Optional[MobMemberBinding]]
    session_id: NotRequired[Optional[str]]


class InstructionKeyRef(TypedDict, total=False):
    """One instruction key a fork notice names.
    """
    key: Required[str]
    namespace: Required[str]


class ForkBoundaryNotice(TypedDict, total=False):
    """What a fork child was given of its source, by name only: the typed
    content of a [`SystemNoticeBlock::ForkBoundary`](crate::types::SystemNoticeBlock)
    notice. `summary` is the notice as the model reads it; a reader that does
    not know the block type decodes it as an unknown notice with that summary.
    """
    child_session_id: Required[str]
    earlier_rows_omitted: NotRequired[int]
    fork: Required[ForkNoticeKind]
    injected_rows_carried: NotRequired[int]
    injected_rows_removed: NotRequired[int]
    instructions_added: NotRequired[list[InstructionKeyRef]]
    instructions_carried: NotRequired[list[InstructionKeyRef]]
    instructions_removed: NotRequired[list[InstructionKeyRef]]
    skills_carried: NotRequired[list[SkillKey]]
    skills_removed: NotRequired[list[SkillKey]]
    source: Required[ForkNoticeSource]
    source_system_prompt: Required[ForkNoticeSystemPrompt]
    summary: Required[str]
    tools: Required[ForkNoticeTools]


class SystemNoticePeer(TypedDict, total=False):
    """Peer identity carried in a typed comms transcript block.

    `id` is the canonical routing identity ([`crate::comms::PeerId`]), serialized
    as a hyphenated UUID string on the wire; `display_name` is the presentation
    label. Keeping `id` typed lets the projection logic consume the identity
    directly instead of re-parsing a `String` back into a `PeerId`.
    """
    display_name: NotRequired[Optional[str]]
    id: Required[PeerId]


class DeferredCatalogDelta(TypedDict, total=False):
    """Additive hidden-catalog delta metadata for runtime notices.
    """
    added_hidden_names: NotRequired[list[ToolName]]
    pending_sources: NotRequired[list[str]]
    removed_hidden_names: NotRequired[list[ToolName]]


class ToolConfigChangedPayload(TypedDict, total=False):
    """Payload for tool configuration change notifications.

    The typed `status_info` is the sole owner of the change status; display
    text is derived at read time via [`ToolConfigChangedPayload::status_text`].
    The lifecycle fact is derived from it too ([`Self::settled`],
    [`ToolConfigChangeStatus::is_settled`]). A payload built here is written
    with that value as `settled`; a decoded payload keeps the bit it was stored
    with ([`ToolConfigLifecycleBit`]), so rows written by 0.9.3 and earlier,
    which carry `persisted`, serialize back unchanged.
    """
    applied_at_turn: NotRequired[Optional[int]]
    deferred_catalog_delta: NotRequired[Optional[DeferredCatalogDelta]]
    domain: NotRequired[Optional[ToolConfigChangeDomain]]
    operation: Required[ToolConfigChangeOperation]
    persisted: NotRequired[bool]
    settled: NotRequired[bool]
    status_info: Required[ToolConfigChangeStatus]
    target: Required[str]


class SystemNoticeMessage(TypedDict, total=False):
    """System notice message stored in the canonical transcript.
    """
    blocks: NotRequired[list[SystemNoticeBlock]]
    body: NotRequired[Optional[str]]
    created_at: NotRequired[str]
    kind: Required[SystemNoticeKind]
    runtime_origin: NotRequired[Optional[RuntimeAppendOrigin]]


ToolCallArguments = dict[str, Any]


# The limit a model request was over with the run's own tool results
# whole, as [`AgentEvent::ToolResultsBoundedForRequest`] reports it.
ToolResultBoundAxis = Literal['request_bytes', 'context_window']


# Durable correlation identity for one delegated objective.
ObjectiveId = str


class LiveContextObservationId(TypedDict, total=False):
    """Opaque provenance identifier. Its namespace is data, not admission or
    temporal authority; only the runtime's generated registry grants a claim.
    """
    channel_id: Required[LiveChannelId]
    namespace: Required[str]
    nonce: Required[str]


class RealtimeMessageOrigin(TypedDict, total=False):
    canonical_row_sequence: Required[int]
    channel_id: Required[LiveChannelId]
    context_observation_id: NotRequired[Optional[LiveContextObservationId]]
    provider_item_ids: NotRequired[list[str]]
    session_id: Required[SessionId]


# Authorship of a turn's input that readers act on (see
# [`TranscriptMessageIdentity::turn_input`]). Absent for every other turn
# (spoken, peer-driven, or a batch whose inputs disagree).
TranscriptTurnInput = Literal['runtime_authored', 'typed_text']


class PrincipalRef(TypedDict, total=False):
    """Typed principal reference.

    Public fields preserve the existing data contract, so an in-memory value
    is not proof of valid or authenticated identity. Governed admission must
    call [`Self::validate_qualified`] and separately establish caller authority.
    """
    id: Required[PrincipalId]
    kind: Required[PrincipalKind]
    qualification: NotRequired[PrincipalQualification]


class TurnRequester(TypedDict, total=False):
    """The original requester of a turn: the principal its inputs share, and
    whether it reached them directly.

    The principal is opaque to Core. A host supplies it for the inputs it
    admits (the authenticated caller it acts for), or a governed input's work
    association names it. Core carries it and never interprets it: it has no
    person, account or assurance concept for it.
    """
    carried: NotRequired[bool]
    principal: Required[PrincipalRef]


class TranscriptMessageIdentity(TypedDict, total=False):
    """Stable runtime identity for a transcript message.

    These fields are optional so older persisted sessions deserialize without a
    migration, while new runtime-backed turns can expose the same identity that
    live event streams carry.
    """
    interaction_id: NotRequired[Optional[InteractionId]]
    objective_id: NotRequired[Optional[ObjectiveId]]
    realtime_origin: NotRequired[Optional[RealtimeMessageOrigin]]
    requester: NotRequired[Optional[TurnRequester]]
    run_id: NotRequired[Optional[RunId]]
    turn_input: NotRequired[Optional[TranscriptTurnInput]]


class SystemTime(TypedDict, total=False):
    nanos_since_epoch: Required[int]
    secs_since_epoch: Required[int]


class TranscriptRewriteReason(TypedDict, total=False):
    """Audit annotation carried with a transcript rewrite commit.

    The free-form kind is for review, debugging, and provenance only. It never
    classifies a rewrite as compaction; [`TranscriptRewriteSelection`] owns that
    semantic through its opaque typed compaction range.
    """
    kind: Required[str]
    note: NotRequired[Optional[str]]


class CompactionRewriteRange(TypedDict, total=False):
    """Opaque range carried by the typed compaction rewrite semantic.
    """
    end: Required[int]
    start: Required[int]


class TranscriptEditRewriteRange(TypedDict, total=False):
    """Opaque current-format range carried by an ordinary transcript edit.
    """
    end: Required[int]
    start: Required[int]


class TranscriptRewriteCommit(TypedDict, total=False):
    """Immutable rewrite commit that advances a session transcript head.
    """
    actor: NotRequired[Optional[str]]
    committed_at: Required[SystemTime]
    messages_after: Required[int]
    messages_before: Required[int]
    original_span_digest: Required[str]
    parent_revision: Required[str]
    reason: Required[TranscriptRewriteReason]
    replacement_digest: Required[str]
    revision: Required[str]
    rewrite_generation: NotRequired[int]
    selection: Required[TranscriptRewriteSelection]


class TranscriptRewritePrefixAccumulator(TypedDict, total=False):
    """Rolling, canonical identity of an ordered exact rewrite-commit prefix.

    This is a semantic graph fact, not a replay-cursor assertion. It is carried
    by the graph, folded into checkpoint authority, and independently matched
    against the EventStore's receipt. One ordinary lineage-tail commit extends
    the accumulator with one commit serialization; it never re-hashes the
    accumulated prefix.
    """
    digest: Required[str]
    occurrence_count: Required[int]


class TranscriptRewriteAuditReceiptBatch(TypedDict, total=False):
    """Receipt for one non-empty ordered transcript-rewrite suffix.

    The transition is self-verifying:
    `start_prefix.extend(commits) == end_prefix`. Occurrence generations are
    checked by [`TranscriptRewritePrefixAccumulator::extend`], so neither a gap
    nor a duplicate can be hidden inside one receipt.
    """
    commits: Required[list[TranscriptRewriteCommit]]
    end_prefix: Required[TranscriptRewritePrefixAccumulator]
    start_prefix: Required[TranscriptRewritePrefixAccumulator]


class TranscriptRevisionBody(TypedDict, total=False):
    """Immutable transcript revision body retained by the session-local graph.
    """
    created_at: Required[SystemTime]
    messages: Required[list[Any]]
    parent_revision: NotRequired[Optional[str]]
    revision: Required[str]


class TranscriptRewriteRecord(TypedDict, total=False):
    """Self-contained append-only transcript rewrite record.
    """
    commit: Required[TranscriptRewriteCommit]
    digest_format: NotRequired[int]
    parent_body: Required[TranscriptRevisionBody]
    revision_body: Required[TranscriptRevisionBody]


class TurnUsage(TypedDict, total=False):
    """Usage for one provider turn.

    This is deliberately distinct from cumulative [`Usage`] on event
    boundaries, while retaining the existing flat wire shape.

    # Model and provider attribution

    `accounting` is the single owner of per-call attribution: it carries the
    [`crate::Provider`] and the model string of the request that produced these
    counters, minted by the provider adapter from the lowered request rather than
    from configuration intent. A consumer reading only the event stream can
    therefore attribute one `turn_completed` row to a model without joining
    against session metadata:
    `turn_completed.usage.accounting.provider` /
    `turn_completed.usage.accounting.model`.

    There is deliberately no second copy of the model or provider beside
    `accounting` on the event: attribution has one owner.
    """
    accounting: Required[ProviderTokenAccounting]
    cache_creation_tokens: NotRequired[Optional[int]]
    cache_read_tokens: NotRequired[Optional[int]]
    input_tokens: Required[int]
    output_tokens: Required[int]
    provider_accounting: NotRequired[Optional[ProviderTokenAccounting]]
    reasoning_tokens: NotRequired[Optional[int]]


class UnmeasuredTurnUsageAccounting(TypedDict, total=False):
    """Provider token accounting for one model turn was absent.

    # What this makes untrue, and what it does not

    A provider that streams a complete answer and no usage event has stated
    nothing about tokens. The turn's SEMANTIC facts - what the model said,
    which tools it asked for, what may be committed to the transcript - are
    untouched by that silence, so this absence terminalizes none of them. Only
    the accounting axis is affected, and it is affected by being left exactly
    where it was: no counter advances, no per-call row is published, and no
    value is substituted for the one the provider did not send.

    This value states the absence and nothing more. It does not assert that the
    turn completed: the turn's own terminal fact has its own owner, and a turn
    whose accounting went missing can still fail afterwards on unrelated
    grounds.

    # Why the identity here is not accounting

    `provider` and `model` name the REQUEST this turn was lowered for. They are
    the address of the missing measurement, not a reconstruction of it, and
    carry no counters. This is exactly the line
    [`ProviderTokenAccounting::host_declared`] would cross: it would mint
    provider attribution for numbers no provider issued.
    """
    model: Required[str]
    provider: Required[Provider]


class AgentEventRunStarted(TypedDict, total=False):
    """Agent run started.

    A durable run that a store fence gap suspended before its first round
    commit starts again from its inputs, under the same run id, once the
    fence is back, and publishes `run_started` again with no terminal in
    between. An observer reads a repeated `run_started` for a run id that
    has no terminal yet as that run starting over, and drops what it
    received for the run id before.
    """
    identity: NotRequired[TranscriptMessageIdentity]
    input: Required[RunInput]
    reasoning_effort: NotRequired[Optional[ReasoningEffortResolution]]
    request_reasoning: NotRequired[Optional[ReasoningBatchDisposition]]
    session_id: Required[SessionId]
    type: Required[Literal['run_started']]


class AgentEventRunCompleted(TypedDict, total=False):
    """Agent run completed successfully
    """
    assistant_message_id: NotRequired[Optional[AssistantMessageId]]
    extraction_required: NotRequired[bool]
    identity: NotRequired[TranscriptMessageIdentity]
    no_action: NotRequired[Optional[NoActionDeclaration]]
    result: Required[str]
    session_id: Required[SessionId]
    structured_output: NotRequired[Any]
    terminal_cause_kind: NotRequired[Optional[TurnTerminalCauseKind]]
    type: Required[Literal['run_completed']]
    usage: Required[CumulativeUsage]


class AgentEventExtractionSucceeded(TypedDict, total=False):
    """Structured-output extraction succeeded after a completed main run.
    """
    origin: NotRequired[StructuredOutputOrigin]
    request_usage: NotRequired[list[TurnUsage]]
    schema_warnings: NotRequired[Optional[list[SchemaWarning]]]
    session_id: Required[SessionId]
    structured_output: Required[Any]
    type: Required[Literal['extraction_succeeded']]


class AgentEventExtractionFailed(TypedDict, total=False):
    """Structured-output extraction failed after a completed main run.
    """
    attempts: Required[int]
    last_output: Required[str]
    reason: Required[str]
    request_usage: NotRequired[list[TurnUsage]]
    session_id: Required[SessionId]
    type: Required[Literal['extraction_failed']]


class AgentEventRunFailed(TypedDict, total=False):
    """Agent run failed
    """
    error_report: Required[AgentErrorReport]
    identity: NotRequired[TranscriptMessageIdentity]
    session_id: Required[SessionId]
    terminal_cause_kind: NotRequired[Optional[TurnTerminalCauseKind]]
    type: Required[Literal['run_failed']]


class AgentEventHookStarted(TypedDict, total=False):
    """Hook invocation started.
    """
    hook_id: Required[HookId]
    point: Required[HookPoint]
    type: Required[Literal['hook_started']]


class AgentEventHookCompleted(TypedDict, total=False):
    """Hook invocation completed.
    """
    duration_ms: Required[int]
    hook_id: Required[HookId]
    point: Required[HookPoint]
    type: Required[Literal['hook_completed']]


class AgentEventHookFailed(TypedDict, total=False):
    """Hook invocation failed.
    """
    hook_id: Required[HookId]
    point: Required[HookPoint]
    reason: Required[HookFailureReason]
    type: Required[Literal['hook_failed']]


class AgentEventHookDenied(TypedDict, total=False):
    """Hook denied an action.
    """
    hook_id: Required[HookId]
    message: Required[str]
    payload: NotRequired[Any]
    point: Required[HookPoint]
    reason_code: Required[HookReasonCode]
    type: Required[Literal['hook_denied']]


class AgentEventTurnStarted(TypedDict, total=False):
    """New turn started (calling LLM).

    `assistant_message_id` is minted here, before any delta, and names the
    assistant message this provider turn commits if it commits one. A
    repeated `turn_started` for an id that is still open (a re-poll after
    compaction) restarts that message's live buffer.

    Commit is a history fact: the message is committed exactly when a
    history row carries the id. The matching `turn_completed` is only the
    live signal that the provider turn finished; it proves neither commit
    nor durability. It can precede the turn's boundary work (turn-boundary
    hooks and the comms drain after a tool-use turn), the run-completed
    hooks of a structured-output run, and the session save, any of which
    can still fail the run. It is absent when the run fails after the row
    was pushed but before it was published (for example a terminal-turn
    boundary or run-completed hook denial). Reconcile every id against
    history read after the run ends.
    """
    assistant_message_id: NotRequired[Optional[AssistantMessageId]]
    turn_number: Required[int]
    type: Required[Literal['turn_started']]


class AgentEventReasoningDelta(TypedDict, total=False):
    """Streaming reasoning/thinking from the model.

    `assistant_message_id` names the message this delta belongs to. It is
    absent on deltas that are not transcript assistant output (for example
    the compaction summary call) and on clients that do not route through
    the request-attempt path.
    """
    assistant_message_id: NotRequired[Optional[AssistantMessageId]]
    delta: Required[str]
    type: Required[Literal['reasoning_delta']]


class AgentEventReasoningComplete(TypedDict, total=False):
    """Reasoning/thinking complete for this block
    """
    assistant_message_id: NotRequired[Optional[AssistantMessageId]]
    content: Required[str]
    type: Required[Literal['reasoning_complete']]


class AgentEventTextDelta(TypedDict, total=False):
    """Streaming text from the model.

    `assistant_message_id` has the same meaning as on
    [`AgentEvent::ReasoningDelta`].
    """
    assistant_message_id: NotRequired[Optional[AssistantMessageId]]
    delta: Required[str]
    type: Required[Literal['text_delta']]


class AgentEventTextComplete(TypedDict, total=False):
    """Text generation complete for this turn
    """
    assistant_message_id: NotRequired[Optional[AssistantMessageId]]
    content: Required[str]
    type: Required[Literal['text_complete']]


class AgentEventServerToolContent(TypedDict, total=False):
    """Provider-executed tool content surfaced during a model turn.
    """
    assistant_message_id: NotRequired[Optional[AssistantMessageId]]
    content: Required[Any]
    id: NotRequired[Optional[str]]
    kind: Required[ServerToolKind]
    type: Required[Literal['server_tool_content']]


class AgentEventAssistantImageAppended(TypedDict, total=False):
    """Canonical assistant image block appended to transcript history.

    `assistant_message_id` names the committed assistant message that
    carries the image: the provider turn's message, or the separate message
    a tool effect appended (which has no `turn_started`).
    """
    assistant_message_id: NotRequired[Optional[AssistantMessageId]]
    image: Required[AssistantImageEvent]
    type: Required[Literal['assistant_image_appended']]


class AgentEventToolCallRequested(TypedDict, total=False):
    """Model requested a tool call
    """
    args: Required[ToolCallArguments]
    id: Required[str]
    name: Required[str]
    type: Required[Literal['tool_call_requested']]


class AgentEventToolResultReceived(TypedDict, total=False):
    """Tool result received (injected into conversation).

    The conversation-level fact for a tool call: this result entered the
    transcript. It is the only event that carries the result body
    (`content`). [`AgentEvent::ToolExecutionCompleted`] is the paired
    execution-level fact for the same `id`: whether the call failed and
    how long it took. Join the two on `id`.
    """
    content: Required[list[ContentBlock]]
    id: Required[str]
    is_error: Required[bool]
    name: Required[str]
    type: Required[Literal['tool_result_received']]


class AgentEventTurnCompleted(TypedDict, total=False):
    """Turn completed.

    Published once per agent-loop provider request that pushed its
    assistant message row: each tool-loop call (`stop_reason: tool_use`)
    and the call that closes the run, each after the row is pushed, so it
    pairs with the [`AgentEvent::TurnStarted`] of the same request. It is
    a live "turn finished" signal, not the commit: see
    [`AgentEvent::TurnStarted`] for why history is the only commit fact. Structured-output
    extraction requests publish their accounting on the extraction outcome
    event instead (`request_usage`).

    # Why `usage` is optional

    This event states one semantic fact - a model turn reached its
    terminal - and carries one accounting
    fact beside it. The two have different owners and different failure
    modes: a provider stream that ends without ever sending a usage event
    has said nothing about tokens while having said everything about the
    answer. Absence is therefore representable here, because the only
    alternatives are to fabricate counters no provider issued or to
    suppress the completion of a turn the caller has already read.

    `usage: None` means exactly "no accounting exists for this turn": no
    counter advanced, and no per-call row should be reconciled for it. The
    paired [`AgentEvent::TurnUsageAccountingUnmeasured`] carries the
    explanation (which provider and model went unaccounted); this field
    owns only the number's presence or absence. Consumers must skip an
    absent row, never treat it as zero.
    """
    assistant_message_id: NotRequired[Optional[AssistantMessageId]]
    stop_reason: Required[StopReason]
    type: Required[Literal['turn_completed']]
    usage: NotRequired[Optional[TurnUsage]]


class AgentEventToolExecutionStarted(TypedDict, total=False):
    """Starting tool execution
    """
    id: Required[str]
    name: Required[str]
    type: Required[Literal['tool_execution_started']]


class AgentEventToolExecutionCompleted(TypedDict, total=False):
    """Tool execution completed.

    The execution-level fact for a tool call: the call finished, whether
    it failed, and how long it took. It carries no result body. The body
    is on [`AgentEvent::ToolResultReceived`] for the same `id`, the
    conversation-level fact, so a consumer that keeps both events stores
    each body once and joins the two on `id`.

    Before 0.9.5 this event also carried a copy of the body in `content`.
    A stored event that still has the field decodes, and the field is
    ignored.
    """
    duration_ms: Required[int]
    id: Required[str]
    is_error: Required[bool]
    name: Required[str]
    type: Required[Literal['tool_execution_completed']]


class AgentEventToolExecutionTimedOut(TypedDict, total=False):
    """Tool execution timed out
    """
    id: Required[str]
    name: Required[str]
    timeout_ms: Required[int]
    type: Required[Literal['tool_execution_timed_out']]


class AgentEventCompactionStarted(TypedDict, total=False):
    """Context compaction started.
    """
    estimated_history_tokens: Required[int]
    input_tokens: Required[int]
    message_count: Required[int]
    type: Required[Literal['compaction_started']]


class AgentEventCompactionCompleted(TypedDict, total=False):
    """Context compaction completed successfully.
    """
    estimated_history_tokens_after: NotRequired[Optional[int]]
    messages_after: Required[int]
    messages_before: Required[int]
    summary_source: NotRequired[Optional[CompactionSummarySource]]
    summary_tokens: Required[int]
    type: Required[Literal['compaction_completed']]


class AgentEventCompactionFailed(TypedDict, total=False):
    """Context compaction failed (non-fatal — agent continues with uncompacted history).
    """
    reason: Required[CompactionFailureReason]
    type: Required[Literal['compaction_failed']]


class AgentEventBudgetWarning(TypedDict, total=False):
    """Budget warning (approaching limits)
    """
    budget_type: Required[BudgetType]
    limit: Required[int]
    percent: Required[float]
    type: Required[Literal['budget_warning']]
    used: Required[int]


class AgentEventRetrying(TypedDict, total=False):
    """Retrying after a recoverable LLM failure.

    The typed schedule is the single owner of the retry facts (failure
    kind/provider/diagnostic and plan attempt/delay); display strings are
    derived from it, never carried beside it.

    `assistant_message_id` names the provider turn being retried. Retries
    reuse the id, so a consumer discards the live buffer it holds for that
    id and renders the retry's deltas in its place.
    """
    assistant_message_id: NotRequired[Optional[AssistantMessageId]]
    retry: Required[LlmRetrySchedule]
    type: Required[Literal['retrying']]


class AgentEventSkillsResolved(TypedDict, total=False):
    """Skills resolved for this turn.
    """
    injection_bytes: Required[int]
    skills: Required[list[SkillKey]]
    type: Required[Literal['skills_resolved']]


class AgentEventSkillResolutionFailed(TypedDict, total=False):
    """A skill reference could not be resolved.
    """
    reason: Required[SkillResolutionFailureReason]
    skill_key: NotRequired[Optional[SkillKey]]
    type: Required[Literal['skill_resolution_failed']]


class AgentEventInteractionComplete(TypedDict, total=False):
    """An interaction completed successfully (terminal event for tap subscribers).
    """
    interaction_id: Required[InteractionId]
    no_action: NotRequired[Optional[NoActionDeclaration]]
    result: Required[str]
    structured_output: NotRequired[Any]
    type: Required[Literal['interaction_complete']]


class AgentEventInteractionCallbackPending(TypedDict, total=False):
    """An interaction reached an external callback boundary and is waiting for
    tool results before the session can continue.
    """
    args: Required[Any]
    interaction_id: Required[InteractionId]
    pending_tool_calls: NotRequired[list[PendingCallbackToolCall]]
    tool_name: Required[str]
    type: Required[Literal['interaction_callback_pending']]


class AgentEventInteractionFailed(TypedDict, total=False):
    """An interaction failed (terminal event for tap subscribers).
    """
    interaction_id: Required[InteractionId]
    reason: Required[InteractionFailureReason]
    type: Required[Literal['interaction_failed']]


class AgentEventStreamTruncated(TypedDict, total=False):
    """Some streaming events were dropped due to channel backpressure.
    Best-effort marker — the terminal event is authoritative.
    """
    reason: Required[StreamTruncationReason]
    type: Required[Literal['stream_truncated']]


class AgentEventToolConfigChanged(TypedDict, total=False):
    """Live tool configuration changed for this session.
    """
    payload: Required[ToolConfigChangedPayload]
    type: Required[Literal['tool_config_changed']]


class AgentEventBackgroundJobCompleted(TypedDict, total=False):
    """A background shell job completed (or failed/cancelled/timed out).
    """
    detail: Required[str]
    display_name: Required[str]
    job_id: Required[str]
    terminal_status: Required[BackgroundJobTerminalStatus]
    type: Required[Literal['background_job_completed']]


class AgentEventTranscriptRewriteCommitted(TypedDict, total=False):
    """Released 0.8.10 generation-zero full-body compatibility row.

    Current writers must never emit this variant. It is decoded only by the
    one-time compatibility reconciliation path; receipt batches supersede
    the redundant body copy.
    """
    record: Required[TranscriptRewriteRecord]
    session_id: Required[SessionId]
    type: Required[Literal['transcript_rewrite_committed']]


class AgentEventTranscriptRewriteAuditReceiptCommitted(TypedDict, total=False):
    """Receipt-only evidence for one non-empty ordered rewrite suffix.

    The sealed Session graph remains the singular body authority. The
    optional terminal assistant text is a delta-sized derived projection
    used to rebuild `summary.txt`; `None` explicitly removes a stale
    summary when the retained successor has no assistant text.
    """
    final_assistant_text: NotRequired[Optional[str]]
    receipt: Required[TranscriptRewriteAuditReceiptBatch]
    session_id: Required[SessionId]
    type: Required[Literal['transcript_rewrite_audit_receipt_committed']]


class AgentEventProviderCacheBreakpointsDiscarded(TypedDict, total=False):
    """Provider-authored cache breakpoints were discarded at a turn commit.

    A cache breakpoint is an optimization artifact anchored to one exact
    committed transcript prefix. Ordinary transcript motion unbinds it, and
    dropping it costs caching for the turn - never the turn itself. This
    event is the host-observable record of that cost, so a degraded turn is
    a routed fact rather than a log line: the same turn still completes.

    `origin` on each discard separates inherited poison (persisted by an
    earlier turn) from this turn's own lowering disagreeing with the
    committed transcript. Those have different root causes and are
    indistinguishable without it.
    """
    discarded: Required[list[DiscardedCacheBreakpoint]]
    retained: Required[int]
    session_id: Required[SessionId]
    type: Required[Literal['provider_cache_breakpoints_discarded']]


class AgentEventPeerContentIngested(TypedDict, total=False):
    """Inbound peer content was committed into this session's context.

    Emitted as a pure projection of the typed transcript carrier
    ([`crate::types::SystemNoticeBlock::Comms`] with incoming direction)
    at the moment the agent commits it: a delivery appended to the
    transcript at run assembly, or a steer written into the running turn's
    transcript at a model boundary. One event per committed comms block, so
    a host taint tracker classifies peer ingestion from typed facts
    (canonical peer identity + the sender's signed content-taint
    declaration) instead of parsing rendered projection text.

    The event stream is best-effort observability (see `event_tap`); the
    transcript block remains the durable owner of these facts.
    """
    delivery_id: NotRequired[Optional[InteractionId]]
    kind: Required[CommsNoticeKind]
    peer: NotRequired[Optional[SystemNoticePeer]]
    request_id: NotRequired[Optional[str]]
    sender_taint: NotRequired[Optional[SenderContentTaint]]
    type: Required[Literal['peer_content_ingested']]


class AgentEventTurnUsageAccountingUnmeasured(TypedDict, total=False):
    """One model turn's provider token accounting was absent.

    The routed form of the `unmeasured:turn_usage_accounting` marker. It
    states exactly one thing: the provider stream for this turn carried no
    normalized accounting, so no accounting axis advanced for it - no
    budget charge, no session usage, no presented-token update.

    It deliberately does NOT claim the turn completed. This is published at
    the model boundary, before the boundary effects and terminal hooks that
    can still fail the turn on their own (unrelated) grounds, and the
    absence of accounting is true either way. Whether the turn completed is
    owned by [`AgentEvent::TurnCompleted`] - whose `usage` is `None` on the
    turns this marker names - and a turn that fails afterwards publishes
    its own terminal fact.

    What this is not is a cause of failure. A number nobody has cannot
    invalidate an answer the user has already read; see
    [`crate::UnmeasuredTurnUsageAccounting`].
    """
    session_id: Required[SessionId]
    type: Required[Literal['turn_usage_accounting_unmeasured']]
    unmeasured: Required[UnmeasuredTurnUsageAccounting]


class AgentEventTurnUsageAccountingIdentityDisputed(TypedDict, total=False):
    """One model turn's accounting named a provider/model other than the
    request it answered.

    The routed form of the `disputed:turn_usage_accounting_identity`
    marker. Unlike [`AgentEvent::TurnUsageAccountingUnmeasured`] the
    counters exist and are internally consistent, so the token axis still
    advances on them; what is in dispute is attribution. The reported
    identity is published exactly as the adapter minted it and is never
    rewritten to the active identity.
    """
    dispute: Required[DisputedTurnUsageAccountingIdentity]
    session_id: Required[SessionId]
    type: Required[Literal['turn_usage_accounting_identity_disputed']]


class AgentEventModelFallbackSkipped(TypedDict, total=False):
    retry: Required[LlmRetrySchedule]
    target: Required[ModelFallbackSkippedTarget]
    type: Required[Literal['model_fallback_skipped']]


class AgentEventModelFallbackStaged(TypedDict, total=False):
    previous: Required[SessionLlmIdentity]
    retry: Required[LlmRetrySchedule]
    target: Required[SessionLlmIdentity]
    type: Required[Literal['model_fallback_staged']]


class AgentEventModelFallbackCommitted(TypedDict, total=False):
    previous: Required[SessionLlmIdentity]
    retry: Required[LlmRetrySchedule]
    target: Required[SessionLlmIdentity]
    type: Required[Literal['model_fallback_committed']]


class AgentEventModelFallbackTargetFailed(TypedDict, total=False):
    error: Required[AgentErrorReport]
    previous: Required[SessionLlmIdentity]
    target: Required[SessionLlmIdentity]
    type: Required[Literal['model_fallback_target_failed']]


class AgentEventBoundaryAppendApplied(TypedDict, total=False):
    """A durable runtime input joined the running turn at a cooperative model
    boundary: its typed conversation appends (for example a background
    job's persisted system notice delivered as a Steer) were written into
    the session transcript before the next model request of the same run.

    Emitted once, after the append is applied, so live streams and consoles
    see a mid-turn append without waiting for history. The appends commit
    with the run like tool results. If the image that carried them is later
    discarded (an uncommitted persistent run, or a compaction rollback),
    the runtime redelivers the input in exactly one follow-up turn, so
    consumers should reconcile against exact discard facts and canonical
    transcript history. A run terminal alone is not proof of discard.
    Request-only steers never emit it.
    """
    append_count: Required[int]
    content: Required[ContentInput]
    input_id: Required[InputId]
    notices: NotRequired[list[SystemNoticeMessage]]
    run_id: Required[RunId]
    transcript_start: NotRequired[Optional[int]]
    type: Required[Literal['boundary_append_applied']]


class AgentEventBoundaryAppendsDiscarded(TypedDict, total=False):
    """Exact negative application fact projected from durable boundary join resolution.

    This does not terminalize an input or invalidate a later application in a
    different run. A canonical retained history row remains authoritative.
    """
    input_ids: Required[list[InputId]]
    run_id: Required[RunId]
    session_id: Required[SessionId]
    type: Required[Literal['boundary_appends_discarded']]


class AgentEventLiveChannelClosed(TypedDict, total=False):
    """The runtime closed one of this session's live channels for a typed
    cause (a media fault on its first assistant output). Published on the
    session event stream after the close commits, so every observer
    learns the cause and whether the session may reopen the channel with
    its retained context, without polling `live/status`.

    Appended after every released variant: declaration order is the
    implicit discriminant (the xtask `released_enum_ordinals` test).
    """
    channel_id: Required[str]
    reason: Required[LiveChannelCloseReason]
    reopen_recommended: Required[bool]
    session_id: Required[SessionId]
    type: Required[Literal['live_channel_closed']]


class AgentEventOperationObservationFailed(TypedDict, total=False):
    """A real operation returned, but its protected audit outcome could not
    be retained. This safe diagnostic is nonterminal and grants no retry.
    """
    operation_id: Required[OperationId]
    phase: Required[OperationObservationPhase]
    type: Required[Literal['operation_observation_failed']]


class AgentEventHookLaunchRefused(TypedDict, total=False):
    """A hook prerequisite was refused before target code entered.
    """
    hook_id: Required[HookId]
    point: Required[HookPoint]
    reason: Required[HookFailureReason]
    tool_use_id: NotRequired[Optional[str]]
    type: Required[Literal['hook_launch_refused']]


class AgentEventRequestReasoningLowered(TypedDict, total=False):
    """One provider attempt of a turn that carries a reasoning-effort
    preference: what the batch requested, what the attempt's baseline
    request already said, and the level judged for the attempt. Emitted
    per prepared request (and again for a model-fallback attempt, also
    one that is then skipped before any request is sent), so a turn
    whose attempts differ reports each one; never a turn-level claim. For
    a model-fallback attempt the preference is judged on the direct route
    of the target's provider and the target model's catalog row;
    `RequestReasoningEffortResolved` is the authoritative record of what
    a request was sent with.
    """
    baseline: Required[ReasoningLoweringBaseline]
    fallback_attempt: NotRequired[Optional[int]]
    model: NotRequired[Optional[str]]
    outcome: NotRequired[Optional[ReasoningLoweringOutcome]]
    provider: NotRequired[Optional[Provider]]
    requested: Required[ReasoningBatchDisposition]
    turn_number: NotRequired[Optional[int]]
    type: Required[Literal['request_reasoning_lowered']]


class AgentEventRunResumed(TypedDict, total=False):
    """A durable run resumed from its run cursor, in place of `run_started`:
    after a restart, or in the same process once a store fence gap that
    suspended it ended. The same run continues under its run id, and its
    terminal follows as for any run.

    At `tools_pending` the run takes the round's staged assistant message
    as the model's response and dispatches its tool calls again under
    their call ids; nothing is published again for the staged message (no
    `tool_call_requested`, no `turn_completed`). At `awaiting_model` the
    run continues with its next model call, after the last committed
    round.
    """
    reasoning_effort: NotRequired[Optional[ReasoningEffortResolution]]
    resume_point: Required[RunResumePointKind]
    round: Required[int]
    run_id: Required[RunId]
    session_id: Required[SessionId]
    type: Required[Literal['run_resumed']]


class AgentEventToolResultsBoundedForRequest(TypedDict, total=False):
    """One model request of a run carried some of the run's own tool results
    shortened, for that request only: with them whole the request was over
    the provider's request-body cap, or its forecast was over the model's
    context window, and no compaction made room (a compaction inside a run
    keeps the run's request and newest round).

    Each named result kept the head of its text, media as placeholders,
    with a marker naming the call that the model reads. The stored
    transcript keeps every result whole. With the default compactor the
    next run's first check then compacts the whole transcript once; with
    compaction off the request is still bounded and nothing is recorded.
    Published before the request is sent, once for each request that
    carries a bound.
    """
    axis: Required[ToolResultBoundAxis]
    results: Required[list[BoundedToolResult]]
    run_id: Required[RunId]
    type: Required[Literal['tool_results_bounded_for_request']]


class AgentEventRequestedCompactionSkipped(TypedDict, total=False):
    """The compaction check that consumed a host's compaction request
    (`MeerkatMachine::request_compaction`: JSON-RPC `session/compact` and
    `mob/compact_member`) compacted nothing.

    A check that compacts at the request publishes the ordinary
    `compaction_started`, then `compaction_completed` or
    `compaction_failed`. When the check has nothing to compact, it
    publishes this event instead, so the host can tell that the request
    was consumed and that nothing was compacted. Published at that check,
    before its model request is sent. A check that consumed no request
    publishes nothing new.
    """
    reason: Required[RequestedCompactionSkipReason]
    run_id: Required[RunId]
    type: Required[Literal['requested_compaction_skipped']]


class AgentEventOperatorInstructionsApplied(TypedDict, total=False):
    """An operator-instruction entry of this session was applied. It reports
    the instructions now in effect for the live session, not their
    durability: the delta entry a fresh run start appended is published
    once the run whose start appended it starts, and the snapshot entry a
    compaction folded the session's entry rows into once that compaction
    commits (for a staged memory projection, when the runtime commits it,
    right after its `CompactionCompleted`; a compaction rolled back before
    its commit is never observed, and its entry sequence goes to the next
    entry). A restart before the entry is durable (the run's first
    checkpoint, or the projection's commit) applies the changes again at
    the next fresh run start and publishes this event again.

    An observation only, projected from the entry row's typed identity:
    the session's operator-instruction status read is the authority on
    what is in effect. A run that never starts takes its entry back, so
    the changes stay pending and a later run start applies them again.

    Appended after every released variant: declaration order is the
    implicit discriminant (the xtask `released_enum_ordinals` test).
    """
    active: NotRequired[list[InstructionActiveRef]]
    changes: NotRequired[list[InstructionChange]]
    entry_sequence: Required[int]
    kind: Required[InstructionEntryKind]
    run_id: NotRequired[Optional[RunId]]
    session_id: Required[SessionId]
    type: Required[Literal['operator_instructions_applied']]


class AgentEventRequestReasoningEffortResolved(TypedDict, total=False):
    """One provider request was sent with the session's provider-neutral
    `reasoning_effort` level: the level the request named, the level
    sent, the model, the route and the provider fields it was written
    to. Published once for each request that was handed to the provider
    (a turn's request, an extraction request, a compaction summary
    request, a controller request, a model-fallback attempt), after the
    request settled; a request refused before it was sent reports
    nothing. Requests of a session that sets no level report nothing.
    The event states what was sent, never what was planned: a request
    that is prepared again (after a route change, say) reports the
    resolution of the preparation that was sent.

    Appended after every released variant: declaration order is the
    implicit discriminant (the xtask `released_enum_ordinals` test).
    """
    fallback_attempt: NotRequired[Optional[int]]
    resolution: Required[ReasoningEffortResolution]
    turn_number: NotRequired[Optional[int]]
    type: Required[Literal['request_reasoning_effort_resolved']]


# Events emitted during agent execution
#
# These events form the streaming API for consumers.
AgentEvent = AgentEventRunStarted | AgentEventRunCompleted | AgentEventExtractionSucceeded | AgentEventExtractionFailed | AgentEventRunFailed | AgentEventHookStarted | AgentEventHookCompleted | AgentEventHookFailed | AgentEventHookDenied | AgentEventTurnStarted | AgentEventReasoningDelta | AgentEventReasoningComplete | AgentEventTextDelta | AgentEventTextComplete | AgentEventServerToolContent | AgentEventAssistantImageAppended | AgentEventToolCallRequested | AgentEventToolResultReceived | AgentEventTurnCompleted | AgentEventToolExecutionStarted | AgentEventToolExecutionCompleted | AgentEventToolExecutionTimedOut | AgentEventCompactionStarted | AgentEventCompactionCompleted | AgentEventCompactionFailed | AgentEventBudgetWarning | AgentEventRetrying | AgentEventSkillsResolved | AgentEventSkillResolutionFailed | AgentEventInteractionComplete | AgentEventInteractionCallbackPending | AgentEventInteractionFailed | AgentEventStreamTruncated | AgentEventToolConfigChanged | AgentEventBackgroundJobCompleted | AgentEventTranscriptRewriteCommitted | AgentEventTranscriptRewriteAuditReceiptCommitted | AgentEventProviderCacheBreakpointsDiscarded | AgentEventPeerContentIngested | AgentEventTurnUsageAccountingUnmeasured | AgentEventTurnUsageAccountingIdentityDisputed | AgentEventModelFallbackSkipped | AgentEventModelFallbackStaged | AgentEventModelFallbackCommitted | AgentEventModelFallbackTargetFailed | AgentEventBoundaryAppendApplied | AgentEventBoundaryAppendsDiscarded | AgentEventLiveChannelClosed | AgentEventOperationObservationFailed | AgentEventHookLaunchRefused | AgentEventRequestReasoningLowered | AgentEventRunResumed | AgentEventToolResultsBoundedForRequest | AgentEventRequestedCompactionSkipped | AgentEventOperatorInstructionsApplied | AgentEventRequestReasoningEffortResolved


class StreamScopeFramePrimary(TypedDict, total=False):
    """Top-level primary session scope.
    """
    scope: Required[Literal['primary']]
    session_id: Required[str]


class StreamScopeFrameMobMember(TypedDict, total=False):
    """Mob member scope for flow dispatch turns.
    """
    agent_identity: Required[str]
    flow_run_id: Required[str]
    scope: Required[Literal['mob_member']]


# Scope attribution frame for multi-agent streaming.
StreamScopeFrame = StreamScopeFramePrimary | StreamScopeFrameMobMember
