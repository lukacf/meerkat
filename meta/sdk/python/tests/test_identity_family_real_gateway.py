"""The long-term agent calls against a real gateway.

``test_identity_family.py`` pins the SDK's reading of the wire on a scripted
transport. These rows run the same calls through the shipping path, Python
SDK -> rpc_gateway -> Meta, so the SDK and the host methods cannot drift
apart unnoticed: the request types refuse an unknown member, so each call
that answers here is spelled as the gateway reads it.

No row makes a model call: an agent a create commits is dormant, no row
sends a first message, and no row delivers anything.

Run:
    scripts/repo-cargo build -p meerkat-meta --bin rpc_gateway
    PYTHONPATH=sdk/python python3 -m pytest sdk/python/tests/test_identity_family_real_gateway.py -q
"""
from __future__ import annotations

import asyncio
import contextlib
import json
import os
import time
import urllib.request
from pathlib import Path

import pytest

from meerkat_meta import (
    AgentDirectoryPage,
    AgentPage,
    AgentRecord,
    AgentRef,
    AgentSet,
    AgentSpec,
    ConsoleIdentityRecord,
    CreateAgents,
    IDENTITY_REFUSAL_KINDS,
    INSTRUCTION_OUTCOME_KINDS,
    IdentityChangePlan,
    IdentityChangesHold,
    IdentityDone,
    IdentityOperationUnknown,
    IdentityPendingDecision,
    IdentityPendingPreparation,
    IdentityRefused,
    IdentityRefusedError,
    IdentityWithdrawn,
    SchedulesFollowed,
    UpdateAgent,
)
from meerkat_meta.builder import Meta
from meerkat_meta.errors import RpcError
from meerkat_meta.identity_first_models import DurableAgentSpec

from .gateway_lookup import find_gateway_as_written, report

# The path META_GATEWAY_BIN names, as written, or else the gateway this tree
# built with either Cargo wrapper.
_GATEWAY = report(find_gateway_as_written())
_GATEWAY_BIN = _GATEWAY.path

pytestmark = [
    pytest.mark.skipif(
        not _GATEWAY_BIN or not os.path.isfile(_GATEWAY_BIN),
        reason=_GATEWAY.missing_reason(),
    ),
    pytest.mark.asyncio,
    pytest.mark.timeout(120),
]

_MOB_TOML = """\
[mob]
id = "identity-family-python"

[profiles.researcher]
model = "gpt-5.5"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.researcher.tools]
comms = true

[profiles.writer]
model = "gpt-5.5"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.writer.tools]
comms = true
"""

# The host on the stdio surface may make every change a rule may allow
# without a person (an authority change always needs one).
_HOST_MAY_CHANGE_AGENTS = {
    "enabled": True,
    "approval": {
        "rules": [
            {
                "change": [
                    "create",
                    "descriptive",
                    "capability",
                    "peers",
                    "profile",
                    "archive",
                    "remove",
                    "adopt",
                ],
                "requester": {"kind": "host", "surface": "rpc"},
                "outcome": {"kind": "allow"},
            }
        ]
    },
    # Which peers an agent may list; the default is deny.
    "peers": {"default": "allow"},
}


# A person decides every create the host asks for on the stdio surface.
_A_PERSON_DECIDES_A_CREATE = {
    "enabled": True,
    "approval": {
        "rules": [
            {
                "change": ["create"],
                "requester": {"kind": "host", "surface": "rpc"},
                "outcome": {"kind": "require_approval", "approver": {"id": "owner"}},
            }
        ]
    },
    "peers": {"default": "allow"},
}

# The host prepares every new agent of the profile `writer` before its
# first use.
_THE_HOST_PREPARES_WRITERS = dict(
    _HOST_MAY_CHANGE_AGENTS, preparation={"writer": {"mode": "required"}}
)

# A person decides every descriptive change (a display name, for one) the
# host asks for; the host may make the other changes by itself.
_A_PERSON_DECIDES_A_DESCRIPTIVE_CHANGE = {
    "enabled": True,
    "approval": {
        "rules": [
            {
                "change": ["descriptive"],
                "requester": {"kind": "host", "surface": "rpc"},
                "outcome": {"kind": "require_approval", "approver": {"id": "owner"}},
            },
            {
                "change": ["create", "capability", "peers", "profile", "archive", "remove", "adopt"],
                "requester": {"kind": "host", "surface": "rpc"},
                "outcome": {"kind": "allow"},
            },
        ]
    },
    "peers": {"default": "allow"},
}


class Roster:
    """The agents the host's configuration declares: one, ``scout``."""

    async def roster(self, context: dict) -> list[DurableAgentSpec]:
        return [
            DurableAgentSpec(
                identity="scout",
                profile="researcher",
                addressability="addressable",
                display_name="Scout",
                additional_instructions=["Find sources."],
                runtime_mode_override="turn_driven",
            )
        ]


@contextlib.asynccontextmanager
async def started(
    tmp_path: Path,
    policy: dict | None = _HOST_MAY_CHANGE_AGENTS,
    *,
    open_console: bool = False,
):
    """The runtime of a gateway on the row's own state. ``open_console``
    lets the row read the gateway's Console listing without a signed
    token."""
    mob_toml = tmp_path / "mob.toml"
    mob_toml.write_text(_MOB_TOML)
    state_dir = tmp_path / "state"
    state_dir.mkdir(exist_ok=True)
    builder = (
        Meta.builder()
        .gateway(_GATEWAY_BIN)
        .mob(str(mob_toml))
        .persistent_state(str(state_dir))
        .roster(Roster())
    )
    if policy is not None:
        builder = builder.identity_creation(policy)
    if open_console:
        builder = builder.console_auth_required(False)
    runtime = await builder.build()
    try:
        yield runtime
    finally:
        await runtime.shutdown()


@contextlib.asynccontextmanager
async def gateway(tmp_path: Path, policy: dict | None = _HOST_MAY_CHANGE_AGENTS):
    async with started(tmp_path, policy) as runtime:
        yield runtime.identities


async def _created(identities, name: str = "editor") -> str:
    """Create ``name`` and return its spec digest."""
    outcome = await identities.create(
        [AgentSpec(name=name, profile="writer", instructions=["Edit for clarity."])],
        request_id=f"create-{name}",
    )
    assert isinstance(outcome, IdentityDone), outcome
    assert [agent.name for agent in outcome.agents] == [name]
    digest = outcome.agents[0].spec_digest
    assert digest and digest.startswith("sha256:")
    return digest


