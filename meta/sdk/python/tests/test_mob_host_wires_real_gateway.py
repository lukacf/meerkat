"""A wire between an agent placed on a member host and an agent the gateway
itself runs, against a real gateway and a real member host.

One scene. The mob has one local agent (``clerk``) and one agent placed on a
bound member host (``outpost``). The gateway wires them by its own dynamic
wiring: the host's topology provider names the edge and ``reconcile_edges``
applies it.

What holds for such a wire:

- The gateway's agent of it stays built. A retire of it, which is taken
  while the agent has no such wire, is refused while the wire stands, and
  the agent is as it was.
- An agent that is at rest when the wire is made is built by the wiring.
- The wire goes with the placed agent: once the roster names the placed
  agent no longer and is reconciled, the placed agent is retired, the wire
  is gone, and a retire of the gateway's agent is taken again.
- A wire the topology names no longer is not taken away by a gateway that
  names no address for its own agents: the wiring call reports the failed
  unwire on that edge and is not complete, and a gateway that is started
  again in that state comes up, with the wire and the same report.
- The wire is committed and delivers in neither direction: the gateway
  names no address at which a member host reaches the gateway's own agents.
  The wiring call answers, and the mob lists the wire on both agents. The
  local agent's send is not acknowledged, the placed agent lists no peer,
  and the gateway's log says that the route to the member host is still
  owed.

A delivery is what the cross-mob rows call one: a model request of the OTHER
agent that carries the sender's token as a peer message. No row calls a model
provider: both processes run their agents on the local chat-completions
stand-in of the cross-mob rows, over the self-hosted route with no
credential.

What these rows do not show: a second mob of the same gateway.

Run, as the rows of ``test_mob_hosts_real_gateway.py``:
    scripts/repo-cargo build -p meerkat-meta --bin rpc_gateway
    scripts/repo-cargo build -p rkat
    META_GATEWAY_BIN=<rpc_gateway> META_MEMBER_HOST_RKAT_BIN=<rkat> \\
        PYTHONPATH=sdk/python python3 -m pytest \\
        sdk/python/tests/test_mob_host_wires_real_gateway.py -q
"""
from __future__ import annotations

import asyncio
import contextlib
import json
import re
import time
from pathlib import Path

import pytest

from meerkat_meta.builder import Meta
from meerkat_meta.errors import RpcError
from meerkat_meta.identity_first_models import ManagedPeerEdge

from . import test_mob_hosts_real_gateway as rows
from .test_mob_hosts_real_gateway import scratch  # noqa: F401  (the rows' fixture)
from .test_wire_cross_mob_real_gateways import _delivered, _sender_result

pytestmark = rows.pytestmark

# The names the two agents have as peers of each other.
_LOCAL_PEER = f"{rows._MOB_ID}/researcher/{rows._LOCAL}"
_PLACED_PEER = f"{rows._MOB_ID}/researcher/{rows._PLACED}"

_FROM_LOCAL = "wire-from-clerk-3d1f"
_FROM_PLACED = "wire-from-outpost-8a27"

# A retire that Core does not carry out now and that a later call may:
# the agent is being built, or has work in flight.
_NOT_NOW = -32052
# What a retire that was taken answers.
_RETIRED = {"identity": rows._LOCAL, "cleanup_warning": None}
# How a retire of the gateway's agent of such a wire is refused: as an
# internal error, whose message ends with the mob's reason. The message is
# no contract: the rows hold its ending to tell this refusal from any other
# internal error.
_REFUSED = -32603
_STAYS_BUILT = "a member wired to a placed member stays live while that wiring exists"
# The reason a retire of the placed agent itself is refused with.
_HOST_OWNED = "a placed member's materialization is owned by its member host"

_PEERS_TRIGGER = re.compile(r"SCRIPTED-PEERS token=([a-z0-9-]+)")
_PEER_ID = re.compile(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}")
_CHUNK = {"id": "fake", "object": "chat.completion.chunk", "created": 1, "model": rows._MODEL}


