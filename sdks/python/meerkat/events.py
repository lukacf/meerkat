"""Typed event hierarchy for the Meerkat streaming API.

Every event emitted by the agent loop is represented as a frozen dataclass,
enabling ``match``/``case`` pattern matching (Python 3.10+) and IDE
autocompletion on event fields.

Missing semantic fields remain absent so partially delivered streaming payloads
do not become authoritative SDK state.
Malformed known wire payloads are preserved as ``UnknownEvent`` instances with
``type="malformed_event"`` instead of being coerced into typed semantic events
with fabricated defaults.

Example::

    async for event in session.stream("Explain monads"):
        match event:
            case TextDelta(delta=chunk):
                print(chunk, end="", flush=True)
            case ToolCallRequested(name=name):
                print(f"\\nCalling tool: {name}")
            case TurnCompleted(usage=u):
                # `u` is None when the provider sent no accounting for the turn.
                print(f"\\nTokens: {u.input_tokens} in / {u.output_tokens} out" if u
                      else "\\nTokens: unmeasured")
            case _:
                pass
"""

from __future__ import annotations

from dataclasses import dataclass, field
from typing import TYPE_CHECKING, Any, Literal, TypeAlias, TypedDict, cast
from uuid import UUID

from .errors import MeerkatError
from .reasoning_effort import (
    ReasoningEffortRefusal,
    ReasoningEffortResolution,
    parse_reasoning_effort_refusal,
    parse_reasoning_effort_resolution,
)
from .generated.event_inventory import KNOWN_AGENT_EVENT_TYPES
from .generated.event_types import (
    ConfinementRefusal,
    HookFailureReason as NativeHookFailureReason,
    LiveChannelId,
    LiveContextObservationId,
    ObjectiveId,
    RealtimeMessageOrigin,
    RunId,
    RunInput,
    TranscriptMessageIdentity,
)

if TYPE_CHECKING:
    from .types import SkillKey

ContentBlock = dict[str, Any]
ContentInput = str | list[ContentBlock]
BackgroundJobTerminalStatus = Literal[
    "completed",
    "failed",
    "aborted",
    "cancelled",
    "retired",
    "terminated",
]
HookId = str
AgentErrorClass = str


# ---------------------------------------------------------------------------
# Shared value types (also re-exported from types.py)
# ---------------------------------------------------------------------------

@dataclass(frozen=True, slots=True)
class ProviderTokenAccounting:
    """Provider-authored attribution and normalized input total for one call.

    ``provider`` and ``model`` name the resolved model the request was actually
    lowered to, so one ``turn_completed`` event attributes its own cost without
    a join against session metadata.

    ``presented_tokens`` is the provider-normalized input presented to the
    model for that one call. It is the value to sum across turns;
    ``Usage.input_tokens`` is not (see :class:`Usage`).
    """

    provider: str
    model: str
    presented_tokens: int
    convention: str
    aggregation: str


@dataclass(frozen=True, slots=True)
class Usage:
    """Token usage.

    The same shape carries two different denominators:

    * Per-call (``turn_completed.usage``): raw provider counters for one
      request, plus ``accounting``. For Anthropic ``input_tokens`` is the
      *uncached* input only, with cache-write/cache-read input in the separate
      cache fields; the normalized presented input is
      ``accounting.presented_tokens``.
    * Cumulative (``run_completed.usage``, ``RunResult.usage``): a
      *session*-cumulative total whose ``input_tokens`` is already the sum of
      each recorded call's presented tokens, whose cache and reasoning fields
      are normalized sums (``cache_read_tokens <= input_tokens`` and
      ``reasoning_tokens <= output_tokens`` on every provider), and which
      carries no ``accounting`` because a session may span providers and
      models. It is persisted with the session, so on the second
      run of a session it already contains the first run's calls.

    Do not sum the cumulative value with anything - take the latest one - and do
    not sum per-call ``input_tokens`` (that undercounts on cache-heavy Anthropic
    sessions); sum ``accounting.presented_tokens`` instead. Every committed
    agent-loop call publishes a ``turn_completed`` row; extraction requests,
    compaction summaries and turns that fail after the provider answered do
    not, so the rows need not reconcile with the cumulative total. See
    ``docs/reference/usage-accounting.mdx``.
    """

    input_tokens: int = 0
    output_tokens: int = 0
    cache_creation_tokens: int | None = None
    cache_read_tokens: int | None = None
    accounting: ProviderTokenAccounting | None = None
    #: Reasoning (thinking) tokens, a subset of ``output_tokens``. ``None`` when
    #: the provider reports no separate count (Anthropic).
    reasoning_tokens: int | None = None


# ---------------------------------------------------------------------------
# Base event
# ---------------------------------------------------------------------------

@dataclass(frozen=True, slots=True)
class Event:
    """Base class for all agent events.

    Subclasses are frozen dataclasses whose positional ``__match_args__``
    enable clean structural pattern matching.
    """


# ---------------------------------------------------------------------------
# Session lifecycle
# ---------------------------------------------------------------------------

@dataclass(frozen=True, slots=True)
class RunStarted(Event):
    """Agent run has started."""

    session_id: str
    input: RunInput
    identity: TranscriptMessageIdentity | None = None
    # How the session's reasoning effort level resolves against its
    # route at the start of the run. ``None`` when the session has none.
    reasoning_effort: ReasoningEffortResolution | None = None


@dataclass(frozen=True, slots=True)
class RunCompleted(Event):
    """Agent run completed successfully."""

    session_id: str = ""
    result: str = ""
    usage: Usage = field(default_factory=Usage)
    terminal_cause_kind: TurnTerminalCauseKind | None = None
    structured_output: Any = None
    extraction_required: bool = False
    identity: TranscriptMessageIdentity | None = None
    # The committed assistant message whose text ``result`` repeats (possibly
    # one from an earlier run). ``None`` when no such message carries an id.
    assistant_message_id: str | None = None


@dataclass(frozen=True, slots=True)
class ExtractionSucceeded(Event):
    """Structured-output extraction succeeded after a completed main run."""

    session_id: str = ""
    structured_output: Any = None
    schema_warnings: list[Any] | None = None


@dataclass(frozen=True, slots=True)
class ExtractionFailed(Event):
    """Structured-output extraction failed after a completed main run."""

    session_id: str = ""
    last_output: str = ""
    attempts: int = 0
    reason: str = ""


TurnTerminalOutcome = Literal[
    "none",
    "completed",
    "failed",
    "cancelled",
    "budget_exhausted",
    "time_budget_exceeded",
    "structured_output_validation_failed",
]

TurnTerminalCauseKind = Literal[
    "unknown",
    "hook_denied",
    "hook_failure",
    "llm_failure",
    "tool_failure",
    "structured_output_validation_failed",
    "budget_exhausted",
    "time_budget_exceeded",
    "retry_exhausted",
    "turn_limit_reached",
    "runtime_apply_failure",
    "fatal_failure",
]


@dataclass(frozen=True, slots=True)
class AgentErrorReason:
    """Structured machine-owned reason for an agent failure."""

    reason_type: str = "unknown"
    outcome: str | None = None
    cause_kind: str | None = None
    raw_reason_type: str | None = None
    raw: dict[str, Any] = field(default_factory=dict)
    provider_error_kind: str | None = None
    provider_error_retryability: Literal["retryable", "non_retryable"] | None = None
    provider_error: Any = None
    # ``content_filtered``: the refusing stop, and the provider's own account
    # of it (tagged by ``provider``; ``None`` when it sent none).
    stop: Literal["refusal", "content_filter"] | None = None
    detail: dict[str, Any] | None = None
    # ``reasoning_effort_refused``: the typed refusal of the session's
    # reasoning effort level, raised before a provider request.
    reasoning_effort_refusal: ReasoningEffortRefusal | None = None

    def __getitem__(self, key: str) -> Any:
        if key == "reason_type":
            return self.reason_type
        if key == "outcome":
            return self.outcome
        if key == "cause_kind":
            return self.cause_kind
        if key == "raw_reason_type":
            return self.raw_reason_type
        if key == "raw":
            return self.raw
        return self.raw[key]

    def __contains__(self, key: object) -> bool:
        return key in {
            "reason_type",
            "outcome",
            "cause_kind",
            "raw_reason_type",
            "raw",
        } or key in self.raw


@dataclass(frozen=True, slots=True)
class AgentErrorReport:
    """Structured agent failure report carried by run_failed events."""

    class_: str = ""
    message: str = ""
    reason: AgentErrorReason | None = None

    def __getitem__(self, key: str) -> Any:
        if key == "class":
            return self.class_
        if key == "message":
            return self.message
        if key == "reason":
            return self.reason
        raise KeyError(key)

    def __contains__(self, key: object) -> bool:
        return key in {"class", "message", "reason"}


@dataclass(frozen=True, slots=True)
class RunFailed(Event):
    """Agent run failed."""

    session_id: str = ""
    error_class: str = ""
    error: str = ""
    terminal_cause_kind: TurnTerminalCauseKind | None = None
    error_report: AgentErrorReport | None = None
    identity: TranscriptMessageIdentity | None = None


# ---------------------------------------------------------------------------
# Turn / LLM
# ---------------------------------------------------------------------------

