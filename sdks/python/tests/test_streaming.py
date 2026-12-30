"""Tests for the streaming API: _StdoutDispatcher and EventStream."""

import asyncio
import json

import pytest

from meerkat.errors import (
    HostUnavailableError,
    MeerkatError,
    ScopeDeniedError,
    StaleCursorError,
    StaleDeliveryScopeError,
    StaleFenceError,
    meerkat_error_from_jsonrpc_code,
    meerkat_error_from_semantic_code,
)
from meerkat.events import (
    Event,
    TextDelta,
    TurnCompleted,
    TurnStarted,
    Usage,
)
from meerkat.streaming import (
    RPC_STDOUT_LIMIT_BYTES,
    EventStream,
    _StdoutDispatcher,
    _SubscriptionEnd,
    _SubscriptionEvent,
    _SubscriptionItem,
)
from meerkat.types import RunResult


# ---------------------------------------------------------------------------
# Helpers
# ---------------------------------------------------------------------------

def make_reader(lines: list[str]) -> asyncio.StreamReader:
    """Create a StreamReader pre-loaded with newline-terminated JSON lines."""
    reader = asyncio.StreamReader()
    for line in lines:
        if not line.endswith("\n"):
            line += "\n"
        reader.feed_data(line.encode())
    reader.feed_eof()
    return reader


def jline(obj: dict) -> str:
    """Serialize a dict to a JSON line."""
    return json.dumps(obj)


def response(request_id: int, result: dict) -> str:
    return jline({"jsonrpc": "2.0", "id": request_id, "result": result})


def error_response(request_id: int, code: int, message: str) -> str:
    return jline({"jsonrpc": "2.0", "id": request_id, "error": {"code": code, "message": message}})


def agent_event_envelope(
    event: dict, *, event_id: str = "00000000-0000-4000-8000-000000000010"
) -> dict:
    return {
        "event_id": event_id,
        "source": {"type": "callback"},
        "seq": 0,
        "timestamp_ms": 1,
        "payload": event,
    }


def event_notification(session_id: str, event: dict) -> str:
    return jline({
        "jsonrpc": "2.0",
        "method": "session/event",
        "params": {
            "session_id": session_id,
            "event": agent_event_envelope(event),
        },
    })


RUN_RESULT = {
    "session_id": "s1",
    "text": "Hello!",
    "turns": 1,
    "tool_calls": 0,
    "usage": {"input_tokens": 10, "output_tokens": 5, "total_tokens": 15},
}

MULTI_HOST_ERROR_CASES = [
    (
        -32025,
        "SCOPE_DENIED",
        ScopeDeniedError,
        {"required": "live", "presented": ["list", "read_history"]},
        {"required": "live"},
    ),
    (
        -32026,
        "HOST_UNAVAILABLE",
        HostUnavailableError,
        {"host": "host:remote-1", "timeout_ms": 5000},
        {"timeout_ms": -1},
    ),
    (
        -32027,
        "STALE_CURSOR",
        StaleCursorError,
        {"watermark": 42, "generation": 3, "requested": 7},
        {"generation": 3},
    ),
    (
        -32028,
        "STALE_FENCE",
        StaleFenceError,
        {"runtime_id": "runtime-1", "expected": 9, "actual": 8},
        {"runtime_id": 7},
    ),
    (
        -32036,
        "STALE_DELIVERY_SCOPE",
        StaleDeliveryScopeError,
        {"agent_identity": "worker", "expected_session_id": "s-a", "actual_session_id": "s-b"},
        {"agent_identity": "worker"},
    ),
]


def _parse_run_result(data: dict) -> RunResult:
    """Minimal RunResult parser for tests."""
    usage_data = data.get("usage", {})
    return RunResult(
        session_id=data.get("session_id", ""),
        text=data.get("text", ""),
        turns=data.get("turns", 0),
        tool_calls=data.get("tool_calls", 0),
        usage=Usage(
            input_tokens=usage_data.get("input_tokens", 0),
            output_tokens=usage_data.get("output_tokens", 0),
        ),
    )


# ===========================================================================
# _StdoutDispatcher tests
# ===========================================================================