class _ModelThatReadsPeers(rows._ModelThatKeepsTools):
    """The stand-in model of the placed rows, with one more scripted call: a
    user message ``SCRIPTED-PEERS token=<t>`` makes the agent call its
    ``peers`` tool once, and the request that follows carries what the tool
    answered."""

    def __init__(self) -> None:
        self._peers_asked: set[str] = set()
        super().__init__()

    def answer(self, body: dict) -> list[dict]:
        triggers = _PEERS_TRIGGER.findall(json.dumps(body.get("messages", [])))
        with self._lock:
            asks_now = bool(triggers) and triggers[-1] not in self._peers_asked
            if asks_now:
                self._peers_asked.add(triggers[-1])
        if not asks_now:
            return super().answer(body)
        call = {
            "role": "assistant",
            "tool_calls": [
                {
                    "index": 0,
                    "id": f"call-peers-{triggers[-1]}",
                    "type": "function",
                    "function": {"name": "peers", "arguments": "{}"},
                }
            ],
        }
        return [
            {**_CHUNK, "choices": [{"index": 0, "delta": call, "finish_reason": None}]},
            {**_CHUNK, "choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls"}]},
            {
                **_CHUNK,
                "choices": [],
                "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2},
            },
        ]

    def peers_answer(self, token: str) -> str | None:
        """What the ``peers`` tool answered the agent asked with ``token``:
        the rest of the recorded request that follows the trigger."""
        marker = f"SCRIPTED-PEERS token={token}"
        with self._lock:
            for text in reversed(self.requests):
                if marker in text:
                    return text.rsplit(marker, 1)[-1]
        return None


class _TheWire:
    """The host's topology: the one wire between the local agent and the
    placed one, while the row has it on."""

    def __init__(self) -> None:
        self.on = False

    async def compute_edges(self, target_identities: list[str], context) -> list[ManagedPeerEdge]:
        if not self.on:
            return []
        return [ManagedPeerEdge(a=rows._LOCAL, b=rows._PLACED)]


async def _a_gateway(scratch: Path, fake, roster, wire: _TheWire):  # noqa: F811
    """Start a gateway on the scene's state: the first start writes the
    scene's files, a later start finds them."""
    scratch.mkdir(parents=True, exist_ok=True)
    mob_toml = scratch / "mob.toml"
    if not mob_toml.exists():
        mob_toml.write_text(rows._placed_mob_toml(skill=True))
    config = scratch / "config.toml"
    if not config.exists():
        config.write_text(rows._config_toml(fake.base_url))
    state_dir = scratch / "state"
    state_dir.mkdir(exist_ok=True)
    return await (
        Meta.builder()
        .gateway(rows._GATEWAY_BIN)
        .mob(str(mob_toml))
        .meerkat_config(config)
        .persistent_state(str(state_dir))
        .roster(roster)
        .topology_provider(wire)
        .build()
    )


class _Scene:
    """The gateway and its mob, the bound member host with the id the mob
    knows it by, the roster the host declares, and the wire the host's
    topology names."""

    def __init__(self, scratch: Path, fake, runtime, host, wire: _TheWire, roster) -> None:  # noqa: F811
        self.scratch = scratch
        self.fake = fake
        self.runtime = runtime
        self.mob = None
        self.host = host
        self.host_id = ""
        self.wire = wire
        self.roster = roster
        # Whether the gateway is down: between a shutdown and the start that
        # follows it.
        self.down = False

    async def started_again(self) -> None:
        """Shut the gateway down and start it again on its state."""
        await self.runtime.shutdown()
        self.down = True
        self.runtime = await _a_gateway(self.scratch, self.fake, self.roster, self.wire)
        self.down = False
        await self.runtime.wait_identity_bootstrap(timeout=120)
        self.mob = self.runtime.mob_handle()

    async def wired(self) -> dict[str, list[str]]:
        """Whom the mob lists each agent as wired to."""
        return {
            member.agent_identity: sorted(member.wired_to)
            for member in await self.mob.list_members()
        }

    async def make_the_wire(self) -> None:
        """The host's topology names the wire and the gateway applies it:
        the wiring call answers and names the wire as made, and the mob
        lists it on both agents."""
        self.wire.on = True
        report = await self.mob.reconcile_edges()
        assert report.is_complete, report
        assert report.wired_edges == [{"a": rows._LOCAL, "b": rows._PLACED}], report
        assert await self.wired() == {
            rows._LOCAL: [rows._PLACED],
            rows._PLACED: [rows._LOCAL],
        }