@dataclass(frozen=True, slots=True)
class TurnStarted(Event):
    """A new LLM turn has begun.

    ``assistant_message_id`` is assigned here, before any delta, and equals the
    ``assistant_message_id`` of the ``block_assistant`` history row this turn
    commits, if it commits one. Join live rows to history by this id, never by
    text or rank. A repeated ``turn_started`` for an id that is still open (a
    re-poll after compaction) restarts that message's live buffer. ``None`` on
    events written before 0.8.45.

    The message is committed exactly when a history row carries the id. The
    matching ``turn_completed`` is only a live "turn finished" signal: it can
    arrive before boundary work, run-completed hooks and persistence that can
    still fail the run, and it is absent when a run fails after the row was
    pushed. When the run ends, reconcile every id against history.
    """

    turn_number: int = 0
    assistant_message_id: str | None = None


@dataclass(frozen=True, slots=True)
class TextDelta(Event):
    """An incremental text chunk from the LLM.

    ``assistant_message_id`` names the assistant message the chunk belongs to;
    ``None`` on output that is not a transcript assistant message.
    """

    delta: str = ""
    assistant_message_id: str | None = None


@dataclass(frozen=True, slots=True)
class TextComplete(Event):
    """Full assistant text for the current turn.

    ``assistant_message_id`` names the assistant message the text belongs to;
    ``None`` on output that is not a transcript assistant message and on
    realtime materializer commits, whose row carries no id and pairs through
    ``SessionMessage.realtime_origin["provider_item_ids"]``.
    """

    content: str = ""
    assistant_message_id: str | None = None


@dataclass(frozen=True, slots=True)
class ToolCallRequested(Event):
    """The LLM wants to invoke a tool."""

    id: str = ""
    name: str = ""
    args: Any = None


@dataclass(frozen=True, slots=True)
class ToolResultReceived(Event):
    """A tool result was fed back to the LLM.

    The only event that carries the result body (``content``).
    :class:`ToolExecutionCompleted` for the same ``id`` carries the
    execution facts.
    """

    id: str = ""
    name: str = ""
    content: list[ContentBlock] = field(default_factory=list)
    is_error: bool | None = None


@dataclass(frozen=True, slots=True)
class TurnCompleted(Event):
    """An LLM turn finished.

    A live "turn finished" signal, not the commit: only a history row that
    carries ``assistant_message_id`` is the commit (see ``TurnStarted``).
    ``assistant_message_id`` is ``None`` when the turn pushed no row, and on
    realtime materializer turns, which DO commit a row: that row carries no
    ``assistant_message_id`` and pairs with the live transport's realtime
    observations through ``SessionMessage.realtime_origin["provider_item_ids"]``.
    ``None`` therefore does not mean no row was committed.

    ``usage`` is ``None`` when the provider stream carried no normalized token
    accounting for the turn. That is an honest absence, not a zero: the turn
    completed, and no token counter advanced for it. The paired ``turn_usage_accounting_unmeasured`` event
    names which provider and model went unaccounted. Skip an absent row when
    aggregating; never fold it in as zero.
    """

    stop_reason: str | None = None
    usage: Usage | None = None
    assistant_message_id: str | None = None


# ---------------------------------------------------------------------------
# Tool execution
# ---------------------------------------------------------------------------

@dataclass(frozen=True, slots=True)
class ToolExecutionStarted(Event):
    """A tool began executing."""

    id: str = ""
    name: str = ""


@dataclass(frozen=True, slots=True)
class ToolExecutionCompleted(Event):
    """A tool finished executing: whether it failed, and how long it took.

    It carries no result body. The body is on :class:`ToolResultReceived`
    for the same ``id``. An event from an older server that still carries
    ``content`` parses, and the field is ignored.
    """

    id: str = ""
    name: str = ""
    is_error: bool | None = None
    duration_ms: int | None = None


@dataclass(frozen=True, slots=True)
class ToolExecutionTimedOut(Event):
    """A tool execution exceeded its timeout."""

    id: str = ""
    name: str = ""
    timeout_ms: int = 0


# ---------------------------------------------------------------------------
# Compaction
# ---------------------------------------------------------------------------

@dataclass(frozen=True, slots=True)
class CompactionStarted(Event):
    """Context compaction has begun."""

    input_tokens: int = 0
    estimated_history_tokens: int = 0
    message_count: int = 0


@dataclass(frozen=True, slots=True)
class SummarizationSourceBound:
    """How much of the history a compaction summary's source carried.

    ``kind`` is ``whole``, ``trimmed`` (with ``through``: ``tool_results``,
    ``context`` or ``user_requests``) or ``requests_only`` (the newest ``kept``
    of ``of`` user requests). A kind this SDK version does not know is
    ``unknown``, with the wire object in ``raw``.
    """

    kind: str = "unknown"
    through: str | None = None
    kept: int | None = None
    of: int | None = None
    raw_kind: str | None = None
    raw: dict[str, Any] = field(default_factory=dict)


@dataclass(frozen=True, slots=True)
class CompactionSummarySource:
    """Who wrote a compaction summary.

    ``kind`` is ``provider_call`` (with ``source_bound``), ``host_curator`` or
    ``mechanical_fallback``. A kind this SDK version does not know is
    ``unknown``, with the wire object in ``raw``.
    """

    kind: str = "unknown"
    source_bound: SummarizationSourceBound | None = None
    raw_kind: str | None = None
    raw: dict[str, Any] = field(default_factory=dict)


@dataclass(frozen=True, slots=True)
class CompactionCompleted(Event):
    """Context compaction finished."""

    summary_tokens: int = 0
    messages_before: int = 0
    messages_after: int = 0
    # None only for a completion recorded before the source was reported.
    summary_source: CompactionSummarySource | None = None
    # Estimated history tokens the rewrite left, in the unit of
    # CompactionStarted.estimated_history_tokens. None for a completion
    # recorded before it was reported, or when the history was not measured.
    estimated_history_tokens_after: int | None = None


@dataclass(frozen=True, slots=True)
class CompactionFailed(Event):
    """Context compaction failed."""

    # Typed failure reason object ({"kind": ..., ...}); mirrors the Rust
    # CompactionFailureReason tagged enum (was a bare `error` string).
    reason: dict[str, Any] = field(default_factory=dict)


# ---------------------------------------------------------------------------
# Budget
# ---------------------------------------------------------------------------

@dataclass(frozen=True, slots=True)
class BudgetWarning(Event):
    """A budget threshold has been crossed."""

    budget_type: str = ""
    used: int = 0
    limit: int = 0
    percent: float = 0.0


# ---------------------------------------------------------------------------
# Retry
# ---------------------------------------------------------------------------

@dataclass(frozen=True, slots=True)
class Retrying(Event):
    """An LLM request is being retried after a transient failure.

    The wire carries one typed ``retry`` schedule; ``attempt`` (``plan.attempt``),
    ``max_attempts`` (``plan.max_retries``), ``error`` (``failure.message``) and
    ``delay_ms`` (``plan.selected_delay_ms``) are projections of it. Retries
    reuse ``assistant_message_id``, so discard the live buffer held for that id
    and render the retry's deltas in its place.
    """

    attempt: int = 0
    max_attempts: int = 0
    error: str = ""
    delay_ms: int = 0
    retry: dict[str, Any] | None = None
    assistant_message_id: str | None = None


# ---------------------------------------------------------------------------
# Hooks
# ---------------------------------------------------------------------------

@dataclass(frozen=True, slots=True)
class HookStarted(Event):
    """A hook invocation started."""

    hook_id: HookId = ""
    point: str = ""


@dataclass(frozen=True, slots=True)
class HookCompleted(Event):
    """A hook invocation completed."""

    hook_id: HookId = ""
    point: str = ""
    duration_ms: int = 0


class UnknownHookFailureReason(TypedDict):
    """SDK wrapper retaining an unrecognized native cause's exact wire object."""

    reason_code: Literal["unknown"]
    raw_reason_code: str
    raw: dict[str, Any]


HookFailureReason: TypeAlias = NativeHookFailureReason | UnknownHookFailureReason


@dataclass(frozen=True, slots=True)
class HookFailed(Event):
    """A hook invocation failed; error is the display projection of reason."""

    hook_id: HookId = ""
    point: str = ""
    error: str = ""
    reason: HookFailureReason | None = None


@dataclass(frozen=True, slots=True)
class HookDenied(Event):
    """A hook denied the current operation."""

    hook_id: HookId = ""
    point: str = ""
    reason_code: str = ""
    message: str = ""
    payload: Any = None


# ---------------------------------------------------------------------------
# Skills
# ---------------------------------------------------------------------------

@dataclass(frozen=True, slots=True)
class SkillsResolved(Event):
    """Skills were resolved for this turn."""

    skills: list[SkillKey] = field(default_factory=list)
    injection_bytes: int = 0


