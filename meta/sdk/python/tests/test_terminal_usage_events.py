"""Terminal usage comes from the Meta SSE payload, never reconstructed totals.

The payload fields follow meerkat-core's serialized usage on the two terminal
events, AgentEvent::{RunCompleted,TurnCompleted} with CumulativeUsage and
TurnUsage. Meta's console_agent_event_payload forwards those usage objects
unchanged.

A `turn_completed` carries one model call's counters, with the provider's
accounting: a `TurnUsage`. A `run_completed` carries the session's total to
date, which is the run's own share only on a session's first run: a
`CumulativeUsage`. The two are different types, named as on the wire, so the
type of a completed run's `usage` says that it is a total.
"""

import dataclasses
import json
import logging
import typing

import pytest

import meerkat_meta
from meerkat_meta._sse import SseEvent
from meerkat_meta.events import (
    AgentEvent,
    EventStream,
    MobEvent,
    RunCompleted,
    TextDelta,
    TurnCompleted,
    UnknownEvent,
    parse_agent_event,
)

COUNTERS = [
    "input_tokens", "output_tokens",
    "cache_creation_tokens", "cache_read_tokens", "reasoning_tokens",
]


def usage_type(kind):
    """The type of `usage` on the typed event of `kind`."""
    return meerkat_meta.TurnUsage if kind == "turn_completed" else meerkat_meta.CumulativeUsage


def measured_usage():
    return {
        "input_tokens": 300,
        "output_tokens": 40,
        "cache_creation_tokens": 100,
        "cache_read_tokens": 200,
        "reasoning_tokens": 10,
        "accounting": {
            "provider": "anthropic",
            "model": "fixture-model",
            "presented_tokens": 600,
            "convention": "anthropic_disjoint_input_components",
            "aggregation": "sum_disjoint_provider_components",
        },
    }


def terminal(kind, **fields):
    common = (
        {"session_id": "session-1", "result": "done", "structured_output": {"ok": True}}
        if kind == "run_completed"
        else {"stop_reason": "end_turn"}
    )
    return {"type": kind, **common, **fields}


def test_a_call_and_a_session_total_are_different_types_named_as_on_the_wire():
    turn_usage, total = meerkat_meta.TurnUsage, meerkat_meta.CumulativeUsage
    assert turn_usage is not total
    assert [field.name for field in dataclasses.fields(turn_usage)] == [*COUNTERS, "accounting"]
    # A total has no accounting: a session can span providers and models.
    assert [field.name for field in dataclasses.fields(total)] == COUNTERS
    assert turn_usage(1, 2) != total(1, 2), "a call's counters are never equal to a total"
    # The member's own type says which of the two an event carries.
    assert dataclasses.fields(RunCompleted)[-1].name == "usage"
    assert dataclasses.fields(TurnCompleted)[-1].name == "usage"
    assert typing.get_type_hints(RunCompleted)["usage"] == (total | None)
    assert typing.get_type_hints(TurnCompleted)["usage"] == (turn_usage | None)


@pytest.mark.parametrize("kind", ["turn_completed", "run_completed"])
def test_terminal_usage_is_a_typed_payload_projection(kind):
    raw = {"input_tokens": 600, "output_tokens": 40,
           "cache_creation_tokens": None, "cache_read_tokens": 200,
           "reasoning_tokens": 10}
    event = parse_agent_event(terminal(kind, usage=raw))
    usage = getattr(event, "usage", None)
    assert usage is not None, "the terminal payload's usage must not be discarded"
    assert dataclasses.is_dataclass(usage)
    assert type(usage) is usage_type(kind)
    assert usage.input_tokens == 600
    assert usage.output_tokens == 40
    assert usage.cache_creation_tokens is None
    assert usage.cache_read_tokens == 200
    assert usage.reasoning_tokens == 10
    assert not hasattr(usage, "total_tokens"), "these events carry no total_tokens field"
    if isinstance(event, RunCompleted):
        assert not hasattr(usage, "accounting"), "a session's total names no provider or model"
        assert event.result == "done"
        assert event.structured_output == {"ok": True}
    else:
        assert isinstance(event, TurnCompleted)
        assert usage.accounting is None
        assert event.stop_reason == "end_turn"


