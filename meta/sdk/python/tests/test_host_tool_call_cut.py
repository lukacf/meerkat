"""The time limit of a host tool call, and its cut, on the host side.

The gateway waits for the answer to ``callback/call_tool`` for a limited
time. It says with every call what the call has left (``time_limit_ms``),
advertises its own limit in the ``accepted`` answer of ``meta/init``
(``host_tool_call_time_limit_ms``), and tells the host when it stopped waiting
at a time bound (``callback/call_tool/cut``, with the call's id, the reason
and the bound).

The SDK passes the call to a handler that declares a ``call`` parameter,
cancels the handler of a cut call with the typed cut set first, sends no
answer for it, and reports the gateway's limit on the runtime. Its own wait
for a handler stays as the backstop, and names itself as the reason.
"""
from __future__ import annotations

import asyncio
import json
import logging
import threading
import time
from typing import Any
from unittest.mock import MagicMock, patch

import pytest

import meerkat_meta
from meerkat_meta._transport import PersistentTransport
from meerkat_meta.agent_builder import CallbackDispatcher
from meerkat_meta.models import SessionBuildOptions
from meerkat_meta.runtime import MetaRuntime

CUT_METHOD = "callback/call_tool/cut"
GATEWAY_LIMIT = "host_tool_call_time_limit"


class _Calls:
    """What the host's tool handlers saw, in order."""

    def __init__(self) -> None:
        self.started = asyncio.Event()
        self.ended = asyncio.Event()
        #: The ``call`` each handler received (``None`` when it declares none).
        self.calls: list[Any] = []
        #: How each handler ended: ``("returned", value)`` or
        #: ``("cancelled", the call's cut at that moment)``.
        self.ends: list[tuple[str, Any]] = []


def _slow_tool(seen: _Calls, *, takes_call: bool):
    """A tool that works until it is cancelled."""

    async def work(call: Any) -> str:
        seen.calls.append(call)
        seen.started.set()
        try:
            await asyncio.Event().wait()
        except asyncio.CancelledError:
            seen.ends.append(("cancelled", getattr(call, "cut", None)))
            seen.ended.set()
            raise
        return "unreachable"

    if takes_call:

        async def slow(args: dict[str, Any], call: Any = None) -> str:
            return await work(call)

        return slow

    async def slow_without_call(args: dict[str, Any]) -> str:
        return await work(None)

    return slow_without_call


class _Builder:
    def __init__(self, tools: dict[str, Any]) -> None:
        self.tools = tools

    async def build_agent(self, opts: SessionBuildOptions) -> None:
        for name, handler in self.tools.items():
            opts.register_tool(name, handler)


async def _host(tools: dict[str, Any]) -> tuple[PersistentTransport, list[dict[str, Any]]]:
    """A transport wired to a dispatcher that serves ``tools`` in the build
    scope ``s1``, and every line it writes to the gateway."""
    dispatcher = CallbackDispatcher()
    dispatcher.register_builder(_Builder(tools))
    await dispatcher.handle_callback("callback/build_agent", {"options": {"scope_id": "s1"}})
    transport = PersistentTransport("unused")
    transport._loop = asyncio.get_running_loop()
    transport.set_callback_handler(dispatcher.handle_callback)
    written: list[dict[str, Any]] = []
    transport._write_line = lambda obj, **_: written.append(obj)  # type: ignore[method-assign]
    return transport, written


def _call_tool(transport: PersistentTransport, callback_id: str, tool: str, **params: Any) -> None:
    """The gateway sends one ``callback/call_tool``."""
    transport._read_line(
        _line(
            {
                "jsonrpc": "2.0",
                "id": callback_id,
                "method": "callback/call_tool",
                "params": {"scope_id": "s1", "tool": tool, "arguments": {}, **params},
            }
        )
    )


def _cut(transport: PersistentTransport, callback_id: str, tool: str, reason: str, limit_ms: int) -> None:
    """The gateway tells the host it stopped waiting for one call."""
    transport._read_line(
        _line(
            {
                "jsonrpc": "2.0",
                "method": CUT_METHOD,
                "params": {
                    "callback_id": callback_id,
                    "scope_id": "s1",
                    "tool": tool,
                    "reason": reason,
                    "limit_ms": limit_ms,
                },
            }
        )
    )


def _line(message: dict[str, Any]) -> bytes:
    """One line of the gateway's standard output."""
    return (json.dumps(message) + "\n").encode("utf-8")


async def _within(event: asyncio.Event, seconds: float = 5.0) -> bool:
    try:
        await asyncio.wait_for(event.wait(), seconds)
    except asyncio.TimeoutError:
        return False
    return True


async def _callback_threads_ended(seconds: float = 5.0) -> bool:
    """Whether every thread that waits for a callback's result has ended."""
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        if not any(thread.name == "meta-callback" for thread in threading.enumerate()):
            return True
        await asyncio.sleep(0.01)
    return False