class TestStdoutDispatcher:

    @pytest.mark.parametrize(
        "rpc_code,semantic_code,error_class,details,_malformed",
        MULTI_HOST_ERROR_CASES,
    )
    def test_multi_host_error_factories_map_numeric_and_semantic_codes(
        self, rpc_code, semantic_code, error_class, details, _malformed
    ):
        semantic = meerkat_error_from_semantic_code(
            semantic_code, "typed message", details
        )
        assert isinstance(semantic, error_class)
        assert semantic.details == details

        numeric = meerkat_error_from_jsonrpc_code(
            rpc_code, None, "numeric message", details
        )
        assert isinstance(numeric, error_class)

    @pytest.mark.asyncio
    @pytest.mark.parametrize(
        "rpc_code,semantic_code,error_class,details,_malformed",
        MULTI_HOST_ERROR_CASES,
    )
    async def test_dispatcher_raises_typed_multi_host_errors(
        self, rpc_code, semantic_code, error_class, details, _malformed
    ):
        payload = {
            "jsonrpc": "2.0",
            "id": 1,
            "error": {
                "code": rpc_code,
                "message": "presentation text",
                "data": {
                    "code": semantic_code,
                    "message": "typed message",
                    "details": details,
                },
            },
        }
        reader = make_reader([jline(payload)])
        dispatcher = _StdoutDispatcher(reader)
        dispatcher.start()
        future = dispatcher.expect_response(1)
        with pytest.raises(error_class) as exc_info:
            await asyncio.wait_for(future, timeout=1.0)
        assert exc_info.value.code == semantic_code
        assert exc_info.value.message == "typed message"
        assert exc_info.value.details == details
        await dispatcher.stop()

    @pytest.mark.asyncio
    @pytest.mark.parametrize(
        "rpc_code,semantic_code,_error_class,_details,malformed",
        MULTI_HOST_ERROR_CASES,
    )
    async def test_dispatcher_keeps_malformed_multi_host_details_generic(
        self, rpc_code, semantic_code, _error_class, _details, malformed
    ):
        payload = {
            "jsonrpc": "2.0",
            "id": 1,
            "error": {
                "code": rpc_code,
                "message": "presentation text",
                "data": {
                    "code": semantic_code,
                    "message": "typed message",
                    "details": malformed,
                },
            },
        }
        reader = make_reader([jline(payload)])
        dispatcher = _StdoutDispatcher(reader)
        dispatcher.start()
        future = dispatcher.expect_response(1)
        with pytest.raises(MeerkatError) as exc_info:
            await asyncio.wait_for(future, timeout=1.0)
        assert type(exc_info.value) is MeerkatError
        assert exc_info.value.code == semantic_code
        assert exc_info.value.details == malformed
        await dispatcher.stop()

    def test_jsonrpc_factory_rejects_numeric_semantic_mismatch(self):
        mismatch = meerkat_error_from_jsonrpc_code(
            -32025,
            "HOST_UNAVAILABLE",
            "mismatched envelope",
            {"host": "host:remote-1"},
        )
        assert type(mismatch) is MeerkatError

    def test_member_reload_required_semantic_factory_is_generic_and_distinct(self):
        """#1105: `MEMBER_RELOAD_REQUIRED` reuses the generic `MeerkatError`
        transport (no dedicated subclass, unlike the four multi-host codes)
        while preserving its full structured details, and is distinct from
        `SESSION_BUSY` in both code and category-relevant shape."""
        details = {
            "kind": "mob_member_reload_required",
            "member_id": "m1",
            "reason": "durable commit could not be reconciled with the live shell",
            "retryable": False,
            "authority_retained": True,
            "required_action": "reload_member_registration",
        }
        reload_required = meerkat_error_from_semantic_code(
            "MEMBER_RELOAD_REQUIRED", "typed message", details
        )
        assert type(reload_required) is MeerkatError
        assert reload_required.code == "MEMBER_RELOAD_REQUIRED"
        assert reload_required.details == details
        assert reload_required.details["retryable"] is False
        assert reload_required.details["required_action"] == "reload_member_registration"

        # Same shape via the numeric-code factory (as a corrected transport
        # that threads the semantic code alongside the JSON-RPC number would
        # call it) — the dedicated code is still generic MeerkatError, still
        # distinct from SessionBusy, and its own projections are pinned.
        via_numeric = meerkat_error_from_jsonrpc_code(
            -32029, "MEMBER_RELOAD_REQUIRED", "typed message", details
        )
        assert type(via_numeric) is MeerkatError
        assert via_numeric.code == "MEMBER_RELOAD_REQUIRED"
        assert via_numeric.details == details

        session_busy = meerkat_error_from_semantic_code(
            "SESSION_BUSY", "turn already in progress", {"stage": "turn_active"}
        )
        assert type(session_busy) is MeerkatError
        assert session_busy.code == "SESSION_BUSY"
        assert session_busy.code != reload_required.code
        assert not isinstance(reload_required, type(session_busy)) or type(
            session_busy
        ) is MeerkatError

    @pytest.mark.asyncio
    async def test_member_reload_required_dispatches_with_full_details_preserved(self):
        """End-to-end over the real `_StdoutDispatcher`, using the exact bare
        `structured_data()` wire shape `MobError::MemberReloadRequired`
        actually sends (`error.data` is the bare dict, no `code`/`details`
        wrapper — see `crates/meerkat-mob/src/error.rs`). Proves the dispatcher no
        longer narrows a payload that happens to carry both `reason` and
        richer sibling fields (`retryable`, `required_action`, `kind`) down
        to a bare `reason` string."""
        details = {
            "kind": "mob_member_reload_required",
            "member_id": "m1",
            "reason": "durable commit could not be reconciled with the live shell",
            "retryable": False,
            "authority_retained": True,
            "required_action": "reload_member_registration",
        }
        payload = {
            "jsonrpc": "2.0",
            "id": 1,
            "error": {
                "code": -32029,
                "message": (
                    "member m1 requires a runtime reload before it can accept "
                    "work: durable commit could not be reconciled with the "
                    "live shell"
                ),
                "data": details,
            },
        }
        reader = make_reader([jline(payload)])
        dispatcher = _StdoutDispatcher(reader)
        dispatcher.start()
        future = dispatcher.expect_response(1)
        with pytest.raises(MeerkatError) as exc_info:
            await asyncio.wait_for(future, timeout=1.0)
        err = exc_info.value
        assert type(err) is MeerkatError
        assert err.code == "-32029"
        assert err.details == details
        assert err.details["retryable"] is False
        assert err.details["required_action"] == "reload_member_registration"
        assert err.details["kind"] == "mob_member_reload_required"
        await dispatcher.stop()

    @pytest.mark.asyncio
    async def test_session_busy_mob_dispatch_unchanged_by_reload_required_fix(self):
        """Baseline regression: a SessionBusy-mapped mob lifecycle error
        (`RetirementInProgress`, no `reason` key) must dispatch exactly as
        before the `MemberReloadRequired`-motivated details-preservation fix
        — same code string, same full details dict."""
        details = {
            "kind": "mob_retirement_in_progress",
            "session_id": "s1",
            "stage": "session_archive_and_unregister",
            "deadline_reached": True,
            "retryable": True,
            "authority_retained": True,
        }
        payload = {
            "jsonrpc": "2.0",
            "id": 1,
            "error": {
                "code": -32002,
                "message": "retirement in progress",
                "data": details,
            },
        }
        reader = make_reader([jline(payload)])
        dispatcher = _StdoutDispatcher(reader)
        dispatcher.start()
        future = dispatcher.expect_response(1)
        with pytest.raises(MeerkatError) as exc_info:
            await asyncio.wait_for(future, timeout=1.0)
        err = exc_info.value
        assert type(err) is MeerkatError
        assert err.code == "-32002"
        assert err.details == details
        await dispatcher.stop()

    @pytest.mark.asyncio
    async def test_response_dispatched_to_correct_future(self):
        reader = make_reader([response(1, {"text": "hello"})])
        d = _StdoutDispatcher(reader)
        d.start()
        future = d.expect_response(1)
        result = await asyncio.wait_for(future, timeout=1.0)
        assert result == {"text": "hello"}
        await d.stop()

    @pytest.mark.asyncio
    async def test_corrupted_frame_records_permanent_transport_fault(self):
        reader = make_reader(["this is not json{"])
        d = _StdoutDispatcher(reader)
        d.start()
        pending = d.expect_response(1)
        with pytest.raises(MeerkatError) as exc:
            await asyncio.wait_for(pending, timeout=1.0)
        assert exc.value.code == "PROTOCOL_ERROR"
        # The fault is PERMANENT transport state: later callers must be able to
        # fail closed on it instead of registering futures no read loop will
        # ever resolve.
        assert d.transport_fault is not None
        assert d.transport_fault.code == "PROTOCOL_ERROR"
        await d.stop()

    @pytest.mark.asyncio
    async def test_large_response_line_within_rpc_stdout_limit(self):
        payload = "x" * (128 * 1024)
        reader = asyncio.StreamReader(limit=RPC_STDOUT_LIMIT_BYTES)
        reader.feed_data((response(1, {"data": payload}) + "\n").encode())
        reader.feed_eof()
        d = _StdoutDispatcher(reader)
        d.start()
        future = d.expect_response(1)
        result = await asyncio.wait_for(future, timeout=1.0)
        assert result == {"data": payload}
        await d.stop()

    @pytest.mark.asyncio
    async def test_error_response_rejects_future(self):
        reader = make_reader([error_response(1, -32600, "bad request")])
        d = _StdoutDispatcher(reader)
        d.start()
        future = d.expect_response(1)
        with pytest.raises(MeerkatError, match="bad request"):
            await asyncio.wait_for(future, timeout=1.0)
        await d.stop()

    @pytest.mark.asyncio
    async def test_error_message_string_is_never_parsed_as_typed_error(self):
        # `error.message` is presentation text. A JSON-looking message must
        # NOT be recovered into typed code/message/details — only the typed
        # `error.data` projection carries those.
        embedded = json.dumps({"code": "FOLKLORE", "message": "from-message", "details": {"x": 1}})
        reader = make_reader([error_response(1, -32600, embedded)])
        d = _StdoutDispatcher(reader)
        d.start()
        future = d.expect_response(1)
        with pytest.raises(MeerkatError) as exc_info:
            await asyncio.wait_for(future, timeout=1.0)
        assert exc_info.value.code == "-32600"
        assert exc_info.value.message == embedded
        await d.stop()

    @pytest.mark.asyncio
    async def test_session_restore_rejection_preserves_bare_error_data(self):
        details = {
            "kind": "session_restore_rejected",
            "record": "metadata",
            "retryable": False,
        }
        message = json.dumps({"code": "SESSION_NOT_FOUND", "details": {"retryable": True}})
        payload = {
            "jsonrpc": "2.0",
            "id": 1,
            "error": {"code": -32603, "message": message, "data": details},
        }
        dispatcher = _StdoutDispatcher(make_reader([jline(payload)]))
        dispatcher.start()
        try:
            future = dispatcher.expect_response(1)
            with pytest.raises(MeerkatError) as exc_info:
                await asyncio.wait_for(future, timeout=1.0)
            error = exc_info.value
            assert type(error) is MeerkatError
            assert error.code == "-32603"
            assert error.message == message
            assert error.details == details
            assert error.details["retryable"] is False
        finally:
            await dispatcher.stop()

    @pytest.mark.asyncio
    async def test_error_typed_data_projection_is_used(self):
        payload = {
            "jsonrpc": "2.0",
            "id": 1,
            "error": {
                "code": -32600,
                "message": "presentation text",
                "data": {"code": "TYPED_CODE", "message": "typed message", "details": {"k": "v"}},
            },
        }
        reader = make_reader([jline(payload)])
        d = _StdoutDispatcher(reader)
        d.start()
        future = d.expect_response(1)
        with pytest.raises(MeerkatError) as exc_info:
            await asyncio.wait_for(future, timeout=1.0)
        assert exc_info.value.code == "TYPED_CODE"
        assert exc_info.value.message == "typed message"
        assert exc_info.value.details == {"k": "v"}
        await d.stop()

    @pytest.mark.asyncio
    async def test_notification_dispatched_to_event_queue(self):
        ev = {"type": "text_delta", "delta": "hi"}
        reader = make_reader([event_notification("s1", ev)])
        d = _StdoutDispatcher(reader)
        d.start()
        queue = d.subscribe_events("s1")
        event = await asyncio.wait_for(queue.get(), timeout=1.0)
        assert event == agent_event_envelope(ev)
        await d.stop()

    @pytest.mark.asyncio
    async def test_unsubscribed_notifications_dropped(self):
        """Events for sessions with no subscriber are silently dropped."""
        reader = make_reader([
            event_notification("unknown", {"type": "text_delta", "delta": "x"}),
            response(1, {}),
        ])
        d = _StdoutDispatcher(reader)
        d.start()
        future = d.expect_response(1)
        result = await asyncio.wait_for(future, timeout=1.0)
        assert result == {}
        await d.stop()

    @pytest.mark.asyncio
    async def test_interleaved_events_and_response(self):
        reader = make_reader([
            event_notification("s1", {"type": "turn_started", "turn_number": 0}),
            event_notification("s1", {"type": "text_delta", "delta": "Hello"}),
            event_notification("s1", {"type": "text_complete", "content": "Hello"}),
            response(1, RUN_RESULT),
        ])
        d = _StdoutDispatcher(reader)
        d.start()
        queue = d.subscribe_events("s1")
        future = d.expect_response(1)

        events = []
        while not future.done():
            try:
                ev = await asyncio.wait_for(queue.get(), timeout=0.2)
                if ev is not None:
                    events.append(ev)
            except asyncio.TimeoutError:
                pass
        while not queue.empty():
            ev = queue.get_nowait()
            if ev is not None:
                events.append(ev)

        result = await future
        assert len(events) == 3
        assert events[0]["payload"]["type"] == "turn_started"
        assert events[1]["payload"]["type"] == "text_delta"
        assert events[2]["payload"]["type"] == "text_complete"
        assert result["session_id"] == "s1"
        await d.stop()

    @pytest.mark.asyncio
    async def test_eof_fails_pending_futures(self):
        reader = make_reader([])
        d = _StdoutDispatcher(reader)
        d.start()
        future = d.expect_response(1)
        with pytest.raises(MeerkatError, match="rpc process closed"):
            await asyncio.wait_for(future, timeout=1.0)
        await d.stop()

    @pytest.mark.asyncio
    async def test_eof_sends_sentinel_to_queues(self):
        reader = make_reader([])
        d = _StdoutDispatcher(reader)
        d.start()
        queue = d.subscribe_events("s1")
        sentinel = await asyncio.wait_for(queue.get(), timeout=1.0)
        assert sentinel is None
        await d.stop()

    @pytest.mark.asyncio
    async def test_pending_stream_buffers_then_flushes(self):
        ev1 = {"type": "run_started", "session_id": "new-id", "input": {"kind": "content", "content": "hi"}}
        ev2 = {"type": "text_delta", "delta": "hello"}
        reader = make_reader([
            event_notification("new-id", ev1),
            event_notification("new-id", ev2),
            response(1, {"session_id": "new-id", "text": "done"}),
        ])
        d = _StdoutDispatcher(reader)
        d.start()
        queue = d.subscribe_pending_stream(request_id=1)
        _ = d.expect_response(1)
        e1 = await asyncio.wait_for(queue.get(), timeout=1.0)
        assert e1["payload"]["type"] == "run_started"
        e2 = await asyncio.wait_for(queue.get(), timeout=1.0)
        assert e2["payload"]["type"] == "text_delta"
        await d.stop()

    @pytest.mark.asyncio
    async def test_pending_stream_rejects_other_session_events(self):
        ev_other = {"type": "text_delta", "delta": "wrong"}
        ev_ours = {"type": "text_delta", "delta": "right"}
        reader = make_reader([
            event_notification("other-session", ev_other),
            event_notification("our-session", ev_ours),
            response(1, {"session_id": "our-session", "text": "done"}),
        ])
        d = _StdoutDispatcher(reader)
        d.start()
        queue = d.subscribe_pending_stream(request_id=1)
        _ = d.expect_response(1)
        e = await asyncio.wait_for(queue.get(), timeout=1.0)
        assert e["payload"]["delta"] == "right"
        sentinel = await asyncio.wait_for(queue.get(), timeout=1.0)
        assert sentinel is None
        await d.stop()

    @pytest.mark.asyncio
    async def test_concurrent_pending_streams_bind_independently(self):
        # Two streaming creates may be pending at once; each request's queue
        # binds to exactly its own session_id. Admission is server-owned —
        # there is no client-local singleton invariant.
        reader = make_reader([
            event_notification("sid-a", {"type": "text_delta", "delta": "A"}),
            event_notification("sid-b", {"type": "text_delta", "delta": "B"}),
            response(1, {"session_id": "sid-a", "text": "done-a"}),
            response(2, {"session_id": "sid-b", "text": "done-b"}),
        ])
        d = _StdoutDispatcher(reader)
        d.start()
        queue_a = d.subscribe_pending_stream(request_id=1)
        queue_b = d.subscribe_pending_stream(request_id=2)
        _ = d.expect_response(1)
        _ = d.expect_response(2)
        ea = await asyncio.wait_for(queue_a.get(), timeout=1.0)
        assert ea["payload"]["delta"] == "A"
        eb = await asyncio.wait_for(queue_b.get(), timeout=1.0)
        assert eb["payload"]["delta"] == "B"
        await d.stop()

    @pytest.mark.asyncio
    async def test_pending_stream_rejected_create_fails_closed(self):
        # A server-rejected create tears down only that request's pending
        # stream (None sentinel), leaving concurrent pending streams intact.
        reader = make_reader([
            error_response(1, -32000, "create rejected"),
            event_notification("sid-b", {"type": "text_delta", "delta": "B"}),
            response(2, {"session_id": "sid-b", "text": "done-b"}),
        ])
        d = _StdoutDispatcher(reader)
        d.start()
        queue_a = d.subscribe_pending_stream(request_id=1)
        queue_b = d.subscribe_pending_stream(request_id=2)
        future_a = d.expect_response(1)
        _ = d.expect_response(2)
        sentinel = await asyncio.wait_for(queue_a.get(), timeout=1.0)
        assert sentinel is None
        with pytest.raises(MeerkatError):
            await asyncio.wait_for(future_a, timeout=1.0)
        eb = await asyncio.wait_for(queue_b.get(), timeout=1.0)
        assert eb["payload"]["delta"] == "B"
        await d.stop()

    @pytest.mark.asyncio
    async def test_multiple_sessions_routed_independently(self):
        reader = make_reader([
            event_notification("s1", {"type": "text_delta", "delta": "A"}),
            event_notification("s2", {"type": "text_delta", "delta": "B"}),
        ])
        d = _StdoutDispatcher(reader)
        d.start()
        q1 = d.subscribe_events("s1")
        q2 = d.subscribe_events("s2")
        e1 = await asyncio.wait_for(q1.get(), timeout=1.0)
        e2 = await asyncio.wait_for(q2.get(), timeout=1.0)
        assert e1["payload"]["delta"] == "A"
        assert e2["payload"]["delta"] == "B"
        await d.stop()

    @pytest.mark.asyncio
    async def test_unsubscribe_removes_queue(self):
        reader = make_reader([
            event_notification("s1", {"type": "text_delta", "delta": "A"}),
            response(1, {}),
        ])
        d = _StdoutDispatcher(reader)
        d.start()
        queue = d.subscribe_events("s1")
        d.unsubscribe_events("s1")
        assert "s1" not in d._event_queues
        future = d.expect_response(1)
        result = await asyncio.wait_for(future, timeout=1.0)
        assert result == {}
        await d.stop()

    @pytest.mark.asyncio
    async def test_multiple_responses_dispatched_correctly(self):
        reader = make_reader([
            response(2, {"b": True}),
            response(1, {"a": True}),
        ])
        d = _StdoutDispatcher(reader)
        d.start()
        f1 = d.expect_response(1)
        f2 = d.expect_response(2)
        r2 = await asyncio.wait_for(f2, timeout=1.0)
        r1 = await asyncio.wait_for(f1, timeout=1.0)
        assert r1 == {"a": True}
        assert r2 == {"b": True}
        await d.stop()