def test_turn_usage_retains_provider_accounting_without_normalizing_raw_input():
    event = parse_agent_event(terminal("turn_completed", usage=measured_usage()))
    usage = getattr(event, "usage", None)
    assert usage is not None, "the measured turn's usage must not be discarded"
    assert usage.input_tokens == 300
    assert usage.accounting.presented_tokens == 600
    assert isinstance(usage.accounting, meerkat_meta.ProviderTokenAccounting)
    assert dataclasses.asdict(usage.accounting) == measured_usage()["accounting"]
    with pytest.raises(dataclasses.FrozenInstanceError):
        usage.input_tokens = 1


@pytest.mark.parametrize("kind", ["turn_completed", "run_completed"])
@pytest.mark.parametrize("fields", [{}, {"usage": None}])
def test_missing_or_null_usage_is_not_a_zero_measurement(kind, fields):
    event = parse_agent_event(terminal(kind, **fields))
    assert event.usage is None


@pytest.mark.parametrize("kind", ["turn_completed", "run_completed"])
def test_explicit_zero_counters_and_absent_details_stay_distinct(kind):
    event = parse_agent_event(terminal(kind, usage={"input_tokens": 0, "output_tokens": 0}))
    assert event.usage == usage_type(kind)(0, 0)
    assert event.usage.input_tokens == event.usage.output_tokens == 0
    assert event.usage.cache_creation_tokens is None
    assert event.usage.cache_read_tokens is None
    assert event.usage.reasoning_tokens is None


@pytest.mark.parametrize("kind", ["turn_completed", "run_completed"])
def test_explicit_zero_detail_counters_are_preserved(kind):
    event = parse_agent_event(terminal(kind, usage={
        "input_tokens": 0, "output_tokens": 0, "cache_creation_tokens": 0,
        "cache_read_tokens": 0, "reasoning_tokens": 0,
    }))
    assert event.usage.cache_creation_tokens == 0
    assert event.usage.cache_read_tokens == 0
    assert event.usage.reasoning_tokens == 0


@pytest.mark.parametrize("kind", ["turn_completed", "run_completed"])
@pytest.mark.parametrize("wrapper", ["agent", "mob"])
def test_terminal_usage_survives_both_sse_wrappers(kind, wrapper):
    raw = terminal(kind, usage={"input_tokens": 600, "output_tokens": 40})
    if wrapper == "agent":
        envelope = AgentEvent.from_sse(SseEvent(event=kind, data=json.dumps(raw)))
    else:
        envelope = MobEvent.from_sse(SseEvent(event=kind, data=json.dumps({
            "member_id": "agent-1", "payload": raw, "timestamp_ms": 7,
        })))
        assert envelope.member_id == "agent-1"
        assert envelope.timestamp_ms == 7
    assert envelope.event.usage.input_tokens == 600
    assert envelope.event.usage.output_tokens == 40