async def test_list_names_every_agent_the_same_way(tmp_path):
    async with gateway(tmp_path) as identities:
        await _created(identities)
        page = await identities.list()
        assert isinstance(page, AgentPage)
        by_name = {agent.name: agent for agent in page.agents}
        assert set(by_name) == {"scout", "editor"}
        for agent in by_name.values():
            assert agent.spec_digest.startswith("sha256:")
            assert agent.archived is False
            assert isinstance(agent.readiness, str)
        assert by_name["scout"].profile == "researcher"
        assert by_name["editor"].profile == "writer"
        only = await identities.list(profile="writer")
        assert [agent.name for agent in only.agents] == ["editor"]


async def test_an_agent_without_a_display_name_has_none(tmp_path):
    """The wire leaves ``display_name`` out for an agent that has none: it
    is never the agent's name in its place."""
    async with gateway(tmp_path) as identities:
        await _created(identities)
        assert (await identities.get("editor")).display_name is None
        listed = {agent.name: agent for agent in (await identities.list()).agents}
        assert listed["editor"].display_name is None
        assert listed["scout"].display_name == "Scout"
        peers = {peer.name: peer for peer in (await identities.directory()).peers}
        assert peers["editor"].display_name is None
        assert peers["scout"].display_name == "Scout"


async def test_get_reads_one_agent_in_full(tmp_path):
    async with gateway(tmp_path) as identities:
        record = await identities.get("scout")
        assert isinstance(record, AgentRecord)
        assert record.name == "scout"
        assert record.profile == "researcher"
        assert record.display_name == "Scout"
        assert record.instructions == ("Find sources.",)
        assert record.spec_digest.startswith("sha256:")
        listed = {agent.name: agent for agent in (await identities.list()).agents}
        assert listed["scout"].spec_digest == record.spec_digest

        with pytest.raises(IdentityRefusedError) as refused:
            await identities.get("nobody")
        assert refused.value.kind == "identity_unknown"
        assert refused.value.known_kind


async def test_adopt_releases_a_configured_agent_and_replays(tmp_path):
    async with gateway(tmp_path) as identities:
        record = await identities.get("scout")

        # Declared by configuration: a run-time change is refused until it
        # is adopted.
        with pytest.raises(IdentityRefusedError) as refused:
            await identities.update(
                "scout",
                expected_spec_digest=record.spec_digest,
                request_id="update-before-adopt",
                set=AgentSet(display_name="Scout II"),
            )
        assert refused.value.kind == "owner_read_only"

        adopted = await identities.adopt(
            "scout", expected_spec_digest=record.spec_digest, request_id="adopt-scout"
        )
        assert isinstance(adopted, IdentityDone), adopted
        assert [agent.name for agent in adopted.agents] == ["scout"]
        # One spec digest on every surface; an adoption does not change it.
        assert adopted.agents[0].spec_digest == record.spec_digest
        assert (await identities.get("scout")).spec_digest == record.spec_digest

        # The same id and request return the same state.
        again = await identities.adopt(
            "scout", expected_spec_digest=record.spec_digest, request_id="adopt-scout"
        )
        assert again == adopted

        # From now on it is changed at run time.
        updated = await identities.update(
            "scout",
            expected_spec_digest=record.spec_digest,
            request_id="update-after-adopt",
            set=AgentSet(display_name="Scout II"),
        )
        assert isinstance(updated, IdentityDone), updated
        assert (await identities.get("scout")).display_name == "Scout II"


async def test_operation_reads_a_change_by_either_name(tmp_path):
    async with gateway(tmp_path) as identities:
        record = await identities.get("scout")
        adopted = await identities.adopt(
            "scout", expected_spec_digest=record.spec_digest, request_id="adopt-scout"
        )
        assert await identities.operation(request_id="adopt-scout") == adopted
        assert await identities.operation(operation_id=adopted.operation_id) == adopted

        unknown = await identities.operation(request_id="never-asked")
        assert isinstance(unknown, IdentityOperationUnknown)
        assert unknown.operation_id


async def test_create_commits_a_dormant_agent(tmp_path):
    async with gateway(tmp_path) as identities:
        outcome = await identities.create(
            [
                AgentSpec(
                    name="editor",
                    profile="writer",
                    display_name="Editor",
                    instructions=["Edit for clarity."],
                    context={"desk": "features"},
                    labels={"area": "features"},
                    peers=["scout"],
                ),
                AgentSpec(name="proofreader", profile="writer", peers=["editor"]),
            ],
            request_id="create-desk",
        )
        assert isinstance(outcome, IdentityDone), outcome
        assert [agent.name for agent in outcome.agents] == ["editor", "proofreader"]
        for agent in outcome.agents:
            assert agent.seat == "seated"
            assert agent.spec_digest.startswith("sha256:")

        record = await identities.get("editor")
        assert record.display_name == "Editor"
        assert record.instructions == ("Edit for clarity.",)
        assert record.context == {"desk": "features"}
        assert record.labels.get("area") == "features"
        assert record.peers == ("scout",)
        assert record.spec_digest == outcome.agents[0].spec_digest

        # A name is taken once: by an agent of the mob, or by another agent
        # of the same create. Either way the refusal names the agent of the
        # request whose name it is.
        with pytest.raises(IdentityRefusedError) as refused:
            await identities.create(
                [AgentSpec(name="editor", profile="writer")], request_id="create-again"
            )
        assert refused.value.kind == "name_taken"
        assert refused.value.field == "agents[0].name"
        assert refused.value.details.get("by") == "identity"
        with pytest.raises(IdentityRefusedError) as refused:
            await identities.create(
                [
                    AgentSpec(name="twin", profile="writer"),
                    AgentSpec(name="twin", profile="writer"),
                ],
                request_id="create-twins",
            )
        assert refused.value.kind == "name_taken"
        assert refused.value.field == "agents[1].name"


