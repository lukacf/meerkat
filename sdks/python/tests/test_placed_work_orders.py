"""A profile's ``tools.placed_work_orders`` key through the Python SDK.

A mob definition gives a profile's members that are placed on another host
the four work order tools with ``tools.placed_work_orders``. The key is a
member of a profile's tool table in every form the SDK sends one in: the
generated ``MobToolConfigInput`` of a definition, the generated
``WireMobToolConfig`` of a spawn's own profile, and the plain mapping a realm
profile is written as (``MobProfileTools``).

The first rows hold what the client writes for the typed forms. The last
rows start the built ``rkat-rpc`` over a state root of their own and hold
that a server takes the key: a realm profile that states it is stored and
read back whole, and a definition that states it is accepted. No model is
called and no key is read.

The binary is the caller's, built from this tree and named exactly. It is
the ``rkat-rpc`` the suite's skill resources rows drive, taken by the name
those rows gave it, ``MEERKAT_SKILL_RESOURCES_RPC``: one built binary serves
them all, and a lane that names it runs them all. ``MEERKAT_BIN_PATH`` is
not read here: the client under test reads it wherever a row gives it no
binary, so a lane that names it for the whole suite changes what other rows
start. Without the name the server rows are skipped with their reason; with
``MEERKAT_REQUIRE_SKILL_RESOURCES_ROWS=1`` they fail instead.
"""

from __future__ import annotations

import os
from collections.abc import AsyncIterator
from contextlib import asynccontextmanager
from pathlib import Path
from typing import Any, get_type_hints

import pytest

from meerkat import MeerkatClient
from meerkat.errors import MeerkatError
from meerkat.generated.types import (
    MobDefinitionInput,
    MobProfileInput,
    MobToolConfigInput,
    WireMobProfile,
    WireMobToolConfig,
)
from meerkat.types import MobProfileTools

_RPC = "MEERKAT_SKILL_RESOURCES_RPC"
_REQUIRE = "MEERKAT_REQUIRE_SKILL_RESOURCES_ROWS"

_MODEL = "claude-sonnet-4-6"
_CLAIM_TOKEN = "mct_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"

# Names a child process must not inherit: the server rows call no model, and
# a server that found a key could.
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


def _recording_client(answers: dict[str, Any]) -> tuple[MeerkatClient, list[Any]]:
    """A client whose requests are recorded and answered from ``answers``."""
    client = MeerkatClient()
    calls: list[Any] = []

    async def fake_request(method: str, params: dict[str, Any]) -> Any:
        calls.append((method, params))
        return answers.get(method, {})

    client._request = fake_request  # type: ignore[method-assign]
    client.require_capability = lambda _cap: None  # type: ignore[method-assign]
    return client, calls


@pytest.mark.asyncio
async def test_create_mob_sends_a_typed_profiles_placed_work_orders_key():
    client, calls = _recording_client(
        {"mob/create": {"mob_id": "mob-1", "claim_token": _CLAIM_TOKEN}}
    )

    await client.create_mob(
        definition=MobDefinitionInput(
            id="mob-1",
            profiles={
                "keeper": MobProfileInput(
                    model=_MODEL,
                    tools=MobToolConfigInput(comms=True, placed_work_orders=True),
                ),
                "clerk": MobProfileInput(
                    model=_MODEL,
                    tools=MobToolConfigInput(comms=True),
                ),
            },
        )
    )

    assert calls == [
        (
            "mob/create",
            {
                "definition": {
                    "id": "mob-1",
                    "profiles": {
                        "keeper": {
                            "model": _MODEL,
                            "tools": {"comms": True, "placed_work_orders": True},
                        },
                        # A tool table that does not set the key sends none.
                        "clerk": {"model": _MODEL, "tools": {"comms": True}},
                    },
                }
            },
        )
    ]


@pytest.mark.asyncio
async def test_a_spawns_own_profile_carries_the_placed_work_orders_key():
    client, calls = _recording_client(
        {"mob/spawn": {"mob_id": "mob-1", "agent_identity": "outpost", "member_ref": "ref-1"}}
    )

    await client.spawn_mob_member(
        "mob-1",
        profile="keeper",
        agent_identity="outpost",
        override_profile=WireMobProfile(
            model=_MODEL,
            tools=WireMobToolConfig(comms=True, placed_work_orders=True),
        ),
    )

    (method, params) = calls[0]
    assert method == "mob/spawn"
    # The key is carried as written. It gives a member nothing there: the
    # role's profile in the definition decides.
    assert params["override_profile"] == {
        "model": _MODEL,
        "tools": {"comms": True, "placed_work_orders": True},
    }