@dataclass(frozen=True, slots=True)
class SkillResolutionFailureReason:
    """Structured reason a skill reference could not be resolved."""

    reason_type: str | None = None
    key: SkillKey | None = None
    capability: str | None = None
    message: str = ""
    source_uuid: str = ""
    skill_name: str = ""
    existing_fingerprint: str = ""
    new_fingerprint: str = ""
    fingerprint: str = ""
    existing_source_uuid: str = ""
    mutated_source_uuid: str = ""
    event_id: str = ""
    event_kind: str = ""
    from_source_uuid: str = ""
    from_skill_name: str = ""
    to_source_uuid: str = ""
    to_skill_name: str = ""
    alias: str = ""
    requested: list[SkillKey] = field(default_factory=list)
    raw_reason_type: str | None = None


@dataclass(frozen=True, slots=True)
class SkillResolutionFailed(Event):
    """A skill reference could not be resolved."""

    skill_key: SkillKey | None = None
    reason: SkillResolutionFailureReason | None = None


# ---------------------------------------------------------------------------
# Interaction (comms)
# ---------------------------------------------------------------------------

@dataclass(frozen=True, slots=True)
class InteractionComplete(Event):
    """An interaction completed successfully."""

    interaction_id: str = ""
    result: str = ""
    structured_output: Any = None


@dataclass(frozen=True, slots=True)
class InteractionFailureReason:
    """Typed reason carried by an ``interaction_failed`` wire event."""

    kind: str = "unknown"
    last_output: str = ""
    attempts: int = 0
    reason: str = ""
    detail: str = ""
    raw_kind: str | None = None
    raw: dict[str, Any] = field(default_factory=dict)


@dataclass(frozen=True, slots=True)
class InteractionFailed(Event):
    """An interaction failed."""

    interaction_id: str = ""
    reason: InteractionFailureReason = field(default_factory=InteractionFailureReason)


# ---------------------------------------------------------------------------
# Stream management
# ---------------------------------------------------------------------------

@dataclass(frozen=True, slots=True)
class StreamTruncationReason:
    """Typed reason carried by a ``stream_truncated`` wire event."""

    kind: str = "unknown"
    dropped: int | None = None
    watermark: int | None = None
    durable_seq: int | None = None
    encoded_bytes: int | None = None
    max_bytes: int | None = None
    raw_kind: str | None = None
    raw: dict[str, Any] = field(default_factory=dict)


@dataclass(frozen=True, slots=True)
class RequestReasoningEffortResolved(Event):
    """One provider request carried the session's reasoning effort level.

    Emitted once per provider request that carries the level (turn
    requests, structured-output extraction, compaction summaries,
    model fallback attempts). ``resolution`` says what was sent: the
    level, the provider and model, the route and the provider fields
    written. Advisory: values this SDK does not know are kept as sent.
    """

    resolution: ReasoningEffortResolution | None = None
    turn_number: int | None = None
    fallback_attempt: int | None = None


@dataclass(frozen=True, slots=True)
class StreamTruncated(Event):
    """The event stream was truncated."""

    reason: StreamTruncationReason = field(default_factory=StreamTruncationReason)


@dataclass(frozen=True, slots=True)
class BoundaryAppliedToolConfigChangeStatus:
    """Structured status for a tool-scope boundary apply."""

    kind: Literal["boundary_applied"] = "boundary_applied"
    base_changed: bool = False
    visible_changed: bool = False
    revision: int = 0


@dataclass(frozen=True, slots=True)
class DeferredCatalogDeltaToolConfigChangeStatus:
    """Structured status for a deferred-catalog boundary delta."""

    kind: Literal["deferred_catalog_delta"] = "deferred_catalog_delta"
    added_hidden_count: int = 0
    removed_hidden_count: int = 0
    pending_source_count: int = 0


@dataclass(frozen=True, slots=True)
class WarningFailedClosedToolConfigChangeStatus:
    """Structured status for fail-closed tool-scope warnings."""

    kind: Literal["warning_failed_closed"] = "warning_failed_closed"
    error: str = ""


@dataclass(frozen=True, slots=True)
class ExternalToolDeltaToolConfigChangeStatus:
    """External-tool lifecycle status with an optional native refusal observation."""

    kind: Literal["external_tool_delta"] = "external_tool_delta"
    phase: Literal["pending", "applied", "draining", "forced", "failed"] = "pending"
    detail: str | None = None
    confinement_refusal: ConfinementRefusal | None = None


ToolConfigChangeStatus = (
    BoundaryAppliedToolConfigChangeStatus
    | DeferredCatalogDeltaToolConfigChangeStatus
    | WarningFailedClosedToolConfigChangeStatus
    | ExternalToolDeltaToolConfigChangeStatus
)


@dataclass(frozen=True, slots=True)
class ToolConfigChangedPayload:
    """Payload for tool configuration change notifications.

    ``settled`` says whether the change is a settled lifecycle fact rather than
    a pending or draining step. It is derived from ``status_info`` the way
    rkat-rpc derives it, so payloads stored by 0.9.3 and earlier read
    correctly. It says nothing about configuration: whether a change was
    written there is the ``persisted`` of the ``mcp_add`` / ``mcp_remove``
    response.
    """

    operation: str | None = None
    target: str | None = None
    status_info: ToolConfigChangeStatus | None = None
    settled: bool | None = None
    applied_at_turn: int | None = None


@dataclass(frozen=True, slots=True)
class ToolConfigChanged(Event):
    """Live tool configuration changed for this session."""

    payload: ToolConfigChangedPayload = field(default_factory=ToolConfigChangedPayload)


@dataclass(frozen=True, slots=True)
class BackgroundJobCompleted(Event):
    """A background shell job reached a typed terminal state."""

    job_id: str
    display_name: str
    terminal_status: BackgroundJobTerminalStatus
    detail: str


@dataclass(frozen=True, slots=True)
class LiveChannelClosed(Event):
    """One of the session's live channels closed (every committed close).

    `reason` names why: `client_requested`, `client_disconnected`,
    `provider_closed`, `error`, `media_fault` (the first assistant output had a
    transcript but no audible audio), `replaced` (a recovery reopened the
    session on a fresh channel) or `open_abandoned`.
    `reopen_recommended` is true only for a media fault whose session may
    still reopen with its retained context.
    """

    session_id: str
    channel_id: str
    reason: str
    reopen_recommended: bool = False


@dataclass(frozen=True, slots=True)
class TranscriptRewriteCommitted(Event):
    """A same-session transcript rewrite was durably committed."""

    session_id: str
    record: dict[str, Any]


# ---------------------------------------------------------------------------
# Scoped streaming attribution
# ---------------------------------------------------------------------------

@dataclass(frozen=True, slots=True)
class ScopedEvent(Event):
    """A scoped wrapper around a base agent event."""

    scope_id: str = ""
    scope_path: list[dict[str, Any]] = field(default_factory=list)
    event: Event = field(default_factory=Event)


# ---------------------------------------------------------------------------
# Unknown / forward-compat
# ---------------------------------------------------------------------------

@dataclass(frozen=True, slots=True)
class UnknownEvent(Event):
    """An event type not recognised by this SDK version.

    The ``type`` field contains the wire discriminator and ``data`` holds
    the raw dict so callers can still inspect it.
    """

    type: str = ""
    data: dict[str, Any] = field(default_factory=dict)


# ---------------------------------------------------------------------------
# Model fallback
# ---------------------------------------------------------------------------

#: Why a model-fallback target can be skipped. A server newer than this SDK
#: may send a reason that is not listed here; it is delivered as its wire
#: string.
MODEL_FALLBACK_SKIP_REASONS: frozenset[str] = frozenset({
    "provider_boundary",
    "auth_unavailable",
    "context_fit",
    "context_unknown",
    "output_budget",
    "tool_parity",
    "modality_parity",
    "request_unsupported",
    "admission_unavailable",
    "tool_choice_unsupported",
    "reasoning_effort_unsupported",
})


@dataclass(frozen=True, slots=True)
class ModelFallbackModel:
    """A model that a model-fallback event names."""

    provider: str = ""
    model: str = ""


@dataclass(frozen=True, slots=True, eq=False)
class ModelFallbackEvent(UnknownEvent):
    """Base of the typed model-fallback events.

    Each one is an :class:`UnknownEvent`: its ``type`` and ``data`` are what
    the plain ``UnknownEvent`` carried before these classes existed, and it
    compares equal to that plain event. Code written against ``UnknownEvent``
    reads a model-fallback event unchanged.

    ``attempt`` is the one-based failed attempt the fallback belongs to,
    where the event carries a retry schedule.
    """

    attempt: int | None = None

    def __eq__(self, other: object) -> bool:
        if isinstance(other, UnknownEvent):
            return self.type == other.type and self.data == other.data
        return NotImplemented

    __hash__ = UnknownEvent.__hash__


@dataclass(frozen=True, slots=True, eq=False)
class ModelFallbackStaged(ModelFallbackEvent):
    """A fallback target was selected for the retry of a failed request.

    The run then either goes on with ``target``
    (:class:`ModelFallbackCommitted`) or does not use it
    (:class:`ModelFallbackSkipped`).
    """

    previous: ModelFallbackModel = field(default_factory=ModelFallbackModel)
    target: ModelFallbackModel = field(default_factory=ModelFallbackModel)


@dataclass(frozen=True, slots=True, eq=False)
class ModelFallbackSkipped(ModelFallbackEvent):
    """A fallback target was not used.

    ``target`` is the model and ``reason`` says why: one of
    :data:`MODEL_FALLBACK_SKIP_REASONS`, or the wire string of a reason this
    SDK version does not list. ``context`` is the context budget fact of a
    skip that is about the context window.
    """

    target: ModelFallbackModel = field(default_factory=ModelFallbackModel)
    reason: str = ""
    context: dict[str, Any] | None = None


