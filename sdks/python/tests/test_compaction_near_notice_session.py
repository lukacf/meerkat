"""The near-compaction switch through the SDK, against a real ``rkat-rpc``.

A session whose context nears a compaction is told once, by a system notice
that names the ``memory_handover`` tool. An operator with no Rust host of
their own switches that notice off through this SDK alone: ``patch_config``
writes ``compaction.near_notice = false`` into the realm's configuration, and
a session of the realm is then told nothing while it is still offered the
tool. A realm that states nothing is told as before.

The rows start the built ``rkat-rpc`` over a state root of their own. The
model is scripted: a chat-completions server inside the test, declared to
the realm as a self-hosted model, answers every request with one sentence
and reports an input size close to the realm's compaction threshold. No
provider is called and no key is read.

The binary is the caller's, built from this tree and named exactly. It is
the ``rkat-rpc`` the suite's other scripted-model rows drive, taken by the
name those rows gave it, ``MEERKAT_SKILL_RESOURCES_RPC``: one built binary
serves both, and a lane that names it runs both. ``MEERKAT_BIN_PATH`` is not
read here: the client under test reads it wherever a row gives it no binary,
so a lane that names it for the whole suite changes what other rows start.
Without the name the rows are skipped with their reason; with
``MEERKAT_REQUIRE_SKILL_RESOURCES_ROWS=1`` they fail instead.
"""

from __future__ import annotations

import asyncio
import json
import os
from collections.abc import AsyncIterator
from contextlib import asynccontextmanager
from pathlib import Path
from typing import Any

import pytest

from meerkat import MeerkatClient

_RPC = "MEERKAT_SKILL_RESOURCES_RPC"
_REQUIRE = "MEERKAT_REQUIRE_SKILL_RESOURCES_ROWS"

_MODEL = "scripted-model"
_HANDOVER_TOOL = "memory_handover"
# The first words of the notice a session is given when a compaction is near.
_NOTICE = "Your context is close to being compacted"
# The realm's compaction threshold, and the input size the scripted model
# reports for every request: past three quarters of the threshold, where a
# session is told, and short of the threshold, where it would compact.
_THRESHOLD_TOKENS = 100_000
_NEAR_TOKENS = 80_000
_TURN_SECONDS = 120.0

# Names a child process must not inherit: a provider key would give the
# session a second route, and the rows prove the scripted one.
_PROVIDER_KEYS = (
    "ANTHROPIC_API_KEY",
    "RKAT_ANTHROPIC_API_KEY",
    "OPENAI_API_KEY",
    "RKAT_OPENAI_API_KEY",
    "GEMINI_API_KEY",
    "RKAT_GEMINI_API_KEY",
    "GOOGLE_API_KEY",
    "RKAT_TEST_CLIENT",
)


def _binary() -> str:
    """The exact ``rkat-rpc`` under test, or no run."""
    named = os.environ.get(_RPC, "").strip()
    if not named:
        reason = (
            "NOT RUN, so these rows cover nothing here: they need rkat-rpc built "
            f"from this tree, named by {_RPC}"
        )
        if os.environ.get(_REQUIRE, "").strip() == "1":
            pytest.fail(reason)
        pytest.skip(reason)
    assert os.access(named, os.X_OK), f"{_RPC} is not an executable: {named}"
    return named


def _sse(value: dict[str, Any]) -> str:
    return f"data: {json.dumps(value)}\n\n"


class _ScriptedChat:
    """An OpenAI-compatible chat-completions server with a scripted model.

    Every request is answered with one sentence, and its usage reports
    ``_NEAR_TOKENS`` input tokens. Each request is kept as it was received.
    """

    def __init__(self) -> None:
        self.requests: list[dict[str, Any]] = []
        self._server: asyncio.AbstractServer | None = None
        self.port = 0

    async def start(self) -> None:
        self._server = await asyncio.start_server(self._serve, "127.0.0.1", 0)
        self.port = self._server.sockets[0].getsockname()[1]

    async def stop(self) -> None:
        if self._server is not None:
            self._server.close()
            await self._server.wait_closed()

    async def _serve(
        self, reader: asyncio.StreamReader, writer: asyncio.StreamWriter
    ) -> None:
        try:
            head = (await reader.readuntil(b"\r\n\r\n")).decode("latin-1")
            length = 0
            for line in head.split("\r\n"):
                name, _, value = line.partition(":")
                if name.strip().lower() == "content-length":
                    length = int(value.strip())
            self.requests.append(json.loads(await reader.readexactly(length)))
            body = (
                _sse({"choices": [{"delta": {"content": "Done."}, "finish_reason": None}]})
                + _sse({"choices": [{"delta": {}, "finish_reason": "stop"}]})
                + _sse(
                    {
                        "choices": [],
                        "usage": {"prompt_tokens": _NEAR_TOKENS, "completion_tokens": 5},
                    }
                )
                + "data: [DONE]\n\n"
            ).encode()
            writer.write(
                b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n"
                + f"content-length: {len(body)}\r\nconnection: close\r\n\r\n".encode()
                + body
            )
            await writer.drain()
        finally:
            writer.close()

    def offered(self, request: int) -> list[str]:
        """The tool names the model was offered in the request of that index."""
        return [
            tool["function"]["name"] for tool in self.requests[request].get("tools") or []
        ]

    def notices(self, request: int) -> int:
        """How often the request of that index holds the notice."""
        return json.dumps(self.requests[request].get("messages") or []).count(_NOTICE)


