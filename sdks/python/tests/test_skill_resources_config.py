"""Skill resources through the configuration methods.

A realm states which filesystem skills serve resources in its
``skills.resources`` configuration. ``skills`` names the skills whose own
``references/*.md`` files are served, and each ``shared_documents`` entry
approves one Markdown document of a plugin for the skills it names. A skill is
named by its key, ``{"source_uuid": ..., "skill_name": ...}``: the form
``list_skills`` returns and the two resource tools take as arguments.

The SDK has no method of its own for this. The declaration is a plain mapping
written with ``patch_config`` or ``set_config`` and read with ``get_config``.
These rows drive a client over the transport ``rkat-rpc`` is spoken through
(the lines written to the child's stdin and the lines the read loop parses)
and pin what is written for a declaration, what is handed back, and what a
refused declaration raises.
"""

from __future__ import annotations

import asyncio
import copy
import dataclasses
import json
from collections.abc import AsyncIterator, Callable
from contextlib import asynccontextmanager
from typing import Any

import pytest

from meerkat import MeerkatClient
from meerkat.errors import MeerkatError
from meerkat.streaming import _StdoutDispatcher

_SOURCE = "5f0d7c1e-3b7a-4c2e-9d55-0c6e3a1b2f44"
_ALPHA = {"source_uuid": _SOURCE, "skill_name": "alpha"}
_BETA = {"source_uuid": _SOURCE, "skill_name": "beta"}

# What an operator declares: `alpha` serves its own references, and `alpha`
# and `beta` may each read one shared document of the plugin they belong to.
_DECLARATION: dict[str, Any] = {
    "skills": [_ALPHA],
    "shared_documents": [
        {
            "plugin_root": "/opt/plugins/team",
            "document": "docs/conventions.md",
            "skills": [_ALPHA, _BETA],
        }
    ],
}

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

    ``answer`` returns the ``result`` or the ``error`` member of the response.
    The second value holds every request as the client wrote it.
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
async def test_patch_config_writes_the_declaration_as_given() -> None:
    patch = {"skills": {"resources": _DECLARATION}}
    written = _envelope({"skills": {"enabled": True, "resources": _DECLARATION}}, 5)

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


@pytest.mark.asyncio
async def test_set_config_writes_a_read_config_with_the_declaration_added() -> None:
    stored = {"agent": {"model": "example-model"}, "skills": {"enabled": True}}
    with_resources = copy.deepcopy(stored)
    with_resources["skills"]["resources"] = _DECLARATION

    def answer(method: str, _params: dict[str, Any]) -> dict[str, Any]:
        if method == "config/get":
            return {"result": _envelope(stored, 4)}
        return {"result": _envelope(with_resources, 5)}

    async with _connected(answer) as (client, sent):
        read = await client.get_config()
        config = copy.deepcopy(read["config"])
        config["skills"]["resources"] = copy.deepcopy(_DECLARATION)
        result = await client.set_config(config, expected_generation=read["generation"])

    assert [(request["method"], request["params"]) for request in sent] == [
        ("config/get", {}),
        ("config/set", {"config": with_resources, "expected_generation": 4}),
    ]
    assert result["generation"] == 5
    assert result["config"]["skills"]["resources"] == _DECLARATION


@pytest.mark.asyncio
async def test_get_config_returns_a_stored_declaration_unchanged() -> None:
    stored = _envelope({"skills": {"enabled": True, "resources": _DECLARATION}}, 7)

    async with _connected(lambda _method, _params: {"result": stored}) as (client, sent):
        read = await client.get_config()

    assert [(request["method"], request["params"]) for request in sent] == [("config/get", {})]
    assert read == stored
    assert read["config"]["skills"]["resources"]["shared_documents"][0]["skills"] == [
        _ALPHA,
        _BETA,
    ]


@pytest.mark.asyncio
async def test_a_listed_skill_key_spells_the_declaration() -> None:
    """``list_skills`` returns each key as a dataclass. Its mapping form,
    ``dataclasses.asdict(entry.key)``, is the key a declaration names."""

    def entry(name: str) -> dict[str, Any]:
        return {
            "key": {"source_uuid": _SOURCE, "skill_name": name},
            "name": name,
            "description": f"The {name} skill.",
            "scope": "project",
            "source": {
                "source_uuid": _SOURCE,
                "display_name": "team",
                "transport_kind": "filesystem",
                "fingerprint": "repo-0000000000000000",
            },
            "is_active": True,
        }

    def answer(method: str, _params: dict[str, Any]) -> dict[str, Any]:
        if method == "skills/list":
            return {"result": {"skills": [entry("alpha"), entry("beta"), entry("gamma")]}}
        return {"result": _envelope({}, 2)}

    async with _connected(answer) as (client, sent):
        keys = {
            listed.key.skill_name: dataclasses.asdict(listed.key)
            for listed in await client.list_skills()
        }
        await client.patch_config(
            {
                "skills": {
                    "resources": {
                        "skills": [keys["alpha"]],
                        "shared_documents": [
                            {
                                "plugin_root": "/opt/plugins/team",
                                "document": "docs/conventions.md",
                                "skills": [keys["alpha"], keys["beta"]],
                            }
                        ],
                    }
                }
            }
        )

    assert sent[1]["method"] == "config/patch"
    assert sent[1]["params"] == {"patch": {"skills": {"resources": _DECLARATION}}}