# What fits neither a call's usage nor a session's total.
MALFORMED = [
    {}, [], "unknown", False,
    {"input_tokens": 1},
    {"input_tokens": 1, "output_tokens": "2"},
    {"input_tokens": True, "output_tokens": 2},
    {"input_tokens": -1, "output_tokens": 2},
    {"input_tokens": 1.5, "output_tokens": 2},
    {"input_tokens": 1, "output_tokens": 2, "cache_read_tokens": "0"},
]
# A call's usage carries an accounting; one that is not whole does not fit.
# A session's total has no such member, so the same values are not its
# concern: see the row for members a total does not have.
MALFORMED_ACCOUNTING = [
    {},
    [],
    "anthropic",
    {"provider": "anthropic", "model": "fixture-model", "presented_tokens": 600,
     "convention": "anthropic_disjoint_input_components"},
    {"provider": 7, "model": "fixture-model", "presented_tokens": 600,
     "convention": "anthropic_disjoint_input_components",
     "aggregation": "sum_disjoint_provider_components"},
    {"provider": "anthropic", "model": "fixture-model", "presented_tokens": "600",
     "convention": "anthropic_disjoint_input_components",
     "aggregation": "sum_disjoint_provider_components"},
]
UNFIT = [
    *[(kind, raw) for kind in ("turn_completed", "run_completed") for raw in MALFORMED],
    *[("turn_completed", {"input_tokens": 1, "output_tokens": 2, "accounting": accounting})
      for accounting in MALFORMED_ACCOUNTING],
]


def said_by_the_sdk(caplog):
    return [record.getMessage() for record in caplog.records if record.name == "meerkat_meta"]


@pytest.mark.parametrize("kind,raw", UNFIT)
def test_malformed_usage_makes_no_counters_and_loses_no_event(kind, raw, caplog):
    with caplog.at_level(logging.WARNING, logger="meerkat_meta"):
        event = parse_agent_event(terminal(kind, usage=raw))
    assert event.usage is None
    if kind == "run_completed":
        assert isinstance(event, RunCompleted)
        assert (event.session_id, event.result, event.structured_output) == (
            "session-1", "done", {"ok": True},
        )
    else:
        assert isinstance(event, TurnCompleted)
        assert event.stop_reason == "end_turn"
    said = said_by_the_sdk(caplog)
    assert len(said) == 1, "the usage left out is said once, not silently"
    assert kind in said[0] and "usage" in said[0]


@pytest.mark.parametrize("kind", ["turn_completed", "run_completed"])
@pytest.mark.parametrize("wrapper", ["agent", "mob"])
def test_a_malformed_usage_does_not_end_a_stream(kind, wrapper, caplog):
    raw = terminal(kind, usage={"input_tokens": 1})
    with caplog.at_level(logging.WARNING, logger="meerkat_meta"):
        if wrapper == "agent":
            envelope = AgentEvent.from_sse(SseEvent(event=kind, data=json.dumps(raw)))
        else:
            envelope = MobEvent.from_sse(SseEvent(event=kind, data=json.dumps({
                "member_id": "agent-1", "payload": raw, "timestamp_ms": 7,
            })))
    assert isinstance(envelope.event, RunCompleted if kind == "run_completed" else TurnCompleted)
    assert envelope.event.usage is None
    assert len(said_by_the_sdk(caplog)) == 1


@pytest.mark.parametrize("accounting", [measured_usage()["accounting"], *MALFORMED_ACCOUNTING])
def test_a_session_total_reads_no_accounting(accounting, caplog):
    # The runtime sends no accounting on a total. A value under that name is
    # one more member the total's type does not have: it is not read, so it
    # can neither be reported nor make the total unfit.
    raw = {"input_tokens": 13720, "output_tokens": 440, "accounting": accounting}
    with caplog.at_level(logging.WARNING, logger="meerkat_meta"):
        event = parse_agent_event(terminal("run_completed", usage=raw))
    assert event.usage == meerkat_meta.CumulativeUsage(13720, 440)
    assert not hasattr(event.usage, "accounting")
    assert said_by_the_sdk(caplog) == []


@pytest.mark.parametrize("fields", [
    {}, {"usage": None}, {"usage": {"input_tokens": 0, "output_tokens": 0}},
])
def test_a_fitting_or_missing_usage_says_nothing(fields, caplog):
    with caplog.at_level(logging.WARNING, logger="meerkat_meta"):
        parse_agent_event(terminal("turn_completed", **fields))
        parse_agent_event(terminal("run_completed", **fields))
    assert said_by_the_sdk(caplog) == []


