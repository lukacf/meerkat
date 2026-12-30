"""A run result names the skills its session's build left out.

A session starts although one of the skills it was asked to preload does not
resolve: the build leaves that skill out and the run goes on.  On a call that
does not stream, the server's answer says which skills were left out in the
member ``skill_resolution_failures``.  On a streaming call the server says it
with ``skill_resolution_failed`` events, and the SDK fills the same attribute
from the events it saw.  Either way the developer reads one place,
``RunResult.skill_resolution_failures``, which is ``None`` when nothing was
reported.
"""

import asyncio
import json

import pytest

from meerkat import MeerkatClient, SkillKey, SkillResolutionFailure
from meerkat.events import Event, SkillResolutionFailed, TextDelta, parse_event
from meerkat.streaming import EventStream, _StdoutDispatcher

KEY = {
    "source_uuid": "dc256086-0d2f-4f61-a307-320d4148107f",
    "skill_name": "field-notes",
}
REASON = {"reason_type": "not_found", "key": KEY}
FAILED_EVENT = {"type": "skill_resolution_failed", "skill_key": KEY, "reason": REASON}
FAILURE_MEMBER = {"skill_key": KEY, "reason": REASON}

RUN_RESULT = {
    "session_id": "s1",
    "text": "Hello!",
    "turns": 1,
    "tool_calls": 0,
    "usage": {"input_tokens": 10, "output_tokens": 5, "total_tokens": 15},
}


def left_out() -> list[SkillResolutionFailure]:
    """What the run result lists for the one skill that was left out.

    The reason is the one the SDK's own event parser gives for the same raw
    event, so the rows do not depend on how a reason's unset fields default.
    """
    event = parse_event(dict(FAILED_EVENT))
    assert isinstance(event, SkillResolutionFailed)
    assert event.skill_key == SkillKey(
        source_uuid=KEY["source_uuid"], skill_name=KEY["skill_name"]
    )
    assert event.reason is not None
    return [SkillResolutionFailure(skill_key=event.skill_key, reason=event.reason)]


def make_reader(lines: list[str]) -> asyncio.StreamReader:
    """A StreamReader pre-loaded with newline-terminated JSON lines."""
    reader = asyncio.StreamReader()
    for line in lines:
        reader.feed_data((line + "\n").encode())
    reader.feed_eof()
    return reader


def response(request_id: int, result: dict) -> str:
    return json.dumps({"jsonrpc": "2.0", "id": request_id, "result": result})


def event_notification(session_id: str, event: dict, *, seq: int) -> str:
    return json.dumps(
        {
            "jsonrpc": "2.0",
            "method": "session/event",
            "params": {
                "session_id": session_id,
                "event": {
                    "event_id": f"00000000-0000-4000-8000-0000000000{seq:02d}",
                    "source": {"type": "callback"},
                    "seq": seq,
                    "timestamp_ms": 1,
                    "payload": event,
                },
            },
        }
    )


async def streamed(lines: list[str]) -> tuple[list[Event], EventStream]:
    """The events a streaming call yields over ``lines``, and its stream."""
    dispatcher = _StdoutDispatcher(make_reader(lines))
    dispatcher.start()
    stream = EventStream(
        session_id="s1",
        event_queue=dispatcher.subscribe_events("s1"),
        response_future=dispatcher.expect_response(1),
        dispatcher=dispatcher,
        parse_result=MeerkatClient._parse_run_result,
    )
    events: list[Event] = []
    async with stream:
        async for event in stream:
            events.append(event)
    await dispatcher.stop()
    return events, stream


def test_an_answer_that_names_a_skill_left_out_fills_the_run_result() -> None:
    result = MeerkatClient._parse_run_result(
        {**RUN_RESULT, "skill_resolution_failures": [FAILURE_MEMBER]}
    )
    assert result.text == "Hello!"
    assert result.skill_resolution_failures == left_out()


def test_an_answer_without_the_member_reports_nothing() -> None:
    result = MeerkatClient._parse_run_result(dict(RUN_RESULT))
    assert result.skill_resolution_failures is None


@pytest.mark.asyncio
async def test_a_streamed_call_fills_the_run_result_from_the_events_it_saw() -> None:
    events, stream = await streamed(
        [
            event_notification("s1", FAILED_EVENT, seq=1),
            event_notification("s1", {"type": "text_delta", "delta": "Hi"}, seq=2),
            response(1, RUN_RESULT),
        ]
    )
    # The stream still yields the event itself, once.
    assert [type(event) for event in events] == [SkillResolutionFailed, TextDelta]
    assert stream.result.text == "Hello!"
    assert stream.result.skill_resolution_failures == left_out()


@pytest.mark.asyncio
async def test_a_streamed_call_that_saw_no_such_event_reports_nothing() -> None:
    events, stream = await streamed(
        [
            event_notification("s1", {"type": "text_delta", "delta": "Hi"}, seq=1),
            response(1, RUN_RESULT),
        ]
    )
    assert [type(event) for event in events] == [TextDelta]
    assert stream.result.skill_resolution_failures is None


@pytest.mark.asyncio
async def test_a_streamed_call_whose_answer_also_names_the_skill_lists_it_once() -> None:
    events, stream = await streamed(
        [
            event_notification("s1", FAILED_EVENT, seq=1),
            response(1, {**RUN_RESULT, "skill_resolution_failures": [FAILURE_MEMBER]}),
        ]
    )
    assert [type(event) for event in events] == [SkillResolutionFailed]
    assert stream.result.skill_resolution_failures == left_out()


@pytest.mark.asyncio
async def test_the_result_lists_what_the_stream_yielded_and_nothing_else() -> None:
    """An event written after the answer is listed exactly when it was yielded.

    The stream ends at the answer: it yields the events that were queued when
    it saw the answer and waits for no more.  So an event the server writes
    after its answer may or may not be yielded, and the result lists it in
    the one case and not in the other.
    """
    events, stream = await streamed(
        [
            event_notification("s1", {"type": "text_delta", "delta": "Hi"}, seq=1),
            response(1, RUN_RESULT),
            event_notification("s1", FAILED_EVENT, seq=2),
        ]
    )
    yielded = [event for event in events if isinstance(event, SkillResolutionFailed)]
    assert len(yielded) <= 1
    assert stream.result.skill_resolution_failures == (left_out() if yielded else None)