async def _end_leftover_handlers() -> None:
    """Cancel handlers a failed row left running, so its threads end."""
    current = asyncio.current_task()
    leftover = [task for task in asyncio.all_tasks() if task is not current]
    for task in leftover:
        task.cancel()
    await asyncio.gather(*leftover, return_exceptions=True)


@pytest.mark.asyncio
async def test_a_cut_cancels_the_handler_with_the_typed_cut_and_sends_no_answer(
    caplog: pytest.LogCaptureFixture,
) -> None:
    seen = _Calls()
    transport, written = await _host({"slow": _slow_tool(seen, takes_call=True)})
    try:
        with caplog.at_level(logging.WARNING, logger="meerkat_meta"):
            _call_tool(transport, "cb-1", "slow", time_limit_ms=119_950)
            assert await _within(seen.started), "the handler starts"
            call = seen.calls[0]
            assert call is not None, "a handler that declares `call` receives the call"
            assert (call.tool, call.time_limit_ms, call.cut) == ("slow", 119_950, None)

            _cut(transport, "cb-1", "slow", GATEWAY_LIMIT, 120_000)
            assert await _within(seen.ended), "the cut cancels the handler"
            assert await _callback_threads_ended(), "the call's wait ends with the cut"

        # The cut was set before the task was cancelled, typed.
        assert seen.ends == [
            ("cancelled", meerkat_meta.HostToolCallCut(reason=GATEWAY_LIMIT, limit_ms=120_000))
        ]
        assert call.cut == meerkat_meta.HostToolCallCut(reason=GATEWAY_LIMIT, limit_ms=120_000)
        assert call.cut.reason == meerkat_meta.HostToolCallCut.HOST_TOOL_CALL_TIME_LIMIT
        # The gateway no longer waits: nothing is answered.
        assert written == []
        # One warning, about the cut, with the tool, the reason and the bound.
        warnings = [record.getMessage() for record in caplog.records]
        assert len(warnings) == 1, warnings
        assert all(part in warnings[0] for part in ("slow", GATEWAY_LIMIT, "120000")), warnings
    finally:
        await _end_leftover_handlers()


@pytest.mark.asyncio
async def test_a_handler_without_a_call_parameter_is_cancelled_the_same_way() -> None:
    seen = _Calls()
    transport, written = await _host({"slow": _slow_tool(seen, takes_call=False)})
    try:
        _call_tool(transport, "cb-1", "slow", time_limit_ms=120_000)
        assert await _within(seen.started)
        _cut(transport, "cb-1", "slow", "tool_timeout", 2_000)
        assert await _within(seen.ended), "the cut cancels the handler"
        assert await _callback_threads_ended()
        assert seen.ends == [("cancelled", None)]
        assert written == []
    finally:
        await _end_leftover_handlers()


@pytest.mark.asyncio
async def test_a_cut_ends_only_the_call_it_names() -> None:
    first, second = _Calls(), _Calls()
    release = asyncio.Event()

    async def answers(args: dict[str, Any], call: Any = None) -> str:
        first.calls.append(call)
        first.started.set()
        await release.wait()
        return "done"

    transport, written = await _host(
        {"answers": answers, "slow": _slow_tool(second, takes_call=True)}
    )
    try:
        _call_tool(transport, "cb-1", "answers", time_limit_ms=120_000)
        _call_tool(transport, "cb-2", "slow", time_limit_ms=120_000)
        assert await _within(first.started) and await _within(second.started)

        _cut(transport, "cb-2", "slow", GATEWAY_LIMIT, 120_000)
        assert await _within(second.ended), "the named call is cut"
        assert first.calls[0].cut is None, "the other call stands"

        release.set()
        assert await _callback_threads_ended()
        assert written == [{"jsonrpc": "2.0", "id": "cb-1", "result": {"content": "done"}}]
    finally:
        await _end_leftover_handlers()


@pytest.mark.asyncio
async def test_a_cut_for_a_call_that_already_answered_changes_nothing(
    caplog: pytest.LogCaptureFixture,
) -> None:
    received: list[Any] = []

    async def quick(args: dict[str, Any], call: Any = None) -> str:
        received.append(call)
        return "done"

    transport, written = await _host({"quick": quick})
    with caplog.at_level(logging.WARNING, logger="meerkat_meta"):
        _call_tool(transport, "cb-1", "quick", time_limit_ms=120_000)
        assert await _callback_threads_ended()
        assert written == [{"jsonrpc": "2.0", "id": "cb-1", "result": {"content": "done"}}]

        # A late notification names a call the host no longer has.
        _cut(transport, "cb-1", "quick", GATEWAY_LIMIT, 120_000)
        await asyncio.sleep(0.05)
    assert received[0].cut is None
    assert len(written) == 1, "nothing more is written"
    assert caplog.records == [], [record.getMessage() for record in caplog.records]