@contextlib.asynccontextmanager
async def _a_gateway_and_a_placed_agent(scratch: Path, fake: _ModelThatReadsPeers):  # noqa: F811
    """A gateway and a bound member host with one local agent and one placed
    agent, not wired yet. The placed agent is built by a message of its
    own."""
    host = rows.MemberHost(scratch / "member-host")
    host.set_config(rows._config_toml(fake.base_url))
    host.start()
    try:
        descriptor = await host.descriptor()
        roster = rows.PlacedRoster()
        wire = _TheWire()
        scene = _Scene(
            scratch, fake, await _a_gateway(scratch, fake, roster, wire), host, wire, roster
        )
        try:
            runtime = scene.runtime
            await runtime.wait_identity_bootstrap(timeout=120)
            scene.mob = runtime.mob_handle()
            bound = await scene.mob.bind_host(descriptor)
            scene.host_id = bound.host_id
            roster.placement = bound.host_id
            outcomes = (await runtime.reconcile())["outcomes"]
            assert outcomes[rows._PLACED].get("error") is None, outcomes[rows._PLACED]
            await runtime.send(rows._PLACED, f"Report {rows._PLACED_TOKEN} in one word.")
            await rows._the_turn_that_reports(fake, rows._PLACED_TOKEN, host.log)
            yield scene
        finally:
            if not scene.down:
                await scene.runtime.shutdown()
    finally:
        host.stop()


async def _a_turn_of_the_local_agent(scene: _Scene, fake: _ModelThatReadsPeers, token: str):
    """A message to the local agent runs its turn: the model is asked with
    it."""
    await scene.runtime.send(rows._LOCAL, f"Report {token} in one word.")
    await rows._the_turn_that_reports(fake, token)


async def _the_retire_of(runtime, identity: str, seconds: float = 60):
    """Retire ``identity`` and answer what the gateway answered: the result,
    or the refusal. A retire that Core does not carry out now, because the
    agent is being built or has work in flight, is asked again for up to
    ``seconds``."""
    deadline = time.monotonic() + seconds
    while True:
        try:
            return await runtime.retire(identity)
        except RpcError as refusal:
            if refusal.code != _NOT_NOW or time.monotonic() >= deadline:
                return refusal
        await asyncio.sleep(0.5)


async def _the_peers_of(runtime, fake: _ModelThatReadsPeers, agent: str, token: str) -> str:
    """Have ``agent`` call its ``peers`` tool, and answer what the tool gave
    it."""
    await runtime.send(agent, f"SCRIPTED-PEERS token={token}")
    deadline = time.monotonic() + 90
    while True:
        answer = fake.peers_answer(token)
        if answer is not None:
            return answer
        assert time.monotonic() < deadline, f"{agent} was not answered by its peers tool"
        await asyncio.sleep(0.2)


def _the_one_peer_id(peers_answer: str, peer: str) -> str:
    """The id of ``peer`` in an answer of the ``peers`` tool that lists it
    and nobody else."""
    assert peer in peers_answer, peers_answer
    ids = sorted(set(_PEER_ID.findall(peers_answer)))
    assert len(ids) == 1, f"one peer is listed: {peers_answer}"
    return ids[0]


@rows.needs_a_member_host
async def test_the_gateways_agent_of_a_wire_to_a_placed_agent_is_not_retired_while_the_wire_stands(
    scratch,  # noqa: F811
):
    with contextlib.closing(_ModelThatReadsPeers()) as fake:
        async with _a_gateway_and_a_placed_agent(scratch, fake) as scene:
            # With no wire the retire is taken, and the agent's next message
            # runs its turn.
            await _a_turn_of_the_local_agent(scene, fake, rows._LOCAL_TOKEN)
            retired = await _the_retire_of(scene.runtime, rows._LOCAL)
            assert retired == _RETIRED, retired
            await _a_turn_of_the_local_agent(scene, fake, "clerk-before-the-wire-7b4d")

            # With the wire the retire is refused, and says why.
            await scene.make_the_wire()
            refusal = await _the_retire_of(scene.runtime, rows._LOCAL)
            assert isinstance(refusal, RpcError), refusal
            assert refusal.code == _REFUSED, refusal
            assert str(refusal).endswith(_STAYS_BUILT), refusal
            # A second call is answered the same: nothing was half done.
            again = await _the_retire_of(scene.runtime, rows._LOCAL)
            assert isinstance(again, RpcError), again
            assert (again.code, str(again)) == (refusal.code, str(refusal)), again

            # The agent is as it was: the mob lists it with its wire, and a
            # message to it runs its turn.
            assert await scene.wired() == {
                rows._LOCAL: [rows._PLACED],
                rows._PLACED: [rows._LOCAL],
            }
            await _a_turn_of_the_local_agent(scene, fake, "clerk-after-the-refusal-2c9e")

            # The placed agent's own retire is refused the same way: its
            # member host owns its build.
            placed = await _the_retire_of(scene.runtime, rows._PLACED)
            assert isinstance(placed, RpcError), placed
            assert placed.code == _REFUSED, placed
            assert str(placed).endswith(_HOST_OWNED), placed