@dataclass(frozen=True, slots=True, eq=False)
class ModelFallbackCommitted(ModelFallbackEvent):
    """The run goes on with ``target`` in place of ``previous``."""

    previous: ModelFallbackModel = field(default_factory=ModelFallbackModel)
    target: ModelFallbackModel = field(default_factory=ModelFallbackModel)


@dataclass(frozen=True, slots=True, eq=False)
class ModelFallbackTargetFailed(ModelFallbackEvent):
    """A request failed on a fallback target the session had moved to.

    ``error`` is the failure's message and ``error_report`` its typed report.
    The event carries no retry schedule, so ``attempt`` is ``None``.
    """

    previous: ModelFallbackModel = field(default_factory=ModelFallbackModel)
    target: ModelFallbackModel = field(default_factory=ModelFallbackModel)
    error: str = ""
    error_report: AgentErrorReport | None = None


# ---------------------------------------------------------------------------
# Wire → typed parser
# ---------------------------------------------------------------------------

_USAGE_DEFAULTS = Usage()

_STOP_REASONS = frozenset({
    "end_turn",
    "tool_use",
    "max_tokens",
    "stop_sequence",
    "content_filter",
    "cancelled",
    "refusal",
    "pause_turn",
    "context_window_exceeded",
})

_TOOL_CONFIG_OPERATIONS = frozenset({"add", "remove", "reload"})
_LIVE_CHANNEL_CLOSE_REASONS = frozenset({
    "client_requested",
    "client_disconnected",
    "provider_closed",
    "error",
    "media_fault",
    "replaced",
    "open_abandoned",
})

_BACKGROUND_JOB_TERMINAL_STATUSES = frozenset({
    "completed",
    "failed",
    "aborted",
    "cancelled",
    "retired",
    "terminated",
})

_EVENT_MAP: dict[str, type[Event]] = {
    "run_started": RunStarted,
    "run_completed": RunCompleted,
    "extraction_succeeded": ExtractionSucceeded,
    "extraction_failed": ExtractionFailed,
    "run_failed": RunFailed,
    "turn_started": TurnStarted,
    "text_delta": TextDelta,
    "text_complete": TextComplete,
    "tool_call_requested": ToolCallRequested,
    "tool_result_received": ToolResultReceived,
    "turn_completed": TurnCompleted,
    "tool_execution_started": ToolExecutionStarted,
    "tool_execution_completed": ToolExecutionCompleted,
    "tool_execution_timed_out": ToolExecutionTimedOut,
    "compaction_started": CompactionStarted,
    "compaction_completed": CompactionCompleted,
    "compaction_failed": CompactionFailed,
    "budget_warning": BudgetWarning,
    "retrying": Retrying,
    "hook_started": HookStarted,
    "hook_completed": HookCompleted,
    "hook_failed": HookFailed,
    "hook_denied": HookDenied,
    "skills_resolved": SkillsResolved,
    "skill_resolution_failed": SkillResolutionFailed,
    "interaction_complete": InteractionComplete,
    "interaction_failed": InteractionFailed,
    "stream_truncated": StreamTruncated,
    "tool_config_changed": ToolConfigChanged,
    "background_job_completed": BackgroundJobCompleted,
    "live_channel_closed": LiveChannelClosed,
    "transcript_rewrite_committed": TranscriptRewriteCommitted,
    "request_reasoning_effort_resolved": RequestReasoningEffortResolved,
}


def _malformed(raw: dict[str, Any], _error: str) -> UnknownEvent:
    return UnknownEvent(type="malformed_event", data=raw)


def _is_number(value: Any) -> bool:
    return isinstance(value, (int, float)) and not isinstance(value, bool)


def _parse_accounting(raw: Any) -> ProviderTokenAccounting | None:
    """Parse per-call model attribution.

    Absent on cumulative usage and on rows written before 0.8.22, so ``None``
    is a legitimate answer; a present-but-malformed object is rejected.
    """
    if raw is None:
        return None
    if not isinstance(raw, dict):
        raise ValueError("usage.accounting must be object")
    for field_name in ("provider", "model", "convention", "aggregation"):
        if not isinstance(raw.get(field_name), str):
            raise ValueError(f"usage.accounting.{field_name} must be string")
    if not _is_number(raw.get("presented_tokens")):
        raise ValueError("usage.accounting.presented_tokens must be number")
    return ProviderTokenAccounting(
        provider=raw["provider"],
        model=raw["model"],
        presented_tokens=raw["presented_tokens"],
        convention=raw["convention"],
        aggregation=raw["aggregation"],
    )


def _parse_usage(raw: dict[str, Any] | None) -> Usage:
    if not isinstance(raw, dict):
        raise ValueError("missing usage")
    if not _is_number(raw.get("input_tokens")):
        raise ValueError("usage.input_tokens must be number")
    if not _is_number(raw.get("output_tokens")):
        raise ValueError("usage.output_tokens must be number")
    if raw.get("cache_creation_tokens") is not None and not _is_number(raw.get("cache_creation_tokens")):
        raise ValueError("usage.cache_creation_tokens must be number")
    if raw.get("cache_read_tokens") is not None and not _is_number(raw.get("cache_read_tokens")):
        raise ValueError("usage.cache_read_tokens must be number")
    if raw.get("reasoning_tokens") is not None and not _is_number(raw.get("reasoning_tokens")):
        raise ValueError("usage.reasoning_tokens must be number")
    return Usage(
        input_tokens=raw["input_tokens"],
        output_tokens=raw["output_tokens"],
        cache_creation_tokens=raw.get("cache_creation_tokens"),
        cache_read_tokens=raw.get("cache_read_tokens"),
        accounting=_parse_accounting(raw.get("accounting")),
        reasoning_tokens=raw.get("reasoning_tokens"),
    )


def _parse_agent_error_reason(raw: Any) -> AgentErrorReason | None:
    if raw is None:
        return None
    if not isinstance(raw, dict):
        raise ValueError("error_report.reason must be object")

    reason_type = raw.get("reason_type", raw.get("reasonType"))
    if not isinstance(reason_type, str):
        raise ValueError("error_report.reason.reason_type must be string")

    if reason_type == "turn_terminal_cause":
        outcome = raw.get("outcome")
        cause_kind = raw.get("cause_kind", raw.get("causeKind"))
        if (
            isinstance(outcome, str)
            and isinstance(cause_kind, str)
            and outcome in _TURN_TERMINAL_OUTCOMES
            and cause_kind in _TURN_TERMINAL_CAUSE_KINDS
        ):
            return AgentErrorReason(
                reason_type=reason_type,
                outcome=outcome,
                cause_kind=cause_kind,
            )
        return None

    if reason_type == "llm_provider_error":
        provider_error_kind = raw.get("provider_error_kind")
        retryability = raw.get("provider_error_retryability")
        if not isinstance(provider_error_kind, str):
            raise ValueError("error_report.reason.provider_error_kind must be string")
        if retryability not in ("retryable", "non_retryable"):
            raise ValueError("error_report.reason.provider_error_retryability is invalid")
        if "provider_error" not in raw:
            raise ValueError("error_report.reason.provider_error is required")
        return AgentErrorReason(
            reason_type=reason_type,
            raw=dict(raw),
            provider_error_kind=provider_error_kind,
            provider_error_retryability=retryability,
            provider_error=raw["provider_error"],
        )

    if reason_type == "content_filtered":
        stop = raw.get("stop")
        if stop not in ("refusal", "content_filter"):
            return AgentErrorReason(
                reason_type="unknown",
                raw_reason_type=reason_type,
                raw=dict(raw),
            )
        detail = raw.get("detail")
        # Provider evidence never fails the report: a detail that is not a
        # provider-tagged object reads as absent, as Core decodes it.
        if not (isinstance(detail, dict) and isinstance(detail.get("provider"), str)):
            detail = None
        return AgentErrorReason(
            reason_type=reason_type,
            raw=dict(raw),
            stop=stop,
            detail=dict(detail) if detail is not None else None,
        )

    if reason_type == "reasoning_effort_refused":
        refusal = parse_reasoning_effort_refusal(raw.get("refusal"))
        if refusal is None:
            # A refusal this SDK cannot read (a reason from a newer
            # server) is never read as another one: the raw data stays.
            return AgentErrorReason(
                reason_type="unknown",
                raw_reason_type=reason_type,
                raw=dict(raw),
            )
        return AgentErrorReason(
            reason_type=reason_type,
            raw=dict(raw),
            reasoning_effort_refusal=refusal,
        )

    if reason_type not in {
        "hook_denied",
        "hook_timeout",
        "hook_execution_failed",
    }:
        return AgentErrorReason(
            reason_type="unknown",
            raw_reason_type=reason_type,
            raw=dict(raw),
        )

    reason = {
        key: value
        for key, value in raw.items()
        if key not in {"hook_id", "hook_id_string"}
    }
    reason["reason_type"] = reason_type

    if reason_type == "hook_denied":
        point = raw.get("point")
        reason_code = raw.get("reason_code")
        if not isinstance(point, str):
            raise ValueError("error_report.reason.point must be string")
        if not isinstance(reason_code, str):
            raise ValueError("error_report.reason.reason_code must be string")
        reason["point"] = point
        reason["reason_code"] = reason_code
        hook_id = raw.get("hook_id")
        if "hook_id" in raw:
            if hook_id is not None and not isinstance(hook_id, str):
                raise ValueError("error_report.reason.hook_id must be string or null")
            reason["hook_id"] = hook_id
    else:
        hook_id = raw.get("hook_id")
        if not isinstance(hook_id, str):
            raise ValueError("error_report.reason.hook_id must be string")
        reason["hook_id"] = hook_id

    if reason_type == "hook_timeout":
        timeout_ms = raw.get("timeout_ms")
        if not _is_number(timeout_ms):
            raise ValueError("error_report.reason.timeout_ms must be number")
        reason["timeout_ms"] = timeout_ms
    if reason_type == "hook_execution_failed":
        reason_text = raw.get("reason")
        if not isinstance(reason_text, str):
            raise ValueError("error_report.reason.reason must be string")
        reason["reason"] = reason_text

    return AgentErrorReason(reason_type=reason_type, raw=reason)


