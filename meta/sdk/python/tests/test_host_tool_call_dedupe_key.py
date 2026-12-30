"""The dedupe key of a host tool call, on the host side.

A call an agent's run makes in a tool round has a dedupe key: the run, the
round, the call's id, and a digest of the tool's name and the call's
arguments. Delivery is at least once: a run that is resumed after a restart
sends the calls of a round whose results were not committed again, under the
same key. The gateway sends the key with ``callback/call_tool`` as
``dedupe_key``.

The SDK hands it to a handler that declares a ``call`` parameter, typed, as
:attr:`HostToolCall.dedupe_key`. A call without a key (one made outside a
tool round, or one sent by a gateway that sends none) reads as ``None``, and
so does a key that is not complete: the key is advisory and never fails a
call. A handler that does not declare ``call`` is served as before.
"""
from __future__ import annotations

import asyncio
import json
from typing import Any

import pytest

import meerkat_meta
from meerkat_meta._transport import PersistentTransport
from meerkat_meta.agent_builder import CallbackDispatcher
from meerkat_meta.models import SessionBuildOptions

_KEY = {
    "run_id": "0199f3a2-5c1d-7e4b-9a10-3f6d2b8c4e71",
    "round": 2,
    "call_id": "toolu_01JX4PQ8V2",
    "call_digest": "e979128b57a17e7b86ca9fb7cc3fef6e145fefecccb9cfdd01ff1de0736f8403",
}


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
    line = json.dumps(
        {
            "jsonrpc": "2.0",
            "id": callback_id,
            "method": "callback/call_tool",
            "params": {"scope_id": "s1", "tool": tool, "arguments": {}, **params},
        }
    )
    transport._read_line((line + "\n").encode("utf-8"))


async def _answers(written: list[dict[str, Any]], count: int, seconds: float = 5.0) -> None:
    """Wait until the host has written ``count`` answers."""
    deadline = asyncio.get_running_loop().time() + seconds
    while len(written) < count:
        assert asyncio.get_running_loop().time() < deadline, written
        await asyncio.sleep(0.01)


def _keeping(calls: list[Any]):
    """A tool whose handler declares ``call`` and keeps what it was given."""

    async def tool(args: dict[str, Any], call: Any = None) -> str:
        calls.append(call)
        return "done"

    return tool


@pytest.mark.asyncio
async def test_a_handler_that_declares_call_receives_the_calls_dedupe_key() -> None:
    calls: list[Any] = []
    transport, written = await _host({"charge": _keeping(calls)})

    _call_tool(transport, "cb-1", "charge", dedupe_key=_KEY, time_limit_ms=119_950)
    await _answers(written, 1)

    assert len(calls) == 1
    key = calls[0].dedupe_key
    assert isinstance(key, meerkat_meta.ToolCallDedupeKey), key
    assert key == meerkat_meta.ToolCallDedupeKey(
        run_id=_KEY["run_id"],
        round=2,
        call_id=_KEY["call_id"],
        call_digest=_KEY["call_digest"],
    )
    # The call's other facts are as before, and the handler's answer is sent.
    assert calls[0].tool == "charge"
    assert calls[0].time_limit_ms == 119_950
    assert written[0]["id"] == "cb-1"
    assert "error" not in written[0], written[0]


@pytest.mark.asyncio
async def test_a_call_sent_again_carries_a_key_that_equals_the_first() -> None:
    """The gateway sends a call again after a restart as a new request with
    the same key: the two keys are equal and hash alike, so a host that
    records the key with the effect finds it again."""
    calls: list[Any] = []
    transport, written = await _host({"charge": _keeping(calls)})

    _call_tool(transport, "cb-1", "charge", dedupe_key=_KEY)
    _call_tool(transport, "cb-7", "charge", dedupe_key=dict(_KEY))
    await _answers(written, 2)

    first, again = (call.dedupe_key for call in calls)
    assert first is not None
    assert first == again
    assert len({first, again}) == 1


@pytest.mark.asyncio
async def test_a_call_without_a_key_reads_as_none() -> None:
    calls: list[Any] = []
    transport, written = await _host({"charge": _keeping(calls)})

    _call_tool(transport, "cb-1", "charge")
    await _answers(written, 1)

    assert calls[0].dedupe_key is None
    assert "error" not in written[0], written[0]


@pytest.mark.asyncio
@pytest.mark.parametrize(
    "key",
    [
        "0199f3a2",
        {},
        {name: value for name, value in _KEY.items() if name != "run_id"},
        {name: value for name, value in _KEY.items() if name != "call_digest"},
        {**_KEY, "run_id": 7},
        {**_KEY, "round": "2"},
        {**_KEY, "round": True},
        {**_KEY, "round": -1},
        {**_KEY, "call_id": None},
        {**_KEY, "call_digest": 5},
    ],
)
async def test_a_key_that_is_not_complete_reads_as_none_and_the_call_runs(key: Any) -> None:
    calls: list[Any] = []
    transport, written = await _host({"charge": _keeping(calls)})

    _call_tool(transport, "cb-1", "charge", dedupe_key=key)
    await _answers(written, 1)

    assert calls[0].dedupe_key is None
    assert "error" not in written[0], written[0]


@pytest.mark.asyncio
async def test_members_a_newer_gateway_adds_to_a_key_are_ignored() -> None:
    calls: list[Any] = []
    transport, written = await _host({"charge": _keeping(calls)})

    _call_tool(transport, "cb-1", "charge", dedupe_key={**_KEY, "attempt": 3})
    await _answers(written, 1)

    assert calls[0].dedupe_key == meerkat_meta.ToolCallDedupeKey.from_wire(_KEY)
    assert calls[0].dedupe_key is not None


@pytest.mark.asyncio
async def test_a_handler_that_declares_no_call_is_served_when_the_request_carries_a_key() -> None:
    """A host written before the key existed: its handler takes the
    arguments only, and a request that carries a key is served the same."""
    seen: list[dict[str, Any]] = []

    async def charge(args: dict[str, Any]) -> str:
        seen.append(args)
        return "charged"

    transport, written = await _host({"charge": charge})

    _call_tool(transport, "cb-1", "charge", dedupe_key=_KEY)
    await _answers(written, 1)

    assert seen == [{}]
    assert written[0]["id"] == "cb-1"
    assert "error" not in written[0], written[0]
