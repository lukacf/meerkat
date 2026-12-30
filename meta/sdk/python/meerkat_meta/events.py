"""Typed event models for Meta SDK streaming.

Agent events are frozen dataclasses that support structural pattern matching::

    async for event in handle.subscribe_agent("agent-1"):
        match event:
            case TextDelta(delta=chunk):
                print(chunk, end="", flush=True)
            case RunCompleted(result=text):
                print(f"\\nDone: {text}")
            case RunFailed(error=err):
                print(f"Error: {err}")

Mob events wrap agent events with source attribution::

    async for event in handle.subscribe_mob():
        print(f"[{event.member_id}] {event.event.event_type}")
"""
from __future__ import annotations

import json
import logging
from dataclasses import dataclass, field
from typing import Any, AsyncIterator

from ._sse import SseEvent

_log = logging.getLogger("meerkat_meta")


@dataclass(frozen=True, slots=True)
class ProviderTokenAccounting:
    """Who answered one model call, and how much input it was presented.

    ``provider`` and ``model`` name the request the call's counters belong
    to. ``presented_tokens`` is the whole input presented to the model for
    that call, on every provider. ``provider``, ``convention`` and
    ``aggregation`` are open strings: a value this SDK does not know is kept
    as it was sent.
    """

    provider: str
    model: str
    presented_tokens: int
    convention: str
    aggregation: str


@dataclass(frozen=True, slots=True)
class TurnUsage:
    """One model call's token counters, as ``turn_completed`` supplies them.

    ``input_tokens`` is the provider's own counter: for a provider that
    reports cached input separately it is the uncached part only, so add
    ``accounting.presented_tokens``, not ``input_tokens``, when adding calls
    up. An optional counter that is ``None`` was not reported, which is not
    zero. ``accounting`` is ``None`` only on an event written before per-call
    accounting existed. The SDK computes nothing.
    """

    input_tokens: int
    output_tokens: int
    cache_creation_tokens: int | None = None
    cache_read_tokens: int | None = None
    reasoning_tokens: int | None = None
    accounting: ProviderTokenAccounting | None = None


@dataclass(frozen=True, slots=True)
class CumulativeUsage:
    """A session's token total to date, as ``run_completed`` supplies it.

    The session's total, not one run's share: on a session's first run the
    two are equal, later the total also holds the session's earlier runs.
    Take the latest value and never add two. ``input_tokens`` is the sum of
    each recorded call's presented input. An optional counter that is
    ``None`` was reported by no call so far. A total names no provider and
    no model, so it has no ``accounting``. The SDK computes nothing.
    """

    input_tokens: int
    output_tokens: int
    cache_creation_tokens: int | None = None
    cache_read_tokens: int | None = None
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
    session_id: str = ""
    prompt: str = ""


@dataclass(frozen=True, slots=True)
class RunCompleted(Event):
    """Agent run completed successfully.

    ``structured_output`` is populated when the run was launched with a
    response schema and extraction succeeded; it carries the typed
    value parsed from ``result``. Absent (``None``) when the run had no
    schema, or schema extraction failed (in which case ``result`` is
    still the raw text).

    ``usage`` is the session's total to date, not this run's share: see
    :class:`CumulativeUsage`. A run's own share is what its
    :class:`TurnCompleted` events report. ``None`` means the payload carried
    none, or one that did not fit.
    """
    session_id: str = ""
    result: str = ""
    structured_output: Any = None
    usage: CumulativeUsage | None = None


@dataclass(frozen=True, slots=True)
class RunFailed(Event):
    """Agent run failed.

    ``error_report`` is meerkat's typed failure fact: ``class``, an optional
    ``reason`` object whose ``reason_type`` is the stable discriminator
    (``llm_auth_error``, ``llm_rate_limited``, ...), and ``message``. meerkat
    >= 0.7 carries no flat ``error`` string on the wire, so ``error`` is
    derived from ``error_report["message"]`` when the payload omits it; a
    payload that does carry ``error`` keeps it.
    """
    session_id: str = ""
    error: str = ""
    error_report: dict[str, Any] = field(default_factory=dict)

    def __post_init__(self) -> None:
        if not self.error and isinstance(self.error_report, dict):
            message = self.error_report.get("message")
            if isinstance(message, str):
                object.__setattr__(self, "error", message)

    @property
    def error_class(self) -> str:
        """``error_report["class"]`` (``llm``, ``tool``, ``auth``, ...), or ``""``."""
        value = self.error_report.get("class") if isinstance(self.error_report, dict) else None
        return value if isinstance(value, str) else ""

    @property
    def reason_type(self) -> str:
        """``error_report["reason"]["reason_type"]``, or ``""`` without a typed reason."""
        reason = self.error_report.get("reason") if isinstance(self.error_report, dict) else None
        value = reason.get("reason_type") if isinstance(reason, dict) else None
        return value if isinstance(value, str) else ""