async def test_update_changes_an_agent_and_says_when_instructions_apply(tmp_path):
    async with gateway(tmp_path) as identities:
        digest = await _created(identities)
        updated = await identities.update(
            "editor",
            expected_spec_digest=digest,
            request_id="update-editor",
            set=AgentSet(
                display_name="Chief editor",
                instructions=["Edit for clarity.", "Keep the author's voice."],
                labels={"area": "features"},
            ),
        )
        assert isinstance(updated, IdentityDone), updated
        agent = updated.agents[0]
        assert agent.spec_digest != digest
        # An update that names `set.instructions` answers what became of
        # the instructions change, as one of the closed kinds.
        assert agent.instructions is not None
        assert agent.instructions.kind in INSTRUCTION_OUTCOME_KINDS
        record = await identities.get("editor")
        assert record.display_name == "Chief editor"
        assert record.instructions == ("Edit for clarity.", "Keep the author's voice.")
        assert record.labels.get("area") == "features"
        assert record.spec_digest == agent.spec_digest

        # The spec the caller read is no longer the current one.
        with pytest.raises(IdentityRefusedError) as refused:
            await identities.update(
                "editor",
                expected_spec_digest=digest,
                request_id="update-stale",
                set=AgentSet(display_name="Editor"),
            )
        assert refused.value.kind == "stale_spec"
        assert refused.value.details.get("current_digest") == agent.spec_digest


async def test_a_display_group_is_the_label_group_wherever_the_agent_is_read(tmp_path):
    """Read the independent presentation group and legacy label after each change."""
    async with started(tmp_path, open_console=True) as runtime:
        identities = runtime.identities

        async def listed_editor(record: AgentRecord) -> ConsoleIdentityRecord:
            """Wait up to ten seconds for the Console read model to catch up."""
            deadline = time.monotonic() + 10
            while True:
                listed = next(
                    (one for one in await runtime.list_identities() if one.identity == "editor"),
                    None,
                )
                agrees = (
                    listed is not None
                    and listed.presentation_group == record.presentation_group
                    and all(
                        listed.labels.get(key) == record.labels.get(key)
                        for key in ("group", "area")
                    )
                )
                if agrees or time.monotonic() >= deadline:
                    assert listed is not None, "the Console lists the editor"
                    return listed
                await asyncio.sleep(0.1)

        async def read() -> dict:
            record = await identities.get("editor")
            summary = next(a for a in (await identities.list()).agents if a.name == "editor")
            assert summary.presentation_group == record.presentation_group
            member = next(
                member for member in await runtime.mob_handle().list_members()
                if member.agent_identity == "editor"
            )
            console = await listed_editor(record)
            return {
                "display_group": record.display_group,
                "presentation_group": record.presentation_group,
                "console_presentation_group": console.presentation_group,
                "record": record.labels.get("group"),
                "member": member.labels.get("group"),
                "console": console.labels.get("group"),
                "area": (
                    record.labels.get("area"), member.labels.get("area"), console.labels.get("area")
                ),
            }

        def everywhere(group: str | None, presentation: str | None = None) -> dict:
            return {
                "presentation_group": presentation,
                "console_presentation_group": presentation,
                "display_group": group, "record": group, "member": group, "console": group,
                # The agent's other label is kept through every change.
                "area": ("features",) * 3,
            }

        created = await identities.create(
            [
                AgentSpec(
                    name="editor",
                    profile="writer",
                    labels={"area": "features"},
                    display_group=" Review ",
                    presentation_group=" Editorial ",
                )
            ],
            request_id="create-editor",
        )
        assert isinstance(created, IdentityDone), created
        assert await read() == everywhere("Review", "Editorial")

        updated = await identities.update(
            "editor",
            expected_spec_digest=created.agents[0].spec_digest,
            request_id="group-set",
            set=AgentSet(display_group="Desk"),
        )
        assert isinstance(updated, IdentityDone), updated
        assert await read() == everywhere("Desk", "Editorial")

        regrouped = await identities.update(
            "editor",
            expected_spec_digest=updated.agents[0].spec_digest,
            request_id="presentation-set",
            set=AgentSet(presentation_group=" News "),
        )
        assert isinstance(regrouped, IdentityDone), regrouped
        assert await read() == everywhere("Desk", "News")

        reset = await identities.update(
            "editor",
            expected_spec_digest=regrouped.agents[0].spec_digest,
            request_id="presentation-cleared",
            set=AgentSet(clear_presentation_group=True),
        )
        assert isinstance(reset, IdentityDone), reset
        assert await read() == everywhere("Desk")

        cleared = await identities.update(
            "editor",
            expected_spec_digest=reset.agents[0].spec_digest,
            request_id="group-cleared",
            set=AgentSet(clear_display_group=True),
        )
        assert isinstance(cleared, IdentityDone), cleared
        assert await read() == everywhere(None)

        # Written as a label, the group goes as it is given: the gateway
        # takes an empty value, which the record reads as no display group.
        raw = await identities.update(
            "editor",
            expected_spec_digest=cleared.agents[0].spec_digest,
            request_id="group-raw-empty",
            set=AgentSet(labels={"group": ""}),
        )
        assert isinstance(raw, IdentityDone), raw
        assert await read() == dict(everywhere(""), display_group=None)


async def test_archive_and_unarchive_keep_the_agent(tmp_path):
    async with gateway(tmp_path) as identities:
        digest = await _created(identities)
        with pytest.raises(IdentityRefusedError) as refused:
            await identities.unarchive(
                "editor", expected_spec_digest=digest, request_id="unarchive-early"
            )
        assert refused.value.kind == "not_archived"

        archived = await identities.archive(
            "editor", expected_spec_digest=digest, request_id="archive-editor"
        )
        assert isinstance(archived, IdentityDone), archived
        assert "editor" not in {agent.name for agent in (await identities.list()).agents}
        listed = {
            agent.name: agent
            for agent in (await identities.list(include_archived=True)).agents
        }
        assert listed["editor"].archived is True

        restored = await identities.unarchive(
            "editor", expected_spec_digest=digest, request_id="unarchive-editor"
        )
        assert isinstance(restored, IdentityDone), restored
        assert (await identities.get("editor")).archived is False


async def test_remove_retires_the_name_for_good(tmp_path):
    async with gateway(tmp_path) as identities:
        digest = await _created(identities)
        removed = await identities.remove(
            "editor", expected_spec_digest=digest, request_id="remove-editor"
        )
        assert isinstance(removed, IdentityDone), removed
        assert "editor" not in {
            agent.name for agent in (await identities.list(include_archived=True)).agents
        }
        with pytest.raises(IdentityRefusedError) as refused:
            await identities.create(
                [AgentSpec(name="editor", profile="writer")], request_id="create-reuse"
            )
        assert refused.value.kind == "name_taken"
        assert refused.value.field == "agents[0].name"
        assert refused.value.details.get("by") == "removed"