def _parse_agent_error_report(raw: Any) -> AgentErrorReport | None:
    if raw is None:
        return None
    if not isinstance(raw, dict):
        raise ValueError("error_report must be object")

    error_class = raw.get("class")
    message = raw.get("message")
    if not isinstance(error_class, str):
        raise ValueError("error_report.class must be string")
    if not isinstance(message, str):
        raise ValueError("error_report.message must be string")

    reason = None
    if "reason" in raw:
        reason = _parse_agent_error_reason(raw.get("reason"))
    return AgentErrorReport(class_=error_class, message=message, reason=reason)


def _parse_tool_config_change_status(raw: Any) -> ToolConfigChangeStatus | None:
    if not isinstance(raw, dict):
        return None

    kind = str(raw.get("kind", ""))
    if kind == "boundary_applied":
        return BoundaryAppliedToolConfigChangeStatus(
            base_changed=raw.get("base_changed") is True,
            visible_changed=raw.get("visible_changed") is True,
            revision=raw.get("revision", 0) if isinstance(raw.get("revision"), int) else 0,
        )
    if kind == "deferred_catalog_delta":
        return DeferredCatalogDeltaToolConfigChangeStatus(
            added_hidden_count=raw.get("added_hidden_count", 0)
            if isinstance(raw.get("added_hidden_count"), int)
            else 0,
            removed_hidden_count=raw.get("removed_hidden_count", 0)
            if isinstance(raw.get("removed_hidden_count"), int)
            else 0,
            pending_source_count=raw.get("pending_source_count", 0)
            if isinstance(raw.get("pending_source_count"), int)
            else 0,
        )
    if kind == "warning_failed_closed":
        return WarningFailedClosedToolConfigChangeStatus(error=str(raw.get("error", "")))
    if kind == "external_tool_delta":
        phase = str(raw.get("phase", "pending"))
        if phase not in {"pending", "applied", "draining", "forced", "failed"}:
            phase = "pending"
        refusal = None
        if raw.get("confinement_refusal") is not None:
            refusal = _require_str(raw, "confinement_refusal")
            if refusal not in _CONFINEMENT_REFUSAL_MESSAGES:
                raise ValueError("confinement_refusal must be a known native reason")
        return ExternalToolDeltaToolConfigChangeStatus(
            phase=cast(Literal["pending", "applied", "draining", "forced", "failed"], phase),
            detail=str(raw["detail"]) if raw.get("detail") is not None else None,
            confinement_refusal=cast(ConfinementRefusal | None, refusal),
        )
    return None


def _parse_skill_key(raw: Any) -> SkillKey | None:
    if not isinstance(raw, dict):
        return None

    from .types import SkillKey

    source_uuid = raw.get("source_uuid", raw.get("sourceUuid"))
    skill_name = raw.get("skill_name", raw.get("skillName"))
    if not isinstance(source_uuid, str) or source_uuid == "":
        return None
    if not isinstance(skill_name, str) or skill_name == "":
        return None

    return SkillKey(
        source_uuid=source_uuid,
        skill_name=skill_name,
    )


def _parse_skill_key_list(raw: Any) -> list[SkillKey]:
    if not isinstance(raw, list):
        raise ValueError("skills must be SkillKey list")
    skills: list[SkillKey] = []
    for index, item in enumerate(raw):
        skill_key = _parse_skill_key(item)
        if skill_key is None:
            raise ValueError(f"skills[{index}] must be SkillKey")
        skills.append(skill_key)
    return skills


def _parse_optional_str(raw: Any) -> str | None:
    return raw if isinstance(raw, str) else None


def _parse_optional_bool(raw: Any) -> bool | None:
    return raw if isinstance(raw, bool) else None


def _parse_optional_int(raw: Any) -> int | None:
    return raw if isinstance(raw, int) and not isinstance(raw, bool) else None


def _parse_stop_reason(raw: Any) -> str | None:
    return raw if isinstance(raw, str) and raw in _STOP_REASONS else None


def _parse_tool_config_operation(raw: Any) -> str | None:
    return raw if isinstance(raw, str) and raw in _TOOL_CONFIG_OPERATIONS else None


_TURN_TERMINAL_OUTCOMES = {
    "none",
    "completed",
    "failed",
    "cancelled",
    "budget_exhausted",
    "time_budget_exceeded",
    "structured_output_validation_failed",
}

_TURN_TERMINAL_CAUSE_KINDS = {
    "unknown",
    "hook_denied",
    "hook_failure",
    "llm_failure",
    "tool_failure",
    "structured_output_validation_failed",
    "budget_exhausted",
    "time_budget_exceeded",
    "retry_exhausted",
    "turn_limit_reached",
    "runtime_apply_failure",
    "fatal_failure",
}

def _parse_skill_resolution_failure_reason(
    raw: Any,
) -> SkillResolutionFailureReason | None:
    if not isinstance(raw, dict):
        return None

    reason_type = raw.get("reason_type", raw.get("reasonType"))
    if not isinstance(reason_type, str):
        return None
    known_reason_types = {
        "not_found",
        "capability_unavailable",
        "load",
        "parse",
        "source_uuid_collision",
        "source_uuid_mutation_without_lineage",
        "missing_skill_remaps",
        "remap_without_lineage",
        "unknown_skill_alias",
        "remap_cycle",
        "no_skill_engine",
        "unknown",
    }
    normalized_reason_type = reason_type if reason_type in known_reason_types else "unknown"
    key = _parse_skill_key(raw.get("key"))
    if reason_type == "not_found" and key is None:
        return None
    if reason_type == "capability_unavailable":
        capability = raw.get("capability")
        if key is None or not isinstance(capability, str) or capability == "":
            return None
    else:
        capability = raw.get("capability", "")
    requested: list[SkillKey] = []
    if reason_type == "no_skill_engine":
        try:
            requested = _parse_skill_key_list(raw.get("requested"))
        except ValueError:
            return None

    return SkillResolutionFailureReason(
        reason_type=normalized_reason_type,
        key=key,
        requested=requested,
        capability=capability if isinstance(capability, str) else "",
        message=str(raw.get("message", "")),
        source_uuid=str(raw.get("source_uuid", raw.get("sourceUuid", ""))),
        skill_name=str(raw.get("skill_name", raw.get("skillName", ""))),
        existing_fingerprint=str(
            raw.get("existing_fingerprint", raw.get("existingFingerprint", ""))
        ),
        new_fingerprint=str(raw.get("new_fingerprint", raw.get("newFingerprint", ""))),
        fingerprint=str(raw.get("fingerprint", "")),
        existing_source_uuid=str(
            raw.get("existing_source_uuid", raw.get("existingSourceUuid", ""))
        ),
        mutated_source_uuid=str(
            raw.get("mutated_source_uuid", raw.get("mutatedSourceUuid", ""))
        ),
        event_id=str(raw.get("event_id", raw.get("eventId", ""))),
        event_kind=str(raw.get("event_kind", raw.get("eventKind", ""))),
        from_source_uuid=str(raw.get("from_source_uuid", raw.get("fromSourceUuid", ""))),
        from_skill_name=str(raw.get("from_skill_name", raw.get("fromSkillName", ""))),
        to_source_uuid=str(raw.get("to_source_uuid", raw.get("toSourceUuid", ""))),
        to_skill_name=str(raw.get("to_skill_name", raw.get("toSkillName", ""))),
        alias=str(raw.get("alias", "")),
        raw_reason_type=reason_type if reason_type not in known_reason_types else None,
    )


def _require_str(raw: dict[str, Any], field_name: str) -> str:
    value = raw.get(field_name)
    if not isinstance(value, str):
        raise ValueError(f"{field_name} must be string")
    return value


def _require_number(raw: dict[str, Any], field_name: str) -> int | float:
    value = raw.get(field_name)
    if not _is_number(value):
        raise ValueError(f"{field_name} must be number")
    return value


