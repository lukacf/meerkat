"""Skill resources through the SDK, against a real ``rkat-rpc``.

An operator with no Rust host of their own states, through this SDK alone,
which filesystem skills serve resources: ``skills.resources.skills`` switches
on a skill's own ``references/*.md``, and each ``shared_documents`` entry
approves one Markdown document of a plugin for the skills it names. A session
then lists and reads the document under each named key with
``skill_list_resources`` and ``skill_read_resource``, and a key that was not
named is refused.

The rows start the built ``rkat-rpc`` over a state root of their own and
write the realm's configuration with ``patch_config``. The model is scripted:
a chat-completions server inside the test, declared to the realm as a
self-hosted model, answers a turn with the tool calls the row plans. No
provider is called and no key is read.

The binary is the caller's, built from this tree and named exactly:
``MEERKAT_SKILL_RESOURCES_RPC`` (``rkat-rpc``). The name is these rows' own:
``MEERKAT_BIN_PATH`` is read by the client under test wherever a row gives it
no binary, so a lane that names it for the whole suite changes what those
rows start. Without the name the rows are skipped with their reason; with
``MEERKAT_REQUIRE_SKILL_RESOURCES_ROWS=1`` they fail instead.
"""

from __future__ import annotations

import asyncio
import dataclasses
import json
import os
from collections.abc import AsyncIterator
from contextlib import asynccontextmanager
from pathlib import Path
from typing import Any

import pytest

from meerkat import MeerkatClient, Session
from meerkat.errors import MeerkatError
from meerkat.types import SessionToolResult

_RPC = "MEERKAT_SKILL_RESOURCES_RPC"
_REQUIRE = "MEERKAT_REQUIRE_SKILL_RESOURCES_ROWS"

_MODEL = "scripted-model"
_SOURCE = "5f0d7c1e-3b7a-4c2e-9d55-0c6e3a1b2f44"
_LIST = "skill_list_resources"
_READ = "skill_read_resource"
_SHARED = "shared/docs/conventions.md"
_CONVENTIONS = "# Conventions\n\nUse plain words.\n"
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

_Call = tuple[str, dict[str, Any]]
_Turn = tuple[list[str], list[SessionToolResult]]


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


def _key(skill: str) -> dict[str, str]:
    return {"source_uuid": _SOURCE, "skill_name": skill}


def _sse(value: dict[str, Any]) -> str:
    return f"data: {json.dumps(value)}\n\n"


def _call_id(plan: int, index: int) -> str:
    """The id of the ``index``-th tool call of the plan numbered ``plan``."""
    return f"call_{plan}_{index}"


class _ScriptedChat:
    """An OpenAI-compatible chat-completions server with a scripted model.

    A request that ends in the user's message is answered with the tool calls
    of the next plan, all in one assistant message; a request that ends in a
    tool result, or one with no plan left, is answered with a plain sentence.
    Every request's offered tool names are kept.
    """

    def __init__(self) -> None:
        self.offered: list[list[str]] = []
        self._plans: list[tuple[int, list[_Call]]] = []
        self._planned = 0
        self._server: asyncio.AbstractServer | None = None
        self.port = 0

    async def start(self) -> None:
        self._server = await asyncio.start_server(self._serve, "127.0.0.1", 0)
        self.port = self._server.sockets[0].getsockname()[1]

    async def stop(self) -> None:
        if self._server is not None:
            self._server.close()
            await self._server.wait_closed()

    def plan(self, calls: list[_Call]) -> int:
        """Queue the tool calls of the next turn. Returns the plan's number,
        which its call ids carry: a session that takes two turns holds no id
        twice."""
        number = self._planned
        self._planned += 1
        self._plans.append((number, calls))
        return number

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
            request = json.loads(await reader.readexactly(length))
            body = self._reply(request).encode()
            writer.write(
                b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n"
                + f"content-length: {len(body)}\r\nconnection: close\r\n\r\n".encode()
                + body
            )
            await writer.drain()
        finally:
            writer.close()

    def _reply(self, request: dict[str, Any]) -> str:
        messages = request.get("messages") or []
        self.offered.append(
            [tool["function"]["name"] for tool in request.get("tools") or []]
        )
        after_tools = bool(messages) and messages[-1].get("role") == "tool"
        if after_tools or not self._plans:
            chunks = _sse(
                {"choices": [{"delta": {"content": "Done."}, "finish_reason": None}]}
            ) + _sse({"choices": [{"delta": {}, "finish_reason": "stop"}]})
        else:
            number, planned = self._plans.pop(0)
            calls = [
                {
                    "index": index,
                    "id": _call_id(number, index),
                    "type": "function",
                    "function": {"name": name, "arguments": json.dumps(arguments)},
                }
                for index, (name, arguments) in enumerate(planned)
            ]
            chunks = _sse(
                {"choices": [{"delta": {"tool_calls": calls}, "finish_reason": None}]}
            ) + _sse({"choices": [{"delta": {}, "finish_reason": "tool_calls"}]})
        usage = {"prompt_tokens": 10, "completion_tokens": 5}
        return chunks + _sse({"choices": [], "usage": usage}) + "data: [DONE]\n\n"