# ---------------------------------------------------------------------------
# Turn / LLM
# ---------------------------------------------------------------------------

@dataclass(frozen=True, slots=True)
class TurnStarted(Event):
    """A new LLM turn has begun."""
    turn_number: int = 0


@dataclass(frozen=True, slots=True)
class TextDelta(Event):
    """An incremental text chunk from the LLM."""
    delta: str = ""


@dataclass(frozen=True, slots=True)
class TextComplete(Event):
    """Full assistant text for the current turn."""
    content: str = ""


@dataclass(frozen=True, slots=True)
class ToolCallRequested(Event):
    """The LLM wants to invoke a tool."""
    id: str = ""
    name: str = ""
    args: Any = None


@dataclass(frozen=True, slots=True)
class ToolResultReceived(Event):
    """A tool result was fed back to the LLM.

    The only event that carries the tool's output: ``result`` is the text
    of its content. :class:`ToolExecutionCompleted` for the same ``id``
    carries the execution facts. An event from an older server, which
    carried the output on the completion instead, reads ``result`` as
    ``""``.
    """
    id: str = ""
    name: str = ""
    is_error: bool = False
    result: str = ""


@dataclass(frozen=True, slots=True)
class TurnCompleted(Event):
    """An LLM turn finished: one model call.

    ``usage`` is that call's counters, a :class:`TurnUsage`. ``None`` means
    the provider reported no usage for the call (or the payload carried one
    that did not fit): it is not a call of zero tokens.
    """
    stop_reason: str = ""
    usage: TurnUsage | None = None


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

    It carries no output. The output is on :class:`ToolResultReceived`
    for the same ``id``. An event from an older server that still carries
    ``result`` parses, and the field is ignored.
    """
    id: str = ""
    name: str = ""
    is_error: bool = False
    duration_ms: int = 0


# ---------------------------------------------------------------------------
# Catch-all
# ---------------------------------------------------------------------------

@dataclass(frozen=True, slots=True)
class UnknownEvent(Event):
    """An event type not recognized by this SDK version."""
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

    ``error`` is the failure's message and ``error_class`` its class; the
    whole report is ``data["error"]``. The event carries no retry schedule,
    so ``attempt`` is ``None``.
    """
    previous: ModelFallbackModel = field(default_factory=ModelFallbackModel)
    target: ModelFallbackModel = field(default_factory=ModelFallbackModel)
    error: str = ""
    error_class: str = ""


# ---------------------------------------------------------------------------
# Event map + parser
# ---------------------------------------------------------------------------

_EVENT_MAP: dict[str, type[Event]] = {
    "run_started": RunStarted,
    "run_completed": RunCompleted,
    "run_failed": RunFailed,
    "turn_started": TurnStarted,
    "text_delta": TextDelta,
    "text_complete": TextComplete,
    "tool_call_requested": ToolCallRequested,
    "tool_result_received": ToolResultReceived,
    "turn_completed": TurnCompleted,
    "tool_execution_started": ToolExecutionStarted,
    "tool_execution_completed": ToolExecutionCompleted,
}


def _token_count(value: Any, path: str) -> int:
    if type(value) is not int or value < 0:
        raise ValueError(f"{path} must be a non-negative integer")
    return value


def _counters(raw: Any) -> dict[str, int | None]:
    """The five counters a supplied usage object holds, by member name.

    Members it does not name are not read, whatever they hold.
    """
    if not isinstance(raw, dict):
        raise ValueError("usage must be an object")

    def optional_count(name: str) -> int | None:
        value = raw.get(name)
        return None if value is None else _token_count(value, f"usage.{name}")

    return {
        "input_tokens": _token_count(raw.get("input_tokens"), "usage.input_tokens"),
        "output_tokens": _token_count(raw.get("output_tokens"), "usage.output_tokens"),
        "cache_creation_tokens": optional_count("cache_creation_tokens"),
        "cache_read_tokens": optional_count("cache_read_tokens"),
        "reasoning_tokens": optional_count("reasoning_tokens"),
    }