# ===========================================================================
# EventStream tests — events are now typed Event objects
# ===========================================================================

class TestEventStream:

    @pytest.mark.asyncio
    async def test_iterate_yields_typed_events(self):
        """Events are parsed into typed dataclasses, not raw dicts."""
        reader = make_reader([
            event_notification("s1", {"type": "turn_started", "turn_number": 1}),
            event_notification("s1", {"type": "text_delta", "delta": "Hi"}),
            response(1, RUN_RESULT),
        ])
        d = _StdoutDispatcher(reader)
        d.start()
        queue = d.subscribe_events("s1")
        future = d.expect_response(1)

        stream = EventStream(
            session_id="s1",
            event_queue=queue,
            response_future=future,
            dispatcher=d,
            parse_result=_parse_run_result,
        )

        events: list[Event] = []
        async with stream:
            async for event in stream:
                events.append(event)
            result = stream.result

        assert len(events) == 2
        assert isinstance(events[0], TurnStarted)
        assert events[0].turn_number == 1
        assert isinstance(events[1], TextDelta)
        assert events[1].delta == "Hi"
        assert result.session_id == "s1"
        assert result.text == "Hello!"
        await d.stop()

    @pytest.mark.asyncio
    async def test_pattern_matching(self):
        """Events support match/case pattern matching."""
        reader = make_reader([
            event_notification("s1", {"type": "text_delta", "delta": "Hi"}),
            event_notification("s1", {"type": "turn_completed", "stop_reason": "end_turn",
                                       "usage": {"input_tokens": 5, "output_tokens": 3}}),
            response(1, RUN_RESULT),
        ])
        d = _StdoutDispatcher(reader)
        d.start()
        queue = d.subscribe_events("s1")
        future = d.expect_response(1)

        stream = EventStream(
            session_id="s1",
            event_queue=queue,
            response_future=future,
            dispatcher=d,
            parse_result=_parse_run_result,
        )

        text_parts: list[str] = []
        final_usage: Usage | None = None
        async with stream:
            async for event in stream:
                match event:
                    case TextDelta(delta=chunk):
                        text_parts.append(chunk)
                    case TurnCompleted(usage=u):
                        final_usage = u

        assert text_parts == ["Hi"]
        assert final_usage is not None
        assert final_usage.input_tokens == 5
        assert final_usage.output_tokens == 3
        await d.stop()

    @pytest.mark.asyncio
    async def test_result_raises_before_iteration(self):
        reader = make_reader([response(1, RUN_RESULT)])
        d = _StdoutDispatcher(reader)
        d.start()
        queue = d.subscribe_events("s1")
        future = d.expect_response(1)

        stream = EventStream(
            session_id="s1",
            event_queue=queue,
            response_future=future,
            dispatcher=d,
            parse_result=_parse_run_result,
        )

        with pytest.raises(MeerkatError, match="Iterate the stream"):
            _ = stream.result

        await d.stop()

    @pytest.mark.asyncio
    async def test_collect_returns_result(self):
        reader = make_reader([
            event_notification("s1", {"type": "text_delta", "delta": "yo"}),
            response(1, RUN_RESULT),
        ])
        d = _StdoutDispatcher(reader)
        d.start()
        queue = d.subscribe_events("s1")
        future = d.expect_response(1)

        stream = EventStream(
            session_id="s1",
            event_queue=queue,
            response_future=future,
            dispatcher=d,
            parse_result=_parse_run_result,
        )

        result = await stream.collect()
        assert result.text == "Hello!"
        await d.stop()

    @pytest.mark.asyncio
    async def test_collect_text_accumulates_deltas(self):
        reader = make_reader([
            event_notification("s1", {"type": "text_delta", "delta": "Hel"}),
            event_notification("s1", {"type": "text_delta", "delta": "lo!"}),
            response(1, RUN_RESULT),
        ])
        d = _StdoutDispatcher(reader)
        d.start()
        queue = d.subscribe_events("s1")
        future = d.expect_response(1)

        stream = EventStream(
            session_id="s1",
            event_queue=queue,
            response_future=future,
            dispatcher=d,
            parse_result=_parse_run_result,
        )

        text, result = await stream.collect_text()
        assert text == "Hello!"
        assert result.text == "Hello!"
        await d.stop()

    @pytest.mark.asyncio
    async def test_context_manager_unsubscribes(self):
        reader = make_reader([response(1, RUN_RESULT)])
        d = _StdoutDispatcher(reader)
        d.start()
        queue = d.subscribe_events("s1")
        future = d.expect_response(1)

        stream = EventStream(
            session_id="s1",
            event_queue=queue,
            response_future=future,
            dispatcher=d,
            parse_result=_parse_run_result,
        )

        result = await stream.collect()
        assert "s1" not in d._event_queues
        await d.stop()

    @pytest.mark.asyncio
    async def test_no_events_before_response(self):
        reader = make_reader([response(1, RUN_RESULT)])
        d = _StdoutDispatcher(reader)
        d.start()
        queue = d.subscribe_events("s1")
        future = d.expect_response(1)

        stream = EventStream(
            session_id="s1",
            event_queue=queue,
            response_future=future,
            dispatcher=d,
            parse_result=_parse_run_result,
        )

        events: list[Event] = []
        async with stream:
            async for event in stream:
                events.append(event)

        assert events == []
        assert stream.result.session_id == "s1"
        await d.stop()