@dataclasses.dataclass
class _Scene:
    """One plugin on disk, one scripted model and the roots of the realms."""

    binary: str
    chat: _ScriptedChat
    root: Path

    @property
    def plugin(self) -> Path:
        return self.root / "plugins" / "team"

    def write_plugin(self) -> None:
        """``/plugins/team``: two documents, and three skills under ``skills``."""
        docs = self.plugin / "docs"
        docs.mkdir(parents=True)
        (docs / "conventions.md").write_text(_CONVENTIONS)
        (docs / "private.md").write_text("Not approved for any skill.\n")
        for skill in ("alpha", "beta", "gamma"):
            directory = self.plugin / "skills" / skill
            (directory / "references").mkdir(parents=True)
            (directory / "SKILL.md").write_text(
                f"---\nname: {skill}\ndescription: The {skill} skill.\n---\n\n"
                f"Body of {skill}.\n"
            )
            (directory / "references" / "notes.md").write_text(f"Notes of {skill}.\n")

    async def connect(self, realm: str) -> MeerkatClient:
        client = MeerkatClient(self.binary)
        await client.connect(
            realm_id=realm,
            state_root=str(self.root / "realms"),
            context_root=str(self.root / "project"),
            user_config_root=str(self.root / "home"),
        )
        return client

    def scripted_model(self, realm: str) -> dict[str, Any]:
        """The realm's route to the scripted model: test scaffolding only."""
        return {
            "self_hosted": {
                "servers": {
                    "scripted": {"base_url": f"http://127.0.0.1:{self.chat.port}/v1"}
                },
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

    def repository(self) -> dict[str, Any]:
        """The plugin's skills as a filesystem repository of the realm."""
        return {
            "name": "team",
            "source_uuid": _SOURCE,
            "type": "filesystem",
            "path": str(self.plugin / "skills"),
        }

    def declaration(self) -> dict[str, Any]:
        """``alpha`` serves its own references; ``alpha`` and ``beta`` may
        each read the plugin's conventions document."""
        return {
            "skills": [_key("alpha")],
            "shared_documents": [
                {
                    "plugin_root": str(self.plugin),
                    "document": "docs/conventions.md",
                    "skills": [_key("alpha"), _key("beta")],
                }
            ],
        }

    async def open(
        self,
        client: MeerkatClient,
        calls: list[_Call],
        *,
        builtins: bool | None = None,
    ) -> tuple[Session, _Turn]:
        """Create a session whose first turn makes ``calls``.

        The session is created as the SDK creates one when nothing is said
        about the builtin tools, which ``rkat-rpc`` then offers; ``builtins``
        states the choice. The two resource tools are builtin tools. Returns
        the session, the tool names the model was offered and the result of
        each call, in the order of ``calls``, as the session's history holds
        them.
        """
        seen = len(self.chat.offered)
        plan = self.chat.plan(calls)
        session = await asyncio.wait_for(
            client.create_session(
                "Use the skill resources.",
                model=_MODEL,
                provider="self_hosted",
                enable_builtins=builtins,
            ),
            timeout=_TURN_SECONDS,
        )
        return session, await self._turn_of(client, session, seen, plan, len(calls))

    async def again(
        self, client: MeerkatClient, session: Session, calls: list[_Call]
    ) -> _Turn:
        """Run a further turn of ``session`` in which the model makes
        ``calls``: the session is the one that was built, not a new one."""
        seen = len(self.chat.offered)
        plan = self.chat.plan(calls)
        await asyncio.wait_for(
            session.turn("Use the skill resources again."), timeout=_TURN_SECONDS
        )
        return await self._turn_of(client, session, seen, plan, len(calls))

    async def turn(
        self,
        client: MeerkatClient,
        calls: list[_Call],
        *,
        builtins: bool | None = None,
    ) -> _Turn:
        """Run one turn of a new session in which the model makes ``calls``."""
        _, turn = await self.open(client, calls, builtins=builtins)
        return turn

    async def _turn_of(
        self, client: MeerkatClient, session: Session, seen: int, plan: int, calls: int
    ) -> _Turn:
        history = await client.read_session_history(session.id)
        by_call = {
            result.tool_use_id: result
            for message in history.messages
            for result in message.results
        }
        results = [by_call[_call_id(plan, index)] for index in range(calls)]
        return self.chat.offered[seen], results


@asynccontextmanager
async def _scene(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> AsyncIterator[_Scene]:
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
    scene = _Scene(binary=binary, chat=chat, root=tmp_path)
    scene.write_plugin()
    try:
        yield scene
    finally:
        await chat.stop()


def _answer(result: SessionToolResult) -> dict[str, Any]:
    """What a successful resource tool call answered: the data of the one
    structured block the session's history holds for it."""
    assert not result.is_error, result.content
    assert isinstance(result.content, list), result.content
    structured = [
        block
        for block in result.content
        if isinstance(block, dict) and block.get("type") == "structured"
    ]
    assert len(structured) == 1, result.content
    data = structured[0]["data"]
    assert isinstance(data, dict), result.content
    return data


def _listed(result: SessionToolResult) -> list[str]:
    """The paths a successful ``skill_list_resources`` call listed."""
    return [artifact["path"] for artifact in _answer(result)["artifacts"]]


def _read(result: SessionToolResult) -> str:
    """The text a successful ``skill_read_resource`` call read."""
    content: str = _answer(result)["artifact"]["content"]
    return content


def _every_call() -> list[_Call]:
    """What the model asks for: the named keys, a key that was not named,
    and two paths that were not declared."""
    return [
        (_LIST, _key("alpha")),
        (_LIST, _key("beta")),
        (_READ, {**_key("alpha"), "path": _SHARED}),
        (_READ, {**_key("beta"), "path": _SHARED}),
        (_READ, {**_key("alpha"), "path": "references/notes.md"}),
        (_READ, {**_key("beta"), "path": "references/notes.md"}),
        (_LIST, _key("gamma")),
        (_READ, {**_key("gamma"), "path": _SHARED}),
        (_READ, {**_key("alpha"), "path": "shared/docs/private.md"}),
        (_READ, {**_key("alpha"), "path": "../../docs/conventions.md"}),
    ]


def _assert_serves_what_was_declared(turn: _Turn, when: str) -> None:
    """The answers to ``_every_call`` under ``_Scene.declaration``."""
    offered, results = turn
    assert {_LIST, _READ} <= set(offered), f"{when}: {offered}"
    (
        alpha_list,
        beta_list,
        alpha_shared,
        beta_shared,
        alpha_own,
        beta_own,
        gamma_list,
        gamma_shared,
        undeclared,
        relative,
    ) = results

    # Each named skill lists the document under its own key and reads it.
    assert _listed(alpha_list) == ["references/notes.md", _SHARED], when
    assert _listed(beta_list) == [_SHARED], when
    assert _read(alpha_shared) == _CONVENTIONS, when
    assert _read(beta_shared) == _CONVENTIONS, when
    # `alpha` is named for its own references; `beta` is not.
    assert _read(alpha_own) == "Notes of alpha.\n", when
    assert beta_own.is_error, f"{when}: {beta_own.content}"
    # A key that was not named is refused, for a listing and for the document.
    assert gamma_list.is_error, f"{when}: {gamma_list.content}"
    assert gamma_shared.is_error, f"{when}: {gamma_shared.content}"
    # A path that was not declared is refused, also for a named skill: another
    # document of the plugin, and the approved document by its relative place.
    assert undeclared.is_error, f"{when}: {undeclared.content}"
    assert relative.is_error, f"{when}: {relative.content}"
    for refused in (beta_own, gamma_list, gamma_shared, undeclared, relative):
        assert "Use plain words" not in str(refused.content), when
        assert "Not approved" not in str(refused.content), when


@pytest.mark.asyncio
async def test_two_named_skills_list_and_read_one_shared_document(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    """The declaration is written through the SDK; a session of the realm
    then serves exactly what it names, in the process that wrote it and in
    the next one."""
    async with _scene(tmp_path, monkeypatch) as scene:
        realm = "shared-document"
        declaration = scene.declaration()

        operator = await scene.connect(realm)
        try:
            await operator.patch_config(scene.scripted_model(realm))
            written = await operator.patch_config(
                {"skills": {"repositories": [scene.repository()], "resources": declaration}}
            )
            stored = written["config"]["skills"]
            assert stored.get("resources") == declaration, (
                f"the stored skills section does not hold the declaration: {stored}"
            )
            # In force for the next session of the process that wrote it:
            # nothing is restarted. The session says nothing about the
            # builtin tools, which rkat-rpc then offers.
            at_once = await scene.turn(operator, _every_call())
            # The two tools are builtin tools: a session created without the
            # builtin tools is offered neither, and one that asks for them is
            # offered both.
            without_builtins, _ = await scene.turn(
                operator, [(_LIST, _key("alpha"))], builtins=False
            )
            with_builtins, _ = await scene.turn(
                operator, [(_LIST, _key("alpha"))], builtins=True
            )
        finally:
            await operator.close()

        client = await scene.connect(realm)
        try:
            # The keys a declaration names are the keys the realm lists.
            listed = {
                entry.key.skill_name: dataclasses.asdict(entry.key)
                for entry in await client.list_skills()
                if entry.key.source_uuid == _SOURCE
            }
            assert listed == {skill: _key(skill) for skill in ("alpha", "beta", "gamma")}
            after_a_restart = await scene.turn(client, _every_call())
        finally:
            await client.close()

    _assert_serves_what_was_declared(at_once, "in the process that wrote it")
    _assert_serves_what_was_declared(after_a_restart, "in the next process")
    assert _LIST not in without_builtins and _READ not in without_builtins, without_builtins
    assert {_LIST, _READ} <= set(with_builtins), with_builtins


@pytest.mark.asyncio
async def test_a_realm_that_declares_no_resources_serves_none(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    """Resources are off until declared: a realm with the same repository
    and no ``skills.resources`` offers neither tool, as before."""
    async with _scene(tmp_path, monkeypatch) as scene:
        realm = "undeclared"

        operator = await scene.connect(realm)
        try:
            await operator.patch_config(scene.scripted_model(realm))
            written = await operator.patch_config(
                {"skills": {"repositories": [scene.repository()]}}
            )
            assert not written["config"]["skills"].get("resources")
        finally:
            await operator.close()

        client = await scene.connect(realm)
        try:
            offered, results = await scene.turn(
                client,
                [(_LIST, _key("alpha")), (_READ, {**_key("alpha"), "path": _SHARED})],
            )
        finally:
            await client.close()

    assert _LIST not in offered and _READ not in offered, offered
    for result in results:
        assert result.is_error, result.content
        assert "tool_not_found" in str(result.content), result.content


@pytest.mark.asyncio
async def test_a_removed_declaration_is_served_to_no_later_session(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    """A merge patch of ``None`` takes the declaration back: the stored
    configuration holds none, and the next session is offered neither tool.

    A write reaches the sessions built after it, in both directions: a
    session built before the declaration is not offered the tools by it, and
    a session built with the declaration keeps them after it is taken back,
    for as long as that session is not built again."""
    async with _scene(tmp_path, monkeypatch) as scene:
        realm = "removed"
        listing = [(_LIST, _key("alpha"))]
        client = await scene.connect(realm)
        try:
            await client.patch_config(scene.scripted_model(realm))
            await client.patch_config({"skills": {"repositories": [scene.repository()]}})
            early, (before, _) = await scene.open(client, listing)

            await client.patch_config({"skills": {"resources": scene.declaration()}})
            still_without, _ = await scene.again(client, early, listing)
            served, (declared, _) = await scene.open(client, listing)

            removed = await client.patch_config({"skills": {"resources": None}})
            still_with, kept = await scene.again(client, served, listing)
            offered, results = await scene.turn(
                client,
                [(_LIST, _key("alpha")), (_READ, {**_key("alpha"), "path": _SHARED})],
            )
        finally:
            await client.close()

    # Built before the declaration: not offered the tools, then or later.
    assert _LIST not in before and _READ not in before, before
    assert _LIST not in still_without and _READ not in still_without, still_without
    # Built with the declaration: offered both, and still served after the
    # declaration is taken back.
    assert {_LIST, _READ} <= set(declared), declared
    assert {_LIST, _READ} <= set(still_with), still_with
    assert _listed(kept[0]) == ["references/notes.md", _SHARED]
    # Built after it is taken back: offered neither.
    assert not removed["config"]["skills"].get("resources"), removed["config"]["skills"]
    assert _LIST not in offered and _READ not in offered, offered
    for result in results:
        assert result.is_error, result.content
        assert "tool_not_found" in str(result.content), result.content


@pytest.mark.asyncio
async def test_a_wrong_declaration_is_refused_at_the_write(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    """A declaration that cannot be served as written is refused when it is
    written, and the stored configuration stays as it was."""
    async with _scene(tmp_path, monkeypatch) as scene:
        realm = "refused"
        client = await scene.connect(realm)
        try:
            await client.patch_config(
                {"skills": {"repositories": [scene.repository()]}}
            )
            before = await client.get_config()

            def changed(**members: Any) -> dict[str, Any]:
                declaration = scene.declaration()
                declaration["shared_documents"][0].update(members)
                return declaration

            twice = scene.declaration()
            twice["shared_documents"].append(
                {
                    "plugin_root": str(scene.root / "plugins" / "other"),
                    "document": "docs/conventions.md",
                    "skills": [_key("alpha")],
                }
            )
            # What is refused, the entry the refusal names, and its reason.
            wrong: dict[str, tuple[dict[str, Any], int, str]] = {
                "a plugin root that is not absolute": (
                    changed(plugin_root="plugins/team"),
                    0,
                    "plugin_root_not_absolute",
                ),
                "a document outside the plugin root": (
                    changed(document="../outside.md"),
                    0,
                    "document_path_refused",
                ),
                "a document that is not a Markdown file": (
                    changed(document="docs/conventions.txt"),
                    0,
                    "document_path_refused",
                ),
                "a shared document that names no skill": (changed(skills=[]), 0, "no_skill"),
                "one listing name of one skill for two documents": (
                    twice,
                    1,
                    "listing_name_taken",
                ),
            }
            for what, (declaration, index, reason) in wrong.items():
                try:
                    await client.patch_config(
                        {"skills": {"resources": declaration}},
                        expected_generation=before["generation"],
                    )
                except MeerkatError as refused:
                    told = f"{what}: {refused.code}: {refused.message}: {refused.details}"
                    assert refused.code == "-32602", told
                    # The refusal is read from its data, never from its text.
                    assert isinstance(refused.details, dict), told
                    assert refused.details["type"] == "skill_resource_declaration_refused", told
                    assert (
                        refused.details["key"]
                        == f"skills.resources.shared_documents[{index}]"
                    ), told
                    assert refused.details["reason"] == reason, told
                else:
                    pytest.fail(f"{what}: the write was accepted")

            # A member the declaration does not hold is refused when the
            # write is read, with no data: it never became a declaration.
            with pytest.raises(MeerkatError) as unread:
                await client.patch_config({"skills": {"resources": {"skill": []}}})
            assert unread.value.code == "-32602", unread.value.message
            assert unread.value.details is None, unread.value.details

            after = await client.get_config()
        finally:
            await client.close()

    assert after["generation"] == before["generation"]
    assert after["config"]["skills"] == before["config"]["skills"]