def test_existing_positional_construction_and_unrelated_events_still_work():
    run = RunCompleted("session-1", "done", {"ok": True})
    turn = TurnCompleted("end_turn")
    assert (run.session_id, run.result, run.structured_output) == (
        "session-1", "done", {"ok": True},
    )
    assert run.__match_args__[:3] == ("session_id", "result", "structured_output")
    assert turn.__match_args__[:1] == ("stop_reason",)
    assert parse_agent_event({"type": "text_delta", "delta": "hello"}) == TextDelta("hello")


def test_usage_is_read_by_pattern_matching_without_the_raw_event():
    turn = parse_agent_event(terminal("turn_completed", usage=measured_usage()))
    match turn:
        case TurnCompleted("end_turn", meerkat_meta.TurnUsage(
            input_tokens=raw_input,
            output_tokens=output,
            accounting=meerkat_meta.ProviderTokenAccounting(
                model=model, presented_tokens=presented,
            ),
        )):
            assert (raw_input, output, model, presented) == (300, 40, "fixture-model", 600)
        case _:
            pytest.fail("a measured turn did not match its typed usage")

    run = parse_agent_event(terminal(
        "run_completed", usage={"input_tokens": 600, "output_tokens": 40},
    ))
    match run:
        case RunCompleted("session-1", "done", {"ok": True}, meerkat_meta.TurnUsage()):
            pytest.fail("a completed run's usage matched as one call's usage")
        case RunCompleted("session-1", "done", {"ok": True}, meerkat_meta.CumulativeUsage() as total):
            assert total == meerkat_meta.CumulativeUsage(600, 40)
        case _:
            pytest.fail("a completed run did not match with its total as the fourth member")

    match parse_agent_event(terminal("turn_completed")):
        case TurnCompleted(usage=None):
            pass
        case _:
            pytest.fail("a turn without usage did not match usage=None")


# ---------------------------------------------------------------------------
# A run that made several model calls
# ---------------------------------------------------------------------------

# The worked example of the runtime's usage accounting reference: one session,
# two runs, no extraction and no compaction. The first run makes three model
# calls (the first two ask for tools, the third closes the run), the second
# run makes one. Per call: raw input, cache write, cache read, presented
# input, output.
CALLS = [
    (1000, 4000, 0, 5000, 200),
    (300, 0, 4000, 4300, 150),
    (120, 0, 4300, 4420, 90),
    (200, 0, 4500, 4700, 60),
]
# What `run_completed` carries after each run: the session's total to date.
SESSION_AFTER_FIRST_RUN = {
    "input_tokens": 13720, "output_tokens": 440,
    "cache_creation_tokens": 4000, "cache_read_tokens": 8300,
}
SESSION_AFTER_SECOND_RUN = {
    "input_tokens": 18420, "output_tokens": 500,
    "cache_creation_tokens": 4000, "cache_read_tokens": 12800,
}


def call_usage(index):
    raw_input, cache_write, cache_read, presented, output = CALLS[index]
    return {
        "input_tokens": raw_input,
        "output_tokens": output,
        "cache_creation_tokens": cache_write,
        "cache_read_tokens": cache_read,
        "accounting": {
            "provider": "anthropic",
            "model": "fixture-model",
            "presented_tokens": presented,
            "convention": "anthropic_disjoint_input_components",
            "aggregation": "sum_disjoint_provider_components",
        },
    }


def turn_completed(stop_reason, usage=None):
    payload = {"type": "turn_completed", "stop_reason": stop_reason}
    if usage is not None:
        payload["usage"] = usage
    return payload


def two_runs_of_one_session():
    return [
        {"type": "run_started", "session_id": "session-1", "prompt": "first"},
        turn_completed("tool_use", call_usage(0)),
        turn_completed("tool_use", call_usage(1)),
        turn_completed("end_turn", call_usage(2)),
        {"type": "run_completed", "session_id": "session-1", "result": "first done",
         "usage": SESSION_AFTER_FIRST_RUN},
        {"type": "run_started", "session_id": "session-1", "prompt": "second"},
        turn_completed("end_turn", call_usage(3)),
        {"type": "run_completed", "session_id": "session-1", "result": "second done",
         "usage": SESSION_AFTER_SECOND_RUN},
    ]