@pytest.mark.asyncio
async def test_a_key_object_in_the_mapping_is_refused_before_anything_is_written() -> None:
    """The config methods write the mapping as JSON and convert nothing: a
    ``SkillKey`` object left in it is the JSON encoder's ``TypeError``, and no
    request reaches the server. Its mapping form is what a declaration holds."""
    from meerkat import SkillKey

    key = SkillKey(source_uuid=_SOURCE, skill_name="alpha")

    async with _connected(lambda _method, _params: {"result": _envelope({}, 2)}) as (
        client,
        sent,
    ):
        with pytest.raises(TypeError, match="not JSON serializable"):
            await client.patch_config({"skills": {"resources": {"skills": [key]}}})
        assert sent == []

        await client.patch_config(
            {"skills": {"resources": {"skills": [dataclasses.asdict(key)]}}}
        )

    assert [request["params"] for request in sent] == [
        {"patch": {"skills": {"resources": {"skills": [_ALPHA]}}}}
    ]


@pytest.mark.asyncio
async def test_a_refused_declaration_raises_its_typed_refusal() -> None:
    """A declaration the server refuses is an invalid-params error whose data
    names the refused entry and the reason. The data reaches the caller as
    the error's ``details``, member for member, so a caller branches on the
    reason and never on the sentence. Nothing is retried and nothing else is
    sent."""
    sentence = (
        "Invalid config: skills.resources.shared_documents[0]: "
        "plugin root 'plugins/team' is not an absolute path (plugin_root_not_absolute)"
    )
    data = {
        "type": "skill_resource_declaration_refused",
        "key": "skills.resources.shared_documents[0]",
        "reason": "plugin_root_not_absolute",
    }
    wrong = copy.deepcopy(_DECLARATION)
    wrong["shared_documents"][0]["plugin_root"] = "plugins/team"

    def answer(_method: str, _params: dict[str, Any]) -> dict[str, Any]:
        return {"error": {"code": -32602, "message": sentence, "data": data}}

    async with _connected(answer) as (client, sent):
        with pytest.raises(MeerkatError) as refused:
            await client.patch_config({"skills": {"resources": wrong}}, expected_generation=4)

    assert refused.value.code == "-32602"
    assert refused.value.message == sentence
    assert str(refused.value) == sentence
    assert refused.value.details == data
    assert refused.value.details["reason"] == "plugin_root_not_absolute"
    assert [request["method"] for request in sent] == ["config/patch"]


@pytest.mark.asyncio
async def test_a_reason_this_sdk_does_not_know_is_kept_as_sent() -> None:
    """The reasons are the server's and their list can grow: the SDK checks
    none of them and hands every member of the data on."""
    data = {
        "type": "skill_resource_declaration_refused",
        "key": "skills.resources.shared_documents[3]",
        "reason": "a_reason_of_a_later_server",
        "a_member_of_a_later_server": 7,
    }

    def answer(_method: str, _params: dict[str, Any]) -> dict[str, Any]:
        return {"error": {"code": -32602, "message": "Invalid config", "data": data}}

    async with _connected(answer) as (client, _sent):
        with pytest.raises(MeerkatError) as refused:
            await client.set_config({"skills": {"resources": _DECLARATION}})

    assert refused.value.code == "-32602"
    assert refused.value.details == data


@pytest.mark.asyncio
async def test_a_write_the_server_cannot_read_raises_its_sentence_only() -> None:
    """A write that never became a declaration (a member the section does
    not hold, a key that is no key) is refused with no data: the error holds
    the code and the server's sentence."""
    sentence = "Invalid config: skills.resources: unknown field `skill`"

    def answer(_method: str, _params: dict[str, Any]) -> dict[str, Any]:
        return {"error": {"code": -32602, "message": sentence}}

    async with _connected(answer) as (client, _sent):
        with pytest.raises(MeerkatError) as refused:
            await client.patch_config({"skills": {"resources": {"skill": []}}})

    assert refused.value.code == "-32602"
    assert refused.value.message == sentence
    assert refused.value.details is None