@rows.needs_a_member_host
async def test_the_gateways_agent_at_rest_is_built_when_it_is_wired_to_a_placed_agent(
    scratch,  # noqa: F811
):
    with contextlib.closing(_ModelThatReadsPeers()) as fake:
        async with _a_gateway_and_a_placed_agent(scratch, fake) as scene:
            # The local agent is put to rest: with no wire its retire is
            # taken.
            await _a_turn_of_the_local_agent(scene, fake, rows._LOCAL_TOKEN)
            retired = await _the_retire_of(scene.runtime, rows._LOCAL)
            assert retired == _RETIRED, retired

            # The wire is made, and nothing is sent to the local agent. A
            # retire of an agent at rest is taken, since there is nothing to
            # release; this one is refused as the retire of a built agent
            # with such a wire is: the wiring built the agent.
            await scene.make_the_wire()
            refusal = await _the_retire_of(scene.runtime, rows._LOCAL, 90)
            assert isinstance(refusal, RpcError), refusal
            assert refusal.code == _REFUSED, refusal
            assert str(refusal).endswith(_STAYS_BUILT), refusal


@rows.needs_a_member_host
async def test_a_wire_to_a_placed_agent_goes_when_the_roster_names_the_placed_agent_no_longer(
    scratch,  # noqa: F811
):
    with contextlib.closing(_ModelThatReadsPeers()) as fake:
        async with _a_gateway_and_a_placed_agent(scratch, fake) as scene:
            await _a_turn_of_the_local_agent(scene, fake, rows._LOCAL_TOKEN)
            await scene.make_the_wire()
            refusal = await _the_retire_of(scene.runtime, rows._LOCAL)
            assert isinstance(refusal, RpcError), refusal

            # The roster names the placed agent no longer, and is
            # reconciled: the placed agent is retired and the wire goes with
            # it. The topology still names the wire.
            scene.roster.placement = None
            outcomes = (await scene.runtime.reconcile())["outcomes"]
            assert set(outcomes) == {rows._LOCAL}, outcomes
            assert outcomes[rows._LOCAL].get("error") is None, outcomes
            assert await scene.wired() == {rows._LOCAL: []}

            # A retire of the gateway's agent is taken again, and its next
            # message runs its turn.
            retired = await _the_retire_of(scene.runtime, rows._LOCAL)
            assert retired == _RETIRED, retired
            await _a_turn_of_the_local_agent(scene, fake, "clerk-after-the-wire-9f02")


def _the_failed_unwire_of_the_wire(report) -> None:
    """The wiring call's report of a wire the topology names no longer and
    the gateway could not take away: one failed operation, the unwire of
    that edge, and a report that is not complete. The wire is listed neither
    as taken away nor as waiting for a member."""
    assert not report.is_complete, report
    assert [(failure["edge"], failure["operation"]) for failure in report.failures] == [
        ({"a": rows._LOCAL, "b": rows._PLACED}, "unwire")
    ], report
    assert report.failures[0]["error"], report
    assert report.unwired_edges == [], report
    assert report.skipped_missing_members == [], report