def _parse_accounting(raw: Any) -> ProviderTokenAccounting | None:
    if raw is None:
        return None
    if not isinstance(raw, dict):
        raise ValueError("usage.accounting must be an object")
    for name in ("provider", "model", "convention", "aggregation"):
        if not isinstance(raw.get(name), str):
            raise ValueError(f"usage.accounting.{name} must be a string")
    return ProviderTokenAccounting(
        provider=raw["provider"],
        model=raw["model"],
        presented_tokens=_token_count(
            raw.get("presented_tokens"), "usage.accounting.presented_tokens",
        ),
        convention=raw["convention"],
        aggregation=raw["aggregation"],
    )


def _parse_turn_usage(raw: Any) -> TurnUsage | None:
    if raw is None:
        return None
    counters = _counters(raw)
    return TurnUsage(**counters, accounting=_parse_accounting(raw.get("accounting")))


def _parse_cumulative_usage(raw: Any) -> CumulativeUsage | None:
    # A total has no accounting: a member of that name is not read.
    return None if raw is None else CumulativeUsage(**_counters(raw))


# How each terminal event's `usage` is read: a call's counters on a turn, the
# session's total on a completed run.
_USAGE_READERS: dict[type[Event], Any] = {
    TurnCompleted: _parse_turn_usage,
    RunCompleted: _parse_cumulative_usage,
}


def _supplied_usage(read: Any, raw: Any, event_type: str) -> TurnUsage | CumulativeUsage | None:
    """The typed usage a terminal event supplied, read with ``read``.

    ``None`` when none was supplied, and also, with one warning, when the
    supplied value does not fit: the event itself is never lost to its usage,
    and no counter is made from such a value.
    """
    try:
        return read(raw)
    except ValueError as error:
        _log.warning(
            "%s carried a usage that does not fit (%s); the event is delivered without usage",
            event_type,
            error,
        )
        return None


def _model_fallback_model(raw: Any) -> ModelFallbackModel:
    if not isinstance(raw, dict):
        raise ValueError("a model identity must be an object")
    provider = raw.get("provider")
    model = raw.get("model")
    if not isinstance(provider, str) or not isinstance(model, str):
        raise ValueError("a model identity names a provider and a model")
    return ModelFallbackModel(provider=provider, model=model)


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
            if not isinstance(target, dict) or not isinstance(target.get("reason"), str):
                return None
            context = target.get("context")
            return ModelFallbackSkipped(
                type=event_type,
                data=raw,
                attempt=_model_fallback_attempt(raw),
                target=_model_fallback_model(target.get("identity")),
                reason=target["reason"],
                context=context if isinstance(context, dict) else None,
            )
        if event_type == "model_fallback_staged":
            return ModelFallbackStaged(
                type=event_type,
                data=raw,
                attempt=_model_fallback_attempt(raw),
                previous=_model_fallback_model(raw.get("previous")),
                target=_model_fallback_model(raw.get("target")),
            )
        if event_type == "model_fallback_committed":
            return ModelFallbackCommitted(
                type=event_type,
                data=raw,
                attempt=_model_fallback_attempt(raw),
                previous=_model_fallback_model(raw.get("previous")),
                target=_model_fallback_model(raw.get("target")),
            )
        if event_type == "model_fallback_target_failed":
            error = raw.get("error")
            if (
                not isinstance(error, dict)
                or not isinstance(error.get("message"), str)
                or not isinstance(error.get("class"), str)
            ):
                return None
            return ModelFallbackTargetFailed(
                type=event_type,
                data=raw,
                previous=_model_fallback_model(raw.get("previous")),
                target=_model_fallback_model(raw.get("target")),
                error=error["message"],
                error_class=error["class"],
            )
    except ValueError:
        return None
    return None