async def read_stream(payloads, wrapper):
    """The typed events an SDK stream yields for ``payloads``."""

    async def wire():
        for index, payload in enumerate(payloads):
            data = payload if wrapper == "agent" else {
                "member_id": "agent-1", "payload": payload, "timestamp_ms": index,
            }
            yield SseEvent(id=str(index), event=payload["type"], data=json.dumps(data))

    event_cls = AgentEvent if wrapper == "agent" else MobEvent
    return [envelope.event async for envelope in EventStream(wire(), event_cls)]


@pytest.mark.asyncio
@pytest.mark.parametrize("wrapper", ["agent", "mob"])
async def test_a_run_of_several_model_calls_reads_each_call_and_the_session_total(wrapper):
    events = await read_stream(two_runs_of_one_session(), wrapper)
    turns = [event for event in events if isinstance(event, TurnCompleted)]
    runs = [event for event in events if isinstance(event, RunCompleted)]

    # Every model call has a typed row of its own, in order.
    assert [row.stop_reason for row in turns] == ["tool_use", "tool_use", "end_turn", "end_turn"]
    assert all(type(row.usage) is meerkat_meta.TurnUsage for row in turns)
    assert [
        (row.usage.input_tokens, row.usage.cache_creation_tokens, row.usage.cache_read_tokens,
         row.usage.accounting.presented_tokens, row.usage.output_tokens)
        for row in turns
    ] == CALLS
    assert {(row.usage.accounting.provider, row.usage.accounting.model) for row in turns} == {
        ("anthropic", "fixture-model"),
    }

    # A completed run carries the session's total to date, exactly as
    # supplied, and its type says so.
    first, second = runs
    assert first.usage == meerkat_meta.CumulativeUsage(13720, 440, 4000, 8300)
    assert second.usage == meerkat_meta.CumulativeUsage(18420, 500, 4000, 12800)

    # On the session's first run that total is what the run's three calls
    # presented and produced: each call's presented input, never its raw
    # `input_tokens`.
    first_run = turns[:3]
    assert first.usage.input_tokens == sum(
        row.usage.accounting.presented_tokens for row in first_run
    )
    assert first.usage.output_tokens == sum(row.usage.output_tokens for row in first_run)
    assert first.usage.input_tokens != sum(row.usage.input_tokens for row in first_run)

    # On the second run it is still the session's total, not that run's share
    # (4700 presented, 60 produced). The share is the difference between the
    # two totals, which is what the run's one call reported.
    last_call = turns[3].usage
    assert (second.usage.input_tokens, second.usage.output_tokens) != (4700, 60)
    assert second.usage.input_tokens - first.usage.input_tokens == 4700
    assert second.usage.output_tokens - first.usage.output_tokens == 60
    assert (last_call.accounting.presented_tokens, last_call.output_tokens) == (4700, 60)