async def test_changes_hold_refuses_every_change_until_released(tmp_path):
    async with gateway(tmp_path) as identities:
        assert await identities.changes_hold(True, reason="deploy") == IdentityChangesHold(
            held=True
        )
        with pytest.raises(IdentityRefusedError) as refused:
            await identities.create(
                [AgentSpec(name="editor", profile="writer")], request_id="create-held"
            )
        assert refused.value.kind == "changes_held"
        assert refused.value.retryable is True
        assert await identities.changes_hold(False) == IdentityChangesHold(held=False)
        # The same request, unchanged, commits once the hold is released.
        outcome = await identities.create(
            [AgentSpec(name="editor", profile="writer")], request_id="create-held"
        )
        assert isinstance(outcome, IdentityDone), outcome


async def test_withdraw_refuses_an_operation_no_decision_is_held_for(tmp_path):
    async with gateway(tmp_path) as identities:
        with pytest.raises(IdentityRefusedError) as refused:
            await identities.withdraw(request_id="never-asked")
        assert refused.value.kind == "decision_not_found"


async def test_a_change_a_person_must_decide_is_held_read_and_withdrawn(tmp_path):
    """A held decision is a normal answer: nothing is written, the same id
    and request return the same state, the operation reads it by either
    name, and its requester withdraws it. No person decides here and nothing
    runs."""
    async with gateway(tmp_path, policy=_A_PERSON_DECIDES_A_CREATE) as identities:
        agents = [AgentSpec(name="editor", profile="writer")]
        held = await identities.create(agents, request_id="create-editor")
        assert isinstance(held, IdentityPendingDecision), held
        assert held.operation_id and held.decision_id
        assert held.deadline_ms > 0
        listed = (await identities.list(include_archived=True)).agents
        assert "editor" not in {agent.name for agent in listed}

        assert await identities.create(agents, request_id="create-editor") == held
        assert await identities.operation(request_id="create-editor") == held
        assert await identities.operation(operation_id=held.operation_id) == held

        withdrawn = await identities.withdraw(request_id="create-editor")
        assert withdrawn == IdentityWithdrawn(
            operation_id=held.operation_id, decision_id=held.decision_id
        )
        # The decision is closed, and nothing was written: the operation
        # reads the withdrawal, and the same id is not asked again.
        for after in (
            await identities.operation(operation_id=held.operation_id),
            await identities.operation(request_id="create-editor"),
        ):
            assert isinstance(after, IdentityRefused), after
            assert after.refusal.kind == "decision_closed"
            assert after.refusal.details.get("state") == "withdrawn"
        with pytest.raises(IdentityRefusedError) as refused:
            await identities.withdraw(operation_id=held.operation_id)
        assert refused.value.kind == "decision_closed"
        with pytest.raises(IdentityRefusedError) as refused:
            await identities.create(agents, request_id="create-editor")
        assert refused.value.kind == "decision_closed"
        listed = (await identities.list(include_archived=True)).agents
        assert "editor" not in {agent.name for agent in listed}


async def test_a_create_and_an_update_set_who_reaches_an_agent_and_how_it_runs(tmp_path):
    async with gateway(tmp_path) as identities:
        created = await identities.create(
            [
                AgentSpec(
                    name="editor",
                    profile="writer",
                    addressability="internal_only",
                    runtime_mode_override="turn_driven",
                )
            ],
            request_id="create-editor",
        )
        assert isinstance(created, IdentityDone), created
        record = await identities.get("editor")
        assert (record.addressability, record.runtime_mode_override) == (
            "internal_only",
            "turn_driven",
        )
        listed = {agent.name: agent for agent in (await identities.list()).agents}
        assert (listed["editor"].addressability, listed["editor"].runtime_mode_override) == (
            "internal_only",
            "turn_driven",
        )
        # A configured agent reads the same way, from its roster row: the
        # default addressability is left out.
        assert (listed["scout"].addressability, listed["scout"].runtime_mode_override) == (
            None,
            "turn_driven",
        )

        updated = await identities.update(
            "editor",
            expected_spec_digest=record.spec_digest,
            request_id="update-editor",
            set=AgentSet(addressability="addressable"),
        )
        assert isinstance(updated, IdentityDone), updated
        after = await identities.get("editor")
        assert (after.addressability, after.runtime_mode_override) == (None, "turn_driven")
        assert after.spec_digest == updated.agents[0].spec_digest
        assert after.spec_digest != record.spec_digest

        with pytest.raises(IdentityRefusedError) as refused:
            await identities.create(
                [AgentSpec(name="clerk", profile="writer", addressability="by_invitation")],
                request_id="create-clerk",
            )
        assert refused.value.kind == "invalid_request"


async def test_a_change_that_stops_or_restores_an_agent_says_what_became_of_its_schedules(
    tmp_path,
):
    """No schedule targets the agent here, so each first answer says that
    none was followed; a replay states nothing of them."""
    async with gateway(tmp_path) as identities:
        digest = await _created(identities)
        steps = [
            ("archive", identities.archive, "paused"),
            ("unarchive", identities.unarchive, "resumed"),
            ("remove", identities.remove, "ended"),
        ]
        for change, call, effect in steps:
            none_followed = SchedulesFollowed(effect=effect, count=0)
            planned = await identities.plan(
                change,
                AgentRef(
                    name="editor",
                    expected_spec_digest=digest,
                    request_id=f"plan-{change}-editor",
                ),
            )
            assert planned.schedules == none_followed, change

            first = await call(
                "editor", expected_spec_digest=digest, request_id=f"{change}-editor"
            )
            assert isinstance(first, IdentityDone), first
            assert first.agents[0].schedules == none_followed, change

            replay = await call(
                "editor", expected_spec_digest=digest, request_id=f"{change}-editor"
            )
            assert isinstance(replay, IdentityDone), replay
            assert replay.operation_id == first.operation_id
            assert [agent.name for agent in replay.agents] == ["editor"]
            assert replay.agents[0].schedules is None, change
            read = await identities.operation(request_id=f"{change}-editor")
            assert isinstance(read, IdentityDone), read
            assert read.agents[0].schedules is None, change

        # A change that takes no schedule with it says nothing of them.
        record = await identities.get("scout")
        adopted = await identities.adopt(
            "scout", expected_spec_digest=record.spec_digest, request_id="adopt-scout"
        )
        assert isinstance(adopted, IdentityDone), adopted
        assert adopted.agents[0].schedules is None