def _require_non_negative_int(raw: dict[str, Any], field_name: str) -> int:
    value = raw.get(field_name)
    if not isinstance(value, int) or isinstance(value, bool) or value < 0:
        raise ValueError(f"{field_name} must be a non-negative integer")
    return value


_CONFINEMENT_REFUSAL_MESSAGES = {
    "invalid_requirement": "invalid execution confinement requirement",
    "invalid_launch": "invalid confined process launch",
    "unsupported_requirement": "required execution confinement is unsupported by this backend",
    "backend_unavailable": "required execution confinement backend is unavailable",
    "preparation_failed": "confined process preparation failed",
    "untrusted_configuration_source": "launch configuration comes from a source the host does not trust",
}


def _parse_hook_failure_reason(raw: Any) -> HookFailureReason:
    if not isinstance(raw, dict):
        raise ValueError("hook reason must be object")
    code = _require_str(raw, "reason_code")
    if code == "timeout":
        _require_non_negative_int(raw, "timeout_ms")
    elif code in {"execution_failed", "config_invalid"}:
        _require_str(raw, "message")
    elif code == "observe_only_violation":
        pass
    elif code == "confinement_refused":
        refusal = _require_str(raw, "refusal")
        if refusal not in _CONFINEMENT_REFUSAL_MESSAGES:
            return {"reason_code": "unknown", "raw_reason_code": code, "raw": raw}
    else:
        return {"reason_code": "unknown", "raw_reason_code": code, "raw": raw}
    return cast(NativeHookFailureReason, raw)


def _hook_failure_message(reason: HookFailureReason) -> str:
    code = reason["reason_code"]
    if code == "timeout":
        return f"hook timed out after {reason['timeout_ms']}ms"
    if code in {"execution_failed", "config_invalid"}:
        return reason["message"]
    if code == "observe_only_violation":
        return "background hooks are observe-only"
    if code == "confinement_refused":
        return _CONFINEMENT_REFUSAL_MESSAGES[reason["refusal"]]
    return "unknown hook failure"


def _require_bool(raw: dict[str, Any], field_name: str) -> bool:
    value = raw.get(field_name)
    if not isinstance(value, bool):
        raise ValueError(f"{field_name} must be boolean")
    return value


def _tool_config_settled_field(payload: dict[str, Any]) -> str:
    """The field that carries a tool config payload's stored lifecycle bit.

    rkat-rpc 0.9.4 and later write ``settled``; 0.9.3 and earlier wrote the
    bit as ``persisted``, and rkat-rpc serves payloads stored then unchanged.
    """
    return "settled" if "settled" in payload else "persisted"


_SETTLED_TOOL_CONFIG_STATUS_KINDS = frozenset(
    {"boundary_applied", "deferred_catalog_delta", "warning_failed_closed"}
)


def _tool_config_settled(payload: dict[str, Any]) -> bool:
    """A tool config payload's lifecycle fact, derived like rkat-rpc derives it.

    Tool-scope, deferred-catalog and failed-closed changes are settled, and an
    external tool delta is settled unless it is pending or draining. Only a
    status this SDK does not know falls back to the stored bit: the
    ``persisted`` that 0.9.3 and earlier stored was ``False`` for tool-scope,
    deferred-catalog and failed-closed changes that had already applied.
    """
    stored = _require_bool(payload, _tool_config_settled_field(payload))
    status = payload.get("status_info")
    if isinstance(status, dict):
        kind = status.get("kind")
        if kind in _SETTLED_TOOL_CONFIG_STATUS_KINDS:
            return True
        if kind == "external_tool_delta":
            phase = status.get("phase")
            if phase in {"applied", "forced", "failed"}:
                return True
            if phase in {"pending", "draining"}:
                return False
    return stored


def _parse_interaction_failure_reason(raw: Any) -> InteractionFailureReason:
    if not isinstance(raw, dict):
        raise ValueError("interaction_failed.reason must be object")
    kind = _require_str(raw, "kind")
    if kind in {"cancelled", "outcome_unknown"}:
        return InteractionFailureReason(kind=kind)
    if kind == "extraction_failed":
        return InteractionFailureReason(
            kind=kind,
            last_output=_require_str(raw, "last_output"),
            attempts=_require_non_negative_int(raw, "attempts"),
            reason=_require_str(raw, "reason"),
        )
    if kind in {"abandoned", "finalization_failed"}:
        return InteractionFailureReason(
            kind=kind,
            detail=_require_str(raw, "detail"),
        )
    return InteractionFailureReason(
        kind="unknown",
        raw_kind=kind,
        raw=dict(raw),
    )


_SUMMARIZATION_TRIM_STAGES = frozenset({"tool_results", "context", "user_requests"})


def _parse_summarization_source_bound(raw: Any) -> SummarizationSourceBound:
    if not isinstance(raw, dict):
        raise ValueError("summary_source.source_bound must be object")
    kind = _require_str(raw, "kind")
    if kind == "whole":
        return SummarizationSourceBound(kind=kind)
    if kind == "trimmed":
        through = _require_str(raw, "through")
        if through in _SUMMARIZATION_TRIM_STAGES:
            return SummarizationSourceBound(kind=kind, through=through)
    elif kind == "requests_only":
        return SummarizationSourceBound(
            kind=kind,
            kept=_require_non_negative_int(raw, "kept"),
            of=_require_non_negative_int(raw, "of"),
        )
    return SummarizationSourceBound(
        kind="unknown",
        raw_kind=kind,
        raw=dict(raw),
    )


def _parse_compaction_summary_source(raw: Any) -> CompactionSummarySource | None:
    if raw is None:
        return None
    if not isinstance(raw, dict):
        raise ValueError("summary_source must be object")
    kind = _require_str(raw, "kind")
    if kind == "provider_call":
        return CompactionSummarySource(
            kind=kind,
            source_bound=_parse_summarization_source_bound(raw.get("source_bound")),
        )
    if kind in {"host_curator", "mechanical_fallback"}:
        return CompactionSummarySource(kind=kind)
    return CompactionSummarySource(
        kind="unknown",
        raw_kind=kind,
        raw=dict(raw),
    )


def _parse_stream_truncation_reason(raw: Any) -> StreamTruncationReason:
    if not isinstance(raw, dict):
        raise ValueError("stream_truncated.reason must be object")
    kind = _require_str(raw, "kind")
    if kind == "channel_full":
        return StreamTruncationReason(kind=kind)
    if kind in {"stream_lagged", "output_audio_degraded"}:
        return StreamTruncationReason(
            kind=kind,
            dropped=_require_non_negative_int(raw, "dropped"),
        )
    if kind == "remote_cursor_overrun":
        return StreamTruncationReason(
            kind=kind,
            watermark=_require_non_negative_int(raw, "watermark"),
        )
    if kind == "oversized_remote_event":
        return StreamTruncationReason(
            kind=kind,
            durable_seq=_require_non_negative_int(raw, "durable_seq"),
            encoded_bytes=_require_non_negative_int(raw, "encoded_bytes"),
            max_bytes=_require_non_negative_int(raw, "max_bytes"),
        )
    return StreamTruncationReason(
        kind="unknown",
        raw_kind=kind,
        raw=dict(raw),
    )


def _parse_content_blocks(raw: Any, legacy_text: Any = None) -> list[ContentBlock]:
    if isinstance(raw, list) and all(isinstance(block, dict) for block in raw):
        return cast(list[ContentBlock], raw)
    if raw is not None:
        raise ValueError("content must be a content block list")
    if isinstance(legacy_text, str) and legacy_text:
        return [{"type": "text", "text": legacy_text}]
    return []


_STRING_FIELDS = {
    "session_id",
    "result",
    "error_class",
    "error",
    "delta",
    "content",
    "id",
    "name",
    "stop_reason",
    "reason",
    "budget_type",
    "hook_id",
    "point",
    "reason_code",
    "message",
    "interaction_id",
}

_NUMBER_FIELDS = {
    "turn_number",
    "duration_ms",
    "timeout_ms",
    "input_tokens",
    "estimated_history_tokens",
    "message_count",
    "summary_tokens",
    "messages_before",
    "messages_after",
    "used",
    "limit",
    "percent",
    "attempt",
    "attempts",
    "max_attempts",
    "delay_ms",
    "injection_bytes",
}

_BOOL_FIELDS = {"is_error", "extraction_required"}


def _parse_transcript_identity(value: Any) -> TranscriptMessageIdentity:
    """Validate owner lineage without filling optional facts or changing spelling."""
    if not isinstance(value, dict):
        raise ValueError("identity must be object")
    for name in ("interaction_id", "run_id", "objective_id"):
        if name in value and value[name] is not None and not isinstance(value[name], str):
            raise ValueError(f"identity.{name} must be string or null")
    origin = value.get("realtime_origin")
    if origin is not None:
        if not isinstance(origin, dict):
            raise ValueError("identity.realtime_origin must be object or null")
        _require_non_negative_int(origin, "canonical_row_sequence")
        _require_str(origin, "channel_id")
        _require_str(origin, "session_id")
        if "provider_item_ids" in origin:
            items = origin["provider_item_ids"]
            if not isinstance(items, list) or any(not isinstance(item, str) for item in items):
                raise ValueError("identity.realtime_origin.provider_item_ids must be strings")
        observation = origin.get("context_observation_id")
        if observation is not None:
            if not isinstance(observation, dict):
                raise ValueError("identity.realtime_origin.context_observation_id must be object or null")
            for name in ("channel_id", "namespace", "nonce"):
                _require_str(observation, name)
    return cast(TranscriptMessageIdentity, value)