@pytest.mark.asyncio
@pytest.mark.parametrize("wrapper", ["agent", "mob"])
async def test_a_call_that_reported_no_usage_stays_absent_among_measured_calls(wrapper, caplog):
    # The second call's provider sent no usage. Its row carries none, the
    # runtime says so in an event of its own, and the session's total does not
    # move for that call.
    unmeasured = {
        "type": "turn_usage_accounting_unmeasured", "session_id": "session-1",
        "unmeasured": {"provider": "anthropic", "model": "fixture-model"},
    }
    payloads = [
        turn_completed("tool_use", call_usage(0)),
        unmeasured,
        turn_completed("tool_use"),
        turn_completed("end_turn", call_usage(2)),
        {"type": "run_completed", "session_id": "session-1", "result": "done",
         "usage": {"input_tokens": 9420, "output_tokens": 290,
                   "cache_creation_tokens": 4000, "cache_read_tokens": 4300}},
    ]
    with caplog.at_level(logging.WARNING, logger="meerkat_meta"):
        first, marker, second, third, run = await read_stream(payloads, wrapper)

    assert isinstance(marker, UnknownEvent)
    assert marker.data == unmeasured
    assert isinstance(second, TurnCompleted)
    assert second.stop_reason == "tool_use"
    assert second.usage is None, "a call nobody measured is absent, never a row of zeros"
    assert first.usage.accounting.presented_tokens == 5000
    assert third.usage.accounting.presented_tokens == 4420
    assert run.usage == meerkat_meta.CumulativeUsage(9420, 290, 4000, 4300)
    assert said_by_the_sdk(caplog) == []


# ---------------------------------------------------------------------------
# A gateway newer than this SDK
# ---------------------------------------------------------------------------

@pytest.mark.parametrize("kind", ["turn_completed", "run_completed"])
def test_members_this_sdk_does_not_know_do_not_break_the_reader(kind, caplog):
    usage = measured_usage()
    usage["audio_tokens"] = 7
    usage["tiers"] = {"batch": {"input_tokens": "many"}}
    usage["later_member"] = None
    usage["accounting"]["region"] = "elsewhere"
    usage["accounting"]["later_detail"] = [1, {"deep": True}]
    beside_usage = {
        "assistant_message_id": "message-1",
        "terminal_cause_kind": "later_cause",
        "later_member": {"usage": "not a usage"},
    }
    with caplog.at_level(logging.WARNING, logger="meerkat_meta"):
        event = parse_agent_event(terminal(kind, usage=usage, **beside_usage))

    assert said_by_the_sdk(caplog) == []
    assert type(event.usage) is usage_type(kind)
    assert not hasattr(event.usage, "audio_tokens")
    assert not hasattr(event, "later_member")
    if kind == "run_completed":
        counters = {name: measured_usage()[name] for name in COUNTERS}
        assert dataclasses.asdict(event.usage) == counters
        assert (event.session_id, event.result) == ("session-1", "done")
    else:
        assert dataclasses.asdict(event.usage) == measured_usage()
        assert not hasattr(event.usage.accounting, "region")
        assert event.stop_reason == "end_turn"


def test_accounting_strings_this_sdk_does_not_know_are_kept_as_supplied(caplog):
    usage = measured_usage()
    usage["accounting"].update(
        provider="later_provider", convention="later_convention", aggregation="later_aggregation",
    )
    with caplog.at_level(logging.WARNING, logger="meerkat_meta"):
        event = parse_agent_event(terminal("turn_completed", usage=usage))
    accounting = event.usage.accounting
    assert (accounting.provider, accounting.convention, accounting.aggregation) == (
        "later_provider", "later_convention", "later_aggregation",
    )
    assert said_by_the_sdk(caplog) == []


def test_a_turn_usage_without_accounting_keeps_its_counters():
    # Events written before per-call accounting existed carry bare counters.
    event = parse_agent_event(terminal(
        "turn_completed", usage={"input_tokens": 300, "output_tokens": 40},
    ))
    assert event.usage == meerkat_meta.TurnUsage(300, 40)
    assert event.usage.accounting is None


@pytest.mark.parametrize("kind", ["turn_completed", "run_completed"])
def test_a_counter_of_the_whole_wire_range_is_read_exactly(kind):
    # The runtime's counters are unsigned 64-bit integers.
    top = 2**64 - 1
    raw = json.dumps(terminal(kind, usage={"input_tokens": top, "output_tokens": top - 1}))
    event = AgentEvent.from_sse(SseEvent(event=kind, data=raw)).event
    assert (event.usage.input_tokens, event.usage.output_tokens) == (top, top - 1)