async def test_the_host_settles_the_preparation_of_an_agent_it_created(tmp_path):
    async with gateway(tmp_path, policy=_THE_HOST_PREPARES_WRITERS) as identities:
        waiting = await identities.create(
            [AgentSpec(name="editor", profile="writer")], request_id="create-editor"
        )
        assert isinstance(waiting, IdentityPendingPreparation), waiting
        assert [agent.name for agent in waiting.agents] == ["editor"]
        assert (await identities.get("editor")).readiness == "preparation_pending"

        settled = await identities.settle_preparation("editor", request_id="settle-editor")
        assert isinstance(settled, IdentityDone), settled
        agent = settled.agents[0]
        assert (agent.name, agent.state) == ("editor", "committed")
        assert agent.seat in ("seated", "owed")
        assert (await identities.get("editor")).readiness != "preparation_pending"
        # The same id and name answer the same result and write nothing.
        again = await identities.settle_preparation("editor", request_id="settle-editor")
        assert isinstance(again, IdentityDone), again
        assert again.operation_id == settled.operation_id
        # The create reads done once its agent is settled.
        assert isinstance(
            await identities.operation(request_id="create-editor"), IdentityDone
        )

        with pytest.raises(IdentityRefusedError) as refused:
            await identities.settle_preparation("editor", request_id="settle-editor-2")
        assert refused.value.kind == "preparation_not_pending"
        with pytest.raises(IdentityRefusedError) as refused:
            await identities.settle_preparation("nobody", request_id="settle-nobody")
        assert refused.value.kind == "identity_unknown"
        assert refused.value.field == "name"
        # An agent the host configures, of a profile the policy does not
        # prepare, awaits none.
        with pytest.raises(IdentityRefusedError) as refused:
            await identities.settle_preparation("scout", request_id="settle-scout")
        assert refused.value.kind == "preparation_not_pending"


async def test_a_status_says_when_the_roster_lists_an_agent_served_from_its_record(tmp_path):
    async with gateway(tmp_path) as identities:
        runtime = identities._runtime
        assert (await runtime.status("scout")).roster_listing_superseded is False
        record = await identities.get("scout")
        adopted = await identities.adopt(
            "scout", expected_spec_digest=record.spec_digest, request_id="adopt-scout"
        )
        assert isinstance(adopted, IdentityDone), adopted
        # The roster still lists scout, and its record serves it now.
        assert (await runtime.status("scout")).roster_listing_superseded is True
        # An agent the roster does not list says nothing.
        await _created(identities)
        assert (await runtime.status("editor")).roster_listing_superseded is False


async def test_get_list_the_directory_and_a_plan_say_when_the_roster_lists_an_agent(tmp_path):
    async with gateway(tmp_path) as identities:

        async def read(name: str) -> list[bool]:
            listed = {agent.name: agent for agent in (await identities.list()).agents}
            peers = {peer.name: peer for peer in (await identities.directory()).peers}
            return [
                (await identities.get(name)).roster_listing_superseded,
                listed[name].roster_listing_superseded,
                peers[name].roster_listing_superseded,
            ]

        async def planned_rename(name: str, digest: str) -> bool:
            plan = await identities.plan(
                "update",
                UpdateAgent(
                    name=name,
                    expected_spec_digest=digest,
                    request_id=f"plan-rename-{name}",
                    set=AgentSet(display_name="Renamed"),
                ),
            )
            return plan.roster_listing_superseded

        # The roster lists scout and serves it: nothing is superseded.
        record = await identities.get("scout")
        assert await read("scout") == [False, False, False]
        plan = await identities.plan(
            "adopt",
            AgentRef(
                name="scout",
                expected_spec_digest=record.spec_digest,
                request_id="plan-adopt-scout",
            ),
        )
        assert plan.roster_listing_superseded is False

        adopted = await identities.adopt(
            "scout", expected_spec_digest=record.spec_digest, request_id="adopt-scout"
        )
        assert isinstance(adopted, IdentityDone), adopted
        # The roster still lists scout, and its record serves it now.
        assert await read("scout") == [True, True, True]
        assert await planned_rename("scout", record.spec_digest) is True
        # An agent the roster does not list says nothing.
        digest = await _created(identities)
        assert await read("editor") == [False, False, False]
        assert await planned_rename("editor", digest) is False


class LabelledRoster:
    """``scout`` as the host's configuration declares it, with the labels
    that configuration gives it. :meth:`declare` stands for an edit of a
    running host's configuration: the next read of the roster answers the
    new labels."""

    def __init__(self, labels: dict[str, str]) -> None:
        self._labels = dict(labels)

    def declare(self, labels: dict[str, str]) -> None:
        self._labels = dict(labels)

    async def roster(self, context: dict) -> list[DurableAgentSpec]:
        return [
            DurableAgentSpec(
                identity="scout",
                profile="researcher",
                addressability="addressable",
                display_name="Scout",
                labels=dict(self._labels),
                runtime_mode_override="turn_driven",
            )
        ]


@contextlib.asynccontextmanager
async def declaring(tmp_path: Path, roster: LabelledRoster):
    """A gateway over ``tmp_path``'s state whose configuration is
    ``roster``. Its console takes this process's reads, so a row reads what
    a console is sent."""
    mob_toml = tmp_path / "mob.toml"
    mob_toml.write_text(_MOB_TOML)
    state_dir = tmp_path / "state"
    state_dir.mkdir(exist_ok=True)
    runtime = await (
        Meta.builder()
        .gateway(_GATEWAY_BIN)
        .mob(str(mob_toml))
        .persistent_state(str(state_dir))
        .roster(roster)
        .identity_creation(_HOST_MAY_CHANGE_AGENTS)
        .console_auth_required(False)
        .build()
    )
    try:
        yield runtime
    finally:
        await runtime.shutdown()


def _console_experience(base: str) -> dict:
    """The snapshot a console loads first, as the gateway serves it."""
    with urllib.request.urlopen(f"{base}/console/experience", timeout=20) as response:
        return json.loads(response.read().decode("utf-8"))


def _of(labels, keys) -> dict[str, str | None]:
    """``labels`` under ``keys``; a key the labels do not hold reads ``None``."""
    return {key: (labels or {}).get(key) for key in keys}