@rows.needs_a_member_host
async def test_a_wire_to_a_placed_agent_that_is_not_taken_away_is_reported_on_its_edge(
    scratch,  # noqa: F811
):
    with contextlib.closing(_ModelThatReadsPeers()) as fake:
        async with _a_gateway_and_a_placed_agent(scratch, fake) as scene:
            await _a_turn_of_the_local_agent(scene, fake, rows._LOCAL_TOKEN)
            await scene.make_the_wire()

            # The host's topology names the wire no longer. A gateway that
            # names no address for its own agents does not take such a wire
            # away, and the wiring call says so.
            scene.wire.on = False
            _the_failed_unwire_of_the_wire(await scene.mob.reconcile_edges())
            assert await scene.wired() == {
                rows._LOCAL: [rows._PLACED],
                rows._PLACED: [rows._LOCAL],
            }
            # A second call reports the same: the wire is asked for again.
            _the_failed_unwire_of_the_wire(await scene.mob.reconcile_edges())


@rows.needs_a_member_host
async def test_a_gateway_starts_again_while_its_topology_does_not_name_a_wire_to_a_placed_agent(
    scratch,  # noqa: F811
):
    with contextlib.closing(_ModelThatReadsPeers()) as fake:
        async with _a_gateway_and_a_placed_agent(scratch, fake) as scene:
            await _a_turn_of_the_local_agent(scene, fake, rows._LOCAL_TOKEN)
            await scene.make_the_wire()

            # The topology stops naming the wire, and nothing is asked of
            # the gateway before it goes down: the start is the first to
            # meet the wire it cannot take away.
            scene.wire.on = False
            await scene.started_again()

            # The gateway is up, and the wire stands. The start itself said
            # which operation failed, in the gateway's log (no wiring call
            # was made since the topology changed); the wiring call reports
            # it, and the local agent takes a message.
            assert await scene.wired() == {
                rows._LOCAL: [rows._PLACED],
                rows._PLACED: [rows._LOCAL],
            }
            log = (scratch / "gateway.log").read_text(errors="replace")
            assert "edge reconcile operation failed" in log
            _the_failed_unwire_of_the_wire(await scene.mob.reconcile_edges())
            await _a_turn_of_the_local_agent(scene, fake, "clerk-after-the-start-5e1a")


@rows.needs_a_member_host
@pytest.mark.timeout(360)
async def test_a_wire_to_a_placed_agent_delivers_in_neither_direction_on_a_gateway_with_no_address_for_its_agents(
    scratch,  # noqa: F811
):
    with contextlib.closing(_ModelThatReadsPeers()) as fake:
        async with _a_gateway_and_a_placed_agent(scratch, fake) as scene:
            runtime = scene.runtime
            await _a_turn_of_the_local_agent(scene, fake, rows._LOCAL_TOKEN)
            await scene.make_the_wire()

            # The local agent lists the placed one, at the member host's
            # address. The placed agent lists nobody: its host was never sent
            # the local agent's route.
            local_peers = await _the_peers_of(runtime, fake, rows._LOCAL, "local-peers-0")
            placed_id = _the_one_peer_id(local_peers, _PLACED_PEER)
            placed_peers = await _the_peers_of(runtime, fake, rows._PLACED, "placed-peers-0")
            assert _PEER_ID.findall(placed_peers) == [], placed_peers
            assert _LOCAL_PEER not in placed_peers, placed_peers

            # Local to placed: the member host takes the connection and does
            # not acknowledge a sender its agent does not trust. The send
            # ends as an outcome that is not known, and nothing reaches the
            # placed agent.
            await runtime.send(
                rows._LOCAL, f"SCRIPTED-SEND peer_id={placed_id} body={_FROM_LOCAL}"
            )
            unacknowledged = await _sender_result(fake, _FROM_LOCAL, 120)
            assert "peer delivery outcome is ambiguous" in unacknowledged, unacknowledged
            assert not await _delivered(fake, _FROM_LOCAL, 15)

            # Placed to local: the placed agent holds no route to the local
            # agent, whatever id it is given.
            local_id = (await scene.mob.peer_info(rows._LOCAL))["peer_id"]
            await runtime.send(
                rows._PLACED, f"SCRIPTED-SEND peer_id={local_id} body={_FROM_PLACED}"
            )
            no_route = await _sender_result(fake, _FROM_PLACED, 120)
            assert "peer_not_found_or_not_trusted" in no_route, no_route
            assert not await _delivered(fake, _FROM_PLACED, 15)

            # The gateway says what is owed, and to which agent's route.
            log = (scratch / "gateway.log").read_text(errors="replace")
            assert "route-install drain left obligation pending" in log
            assert f"local member '{rows._LOCAL}'" in log