def stream_notification(stream_id: str, event: dict, *, method: str = "session/stream_event") -> str:
    return jline({
        "jsonrpc": "2.0",
        "method": method,
        "params": {"stream_id": stream_id, "event": event},
    })


class TestStandaloneSubscriptions:

    @pytest.mark.asyncio
    async def test_stream_notification_buffered_until_stream_queue_registered(self):
        ev = agent_event_envelope({"type": "text_delta", "delta": "hi"})
        reader = asyncio.StreamReader()
        d = _StdoutDispatcher(reader)
        d.start()
        reader.feed_data((stream_notification("stream-1", ev) + "\n").encode())
        await asyncio.sleep(0)
        queue = d.subscribe_stream("stream-1")
        event = await asyncio.wait_for(queue.get(), timeout=1.0)
        assert event == _SubscriptionEvent(ev, None)
        reader.feed_eof()
        await d.stop()

    @pytest.mark.asyncio
    async def test_stream_notifications_buffered_until_stream_queue_registered_preserve_order(self):
        ev1 = agent_event_envelope(
            {"type": "text_delta", "delta": "hi"},
            event_id="00000000-0000-4000-8000-000000000011",
        )
        ev2 = agent_event_envelope(
            {"type": "text_delta", "delta": "there"},
            event_id="00000000-0000-4000-8000-000000000012",
        )
        reader = asyncio.StreamReader()
        d = _StdoutDispatcher(reader)
        d.start()
        reader.feed_data((stream_notification("stream-1", ev1) + "\n").encode())
        reader.feed_data((stream_notification("stream-1", ev2) + "\n").encode())
        await asyncio.sleep(0)
        queue = d.subscribe_stream("stream-1")
        first = await asyncio.wait_for(queue.get(), timeout=1.0)
        second = await asyncio.wait_for(queue.get(), timeout=1.0)
        assert first == _SubscriptionEvent(ev1, None)
        assert second == _SubscriptionEvent(ev2, None)
        reader.feed_eof()
        await d.stop()

    @pytest.mark.asyncio
    async def test_stream_end_buffered_until_stream_queue_registered(self):
        reader = asyncio.StreamReader()
        d = _StdoutDispatcher(reader)
        d.start()
        reader.feed_data((jline({
            "jsonrpc": "2.0",
            "method": "session/stream_end",
            "params": {"stream_id": "stream-1", "ended": True, "outcome": "remote_end"},
        }) + "\n").encode())
        await asyncio.sleep(0)
        queue = d.subscribe_stream("stream-1")
        event = await asyncio.wait_for(queue.get(), timeout=1.0)
        expected = {
            "stream_id": "stream-1",
            "ended": True,
            "outcome": "remote_end",
        }
        assert event == _SubscriptionEnd(expected)
        assert d.stream_terminal("stream-1") == expected

        from meerkat.streaming import EventSubscription

        subscription = EventSubscription(
            stream_id="stream-1",
            event_queue=queue,
            dispatcher=d,
            close_remote=lambda _stream_id: asyncio.sleep(0),
            parse_event_fn=lambda event: event,
        )
        assert subscription.terminal_outcome == expected
        reader.feed_eof()
        await d.stop()

    @pytest.mark.asyncio
    async def test_stream_notification_dispatched_to_stream_queue(self):
        ev = agent_event_envelope({"type": "text_delta", "delta": "hi"})
        reader = make_reader([stream_notification("stream-1", ev)])
        d = _StdoutDispatcher(reader)
        d.start()
        queue = d.subscribe_stream("stream-1")
        event = await asyncio.wait_for(queue.get(), timeout=1.0)
        assert event == _SubscriptionEvent(ev, None)
        await d.stop()

    @pytest.mark.asyncio
    async def test_event_subscription_context_manager_closes_stream(self):
        queue: asyncio.Queue[_SubscriptionItem] = asyncio.Queue()
        queue.put_nowait(_SubscriptionEvent(
            agent_event_envelope({"type": "text_delta", "delta": "hi"}), None,
        ))
        dispatcher = type("Dispatcher", (), {"unsubscribe_stream": lambda self, _sid: None})()
        closed = []

        async def close_remote(stream_id: str):
            closed.append(stream_id)

        from meerkat.streaming import EventSubscription

        async with EventSubscription(
            stream_id="stream-1",
            event_queue=queue,
            dispatcher=dispatcher,
            close_remote=close_remote,
            parse_event_fn=lambda raw: raw["payload"]["delta"],
        ) as subscription:
            seen = []
            async for event in subscription:
                seen.append(event)
                break

        assert seen == ["hi"]
        assert closed == ["stream-1"]

    @pytest.mark.asyncio
    async def test_event_subscription_close_awaits_server_authority(self):
        # Stream-close authority is server-owned: a rejected close must
        # propagate the typed error and leave the subscription open (no
        # local closed state, no queue sentinel). Only an accepted close
        # flips closed terminal state.
        queue: asyncio.Queue[_SubscriptionItem] = asyncio.Queue()
        unsubscribed = []
        dispatcher = type(
            "Dispatcher",
            (),
            {"unsubscribe_stream": lambda self, sid: unsubscribed.append(sid)},
        )()

        async def rejecting_close(_stream_id: str):
            raise MeerkatError("STREAM_CLOSE_REJECTED", "server said no")

        from meerkat.streaming import EventSubscription

        subscription = EventSubscription(
            stream_id="stream-1",
            event_queue=queue,
            dispatcher=dispatcher,
            close_remote=rejecting_close,
            parse_event_fn=lambda raw: raw,
        )
        with pytest.raises(MeerkatError, match="server said no"):
            await subscription.close()
        assert subscription._closed is False  # noqa: SLF001
        assert unsubscribed == []
        assert queue.empty(), "rejected close must not end the local queue"

        # An accepted close flips closed state and ends the queue.
        accepted = []

        async def accepting_close(stream_id: str):
            accepted.append(stream_id)

        subscription._close_remote = accepting_close  # noqa: SLF001
        await subscription.close()
        assert accepted == ["stream-1"]
        assert subscription._closed is True  # noqa: SLF001
        assert unsubscribed == ["stream-1"]
        assert (await asyncio.wait_for(queue.get(), timeout=1.0)) is None