async def _labels_by_read(runtime, name: str, keys) -> dict[str, dict | None]:
    """``name``'s labels under ``keys`` as each stock read answers them: its
    record, the mob's member, the console's identity list and the row a
    console's sidebar is sent, and with them the group that row files the
    agent under. A member also carries labels the gateway sets itself (its
    profile's name, for one), so only ``keys`` are read. A read that does
    not list the agent answers ``None``."""
    record = await runtime.identities.get(name)
    members = [
        member
        for member in await runtime.mob_handle().list_members()
        if member.agent_identity == name
    ]
    listed = [entry for entry in await runtime.list_identities() if entry.identity == name]
    experience = await asyncio.to_thread(_console_experience, runtime.rust_http_base_url)
    rows = [
        row
        for row in experience["agent_sidebar"]["live_snapshot"]["agents"]
        if row.get("identity") == name
    ]
    return {
        "record": _of(record.labels, keys),
        "member": _of(members[0].labels, keys) if members else None,
        "console identity list": _of(listed[0].labels, keys) if listed else None,
        "sidebar row": _of(rows[0].get("labels"), keys) if rows else None,
        "sidebar group": {"group": rows[0].get("group")} if rows else None,
    }


def _every_read(declared: dict[str, str]) -> dict[str, dict]:
    """What :func:`_labels_by_read` answers of an agent every read knows
    under the labels ``declared``."""
    return {
        "record": dict(declared),
        "member": dict(declared),
        "console identity list": dict(declared),
        "sidebar row": dict(declared),
        "sidebar group": {"group": declared["group"]},
    }


async def _settled(runtime, name: str, declared: dict[str, str], within: float = 20.0):
    """What each read answers of ``name`` once all of them answer
    ``declared``, or what they answer when ``within`` seconds have passed:
    a console's rows follow the mob's members a moment behind."""
    loop = asyncio.get_running_loop()
    deadline = loop.time() + within
    while True:
        reads = await _labels_by_read(runtime, name, declared)
        if reads == _every_read(declared) or loop.time() >= deadline:
            return reads
        await asyncio.sleep(0.5)


async def _seat_of(runtime, name: str) -> tuple[str | None, str] | None:
    """The seat ``name``'s member holds, as the console lists it: the
    session it is bound to and its runtime member id. A member that is
    seated again on its session keeps the session and takes the next id, so
    the pair tells a kept seat from a new one."""
    for entry in await runtime.list_identities():
        if entry.identity == name:
            return (entry.session_id, entry.runtime_member_id)
    return None


async def test_a_declared_agents_changed_labels_are_read_the_same_everywhere_after_a_restart(
    tmp_path,
):
    """The host's configuration declares ``scout`` under one group. The
    gateway stops, the configuration moves the agent to another group, and
    the gateway starts again over the same state. The agent's record, the
    mob's member and what a console is sent then name one group, the one
    the configuration declares now, and the member still holds the seat it
    had, on the same session and under the same runtime member id: nothing
    is seated again for a label. Every read names that group at the first
    read after the start. A roster refresh of the running gateway follows a
    further edit the same way; a console's snapshot carries it from its
    second load, so the reads after the refresh are repeated until they
    agree."""
    before = {"group": "Research", "team": "Research"}
    after = {"group": "Field", "team": "Field"}
    later = {"group": "Review", "team": "Review"}
    async with declaring(tmp_path, LabelledRoster(before)) as runtime:
        assert await _settled(runtime, "scout", before) == _every_read(before)
        seat = await _seat_of(runtime, "scout")
        assert seat and seat[0] and seat[1], seat
    configuration = LabelledRoster(after)
    async with declaring(tmp_path, configuration) as runtime:
        first = await _labels_by_read(runtime, "scout", after)
        assert first == _every_read(after), first
        assert await _seat_of(runtime, "scout") == seat
        configuration.declare(later)
        await runtime.reconcile()
        assert await _settled(runtime, "scout", later) == _every_read(later)
        assert await _seat_of(runtime, "scout") == seat


async def test_an_agent_that_waits_for_its_host_says_so_and_names_its_create(tmp_path):
    async with gateway(tmp_path, policy=_THE_HOST_PREPARES_WRITERS) as identities:
        runtime = identities._runtime
        waiting = await identities.create(
            [AgentSpec(name="editor", profile="writer")], request_id="create-editor"
        )
        assert isinstance(waiting, IdentityPendingPreparation), waiting
        # Its create is open until the host settles it.
        assert (await identities.get("editor")).open_operations == (waiting.operation_id,)
        listed = {agent.name: agent for agent in (await identities.list()).agents}
        assert listed["editor"].open_operations == (waiting.operation_id,)
        assert listed["scout"].open_operations == ()
        status = await runtime.status("editor")
        assert (status.preparation_pending, status.archived) == (True, False)

        settled = await identities.settle_preparation("editor", request_id="settle-editor")
        assert isinstance(settled, IdentityDone), settled
        assert (await identities.get("editor")).open_operations == ()
        status = await runtime.status("editor")
        assert (status.preparation_pending, status.archived) == (False, False)


async def test_an_archived_agent_says_so_on_its_status(tmp_path):
    async with gateway(tmp_path) as identities:
        runtime = identities._runtime
        digest = await _created(identities)
        assert (await runtime.status("editor")).archived is False
        archived = await identities.archive(
            "editor", expected_spec_digest=digest, request_id="archive-editor"
        )
        assert isinstance(archived, IdentityDone), archived
        status = await runtime.status("editor")
        assert (status.archived, status.preparation_pending) == (True, False)
        restored = await identities.unarchive(
            "editor", expected_spec_digest=digest, request_id="unarchive-editor"
        )
        assert isinstance(restored, IdentityDone), restored
        assert (await runtime.status("editor")).archived is False
        assert (await runtime.status("scout")).archived is False


async def test_a_held_change_of_an_agent_is_one_of_its_open_operations(tmp_path):
    async with gateway(tmp_path, policy=_A_PERSON_DECIDES_A_DESCRIPTIVE_CHANGE) as identities:
        digest = await _created(identities)
        assert (await identities.get("editor")).open_operations == ()

        held = await identities.update(
            "editor",
            expected_spec_digest=digest,
            request_id="rename-editor",
            set=AgentSet(display_name="Editor II"),
        )
        assert isinstance(held, IdentityPendingDecision), held
        assert (await identities.get("editor")).open_operations == (held.operation_id,)
        listed = {agent.name: agent for agent in (await identities.list()).agents}
        assert listed["editor"].open_operations == (held.operation_id,)
        assert listed["scout"].open_operations == ()

        await identities.withdraw(request_id="rename-editor")
        assert (await identities.get("editor")).open_operations == ()
        assert (await identities.get("editor")).display_name is None