def _validate_run_input_block(block: Any) -> None:
    """Validate the core ContentBlock union without projecting its payload."""
    if not isinstance(block, dict):
        raise ValueError("input content block must be object")
    kind = block.get("type")
    if kind == "text":
        _require_str(block, "text")
    elif kind in {"image", "video"}:
        _require_str(block, "media_type")
        source = block.get("source")
        if kind == "video":
            duration = _require_non_negative_int(block, "duration_ms")
            if duration > 2**64 - 1:
                raise ValueError("video duration_ms exceeds u64")
        if source == "inline":
            _require_str(block, "data")
        elif kind == "image" and source == "blob":
            _require_str(block, "blob_id")
        elif kind == "video" and source == "uri":
            _require_str(block, "uri")
        else:
            raise ValueError("input content block has unsupported media source")
    elif kind == "structured":
        if "data" not in block:
            raise ValueError("structured input content requires data")
    elif kind == "skill_context":
        key = block.get("skill_key")
        if not isinstance(key, dict):
            raise ValueError("skill context requires skill_key")
        UUID(_require_str(key, "source_uuid"))
        name = _require_str(key, "skill_name")
        if (
            not name
            or name.startswith("-")
            or name.endswith("-")
            or "--" in name
            or any(char not in "abcdefghijklmnopqrstuvwxyz0123456789-" for char in name)
        ):
            raise ValueError("skill context requires a canonical skill_name")
        _require_str(block, "text")
    else:
        raise ValueError("input content block must have a known type")


def _parse_run_input(value: Any) -> RunInput:
    """Preserve the runtime input variant, including promptless continuations."""
    if not isinstance(value, dict):
        raise ValueError("input must be object")
    kind = value.get("kind")
    if kind == "content":
        content = value.get("content")
        if not isinstance(content, str):
            if not isinstance(content, list):
                raise ValueError("input.content must be string or content block list")
            for block in content:
                _validate_run_input_block(block)
    elif kind != "pending_tool_results":
        raise ValueError("input.kind must be a known run input variant")
    return cast(RunInput, value)


def _parse_retry_projection(raw: dict[str, Any]) -> dict[str, Any]:
    """Project ``retrying`` onto its flat fields from the typed schedule.

    The canonical wire shape is ``{"type": "retrying", "retry": {"plan": ...,
    "failure": ...}}``; the flat legacy shape is accepted when no schedule is
    present.
    """
    retry = raw.get("retry")
    if retry is None:
        _require_number(raw, "attempt")
        _require_number(raw, "max_attempts")
        _require_str(raw, "error")
        _require_number(raw, "delay_ms")
        return {
            "attempt": raw["attempt"],
            "max_attempts": raw["max_attempts"],
            "error": raw["error"],
            "delay_ms": raw["delay_ms"],
        }
    if not isinstance(retry, dict):
        raise ValueError("retry must be object")
    plan = retry.get("plan")
    failure = retry.get("failure")
    if not isinstance(plan, dict) or not isinstance(failure, dict):
        raise ValueError("retry.plan and retry.failure must be objects")
    _require_number(plan, "attempt")
    _require_number(plan, "max_retries")
    _require_number(plan, "selected_delay_ms")
    _require_str(failure, "message")
    return {
        "attempt": plan["attempt"],
        "max_attempts": plan["max_retries"],
        "error": failure["message"],
        "delay_ms": plan["selected_delay_ms"],
        "retry": retry,
    }


def _validate_known_event(event_type: str, raw: dict[str, Any]) -> None:
    required: dict[str, tuple[str, ...]] = {
        "run_started": ("session_id", "input"),
        "run_completed": ("session_id", "result", "usage"),
        "extraction_succeeded": ("session_id", "structured_output"),
        "extraction_failed": ("session_id", "last_output", "attempts", "reason"),
        "run_failed": ("session_id",),
        "turn_started": ("turn_number",),
        "text_delta": ("delta",),
        "text_complete": ("content",),
        "tool_call_requested": ("id", "name"),
        "tool_result_received": ("id", "name", "is_error"),
        # `usage` is deliberately not required: a completed turn with no
        # provider accounting is a valid, typed outcome.
        "turn_completed": ("stop_reason",),
        "tool_execution_started": ("id", "name"),
        "tool_execution_completed": ("id", "name"),
        "tool_execution_timed_out": ("id", "name", "timeout_ms"),
        "compaction_started": ("input_tokens", "estimated_history_tokens", "message_count"),
        "compaction_completed": ("summary_tokens", "messages_before", "messages_after"),
        "compaction_failed": ("reason",),
        "budget_warning": ("budget_type", "used", "limit", "percent"),
        # `retrying` is validated separately: the canonical wire carries one
        # typed `retry` schedule, the flat legacy shape is still accepted.
        "hook_started": ("hook_id", "point"),
        "hook_completed": ("hook_id", "point", "duration_ms"),
        "hook_failed": ("hook_id", "point"),
        "hook_denied": ("hook_id", "point", "reason_code", "message"),
        "skills_resolved": ("skills", "injection_bytes"),
        "interaction_complete": ("interaction_id", "result"),
        "interaction_failed": ("interaction_id",),
    }
    if raw.get("assistant_message_id") is not None and not isinstance(
        raw.get("assistant_message_id"), str
    ):
        raise ValueError("assistant_message_id must be string")
    if event_type == "hook_failed":
        if "reason" in raw:
            _parse_hook_failure_reason(raw["reason"])
        else:
            _require_str(raw, "error")
    if event_type == "retrying":
        _parse_retry_projection(raw)
    if event_type == "interaction_failed":
        _parse_interaction_failure_reason(raw.get("reason"))
    if event_type == "stream_truncated":
        _parse_stream_truncation_reason(raw.get("reason"))
    if event_type == "background_job_completed":
        _require_str(raw, "job_id")
        _require_str(raw, "display_name")
        terminal_status = raw.get("terminal_status")
        if terminal_status not in _BACKGROUND_JOB_TERMINAL_STATUSES:
            raise ValueError("terminal_status must be a background job terminal status")
        _require_str(raw, "detail")
        return
    if event_type == "live_channel_closed":
        _require_str(raw, "session_id")
        _require_str(raw, "channel_id")
        if raw.get("reason") not in _LIVE_CHANNEL_CLOSE_REASONS:
            raise ValueError("reason must be a live channel close reason")
        if not isinstance(raw.get("reopen_recommended", False), bool):
            raise ValueError("reopen_recommended must be boolean")
        return
    if event_type == "transcript_rewrite_committed":
        _require_str(raw, "session_id")
        if not isinstance(raw.get("record"), dict):
            raise ValueError("record must be object")
        return
    if event_type == "tool_config_changed":
        payload = raw.get("payload")
        if not isinstance(payload, dict):
            raise ValueError("payload must be object")
        operation = payload.get("operation")
        if operation not in {"add", "remove", "reload"}:
            raise ValueError("payload.operation must be add, remove, or reload")
        _require_str(payload, "target")
        _require_bool(payload, _tool_config_settled_field(payload))
        return
    if event_type == "turn_completed":
        stop_reason = raw.get("stop_reason")
        if stop_reason not in {
            "end_turn",
            "tool_use",
            "max_tokens",
            "stop_sequence",
            "content_filter",
            "cancelled",
            "refusal",
            "pause_turn",
            "context_window_exceeded",
        }:
            raise ValueError("stop_reason must be known")
    if event_type == "budget_warning" and raw.get("budget_type") not in {
        "tokens",
        "time",
        "tool_calls",
    }:
        raise ValueError("budget_type must be known")
    if event_type == "run_failed":
        if _parse_agent_error_report(raw.get("error_report")) is None:
            _require_str(raw, "error_class")
            _require_str(raw, "error")
    if event_type in {"run_completed", "run_failed"} and raw.get("terminal_cause_kind") is not None:
        terminal_cause_kind = raw.get("terminal_cause_kind")
        if terminal_cause_kind not in _TURN_TERMINAL_CAUSE_KINDS:
            raise ValueError("terminal_cause_kind must be known")

    for field_name in required.get(event_type, ()):
        if field_name == "usage":
            _parse_usage(raw.get("usage"))
        elif field_name == "input" and event_type == "run_started":
            _parse_run_input(raw.get("input"))
        elif field_name == "skills":
            _parse_skill_key_list(raw.get("skills"))
        elif field_name in {"patch", "envelope"}:
            if not isinstance(raw.get(field_name), dict):
                raise ValueError(f"{field_name} must be object")
        elif field_name == "reason" and event_type == "compaction_failed":
            reason = raw.get("reason")
            if not isinstance(reason, dict):
                raise ValueError("reason must be object")
            _require_str(reason, "kind")
        elif field_name in _STRING_FIELDS:
            _require_str(raw, field_name)
        elif field_name in _NUMBER_FIELDS:
            _require_number(raw, field_name)
        elif field_name in _BOOL_FIELDS:
            _require_bool(raw, field_name)


