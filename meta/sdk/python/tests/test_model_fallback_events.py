"""Model-fallback events are typed, and stay readable as ``UnknownEvent``.

The four model-fallback events of an agent's stream were delivered as plain
``UnknownEvent`` instances. Each now has a typed class that is an
``UnknownEvent``: the rows below read the typed fields, and then read the
same events the way code written against ``UnknownEvent`` reads them.
"""
from __future__ import annotations

import copy
import json
from pathlib import Path
from typing import Any

import pytest

from meerkat_meta import (
    MODEL_FALLBACK_SKIP_REASONS,
    AgentEvent,
    MobEvent,
    ModelFallbackCommitted,
    ModelFallbackEvent,
    ModelFallbackModel,
    ModelFallbackSkipped,
    ModelFallbackStaged,
    ModelFallbackTargetFailed,
    UnknownEvent,
)
from meerkat_meta._sse import SseEvent
from meerkat_meta.events import parse_agent_event

RETRY: dict[str, Any] = {
    "plan": {
        "attempt": 2,
        "max_retries": 3,
        "computed_delay_ms": 500,
        "selected_delay_ms": 500,
        "budget_capped": False,
        "rate_limit_floor_applied": False,
    },
    "failure": {
        "kind": "retryable_provider_error",
        "message": "Server overloaded (503)",
        "provider": "anthropic",
    },
}
PRIMARY: dict[str, Any] = {"provider": "anthropic", "model": "claude-sonnet-4-5"}
TARGET: dict[str, Any] = {"provider": "openai", "model": "gpt-5.5"}

SKIPPED: dict[str, Any] = {
    "type": "model_fallback_skipped",
    "retry": RETRY,
    "target": {"identity": TARGET, "reason": "request_unsupported", "context": None},
}
STAGED: dict[str, Any] = {
    "type": "model_fallback_staged",
    "retry": RETRY,
    "previous": PRIMARY,
    "target": TARGET,
}
COMMITTED: dict[str, Any] = {
    "type": "model_fallback_committed",
    "retry": RETRY,
    "previous": PRIMARY,
    "target": TARGET,
}
TARGET_FAILED: dict[str, Any] = {
    "type": "model_fallback_target_failed",
    "previous": PRIMARY,
    "target": TARGET,
    "error": {"class": "llm", "message": "Rate limited (429)"},
}
EVERY_EVENT: list[dict[str, Any]] = [SKIPPED, STAGED, COMMITTED, TARGET_FAILED]


def test_a_skipped_target_says_which_model_and_why() -> None:
    event = parse_agent_event(SKIPPED)
    assert isinstance(event, ModelFallbackSkipped)
    assert event.target == ModelFallbackModel(provider="openai", model="gpt-5.5")
    assert event.reason == "request_unsupported"
    assert event.attempt == 2
    assert event.context is None

    about_context = copy.deepcopy(SKIPPED)
    about_context["target"]["reason"] = "context_fit"
    about_context["target"]["context"] = {"state": "forecast_exceeded", "overage_tokens": 9}
    event = parse_agent_event(about_context)
    assert isinstance(event, ModelFallbackSkipped)
    assert event.reason == "context_fit"
    assert event.context == {"state": "forecast_exceeded", "overage_tokens": 9}


def test_a_staged_and_a_committed_target_name_both_models() -> None:
    for raw, cls in ((STAGED, ModelFallbackStaged), (COMMITTED, ModelFallbackCommitted)):
        event = parse_agent_event(raw)
        assert type(event) is cls
        assert event.previous == ModelFallbackModel(
            provider="anthropic", model="claude-sonnet-4-5"
        )
        assert event.target == ModelFallbackModel(provider="openai", model="gpt-5.5")
        assert event.attempt == 2


def test_a_failed_target_carries_its_failure() -> None:
    event = parse_agent_event(TARGET_FAILED)
    assert isinstance(event, ModelFallbackTargetFailed)
    assert event.previous.model == "claude-sonnet-4-5"
    assert event.target.model == "gpt-5.5"
    assert event.error == "Rate limited (429)"
    assert event.error_class == "llm"
    # The event carries no retry schedule.
    assert event.attempt is None