async def test_directory_lists_what_a_change_may_name(tmp_path):
    async with gateway(tmp_path) as identities:
        directory = await identities.directory()
        assert isinstance(directory, AgentDirectoryPage)
        assert {entry.profile for entry in directory.profiles} == {"researcher", "writer"}
        assert all(entry.verdict == "allowed" for entry in directory.profiles)
        assert "scout" in {peer.name for peer in directory.peers}
        narrowed = await identities.directory(query="writ")
        assert {entry.profile for entry in narrowed.profiles} == {"writer"}


async def test_a_model_choice_stays_with_one_sibling_across_restart(tmp_path):
    policy = dict(_HOST_MAY_CHANGE_AGENTS, model_choices={"writer": ["gpt-5.4-mini"]})
    request_id = "model-pair"
    # Reverse name order: an index in a sorted batch identifies the wrong agent.
    agents = [AgentSpec("proofreader", "writer", model="gpt-5.4-mini"), AgentSpec("editor", "writer")]

    async def check_records(identities, saved):
        digests = {agent.name: agent.spec_digest for agent in saved.agents}
        assert len(saved.agents) == 2 and set(digests) == {"proofreader", "editor"}
        selected = await identities.get("proofreader")
        inherited = await identities.get("editor")
        assert selected.profile == inherited.profile == "writer"
        assert selected.model == selected.model_override == "gpt-5.4-mini"
        assert inherited.model == "gpt-5.5"
        assert inherited.model_override is None
        assert selected.spec_digest == digests["proofreader"]
        assert inherited.spec_digest == digests["editor"]

    async with gateway(tmp_path, policy) as identities:
        profiles = {p.profile: p for p in (await identities.directory()).profiles}
        assert profiles["writer"].verdict == "allowed"
        assert profiles["writer"].model == "gpt-5.5"
        assert profiles["writer"].model_choices == ("gpt-5.4-mini",)
        assert profiles["researcher"].model_choices == ()
        plain = [AgentSpec(agent.name, agent.profile) for agent in agents]
        inherited = await identities.plan("create", CreateAgents(plain, request_id))
        plan = await identities.plan("create", CreateAgents(agents, request_id))
        assert plan.outcome == inherited.outcome == "allow"
        assert "gpt-5.4-mini" in plan.rendering
        assert plan.request_digest != inherited.request_digest
        assert plan.subject_digest != inherited.subject_digest
        assert isinstance(await identities.operation(request_id=request_id), IdentityOperationUnknown)
        saved = await identities.create(agents, request_id=request_id)
        assert isinstance(saved, IdentityDone), saved
        await check_records(identities, saved)

    async with gateway(tmp_path, policy) as reopened:
        await check_records(reopened, saved)


async def test_a_withdrawn_model_choice_refuses_plan_and_create_before_either_agent(tmp_path):
    # Keep create permission, but withdraw an option a client legitimately read.
    policy = dict(_HOST_MAY_CHANGE_AGENTS, model_choices={"writer": ["gpt-5.4-mini"]})
    request_id = "stale-model"
    async with gateway(tmp_path, policy) as identities:
        writer = next(p for p in (await identities.directory()).profiles if p.profile == "writer")
        assert writer.model_choices == ("gpt-5.4-mini",)
        agents = [
            AgentSpec("proofreader", "writer"),
            AgentSpec("editor", "writer", model=writer.model_choices[0]),
        ]
        request = CreateAgents(agents, request_id)
        assert (await identities.plan("create", request)).outcome == "allow"

    narrowed = dict(policy, model_choices={"writer": []})
    async with gateway(tmp_path, narrowed) as identities:
        writer = next(p for p in (await identities.directory()).profiles if p.profile == "writer")
        assert writer.verdict == "allowed" and writer.model_choices == ()
        for call in (
            lambda: identities.plan("create", request),
            lambda: identities.create(agents, request_id=request_id),
        ):
            with pytest.raises(IdentityRefusedError) as refused:
                await call()
            assert refused.value.code == -32058
            assert refused.value.kind == "change_denied"
            assert refused.value.field == "agents[1].model"
            assert isinstance(await identities.operation(request_id=request_id), IdentityOperationUnknown)
            for agent in agents:
                with pytest.raises(IdentityRefusedError) as missing:
                    await identities.get(agent.name)
                assert missing.value.kind == "identity_unknown"

        # Neither name nor the request ID was consumed. Only the choice changes.
        corrected = [AgentSpec(agent.name, agent.profile) for agent in agents]
        saved = await identities.create(corrected, request_id=request_id)
        assert isinstance(saved, IdentityDone), saved
        assert {agent.name for agent in saved.agents} == {"proofreader", "editor"}
        for agent in agents:
            record = await identities.get(agent.name)
            assert record.model == "gpt-5.5" and record.model_override is None


async def test_the_directory_says_why_a_profile_is_refused_and_who_asks(tmp_path):
    """The directory names the caller as the host's rules read it, and a
    profile they refuse the caller says why. Under the rule that lets the
    host on the stdio surface create, both profiles are allowed and carry no
    cause; under a policy whose one rule is for an adoption, no rule covers
    a create (``no_rule``); a launch without a policy says that of every
    profile (``no_policy``). Under a rule that allows a create of one named
    agent alone, the list answers the most generous answer an agent the
    rules name would get: ``allowed``, with no cause."""
    from meerkat_meta import DirectoryRequester

    adopt_only = {
        "enabled": True,
        "approval": {
            "rules": [
                {
                    "change": ["adopt"],
                    "requester": {"kind": "host", "surface": "rpc"},
                    "outcome": {"kind": "allow"},
                }
            ]
        },
    }
    one_named_agent = {
        "enabled": True,
        "approval": {
            "rules": [
                {
                    "change": ["create"],
                    "requester": {"kind": "host", "surface": "rpc"},
                    "target": {"identity": ["named-one"]},
                    "outcome": {"kind": "allow"},
                }
            ]
        },
    }
    for launch, policy, verdict, cause in (
        ("allowed", _HOST_MAY_CHANGE_AGENTS, "allowed", None),
        ("no-rule", adopt_only, "not_allowed", "no_rule"),
        ("no-policy", None, "not_allowed", "no_policy"),
        ("one-named-agent", one_named_agent, "allowed", None),
    ):
        home = tmp_path / launch
        home.mkdir()
        async with gateway(home, policy=policy) as identities:
            directory = await identities.directory()
        assert directory.requester == DirectoryRequester(kind="host", surface="rpc"), launch
        assert {
            (entry.profile, entry.verdict, entry.cause) for entry in directory.profiles
        } == {("researcher", verdict, cause), ("writer", verdict, cause)}, launch