def _scripted_model(realm: str, port: int) -> dict[str, Any]:
    """The realm's route to the scripted model: test scaffolding only."""
    return {
        "self_hosted": {
            "servers": {"scripted": {"base_url": f"http://127.0.0.1:{port}/v1"}},
            "models": {_MODEL: {"server": "scripted", "remote_model": _MODEL}},
        },
        "realm": {
            realm: {
                "default_binding": "scripted",
                "backend": {
                    "scripted": {
                        "provider": "self_hosted",
                        "backend_kind": "self_hosted",
                        "server": "scripted",
                    }
                },
                "auth": {
                    "scripted": {
                        "provider": "self_hosted",
                        "auth_method": "none",
                        "source": {"kind": "platform_default"},
                    }
                },
                "binding": {
                    "scripted": {
                        "backend_profile": "scripted",
                        "auth_profile": "scripted",
                    }
                },
            }
        },
    }


@asynccontextmanager
async def _realm(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, realm: str
) -> AsyncIterator[tuple[MeerkatClient, _ScriptedChat]]:
    """A client of ``realm`` over the built ``rkat-rpc``, and the scripted
    model the realm is routed to."""
    binary = _binary()
    for name in _PROVIDER_KEYS:
        monkeypatch.delenv(name, raising=False)
    # The child inherits this process's environment: keep what it writes for
    # its user inside the row's own directory.
    home = tmp_path / "home"
    monkeypatch.setenv("HOME", str(home))
    monkeypatch.setenv("XDG_CONFIG_HOME", str(home / "config"))
    monkeypatch.setenv("XDG_STATE_HOME", str(home / "state"))
    monkeypatch.setenv("XDG_CACHE_HOME", str(home / "cache"))
    for directory in (home, tmp_path / "project", tmp_path / "realms"):
        directory.mkdir()
    chat = _ScriptedChat()
    await chat.start()
    client = MeerkatClient(binary)
    try:
        await client.connect(
            realm_id=realm,
            state_root=str(tmp_path / "realms"),
            context_root=str(tmp_path / "project"),
            user_config_root=str(home),
        )
        await client.patch_config(_scripted_model(realm, chat.port))
        yield client, chat
    finally:
        await client.close()
        await chat.stop()


async def _three_turns(client: MeerkatClient) -> None:
    """Three turns of a new session. The model's answer to each reports a
    context close to the threshold, so the second turn is the first that
    can be told, and the third shows whether it is told a second time."""
    session = await asyncio.wait_for(
        client.create_session("First turn.", model=_MODEL, provider="self_hosted"),
        timeout=_TURN_SECONDS,
    )
    await asyncio.wait_for(session.turn("Second turn."), timeout=_TURN_SECONDS)
    await asyncio.wait_for(session.turn("Third turn."), timeout=_TURN_SECONDS)


@pytest.mark.asyncio
async def test_a_realm_that_switches_the_notice_off_tells_no_session(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    """The switch is written through the SDK. The write hands it back, and a
    session of the realm whose context nears a compaction is told nothing
    while it is still offered the handover tool. Every unmet fact is
    reported, so one run shows all of them."""
    async with _realm(tmp_path, monkeypatch, "notice-off") as (client, chat):
        written = await client.patch_config(
            {
                "compaction": {
                    "auto_compact_threshold": _THRESHOLD_TOKENS,
                    "near_notice": False,
                }
            }
        )
        read = await client.get_config()
        await _three_turns(client)

    unmet: list[str] = []
    for name, answer in (("patch_config", written), ("get_config", read)):
        stored = answer["config"]["compaction"]
        if stored.get("near_notice") is not False:
            unmet.append(f"{name} does not hand the switch back: {stored}")
    assert len(chat.requests) == 3, "setup: one model request per turn"
    for request in range(3):
        if _HANDOVER_TOOL not in chat.offered(request):
            unmet.append(
                f"request {request + 1} does not offer {_HANDOVER_TOOL}: "
                f"{chat.offered(request)}"
            )
        if chat.notices(request):
            unmet.append(
                f"request {request + 1} holds the notice although the realm "
                "switches it off"
            )
    if unmet:
        pytest.fail("\n".join(unmet))


@pytest.mark.asyncio
async def test_a_realm_that_states_nothing_tells_its_session_once(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    """The default, with the same turns: the session is told at the first
    turn whose context is close, and not a second time."""
    async with _realm(tmp_path, monkeypatch, "notice-default") as (client, chat):
        written = await client.patch_config(
            {"compaction": {"auto_compact_threshold": _THRESHOLD_TOKENS}}
        )
        await _three_turns(client)

    assert "near_notice" not in written["config"]["compaction"], written["config"]
    assert len(chat.requests) == 3, "setup: one model request per turn"
    assert all(_HANDOVER_TOOL in chat.offered(request) for request in range(3))
    assert [chat.notices(request) for request in range(3)] == [0, 1, 1], (
        "the second turn is told, and the third holds that one notice only"
    )