def _parse_model_fallback_model(raw: Any) -> ModelFallbackModel:
    if not isinstance(raw, dict):
        raise ValueError("a model identity must be object")
    return ModelFallbackModel(
        provider=_require_str(raw, "provider"),
        model=_require_str(raw, "model"),
    )


def _model_fallback_attempt(raw: dict[str, Any]) -> int | None:
    retry = raw.get("retry")
    plan = retry.get("plan") if isinstance(retry, dict) else None
    attempt = plan.get("attempt") if isinstance(plan, dict) else None
    return attempt if type(attempt) is int else None


def _parse_model_fallback_event(
    event_type: str,
    raw: dict[str, Any],
) -> ModelFallbackEvent | None:
    """The typed reading of a model-fallback event, or ``None``.

    ``None`` for any other event type, and for a payload that does not have
    the shape this SDK reads: the caller then delivers the plain
    :class:`UnknownEvent` it delivered before the typed classes existed, so
    no event is lost to its typing.
    """
    try:
        if event_type == "model_fallback_skipped":
            target = raw.get("target")
            if not isinstance(target, dict):
                return None
            context = target.get("context")
            return ModelFallbackSkipped(
                type=event_type,
                data=raw,
                attempt=_model_fallback_attempt(raw),
                target=_parse_model_fallback_model(target.get("identity")),
                reason=_require_str(target, "reason"),
                context=context if isinstance(context, dict) else None,
            )
        if event_type == "model_fallback_staged":
            return ModelFallbackStaged(
                type=event_type,
                data=raw,
                attempt=_model_fallback_attempt(raw),
                previous=_parse_model_fallback_model(raw.get("previous")),
                target=_parse_model_fallback_model(raw.get("target")),
            )
        if event_type == "model_fallback_committed":
            return ModelFallbackCommitted(
                type=event_type,
                data=raw,
                attempt=_model_fallback_attempt(raw),
                previous=_parse_model_fallback_model(raw.get("previous")),
                target=_parse_model_fallback_model(raw.get("target")),
            )
        if event_type == "model_fallback_target_failed":
            report = _parse_agent_error_report(raw.get("error"))
            if report is None:
                return None
            return ModelFallbackTargetFailed(
                type=event_type,
                data=raw,
                previous=_parse_model_fallback_model(raw.get("previous")),
                target=_parse_model_fallback_model(raw.get("target")),
                error=report.message,
                error_report=report,
            )
    except ValueError:
        return None
    return None


def parse_event(raw: dict[str, Any]) -> Event:
    """Parse a raw event dict (from the wire) into a typed :class:`Event`.

    Fails CLOSED on an unknown discriminant: a ``type`` that is not in the
    generated :data:`KNOWN_AGENT_EVENT_TYPES` inventory raises
    :class:`~meerkat.errors.MeerkatError`. A type that is in the inventory but
    has no parser class in this SDK version is surfaced as :class:`UnknownEvent`
    for forward-compatibility; a known type with a malformed payload is
    preserved as a ``malformed_event`` :class:`UnknownEvent`.
    """
    if "event" in raw and ("scope_id" in raw or "scope_path" in raw):
        inner_raw = raw.get("event")
        inner = parse_event(inner_raw) if isinstance(inner_raw, dict) else UnknownEvent()
        scope_path = raw.get("scope_path", [])
        if isinstance(scope_path, list):
            scope_path = [
                {
                    key: value
                    for key, value in frame.items()
                    if key not in {"agent_runtime_id", "fence_token", "generation"}
                }
                if isinstance(frame, dict)
                else frame
                for frame in scope_path
            ]
        return ScopedEvent(
            scope_id=str(raw.get("scope_id", "")),
            scope_path=list(scope_path) if isinstance(scope_path, list) else [],
            event=inner,
        )

    event_type = raw.get("type", "")
    cls = _EVENT_MAP.get(event_type)
    if cls is None:
        if not event_type:
            # Row #283: a frame with no `type` discriminant is malformed — it is
            # NOT a typed event, so preserve it as `malformed_event` rather than
            # fabricating an UnknownEvent from a missing discriminant (and rather
            # than rejecting a control/keepalive frame outright).
            return _malformed(raw, "missing event type discriminant")
        if event_type in KNOWN_AGENT_EVENT_TYPES:
            # A model-fallback event is read into its typed class, which is
            # an UnknownEvent carrying the same `type` and `data`.
            fallback = _parse_model_fallback_event(event_type, raw)
            if fallback is not None:
                return fallback
            # A schema-known event type this SDK version has no parser class for
            # yet: a genuine forward-compatible event, surfaced as an explicit
            # UnknownEvent marker (raw preserved) — not a fabricated typed event.
            return UnknownEvent(type=event_type, data=raw)
        # Fail CLOSED: a present `type` absent from the schema-derived
        # KNOWN_AGENT_EVENT_TYPES inventory is a contract violation for a
        # version-matched client and is rejected, not laundered. (Version skew is
        # handled separately by the contract-version check.)
        raise MeerkatError(
            "UNKNOWN_EVENT_TYPE",
            f"unknown agent event type {event_type!r}",
            details=raw,
        )

    try:
        _validate_known_event(event_type, raw)
        # Build kwargs, injecting parsed Usage where needed
        kwargs: dict[str, Any] = {}
        for f in cls.__dataclass_fields__:
            if f == "input" and cls is RunStarted:
                kwargs[f] = _parse_run_input(raw.get(f))
            elif f == "reasoning_effort" and cls is RunStarted:
                kwargs[f] = parse_reasoning_effort_resolution(raw.get(f))
            elif f == "resolution" and cls is RequestReasoningEffortResolved:
                kwargs[f] = parse_reasoning_effort_resolution(raw.get(f))
            elif f == "identity" and f in raw:
                kwargs[f] = _parse_transcript_identity(raw[f])
            elif f == "usage":
                if cls is TurnCompleted and raw.get("usage") is None:
                    kwargs["usage"] = None
                else:
                    kwargs["usage"] = _parse_usage(raw.get("usage"))
            elif f == "content" and cls is ToolResultReceived:
                kwargs["content"] = _parse_content_blocks(
                    raw.get("content"),
                    None,
                )
            elif f == "is_error" and cls in {ToolResultReceived, ToolExecutionCompleted}:
                kwargs["is_error"] = _parse_optional_bool(raw.get("is_error"))
            elif f == "duration_ms" and cls is ToolExecutionCompleted:
                kwargs["duration_ms"] = _parse_optional_int(raw.get("duration_ms"))
            elif f == "error_report" and cls is RunFailed:
                kwargs["error_report"] = _parse_agent_error_report(raw.get("error_report"))
            elif f == "skills" and cls is SkillsResolved:
                kwargs["skills"] = _parse_skill_key_list(raw.get("skills"))
            elif f == "skill_key" and cls is SkillResolutionFailed:
                kwargs["skill_key"] = _parse_skill_key(raw.get("skill_key"))
            elif f == "reason" and cls is SkillResolutionFailed:
                kwargs["reason"] = _parse_skill_resolution_failure_reason(
                    raw.get("reason"),
                )
            elif f == "reason" and cls is InteractionFailed:
                kwargs["reason"] = _parse_interaction_failure_reason(raw.get("reason"))
            elif f == "reason" and cls is StreamTruncated:
                kwargs["reason"] = _parse_stream_truncation_reason(raw.get("reason"))
            elif f == "summary_source" and cls is CompactionCompleted:
                kwargs["summary_source"] = _parse_compaction_summary_source(
                    raw.get("summary_source"),
                )
            elif f == "estimated_history_tokens_after" and cls is CompactionCompleted:
                kwargs[f] = (
                    None
                    if raw.get(f) is None
                    else _require_non_negative_int(raw, f)
                )
            elif f == "payload" and cls is ToolConfigChanged:
                payload_raw = raw["payload"]
                assert isinstance(payload_raw, dict)
                applied_at_turn_raw = payload_raw.get("applied_at_turn")
                kwargs["payload"] = ToolConfigChangedPayload(
                    operation=payload_raw["operation"],
                    target=payload_raw["target"],
                    status_info=_parse_tool_config_change_status(
                        payload_raw.get("status_info")
                    ),
                    settled=_tool_config_settled(payload_raw),
                    applied_at_turn=(
                        applied_at_turn_raw
                        if isinstance(applied_at_turn_raw, int)
                        else None
                    ),
                )
            elif f == "terminal_status" and cls is BackgroundJobCompleted:
                kwargs["terminal_status"] = cast(
                    BackgroundJobTerminalStatus,
                    raw["terminal_status"],
                )
            elif f in raw:
                kwargs[f] = raw[f]
        if cls is RunFailed and kwargs["error_report"] is not None:
            kwargs["error_class"] = kwargs["error_report"].class_
            kwargs["error"] = kwargs["error_report"].message
        if cls is HookFailed and "reason" in raw:
            kwargs["reason"] = _parse_hook_failure_reason(raw["reason"])
            kwargs["error"] = _hook_failure_message(kwargs["reason"])
        if cls is Retrying:
            kwargs.update(_parse_retry_projection(raw))
        return cls(**kwargs)
    except (AssertionError, KeyError, TypeError, ValueError):
        return _malformed(raw, "malformed known event")