def test_the_realm_profile_tool_table_names_the_placed_work_orders_key():
    assert get_type_hints(MobProfileTools)["placed_work_orders"] is bool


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


@asynccontextmanager
async def _realm(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, realm: str
) -> AsyncIterator[MeerkatClient]:
    """A client of ``realm`` over the built ``rkat-rpc``."""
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
    client = MeerkatClient(binary)
    try:
        await client.connect(
            realm_id=realm,
            state_root=str(tmp_path / "realms"),
            context_root=str(tmp_path / "project"),
            user_config_root=str(home),
        )
        yield client
    finally:
        await client.close()


@pytest.mark.asyncio
async def test_a_realm_profile_that_states_the_key_is_stored_and_read_back_whole(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
):
    async with _realm(tmp_path, monkeypatch, "placed-orders") as client:
        stored = await client.create_mob_profile(
            "order-taker",
            {"model": _MODEL, "tools": {"comms": True, "placed_work_orders": True}},
        )
        plain = await client.create_mob_profile(
            "clerk", {"model": _MODEL, "tools": {"comms": True}}
        )
        read = await client.get_mob_profile("order-taker")
        listed = {entry["name"]: entry for entry in await client.list_mob_profiles()}
        # A profile written again without the key no longer states it, and a
        # stated false is the same as no word.
        cleared = await client.update_mob_profile(
            "order-taker",
            {"model": _MODEL, "tools": {"comms": True, "placed_work_orders": False}},
            stored["revision"],
        )
        read_again = await client.get_mob_profile("order-taker")

    assert stored["name"] == "order-taker"
    assert stored["profile"]["tools"]["placed_work_orders"] is True
    # The read and the listing give the profile as it was stored.
    assert read == stored
    assert listed["order-taker"]["profile"] == stored["profile"]
    # The key is the whole difference from the profile that does not state
    # it, and that one is shown without the member.
    assert "placed_work_orders" not in plain["profile"]["tools"]
    without_the_key = dict(stored["profile"]["tools"])
    del without_the_key["placed_work_orders"]
    assert without_the_key == plain["profile"]["tools"]
    assert "placed_work_orders" not in cleared["profile"]["tools"]
    assert read_again is not None
    assert read_again["profile"] == cleared["profile"]
    assert cleared["profile"]["tools"] == plain["profile"]["tools"]


@pytest.mark.asyncio
async def test_a_definition_that_states_the_key_is_accepted_by_the_server(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
):
    async with _realm(tmp_path, monkeypatch, "placed-orders") as client:
        await client.create_mob_profile(
            "order-taker",
            {"model": _MODEL, "tools": {"comms": True, "placed_work_orders": True}},
        )
        mob = await client.create_mob(
            definition=MobDefinitionInput(
                id="placed-orders-mob",
                profiles={
                    # A role may state the key in place ...
                    "keeper": MobProfileInput(
                        model=_MODEL,
                        tools=MobToolConfigInput(comms=True, placed_work_orders=True),
                    ),
                    # ... or name a realm profile that states it.
                    "outpost": {"realm_profile": "order-taker"},
                    "clerk": MobProfileInput(
                        model=_MODEL, tools=MobToolConfigInput(comms=True)
                    ),
                },
            )
        )
        listed = [row["mob_id"] for row in await client.list_mobs()]
        # The tool table of a definition is read strictly: a member the
        # server does not know is refused, so the accepted key is one it
        # knows.
        with pytest.raises(MeerkatError) as refused:
            await client.create_mob(
                definition={
                    "id": "misspelled-key-mob",
                    "profiles": {
                        "keeper": {
                            "model": _MODEL,
                            "tools": {"comms": True, "placed_work_order": True},
                        }
                    },
                }
            )
        listed_after = [row["mob_id"] for row in await client.list_mobs()]

    assert mob.id == "placed-orders-mob"
    assert listed == ["placed-orders-mob"]
    assert refused.value.code == "-32602", refused.value.message
    assert listed_after == ["placed-orders-mob"]