@pytest.mark.asyncio
async def test_a_call_without_a_time_limit_and_a_direct_call_still_receive_the_call() -> None:
    received: list[Any] = []

    async def quick(args: dict[str, Any], call: Any = None) -> str:
        received.append(call)
        return "done"

    transport, written = await _host({"quick": quick})
    # An older gateway names no limit.
    _call_tool(transport, "cb-1", "quick")
    assert await _callback_threads_ended()
    assert (received[0].tool, received[0].time_limit_ms, received[0].cut) == ("quick", None, None)
    assert written[0]["result"] == {"content": "done"}

    # A host that calls the dispatcher itself, outside a transport.
    dispatcher = CallbackDispatcher()
    dispatcher.register_builder(_Builder({"quick": quick}))
    await dispatcher.handle_callback("callback/build_agent", {"options": {"scope_id": "s1"}})
    result = await dispatcher.handle_callback(
        "callback/call_tool",
        {"scope_id": "s1", "tool": "quick", "arguments": {}, "time_limit_ms": 5_000},
    )
    assert result == {"content": "done"}
    assert (received[1].tool, received[1].time_limit_ms, received[1].cut) == ("quick", 5_000, None)


@pytest.mark.asyncio
async def test_the_sdks_own_wait_is_the_backstop_and_names_itself() -> None:
    seen = _Calls()
    transport, written = await _host({"slow": _slow_tool(seen, takes_call=True)})
    try:
        with patch("meerkat_meta._transport._PROVIDER_CALLBACK_COMPLETION_SECONDS", 0.05):
            _call_tool(transport, "cb-1", "slow")
            assert await _within(seen.ended), "the SDK's own wait cancels the handler"
            assert await _callback_threads_ended()
        cut = seen.ends[0][1]
        assert cut is not None, "the backstop sets a typed cut as well"
        assert cut.reason == meerkat_meta.HostToolCallCut.HOST_COMPLETION_DEADLINE
        assert cut.limit_ms == 50
        # Unlike a cut the gateway made, the backstop answers: a gateway that
        # tells of no cut is still waiting.
        assert len(written) == 1 and written[0]["id"] == "cb-1"
        assert written[0]["error"]["code"] == -32000
    finally:
        await _end_leftover_handlers()


def _initialized(result: dict[str, Any]) -> PersistentTransport:
    transport = PersistentTransport("unused")
    transport._ensure_running = lambda: None  # type: ignore[method-assign]
    transport._send_sync_running = MagicMock(  # type: ignore[method-assign]
        return_value={"jsonrpc": "2.0", "id": "init", "result": result}
    )
    transport.send_sync({"jsonrpc": "2.0", "id": "init", "method": "meta/init", "params": {}})
    return transport


@pytest.mark.parametrize(
    "result, expected",
    [
        ({"init_state": "accepted", "host_tool_call_time_limit_ms": 120_000}, 120_000),
        ({"init_state": "accepted", "host_tool_call_time_limit_ms": 45_000}, 45_000),
        ({"init_state": "accepted", "host_tool_call_time_limit_ms": "120000"}, None),
        ({"init_state": "accepted", "host_tool_call_time_limit_ms": 0}, None),
        ({"init_state": "accepted", "host_tool_call_time_limit_ms": True}, None),
        ({"init_state": "accepted"}, None),
    ],
    ids=["stock", "another-gateway", "not-a-number", "zero", "boolean", "not-advertised"],
)
def test_the_runtime_reports_the_gateways_host_tool_call_time_limit(
    result: dict[str, Any], expected: int | None
) -> None:
    assert MetaRuntime(None, _initialized(result)).host_tool_call_time_limit_ms == expected


def test_a_runtime_without_a_gateway_reports_no_limit_and_a_new_gateway_inherits_none() -> None:
    assert MetaRuntime(None, None).host_tool_call_time_limit_ms is None
    assert MetaRuntime(None, PersistentTransport("unused")).host_tool_call_time_limit_ms is None

    transport = _initialized({"init_state": "accepted", "host_tool_call_time_limit_ms": 120_000})
    process = MagicMock()
    process.poll.return_value = None
    process.stdout.readline.return_value = b""
    with patch("meerkat_meta._transport.subprocess.Popen", return_value=process):
        transport.start()
    assert MetaRuntime(None, transport).host_tool_call_time_limit_ms is None
    transport._process = None


def test_the_cut_types_are_exported() -> None:
    for name in ("HostToolCall", "HostToolCallCut", "ToolCallDedupeKey"):
        assert hasattr(meerkat_meta, name) and name in meerkat_meta.__all__