async def test_plan_answers_the_outcome_and_writes_nothing(tmp_path):
    async with gateway(tmp_path) as identities:
        record = await identities.get("scout")
        plan = await identities.plan(
            "adopt",
            AgentRef(
                name="scout",
                expected_spec_digest=record.spec_digest,
                request_id="plan-adopt",
            ),
        )
        assert isinstance(plan, IdentityChangePlan)
        assert plan.outcome == "allow"
        assert plan.change == "adopt"
        assert plan.request_digest.startswith("sha256:")
        assert plan.subject_digest.startswith("sha256:")
        assert "scout" in plan.rendering
        # Nothing was written: the operation is unknown, and the agent is
        # still declared by configuration.
        assert isinstance(
            await identities.operation(request_id="plan-adopt"), IdentityOperationUnknown
        )
        with pytest.raises(IdentityRefusedError) as refused:
            await identities.update(
                "scout",
                expected_spec_digest=record.spec_digest,
                request_id="update-after-plan",
                set=AgentSet(display_name="Scout II"),
            )
        assert refused.value.kind == "owner_read_only"


async def test_a_policy_the_gateway_cannot_read_refuses_the_launch(tmp_path):
    """The SDK sends the policy unchanged: the gateway owns its shape, and a
    launch with a policy it cannot read fails at init, naming where."""
    for policy, where in (
        # A rule names the changes it governs.
        (
            {
                "enabled": True,
                "approval": {
                    "rules": [
                        {
                            "requester": {"kind": "host", "surface": "rpc"},
                            "outcome": {"kind": "allow"},
                        }
                    ]
                },
            },
            "identity_creation.approval.rules[0].change",
        ),
        # An authority change always needs a person's decision.
        (
            {
                "enabled": True,
                "approval": {
                    "rules": [{"change": ["authority"], "outcome": {"kind": "allow"}}]
                },
            },
            "identity_creation.approval.rules[0]",
        ),
        # A member the policy does not have.
        ({"enabled": True, "custody": "store"}, "identity_creation"),
    ):
        with pytest.raises(Exception) as raised:
            async with gateway(tmp_path, policy=policy):
                pass
        failure = getattr(raised.value, "startup_error", raised.value)
        assert isinstance(failure, RpcError), repr(failure)
        assert where in str(failure), (policy, str(failure))


async def _reads_answer_and_every_change_is_denied(identities) -> None:
    """The family's reads answer; a change, and the plan of one, is refused
    ``change_denied`` and writes nothing."""
    record = await identities.get("scout")
    assert record.spec_digest.startswith("sha256:")
    assert "scout" in {agent.name for agent in (await identities.list()).agents}
    assert isinstance(await identities.directory(), AgentDirectoryPage)
    request = AgentRef(
        name="scout", expected_spec_digest=record.spec_digest, request_id="adopt-scout"
    )
    for refused_call in (
        lambda: identities.adopt(
            "scout", expected_spec_digest=record.spec_digest, request_id="adopt-scout"
        ),
        lambda: identities.plan("adopt", request),
        lambda: identities.create(
            [AgentSpec(name="editor", profile="writer")], request_id="create-editor"
        ),
    ):
        with pytest.raises(IdentityRefusedError) as refused:
            await refused_call()
        assert refused.value.kind == "change_denied"
        assert refused.value.kind in IDENTITY_REFUSAL_KINDS
        assert refused.value.retryable is False
    assert isinstance(
        await identities.operation(request_id="adopt-scout"), IdentityOperationUnknown
    )
    assert {agent.name for agent in (await identities.list()).agents} == {"scout"}


async def test_a_launch_without_the_policy_refuses_every_change(tmp_path):
    """Never method not found: on a launch that gives no policy the reads
    answer and every change is the family's refusal."""
    async with gateway(tmp_path, policy=None) as identities:
        await _reads_answer_and_every_change_is_denied(identities)


async def test_a_disabled_policy_refuses_every_change(tmp_path):
    async with gateway(tmp_path, policy={"enabled": False}) as identities:
        await _reads_answer_and_every_change_is_denied(identities)


async def test_a_policy_without_a_matching_rule_denies_the_change(tmp_path):
    """An enabled policy governs the changes its rules name; a change no
    rule matches gets the default, deny."""
    adopt_only = {
        "enabled": True,
        "approval": {
            "rules": [
                {
                    "change": ["adopt"],
                    "requester": {"kind": "host", "surface": "rpc"},
                    "outcome": {"kind": "allow"},
                }
            ]
        },
    }
    async with gateway(tmp_path, policy=adopt_only) as identities:
        record = await identities.get("scout")
        with pytest.raises(IdentityRefusedError) as refused:
            await identities.create(
                [AgentSpec(name="editor", profile="writer")], request_id="create-editor"
            )
        assert refused.value.kind == "change_denied"
        assert refused.value.details.get("change") == "create"
        adopted = await identities.adopt(
            "scout", expected_spec_digest=record.spec_digest, request_id="adopt-scout"
        )
        assert isinstance(adopted, IdentityDone), adopted


async def test_params_the_gateway_cannot_read_are_the_familys_refusal(tmp_path):
    async with gateway(tmp_path) as identities:
        runtime = identities._runtime
        digest = "sha256:" + "0" * 64
        for params, problem, field in (
            # A change names its operation.
            ({"name": "scout", "expected_spec_digest": digest}, "empty", "request_id"),
            # A member is missing.
            ({"request_id": "r", "name": "scout"}, "malformed", None),
            # A member the request does not have.
            (
                {
                    "request_id": "r",
                    "name": "scout",
                    "expected_spec_digest": digest,
                    "custody": "store",
                },
                "malformed",
                None,
            ),
        ):
            with pytest.raises(IdentityRefusedError) as refused:
                await runtime._rpc("meta/identity/adopt", params)
            assert refused.value.kind == "invalid_request", params
            assert refused.value.details.get("problem") == problem, params
            assert refused.value.field == field, params