@pytest.mark.parametrize("raw", EVERY_EVENT, ids=lambda raw: raw["type"])
def test_code_written_against_unknown_event_reads_the_event_unchanged(
    raw: dict[str, Any],
) -> None:
    event = parse_agent_event(raw)
    assert isinstance(event, ModelFallbackEvent)

    # What such code did before the typed classes existed.
    assert isinstance(event, UnknownEvent)
    assert event.type == raw["type"]
    assert event.data == raw
    assert event.data is raw
    assert event == UnknownEvent(type=raw["type"], data=raw)
    assert UnknownEvent(type=raw["type"], data=raw) == event
    assert event != UnknownEvent(type="another_type", data=raw)
    # Equal means the same type and the same data, as for the plain event.
    other_data = {**raw, "one_more_field": 1}
    assert event != UnknownEvent(type=raw["type"], data=other_data)
    assert UnknownEvent(type=raw["type"], data=other_data) != event
    assert event != parse_agent_event(other_data)

    match event:
        case UnknownEvent(type=event_type, data=data):
            assert event_type == raw["type"]
            assert data["target"] == raw["target"]
        case _:
            pytest.fail("a model-fallback event matches the UnknownEvent pattern")

    # The stream wrappers carry the same event.
    agent_event = AgentEvent.from_sse(SseEvent(event=raw["type"], data=json.dumps(raw)))
    assert agent_event.event == event
    assert isinstance(agent_event.event, ModelFallbackEvent)
    assert isinstance(agent_event.event, UnknownEvent)
    mob_event = MobEvent.from_sse(
        SseEvent(data=json.dumps({"member_id": "member-1", "payload": raw}))
    )
    assert mob_event.member_id == "member-1"
    assert mob_event.event == event
    assert isinstance(mob_event.event, UnknownEvent)


def test_a_skip_reason_from_a_newer_server_is_delivered_as_its_wire_string() -> None:
    newer = copy.deepcopy(SKIPPED)
    newer["target"]["reason"] = "a_newer_skip_reason"
    event = parse_agent_event(newer)
    assert isinstance(event, ModelFallbackSkipped)
    assert event.reason == "a_newer_skip_reason"
    assert event.reason not in MODEL_FALLBACK_SKIP_REASONS
    assert event.data == newer


@pytest.mark.parametrize(
    "broken",
    [
        {"type": "model_fallback_skipped", "target": {"model": "gpt-5.5", "reason": "x"}},
        {"type": "model_fallback_skipped", "retry": RETRY, "target": "gpt-5.5"},
        {"type": "model_fallback_skipped", "retry": RETRY, "target": {"identity": TARGET}},
        {"type": "model_fallback_staged", "retry": RETRY, "target": TARGET},
        {"type": "model_fallback_committed", "retry": RETRY, "previous": PRIMARY, "target": {}},
        {"type": "model_fallback_target_failed", "previous": PRIMARY, "target": TARGET},
        {
            "type": "model_fallback_target_failed",
            "previous": PRIMARY,
            "target": TARGET,
            "error": {"message": "no class"},
        },
    ],
    ids=lambda raw: f"{raw['type']}:{sorted(raw)}",
)
def test_a_payload_this_sdk_cannot_type_is_delivered_as_before(broken: dict[str, Any]) -> None:
    event = parse_agent_event(broken)
    assert type(event) is UnknownEvent
    assert event.type == broken["type"]
    assert event.data == broken


def test_an_attempt_that_is_no_integer_is_not_read() -> None:
    for attempt in (True, "2", 2.0, None):
        raw = copy.deepcopy(STAGED)
        raw["retry"]["plan"]["attempt"] = attempt
        event = parse_agent_event(raw)
        assert isinstance(event, ModelFallbackStaged)
        assert event.attempt is None


def test_the_listed_skip_reasons_are_the_eleven_wire_names() -> None:
    assert MODEL_FALLBACK_SKIP_REASONS == frozenset(
        {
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
        }
    )


# The schema of the events the runtime emits, generated from the runtime's own
# event type: ``make regen-schemas`` writes it at the repository root and
# ``make verify-schema-freshness`` fails when it is stale.
_EVENTS_SCHEMA = Path(__file__).resolve().parents[4] / "artifacts" / "schemas" / "events.json"


def _wire_skip_reasons() -> list[str]:
    """The skip reasons the wire allows.

    They are the values the events schema gives the ``reason`` of the
    ``target`` of a ``model_fallback_skipped`` event. A schema of a shape this
    reader does not know is an error, never a shorter list.
    """
    schema = json.loads(_EVENTS_SCHEMA.read_text(encoding="utf-8"))["AgentEvent"]

    def resolved(node: dict[str, Any]) -> dict[str, Any]:
        while "$ref" in node:
            node = schema["$defs"][node["$ref"].removeprefix("#/$defs/")]
        return node

    (skipped,) = [
        variant
        for variant in schema["oneOf"]
        if variant.get("properties", {}).get("type", {}).get("const") == "model_fallback_skipped"
    ]
    reason = resolved(resolved(skipped["properties"]["target"])["properties"]["reason"])
    names: list[str] = []
    for branch in reason.get("oneOf", [reason]):
        names.extend(branch["enum"] if "enum" in branch else [branch["const"]])
    assert all(isinstance(name, str) for name in names), names
    assert len(names) == len(set(names)), names
    return names


def test_the_listed_skip_reasons_are_the_ones_the_wire_schema_names() -> None:
    wire = set(_wire_skip_reasons())
    assert wire - MODEL_FALLBACK_SKIP_REASONS == set(), (
        "the wire names a skip reason that MODEL_FALLBACK_SKIP_REASONS does not list"
    )
    assert MODEL_FALLBACK_SKIP_REASONS - wire == set(), (
        "MODEL_FALLBACK_SKIP_REASONS lists a skip reason that the wire does not name"
    )
