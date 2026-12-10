"""The near-compaction switch through the configuration methods.

A session whose context nears a compaction is told once, by a system notice
that names the ``memory_handover`` tool. A host that asks for the handover
itself switches the notice off in the realm's configuration:
``compaction.near_notice`` (a boolean, told when the key is absent). The
handover tool stays offered, and what a session records with it is carried
through a compaction either way.

The SDK has no method of its own for this. The switch is a plain mapping
written with ``patch_config`` or ``set_config`` and read with ``get_config``.
These rows drive a client over the transport ``rkat-rpc`` is spoken through
(the lines written to the child's stdin and the lines the read loop parses)
and pin what is written for the switch and what is handed back. What the
server does with the key is pinned by the server's own rows.
"""

from __future__ import annotations

import asyncio
import copy
import json
from collections.abc import AsyncIterator, Callable
from contextlib import asynccontextmanager
from typing import Any

import pytest

from meerkat import MeerkatClient
from meerkat.streaming import _StdoutDispatcher

_Answer = Callable[[str, dict[str, Any]], dict[str, Any]]


class _Stdin:
    """The child's stdin: every line written is one request."""

    def __init__(self, on_request: Callable[[dict[str, Any]], None]) -> None:
        self._on_request = on_request

    def write(self, data: bytes) -> None:
        self._on_request(json.loads(data))

    async def drain(self) -> None:
        return None


class _Process:
    returncode = None

    def __init__(self, stdin: _Stdin) -> None:
        self.stdin = stdin


@asynccontextmanager
async def _connected(
    answer: _Answer,
) -> AsyncIterator[tuple[MeerkatClient, list[dict[str, Any]]]]:
    """A client whose requests ``answer(method, params)`` answers.

    ``answer`` returns the ``result`` member of the response. The second
    value holds every request as the client wrote it.
    """
    stdout = asyncio.StreamReader()
    sent: list[dict[str, Any]] = []

    def on_request(request: dict[str, Any]) -> None:
        sent.append(request)
        response = {
            "jsonrpc": "2.0",
            "id": request["id"],
            **answer(request["method"], request["params"]),
        }
        stdout.feed_data((json.dumps(response) + "\n").encode())

    client = MeerkatClient()
    client._process = _Process(_Stdin(on_request))  # type: ignore[assignment]
    dispatcher = _StdoutDispatcher(stdout)
    client._dispatcher = dispatcher
    dispatcher.start()
    try:
        yield client, sent
    finally:
        await dispatcher.stop()


def _envelope(config: dict[str, Any], generation: int) -> dict[str, Any]:
    return {
        "config": config,
        "generation": generation,
        "realm_id": "team",
        "instance_id": None,
        "backend": "sqlite",
    }


@pytest.mark.asyncio
@pytest.mark.parametrize("told", [False, True])
async def test_patch_config_writes_the_switch_as_given(told: bool) -> None:
    patch = {"compaction": {"near_notice": told}}
    written = _envelope({"compaction": {"near_notice": told}}, 5)

    async with _connected(lambda _method, _params: {"result": written}) as (client, sent):
        result = await client.patch_config(copy.deepcopy(patch), expected_generation=4)

    assert sent == [
        {
            "jsonrpc": "2.0",
            "id": 1,
            "method": "config/patch",
            "params": {"patch": patch, "expected_generation": 4},
        }
    ]
    assert result == written, "the write result is handed back as the server sent it"
    assert result["config"]["compaction"]["near_notice"] is told


@pytest.mark.asyncio
async def test_set_config_writes_a_read_config_with_the_switch_added() -> None:
    stored = {"agent": {"model": "example-model"}, "compaction": {"recent_turn_budget": 6}}
    switched_off = copy.deepcopy(stored)
    switched_off["compaction"]["near_notice"] = False

    def answer(method: str, _params: dict[str, Any]) -> dict[str, Any]:
        if method == "config/get":
            return {"result": _envelope(stored, 4)}
        return {"result": _envelope(switched_off, 5)}

    async with _connected(answer) as (client, sent):
        read = await client.get_config()
        config = copy.deepcopy(read["config"])
        config["compaction"]["near_notice"] = False
        result = await client.set_config(config, expected_generation=read["generation"])

    assert [(request["method"], request["params"]) for request in sent] == [
        ("config/get", {}),
        ("config/set", {"config": switched_off, "expected_generation": 4}),
    ]
    assert result["generation"] == 5
    assert result["config"]["compaction"] == {"recent_turn_budget": 6, "near_notice": False}


@pytest.mark.asyncio
async def test_get_config_returns_a_stored_switch_unchanged() -> None:
    stored = _envelope({"compaction": {"near_notice": False}}, 7)

    async with _connected(lambda _method, _params: {"result": stored}) as (client, sent):
        read = await client.get_config()

    assert [(request["method"], request["params"]) for request in sent] == [("config/get", {})]
    assert read == stored
    assert read["config"]["compaction"]["near_notice"] is False


@pytest.mark.asyncio
async def test_a_null_in_a_patch_is_written_as_null_and_takes_the_statement_back() -> None:
    """``patch_config`` is a JSON merge patch: a ``None`` member is written
    as ``null``, which removes the key. A realm whose key is removed states
    nothing again, and the answer holds no switch."""
    patch = {"compaction": {"near_notice": None}}
    written = _envelope({"compaction": {"recent_turn_budget": 6}}, 6)

    async with _connected(lambda _method, _params: {"result": written}) as (client, sent):
        result = await client.patch_config(copy.deepcopy(patch))

    assert [request["params"] for request in sent] == [{"patch": patch}]
    assert "near_notice" not in result["config"]["compaction"]