def parse_agent_event(raw: dict[str, Any]) -> Event:
    """Parse a raw event dict into a typed :class:`Event`.

    Unknown event types are returned as :class:`UnknownEvent` for
    forward-compatibility with newer server versions. A model-fallback event
    is returned as its typed class, which is an ``UnknownEvent`` carrying the
    same ``type`` and ``data``.
    A terminal event whose supplied usage does not fit comes back without
    ``usage``, with one warning on the ``meerkat_meta`` logger; missing or
    null usage remains unavailable.
    """
    event_type = raw.get("type", "")
    cls = _EVENT_MAP.get(event_type)
    if cls is None:
        fallback = _parse_model_fallback_event(event_type, raw)
        if fallback is not None:
            return fallback
        return UnknownEvent(type=event_type, data=raw)

    read_usage = _USAGE_READERS.get(cls)
    kwargs: dict[str, Any] = {}
    for f in cls.__dataclass_fields__:
        if f in raw:
            kwargs[f] = (
                _supplied_usage(read_usage, raw[f], event_type)
                if f == "usage" and read_usage is not None
                else raw[f]
            )
    return cls(**kwargs)


# ---------------------------------------------------------------------------
# Mob-level event (wraps agent event with source attribution)
# ---------------------------------------------------------------------------

@dataclass(frozen=True, slots=True)
class MobEvent:
    """A mob-level attributed event from the runtime.

    Wraps an agent :class:`Event` with the ``member_id`` of the agent
    that produced it.
    """
    member_id: str
    event: Event
    timestamp_ms: int = 0

    @classmethod
    def from_sse(cls, sse: SseEvent) -> MobEvent:
        """Parse from a mob SSE event (attributed envelope)."""
        try:
            raw_any = json.loads(sse.data)
        except (json.JSONDecodeError, TypeError):
            raw_any = {}
        # Defensive: the wire CONTRACT is a dict, but a buggy gateway
        # or wire-version skew can deliver a string / list / null. Pre-fix,
        # those returned an `UnknownEvent` with the raw value silently
        # discarded. Wrap them so consumers can recover the original.
        if not isinstance(raw_any, dict):
            return cls(
                member_id="",
                event=UnknownEvent(type="non_dict_payload", data={"raw": raw_any}),
                timestamp_ms=0,
            )
        raw: dict[str, Any] = raw_any
        member_id = raw.get("member_id", raw.get("source", ""))
        payload = raw.get("payload", raw)
        if isinstance(payload, dict):
            event = parse_agent_event(payload)
        else:
            event = UnknownEvent(type="non_dict_payload", data={"raw": payload})
        return cls(
            member_id=member_id,
            event=event,
            timestamp_ms=raw.get("timestamp_ms", 0),
        )


# ---------------------------------------------------------------------------
# Agent-level event (typed wrapper for per-agent SSE stream)
# ---------------------------------------------------------------------------

@dataclass(frozen=True, slots=True)
class AgentEvent:
    """A per-agent event from the runtime.

    The ``event`` field contains the typed :class:`Event` subclass.
    Use pattern matching on it::

        match agent_event.event:
            case TextDelta(delta=chunk): ...
    """
    event_type: str
    event: Event

    @classmethod
    def from_sse(cls, sse: SseEvent, agent_id: str = "") -> AgentEvent:
        """Parse from an agent SSE event."""
        try:
            raw = json.loads(sse.data)
        except (json.JSONDecodeError, TypeError):
            raw = {}
        if isinstance(raw, dict):
            parsed = parse_agent_event(raw)
        else:
            # Pre-fix non-dict payloads dropped the raw value. Preserve
            # it on UnknownEvent so consumers can debug forward-compat
            # events instead of seeing an empty payload.
            parsed = UnknownEvent(type="non_dict_payload", data={"raw": raw})
        return cls(event_type=sse.event, event=parsed)


# ---------------------------------------------------------------------------
# EventStream (generic typed async iterator)
# ---------------------------------------------------------------------------

class EventStream:
    """Typed async iterator wrapping raw SSE events into domain events."""

    def __init__(self, source: AsyncIterator[SseEvent], event_cls: type, **kwargs: Any):
        self._source = source
        self._event_cls = event_cls
        self._kwargs = kwargs

    def __aiter__(self) -> EventStream:
        return self

    async def __anext__(self) -> MobEvent | AgentEvent:
        event = await self._source.__anext__()
        return self._event_cls.from_sse(event, **self._kwargs)
