"""A mob's member hosts against a real gateway, through the Python SDK.

``test_mob_hosts.py`` pins the SDK's reading of the wire on a scripted
transport. These rows run the same calls through the shipping path, Python
SDK -> rpc_gateway -> Meta -> the mob, on a mob that keeps running: its
roster and every agent's session are the same before and after.

Three kinds of rows:

- Rows that need the gateway only. A bind to an address nothing listens on
  is refused and binds nothing; the mob then lists the host as
  ``requested`` and a revoke clears it. That is all three calls on a real
  gateway with no second process.
- Rows that need a member host: a second real process, ``rkat mob host``,
  whose binding descriptor the row reads from the file it wrote. A bind
  commits, the listing shows the host bound with what it declared, and a
  revoke ends the binding. A bind whose proof the host rejects, and one
  with a descriptor whose token was already used, bind nothing. The other
  rows are what an application meets when a host or a bind is not as it
  expected: a host another mob holds, a host that takes a bind or a revoke
  and does not answer, a bound host that is down when it is revoked, and a
  gateway that starts again on the state a bind and a revoke left.
- Rows that place an agent on the member host (the last rows of the file):
  the host's configuration declares an agent on the bound host, the agent
  is built there, the mob lists it, and a message to it runs its turn on
  the member host. One of them has no skill and is built with the
  gateway's base prompt. One runs under a host that composes an agent
  customizer: the customizer is asked for the placed agent and is told
  its placement, the tool it registers is offered to the local agent, and
  the placed agent is built without it. One runs with agent memory on:
  the local agent's turn is given the ``memory`` tool and its protocol,
  and the placed agent is built without either.

The gateway of every row logs at ``debug`` into a file, and keeps its home
under the row's scratch directory: the rows that hand it a bootstrap token
then search its log and every file it wrote for the token.

No row calls a model provider. The rows that place an agent need a model in
both processes, and run them on a stand-in: the local chat-completions fake
of the cross-mob rows, reached over the self-hosted route with no
credential.

What these rows do not show. A candidate launch's refusal: the SDK builder
starts no candidate launch, so that refusal is a row of the gateway's own
suite (``-32047``, ``candidate_launch``) and of ``test_mob_hosts.py`` (the
SDK's reading of it). A revoke of a host that holds a placed agent: the
released members of a revoke are read in ``test_mob_hosts.py`` only.

Run:
    scripts/repo-cargo build -p meerkat-meta --bin rpc_gateway
    scripts/repo-cargo build -p rkat
    META_GATEWAY_BIN=<rpc_gateway> META_MEMBER_HOST_RKAT_BIN=<rkat> \\
        PYTHONPATH=sdk/python python3 -m pytest \\
        sdk/python/tests/test_mob_hosts_real_gateway.py -q
"""
from __future__ import annotations

import asyncio
import contextlib
import json
import logging
import os
import re
import signal
import socket
import stat
import subprocess
import time
import urllib.request
from pathlib import Path

import pytest

from meerkat_meta import (
    MobBindHostResult,
    MobHostOutcomeUncertainError,
    MobHostStatus,
    MobRevokeHostResult,
    WorkOrderOffer,
)
from meerkat_meta.builder import Meta
from meerkat_meta.errors import MetaError, RpcError
from meerkat_meta.identity_first_models import DurableAgentSpec

from .gateway_lookup import find_gateway, report
from .test_asgi_auth import _make_hs256_token
from .test_wire_cross_mob_real_gateways import _MODEL, _FakeModel, _config_toml

# The gateway `META_GATEWAY_BIN` names, or else the one this tree built.
_GATEWAY = report(find_gateway())
_GATEWAY_BIN = _GATEWAY.path
# The member host of the two-process rows: an `rkat` built from this tree.
_RKAT_BIN = os.environ.get("META_MEMBER_HOST_RKAT_BIN", "").strip()

pytestmark = [
    pytest.mark.skipif(not _GATEWAY.found, reason=_GATEWAY.missing_reason()),
    pytest.mark.asyncio,
    pytest.mark.timeout(240),
]

needs_a_member_host = pytest.mark.skipif(
    not _RKAT_BIN or not os.path.isfile(_RKAT_BIN),
    reason=(
        "META_MEMBER_HOST_RKAT_BIN names no rkat executable: the rows that bind a "
        "real member host need one built from this tree "
        "(./scripts/repo-cargo build -p rkat)"
    ),
)

_MOB_ID = "mob-hosts-python"
_MOB_TOML = f"""\
[mob]
id = "{_MOB_ID}"

[profiles.researcher]
model = "gpt-5.5"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.researcher.tools]
comms = true
"""
# The agents the host's configuration declares.
_AGENTS = ("clerk", "scout")

# A well-formed Ed25519 public key (the first test vector of RFC 8032), as a
# descriptor names a member host. Nothing here answers as that host.
_NO_HOSTS_KEY = "ed25519:11qYAYKxCrfVS/7TyWQHOg7hcvPapiMlrwIaaPcHURo="
# The bootstrap token of the rows that reach no host, and the one a row
# offers a real host in place of its own.
_TOKEN = "mob-host-bootstrap-token-python-41e7"
_NOT_THE_HOSTS_TOKEN = "mob-host-bootstrap-token-python-not-the-hosts-5b90"


class Roster:
    """The agents the host's configuration declares."""

    async def roster(self, context: dict) -> list[DurableAgentSpec]:
        return [
            DurableAgentSpec(
                identity=identity,
                profile="researcher",
                addressability="addressable",
                runtime_mode_override="turn_driven",
            )
            for identity in _AGENTS
        ]


@pytest.fixture
def scratch(tmp_path, monkeypatch) -> Path:
    """The row's scratch directory. The gateway the row starts keeps its
    home under it and logs at ``debug`` into ``gateway.log``, so that a row
    can search everything the gateway wrote."""
    home = tmp_path / "gateway-home"
    for name, directory in (
        ("HOME", home),
        ("XDG_CONFIG_HOME", home / "config"),
        ("XDG_STATE_HOME", home / "state"),
        ("XDG_DATA_HOME", home / "data"),
        ("XDG_CACHE_HOME", home / "cache"),
    ):
        directory.mkdir(parents=True, exist_ok=True)
        monkeypatch.setenv(name, str(directory))
    monkeypatch.setenv("META_GATEWAY_STDERR_FILE", str(tmp_path / "gateway.log"))
    monkeypatch.setenv("RUST_LOG", "debug")
    return tmp_path


@contextlib.asynccontextmanager
async def gateway(scratch: Path, *, shutdown_outcome: list | None = None):
    """A gateway on the state directory under ``scratch``.

    With ``shutdown_outcome`` the gateway's shutdown is not raised: what it
    raised, or ``None``, is appended to the list. A row that stops the mob's
    actor on purpose uses it, since a gateway whose mob stopped does not
    complete its own shutdown."""
    scratch.mkdir(parents=True, exist_ok=True)
    mob_toml = scratch / "mob.toml"
    mob_toml.write_text(_MOB_TOML)
    state_dir = scratch / "state"
    state_dir.mkdir(exist_ok=True)
    runtime = await (
        Meta.builder()
        .gateway(_GATEWAY_BIN)
        .mob(str(mob_toml))
        .persistent_state(str(state_dir))
        .roster(Roster())
        .build()
    )
    try:
        await runtime.wait_identity_bootstrap(timeout=120)
        yield runtime
    finally:
        if shutdown_outcome is None:
            await runtime.shutdown()
        else:
            try:
                await runtime.shutdown()
            except (MetaError, RuntimeError) as error:
                shutdown_outcome.append(error)
            else:
                shutdown_outcome.append(None)


async def _the_mob_as_it_stands(runtime) -> tuple:
    """What says the mob is the one the launch built and that nothing of it
    was built again: its roster as the mob lists it, and for every agent its
    session, its generation, its runtime id and its state."""
    roster = sorted(
        (member.agent_identity, member.role, member.state, tuple(sorted(member.wired_to)))
        for member in await runtime.mob_handle().list_members()
    )
    bindings = []
    for identity in _AGENTS:
        status = await runtime.status(identity)
        assert status.session_id, status
        bindings.append(
            (identity, status.session_id, status.generation, status.agent_runtime_id, status.state)
        )
    assert len({binding[1] for binding in bindings}) == len(_AGENTS), bindings
    return (tuple(roster), tuple(bindings))


def _closed_loopback_address() -> str:
    """A loopback address for a member host to listen on: a port the kernel
    just gave out and this process closed again. Nothing holds the port
    between that close and the host's own bind. A row that needs an address
    that refuses a dial takes ``refusing_address``, which holds its port."""
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as probe:
        probe.bind(("127.0.0.1", 0))
        port = probe.getsockname()[1]
    return f"tcp://127.0.0.1:{port}"


@pytest.fixture
def refusing_address():
    """A loopback address that refuses every dial for the row's life: a
    socket of this process bound to a port of the kernel's choosing, which
    does not listen. While the row holds it, a connection there is refused
    and no other process can bind the port and answer in its place."""
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as held:
        held.bind(("127.0.0.1", 0))
        yield f"tcp://127.0.0.1:{held.getsockname()[1]}"


def _descriptor_of_no_host(address: str) -> dict:
    """A host's descriptor with ``address``, an address no host answers at."""
    return {
        "kind": "host",
        "address": address,
        "identity": {"kind": "ed25519_public_key", "public_key": _NO_HOSTS_KEY},
        "bootstrap_token": _TOKEN,
    }


def _files_holding(root: Path, needle: str, *, outside: Path | None = None) -> list[Path]:
    """The files under ``root`` whose bytes hold ``needle``, every file of
    every directory, leaving out the tree ``outside``."""
    wanted = needle.encode()
    return [
        path
        for path in sorted(root.rglob("*"))
        if path.is_file()
        and (outside is None or outside not in path.parents)
        and wanted in path.read_bytes()
    ]


def _the_gateway_wrote_nothing_of(scratch: Path, token: str, *, member_host: Path | None = None):
    """After the gateway has stopped: ``token`` is in no line of the
    gateway's log (it logged at ``debug``) and in no file under the row's
    scratch directory, which holds the gateway's state directory and its
    home. The member host's own directory is left out: the host keeps its
    own token."""
    log = scratch / "gateway.log"
    assert log.is_file() and log.stat().st_size > 0, "the gateway logged into its file"
    assert (scratch / "state").is_dir()
    assert _files_holding(scratch, token, outside=member_host) == []


def _no_record_holds(caplog, token: str) -> None:
    """No log record of this process holds ``token``."""
    for record in caplog.records:
        assert token not in record.getMessage(), record.name
        assert token not in repr(record.__dict__), record.name


async def test_a_mob_without_hosts_lists_none(scratch):
    async with gateway(scratch) as runtime:
        assert await runtime.mob_handle().hosts() == []


async def test_a_bind_that_reaches_no_host_leaves_a_requested_host_that_a_revoke_clears(
    scratch, caplog, refusing_address
):
    caplog.set_level(logging.DEBUG)
    async with gateway(scratch) as runtime:
        mob = runtime.mob_handle()
        before = await _the_mob_as_it_stands(runtime)

        descriptor = _descriptor_of_no_host(refusing_address)
        with pytest.raises(RpcError) as raised:
            await mob.bind_host(descriptor)
        refused = raised.value
        assert _TOKEN not in str(refused) and _TOKEN not in repr(refused)
        assert _TOKEN not in repr(refused.data) and _TOKEN not in repr(refused.__dict__)

        (host,) = await mob.hosts()
        assert isinstance(host, MobHostStatus)
        assert host.bind_phase == "requested" and not host.bound
        # Nothing was committed for the host, and nothing observed of it.
        assert host.endpoint is None
        assert host.authority_epoch is None
        assert host.capabilities is None
        assert host.materialized_member_count == 0
        # The mob's own answer for a host it could not reach, as Meerkat's
        # RPC gives it: the host-unavailable code, and the host named in the
        # data. Nothing was sent to the host.
        assert refused.code == -32026, refused
        assert refused.data == {"host": host.host_id}, refused.data
        assert await _the_mob_as_it_stands(runtime) == before

        # Nothing is left unfinished: the same bind is refused the same way
        # again, and the mob still tracks one host.
        with pytest.raises(RpcError) as raised:
            await mob.bind_host(descriptor)
        assert (raised.value.code, raised.value.data) == (-32026, {"host": host.host_id})
        assert [entry.host_id for entry in await mob.hosts()] == [host.host_id]

        revoked = await mob.revoke_host(host.host_id)
        assert revoked == MobRevokeHostResult(host_id=host.host_id, released_members=())
        assert await mob.hosts() == []
        assert await _the_mob_as_it_stands(runtime) == before

        # A host the mob does not track is the mob's refusal too.
        with pytest.raises(RpcError) as raised:
            await mob.revoke_host(host.host_id)
        assert raised.value.code == -32602, raised.value
        assert await _the_mob_as_it_stands(runtime) == before

    _the_gateway_wrote_nothing_of(scratch, _TOKEN)
    _no_record_holds(caplog, _TOKEN)


async def test_a_mob_this_gateway_does_not_serve_is_refused_before_any_bind(scratch, refusing_address):
    """The calls reach the mob the handle names and no other: a handle for a
    mob the gateway does not serve is refused typed, and the launch's own
    mob is bound to nothing."""
    async with gateway(scratch) as runtime:
        elsewhere = runtime.mob("a-mob-this-gateway-does-not-serve")
        for call in (
            elsewhere.hosts(),
            elsewhere.bind_host(_descriptor_of_no_host(refusing_address)),
            elsewhere.revoke_host("a-host"),
        ):
            with pytest.raises(RpcError) as raised:
                await call
            assert raised.value.code == -32602
            assert raised.value.data["kind"] == "foreign_mob_target", raised.value.data
        assert await runtime.mob_handle().hosts() == []
        # The handle of the launch's mob by its id is the same mob.
        assert await runtime.mob(_MOB_ID).hosts() == []


class MemberHost:
    """One ``rkat mob host`` process with its realm, its identity and its
    descriptor under ``home``. It listens on a loopback port of the kernel's
    choosing unless ``listen`` names an address, and advertises ``advertise``
    when one is given."""

    def __init__(
        self,
        home: Path,
        *,
        listen: str = "127.0.0.1:0",
        advertise: str | None = None,
        member_work_orders: bool = False,
    ):
        self.home = home
        self.listen = listen
        self.advertise = advertise
        # Whether the host declares that agents placed on it may act on work
        # orders offered to them (``rkat mob host --member-work-orders``).
        self.member_work_orders = member_work_orders
        self.descriptor_path = home / "host-binding.json"
        self.log = home / "member-host.log"
        self.process: subprocess.Popen | None = None

    def _environment(self) -> dict[str, str]:
        """The host's own environment: this process's, without any provider
        key, with every home under the host's directory."""
        self.home.mkdir(parents=True, exist_ok=True)
        environment = {
            name: value
            for name, value in os.environ.items()
            if not name.endswith("_API_KEY")
            and name not in ("RUST_LOG", "META_GATEWAY_STDERR_FILE")
        }
        environment.update(
            HOME=str(self.home),
            XDG_CONFIG_HOME=str(self.home / "config"),
            XDG_STATE_HOME=str(self.home / "xdg-state"),
            XDG_DATA_HOME=str(self.home / "xdg-data"),
            XDG_CACHE_HOME=str(self.home / "xdg-cache"),
        )
        return environment

    def _realm(self) -> list[str]:
        """The arguments that name the host's realm."""
        return [
            "--state-root",
            str(self.home / "realms"),
            "--realm",
            "member-host-row",
            "--realm-backend",
            "sqlite",
        ]

    def set_config(self, config_toml: str) -> None:
        """Give the host's realm ``config_toml`` as its configuration, before
        the host starts: an agent built on the host is built from the host's
        own configuration, its model route included."""
        self.home.mkdir(parents=True, exist_ok=True)
        config = self.home / "host-config.toml"
        config.write_text(config_toml)
        subprocess.run(
            [_RKAT_BIN, *self._realm(), "config", "set", str(config)],
            cwd=self.home,
            env=self._environment(),
            stdin=subprocess.DEVNULL,
            stdout=self.log.open("ab"),
            stderr=subprocess.STDOUT,
            check=True,
            timeout=120,
        )

    def start(self) -> None:
        environment = self._environment()
        address = ["--listen-tcp", self.listen]
        if self.advertise is not None:
            address += ["--advertise-tcp", self.advertise]
        self.process = subprocess.Popen(
            [
                _RKAT_BIN,
                *self._realm(),
                "mob",
                "host",
                *address,
                "--identity-dir",
                str(self.home / "host-identity"),
                "--descriptor-out",
                str(self.descriptor_path),
                *(["--member-work-orders"] if self.member_work_orders else []),
            ],
            cwd=self.home,
            env=environment,
            stdin=subprocess.DEVNULL,
            stdout=self.log.open("ab"),
            stderr=subprocess.STDOUT,
        )

    async def descriptor(self, *, other_than: str | None = None) -> dict:
        """The descriptor the host wrote, once it reads whole; with
        ``other_than``, once it holds another bootstrap token (the host
        writes a new one after a bind consumed the last)."""
        deadline = time.monotonic() + 120
        while True:
            assert self.process is not None
            if self.process.poll() is not None:
                raise AssertionError(
                    f"the member host ended ({self.process.returncode}):\n"
                    + self.log.read_text(errors="replace")[-4000:]
                )
            try:
                descriptor = json.loads(self.descriptor_path.read_text())
            except (OSError, ValueError):
                descriptor = None
            if (
                isinstance(descriptor, dict)
                and isinstance(descriptor.get("bootstrap_token"), str)
                and descriptor["bootstrap_token"] != other_than
            ):
                return descriptor
            assert time.monotonic() < deadline, "the member host wrote no descriptor"
            await asyncio.sleep(0.05)

    async def start_again(self) -> dict:
        """Start the stopped host again and return the descriptor it then
        wrote, once the host serves. A host mints a bootstrap token at every
        start, so a descriptor with another token than the one the host left
        is this start's; and the host serves once its address takes a
        connection. Which of the two comes first is the host's own order, so
        the row waits for both: a request sent before the later one could
        reach a host that does not answer yet, or no host at all."""
        left = json.loads(self.descriptor_path.read_text())["bootstrap_token"]
        self.start()
        descriptor = await self.descriptor(other_than=left)
        name, port = descriptor["address"].removeprefix("tcp://").rsplit(":", 1)
        deadline = time.monotonic() + 60
        while True:
            # Connect and close: the host drops a connection that sends
            # nothing.
            with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as probe:
                probe.settimeout(1)
                if probe.connect_ex((name, int(port))) == 0:
                    return descriptor
            assert time.monotonic() < deadline, f"nothing listens at {descriptor['address']}"
            await asyncio.sleep(0.05)

    def stop(self) -> None:
        if self.process is None:
            return
        self.process.terminate()
        try:
            self.process.wait(timeout=30)
        except subprocess.TimeoutExpired:
            self.process.kill()
            self.process.wait(timeout=30)


@contextlib.contextmanager
def member_host(home: Path, *, address: str | None = None):
    """A member host under ``home``. With ``address`` (``tcp://host:port``)
    it listens there and advertises it, so that a row can stop it and start
    it again at the same address."""
    if address is None:
        host = MemberHost(home)
    else:
        host = MemberHost(home, listen=address.removeprefix("tcp://"), advertise=address)
    host.start()
    try:
        yield host
    finally:
        host.stop()


@needs_a_member_host
async def test_a_member_host_is_bound_listed_and_revoked_on_the_running_mob(scratch, caplog):
    caplog.set_level(logging.DEBUG)
    with member_host(scratch / "member-host") as host:
        descriptor = await host.descriptor()
        # The host wrote its descriptor for its owner alone.
        assert stat.S_IMODE(host.descriptor_path.stat().st_mode) == 0o600
        token = descriptor["bootstrap_token"]
        given = json.loads(json.dumps(descriptor))

        async with gateway(scratch) as runtime:
            mob = runtime.mob_handle()
            before = await _the_mob_as_it_stands(runtime)
            assert await mob.hosts() == []

            bound = await mob.bind_host(descriptor)
            assert isinstance(bound, MobBindHostResult)
            assert bound.host_id
            assert bound.capabilities.protocol_min <= bound.capabilities.protocol_max
            assert bound.capabilities.engine_version
            # The SDK kept nothing of the descriptor and changed nothing in
            # the caller's object.
            assert token not in repr(bound)
            assert token not in repr(vars(mob)) and token not in repr(vars(runtime))
            assert token not in repr(vars(runtime._transport))
            assert descriptor == given

            (listed,) = await mob.hosts()
            assert listed.host_id == bound.host_id
            assert listed.bind_phase == "bound" and listed.bound
            assert listed.endpoint == descriptor["address"]
            assert listed.authority_epoch == bound.authority_epoch
            assert listed.capabilities == bound.capabilities
            assert listed.materialized_member_count == 0
            # The mob was not recreated: its roster and every agent's
            # session are what they were.
            assert await _the_mob_as_it_stands(runtime) == before

            # The bind consumed the host's token: the host wrote a new one.
            current = await host.descriptor(other_than=token)
            assert current["bootstrap_token"] != token
            # Binding the bound host again, with the descriptor it holds
            # now, answers the same binding.
            again = await mob.bind_host(current)
            assert again == bound
            assert [entry.host_id for entry in await mob.hosts()] == [bound.host_id]
            assert await _the_mob_as_it_stands(runtime) == before

            revoked = await mob.revoke_host(bound.host_id)
            assert revoked == MobRevokeHostResult(host_id=bound.host_id, released_members=())
            assert await mob.hosts() == []
            assert await _the_mob_as_it_stands(runtime) == before

        # The gateway has stopped: nothing it logged or stored holds a token
        # it was given for a bind.
        for used in (token, current["bootstrap_token"]):
            _the_gateway_wrote_nothing_of(scratch, used, member_host=host.home)
            _no_record_holds(caplog, used)


@needs_a_member_host
async def test_a_bind_whose_proof_the_host_rejects_binds_nothing(scratch, caplog):
    """A descriptor that names a real host and holds a token that is not the
    host's: the host rejects the proof made from it. The mob's refusal comes
    through as Meerkat's RPC answers it, nothing is bound, and the host's
    own token is still good for a bind."""
    caplog.set_level(logging.DEBUG)
    with member_host(scratch / "member-host") as host:
        descriptor = await host.descriptor()
        forged = dict(descriptor, bootstrap_token=_NOT_THE_HOSTS_TOKEN)

        async with gateway(scratch) as runtime:
            mob = runtime.mob_handle()
            before = await _the_mob_as_it_stands(runtime)

            with pytest.raises(RpcError) as raised:
                await mob.bind_host(forged)
            refused = raised.value
            assert refused.code == -32602, refused
            for token in (_NOT_THE_HOSTS_TOKEN, descriptor["bootstrap_token"]):
                assert token not in str(refused) and token not in repr(refused.data)

            (requested,) = await mob.hosts()
            assert requested.bind_phase == "requested" and requested.endpoint is None
            assert await _the_mob_as_it_stands(runtime) == before
            await mob.revoke_host(requested.host_id)
            assert await mob.hosts() == []

            # The rejected bind used nothing up: the host's descriptor is
            # the one it wrote, and it binds.
            assert await host.descriptor() == descriptor
            bound = await mob.bind_host(descriptor)
            assert bound.host_id == requested.host_id
            await mob.revoke_host(bound.host_id)
            assert await mob.hosts() == []
            assert await _the_mob_as_it_stands(runtime) == before

        for token in (_NOT_THE_HOSTS_TOKEN, descriptor["bootstrap_token"]):
            _the_gateway_wrote_nothing_of(scratch, token, member_host=host.home)
            _no_record_holds(caplog, token)


@needs_a_member_host
async def test_a_revoked_host_binds_again_with_its_current_descriptor_only(scratch):
    """A revoke ends the binding and nothing else: the same host is bound to
    the same running mob again with the descriptor it holds now, and not
    with the one whose token the first bind used."""
    with member_host(scratch / "member-host") as host:
        first_descriptor = await host.descriptor()
        async with gateway(scratch) as runtime:
            mob = runtime.mob_handle()
            before = await _the_mob_as_it_stands(runtime)

            first = await mob.bind_host(first_descriptor)
            await mob.revoke_host(first.host_id)
            assert await mob.hosts() == []

            # The first descriptor's token was used: it binds nothing.
            with pytest.raises(RpcError) as raised:
                await mob.bind_host(first_descriptor)
            assert raised.value.code == -32602, raised.value
            assert first_descriptor["bootstrap_token"] not in str(raised.value)
            (requested,) = await mob.hosts()
            assert requested.host_id == first.host_id
            assert requested.bind_phase == "requested"
            await mob.revoke_host(first.host_id)
            assert await mob.hosts() == []

            current = await host.descriptor(other_than=first_descriptor["bootstrap_token"])
            again = await mob.bind_host(current)
            # The same host: its id is its key, not a name of the binding.
            assert again.host_id == first.host_id
            (listed,) = await mob.hosts()
            assert listed.host_id == first.host_id and listed.bound

            await mob.revoke_host(again.host_id)
            assert await mob.hosts() == []
            assert await _the_mob_as_it_stands(runtime) == before


@needs_a_member_host
async def test_a_bound_host_is_still_bound_when_the_gateway_starts_again(scratch):
    """A binding is the mob's durable state, not the process's: a gateway
    started again on the same state directory lists the host bound, as the
    bind answered it, and a revoke then ends the binding."""
    with member_host(scratch / "member-host") as host:
        descriptor = await host.descriptor()
        async with gateway(scratch) as runtime:
            bound = await runtime.mob_handle().bind_host(descriptor)

        async with gateway(scratch) as runtime:
            mob = runtime.mob_handle()
            (listed,) = await mob.hosts()
            assert listed.host_id == bound.host_id and listed.bound
            assert listed.endpoint == descriptor["address"]
            assert listed.authority_epoch == bound.authority_epoch
            assert sorted(member.agent_identity for member in await mob.list_members()) == sorted(_AGENTS)
            await mob.revoke_host(bound.host_id)
            assert await mob.hosts() == []


@needs_a_member_host
async def test_a_host_bound_again_after_a_revoke_is_bound_when_the_gateway_starts_again(scratch):
    """A revoke and a second bind are the mob's durable state too: a gateway
    started again on that state directory serves the mob, with its agents,
    and lists the host bound by its second binding."""
    with member_host(scratch / "member-host") as host:
        first_descriptor = await host.descriptor()
        async with gateway(scratch) as runtime:
            mob = runtime.mob_handle()
            first = await mob.bind_host(first_descriptor)
            await mob.revoke_host(first.host_id)
            current = await host.descriptor(other_than=first_descriptor["bootstrap_token"])
            again = await mob.bind_host(current)
            assert again.host_id == first.host_id
            (bound,) = await mob.hosts()
            assert bound.bound

        async with gateway(scratch) as runtime:
            mob = runtime.mob_handle()
            (listed,) = await mob.hosts()
            assert listed.host_id == first.host_id and listed.bound
            assert listed.endpoint == current["address"]
            assert sorted(member.agent_identity for member in await mob.list_members()) == sorted(_AGENTS)
            await mob.revoke_host(first.host_id)
            assert await mob.hosts() == []


@needs_a_member_host
async def test_a_host_another_mob_holds_is_refused_and_the_mob_keeps_running(scratch):
    """A member host is bound for a mob id by one supervisor. While another
    gateway's mob of the same id holds it, a bind is the host's refusal: the
    mob keeps running and lists the host as ``requested``. After the other
    mob revoked, the same bind is refused once more, with the host's stale
    fence answer, because the entry still names the binding the host has
    since ended; a revoke clears the entry and the bind then commits."""
    with member_host(scratch / "member-host") as host:
        first = await host.descriptor()
        async with gateway(scratch / "other-gateway") as other:
            held = await other.mob_handle().bind_host(first)
            current = await host.descriptor(other_than=first["bootstrap_token"])

            async with gateway(scratch) as runtime:
                mob = runtime.mob_handle()
                before = await _the_mob_as_it_stands(runtime)

                with pytest.raises(RpcError) as raised:
                    await mob.bind_host(current)
                refused = raised.value
                assert (refused.code, refused.data) == (-32602, None), refused
                assert "AlreadyBound" in str(refused), refused
                assert not isinstance(refused, MobHostOutcomeUncertainError)
                assert current["bootstrap_token"] not in str(refused)
                (requested,) = await mob.hosts()
                assert requested.host_id == held.host_id
                assert requested.bind_phase == "requested" and requested.endpoint is None
                assert await _the_mob_as_it_stands(runtime) == before
                # The other mob's binding is untouched.
                (theirs,) = await other.mob_handle().hosts()
                assert theirs.host_id == held.host_id and theirs.bound

                await other.mob_handle().revoke_host(held.host_id)
                with pytest.raises(RpcError) as raised:
                    await mob.bind_host(await host.descriptor())
                stale = raised.value
                assert (stale.code, stale.data) == (-32028, {}), stale
                assert "StaleFence" in str(stale), stale
                assert not isinstance(stale, MobHostOutcomeUncertainError)
                assert await _the_mob_as_it_stands(runtime) == before

                await mob.revoke_host(requested.host_id)
                assert await mob.hosts() == []
                bound = await mob.bind_host(await host.descriptor())
                assert bound.host_id == held.host_id
                (listed,) = await mob.hosts()
                assert listed.bound
                await mob.revoke_host(bound.host_id)
                assert await mob.hosts() == []
                assert await _the_mob_as_it_stands(runtime) == before


@needs_a_member_host
async def test_a_bind_the_host_takes_and_does_not_answer_has_an_outcome_that_is_not_known(scratch):
    """The host's address takes the bind and no answer comes: the outcome is
    not known. The SDK raises ``MobHostOutcomeUncertainError``, which says
    that the mob's actor stopped, and the mob takes no more work in that
    process. After the gateway is started again the unfinished bind is still
    there, a revoke of it is refused, and a bind of the same host at the
    same address, with the descriptor the host holds now, settles it: here
    the host took the first bind, and answers that binding."""
    with member_host(scratch / "member-host") as host:
        descriptor = await host.descriptor()
        token = descriptor["bootstrap_token"]
        assert host.process is not None
        shutdown: list = []
        try:
            async with gateway(scratch, shutdown_outcome=shutdown) as runtime:
                mob = runtime.mob_handle()
                # The host's address still takes connections; the host
                # itself reads nothing until it is continued.
                host.process.send_signal(signal.SIGSTOP)
                with pytest.raises(MobHostOutcomeUncertainError) as raised:
                    await mob.bind_host(descriptor)
                unknown = raised.value
                assert unknown.code == -32602
                assert unknown.command == "bind_host"
                assert unknown.actor_stopped is True
                assert token not in str(unknown) and token not in repr(unknown.data)

                # The listing and the roster still answer; the mob's actor
                # does not.
                (requested,) = await mob.hosts()
                assert requested.bind_phase == "requested"
                assert unknown.host_id == requested.host_id
                assert sorted(member.agent_identity for member in await mob.list_members()) == sorted(_AGENTS)
                with pytest.raises(RpcError) as raised:
                    await runtime.send("scout", "say one word")
                assert raised.value.code == -32603, raised.value
                with pytest.raises(RpcError) as raised:
                    await mob.revoke_host(requested.host_id)
                assert not isinstance(raised.value, MobHostOutcomeUncertainError)
        finally:
            host.process.send_signal(signal.SIGCONT)
        # A gateway whose mob stopped does not complete its own shutdown.
        assert len(shutdown) == 1 and shutdown[0] is not None, shutdown

        # The host ran again and took the bind: it wrote a new descriptor.
        current = await host.descriptor(other_than=token)
        assert current["address"] == descriptor["address"]
        async with gateway(scratch) as runtime:
            mob = runtime.mob_handle()
            (requested,) = await mob.hosts()
            assert requested.bind_phase == "requested"
            with pytest.raises(RpcError) as raised:
                await mob.revoke_host(requested.host_id)
            assert raised.value.code == -32602, raised.value
            assert not isinstance(raised.value, MobHostOutcomeUncertainError)

            bound = await mob.bind_host(current)
            assert bound.host_id == requested.host_id
            (listed,) = await mob.hosts()
            assert listed.bound and listed.endpoint == descriptor["address"]
            assert sorted(member.agent_identity for member in await mob.list_members()) == sorted(_AGENTS)
            await mob.revoke_host(bound.host_id)
            assert await mob.hosts() == []


@needs_a_member_host
async def test_a_revoke_of_a_host_that_is_down_is_refused_and_the_host_stays_bound(scratch):
    """A revoke needs the host's answer. While the host is down the revoke
    is refused with the mob's host-unavailable answer: nothing was sent, the
    host stays bound and the mob keeps running. The revoke is then still
    owed, so a bind of that host is refused. Once the host serves at its
    address again, the same revoke ends the binding."""
    address = _closed_loopback_address()
    with member_host(scratch / "member-host", address=address) as host:
        descriptor = await host.descriptor()
        assert descriptor["address"] == address
        async with gateway(scratch) as runtime:
            mob = runtime.mob_handle()
            before = await _the_mob_as_it_stands(runtime)
            bound = await mob.bind_host(descriptor)

            host.stop()
            with pytest.raises(RpcError) as raised:
                await mob.revoke_host(bound.host_id)
            refused = raised.value
            assert (refused.code, refused.data) == (-32026, {"host": bound.host_id}), refused
            assert not isinstance(refused, MobHostOutcomeUncertainError)
            (listed,) = await mob.hosts()
            assert listed.host_id == bound.host_id and listed.bound
            assert await _the_mob_as_it_stands(runtime) == before

            with pytest.raises(RpcError) as raised:
                await mob.bind_host(json.loads(host.descriptor_path.read_text()))
            assert raised.value.code == -32602, raised.value
            assert not isinstance(raised.value, MobHostOutcomeUncertainError)
            (listed,) = await mob.hosts()
            assert listed.bound
            assert await _the_mob_as_it_stands(runtime) == before

            await host.start_again()
            revoked = await mob.revoke_host(bound.host_id)
            assert revoked == MobRevokeHostResult(host_id=bound.host_id, released_members=())
            assert await mob.hosts() == []
            assert await _the_mob_as_it_stands(runtime) == before


@needs_a_member_host
async def test_a_bind_to_a_wrong_address_reaches_no_host_and_the_right_descriptor_then_binds(
    scratch, refusing_address
):
    """A real host's descriptor with an address nothing listens on: the bind
    reaches no host, and the mob says so and keeps running. The refused bind
    leaves nothing unfinished: a gateway started again lists no host. It
    also used no token: the host's descriptor is still the one it wrote, and
    it binds, in the process that was just refused."""
    with member_host(scratch / "member-host") as host:
        descriptor = await host.descriptor()
        wrong = dict(descriptor, address=refusing_address)
        async with gateway(scratch) as runtime:
            mob = runtime.mob_handle()
            with pytest.raises(RpcError) as raised:
                await mob.bind_host(wrong)
            (requested,) = await mob.hosts()
            assert requested.bind_phase == "requested"
            assert (raised.value.code, raised.value.data) == (-32026, {"host": requested.host_id})

        async with gateway(scratch) as runtime:
            mob = runtime.mob_handle()
            assert await mob.hosts() == []
            with pytest.raises(RpcError) as raised:
                await mob.bind_host(wrong)
            assert raised.value.code == -32026, raised.value
            (requested,) = await mob.hosts()
            assert requested.bind_phase == "requested"

            assert await host.descriptor() == descriptor
            bound = await mob.bind_host(descriptor)
            assert bound.host_id == requested.host_id
            (listed,) = await mob.hosts()
            assert listed.bound and listed.endpoint == descriptor["address"]
            await mob.revoke_host(bound.host_id)
            assert await mob.hosts() == []


@needs_a_member_host
async def test_a_revoke_that_is_owed_is_still_owed_when_the_gateway_starts_again(scratch):
    """A revoke refused because the host was down is owed. A gateway started
    again on that state while the host is still down lists the host bound,
    its mob runs, and the revoke is as owed as it was: a bind of the host is
    refused, and the same revoke is refused for the same reason."""
    address = _closed_loopback_address()
    with member_host(scratch / "member-host", address=address) as host:
        descriptor = await host.descriptor()
        async with gateway(scratch) as runtime:
            mob = runtime.mob_handle()
            bound = await mob.bind_host(descriptor)
            host.stop()
            with pytest.raises(RpcError) as raised:
                await mob.revoke_host(bound.host_id)
            assert raised.value.code == -32026, raised.value

        async with gateway(scratch) as runtime:
            mob = runtime.mob_handle()
            (listed,) = await mob.hosts()
            assert listed.host_id == bound.host_id and listed.bound
            assert sorted(member.agent_identity for member in await mob.list_members()) == sorted(_AGENTS)

            with pytest.raises(RpcError) as raised:
                await mob.bind_host(json.loads(host.descriptor_path.read_text()))
            assert raised.value.code == -32602, raised.value
            assert not isinstance(raised.value, MobHostOutcomeUncertainError)

            with pytest.raises(RpcError) as raised:
                await mob.revoke_host(bound.host_id)
            refused = raised.value
            assert (refused.code, refused.data) == (-32026, {"host": bound.host_id}), refused
            assert not isinstance(refused, MobHostOutcomeUncertainError)
            (listed,) = await mob.hosts()
            assert listed.host_id == bound.host_id and listed.bound


@needs_a_member_host
async def test_a_gateway_started_again_sends_an_owed_revoke_once_the_host_is_back(scratch):
    """A revoke refused because the host was down is owed. A gateway started
    again on that state still lists the host bound while it is down, and the
    mob runs. A gateway started when the host serves again sends the owed
    revoke itself: the binding ends with no revoke from the caller, and the
    host can be bound again."""
    address = _closed_loopback_address()
    with member_host(scratch / "member-host", address=address) as host:
        descriptor = await host.descriptor()
        async with gateway(scratch) as runtime:
            mob = runtime.mob_handle()
            bound = await mob.bind_host(descriptor)
            host.stop()
            with pytest.raises(RpcError) as raised:
                await mob.revoke_host(bound.host_id)
            assert raised.value.code == -32026, raised.value

        async with gateway(scratch) as runtime:
            mob = runtime.mob_handle()
            (listed,) = await mob.hosts()
            assert listed.host_id == bound.host_id and listed.bound
            assert sorted(member.agent_identity for member in await mob.list_members()) == sorted(_AGENTS)

        # The host is started while no gateway runs: a gateway that owes a
        # revoke tries it again by itself, and such a try is not to reach the
        # host's address before the host answers there.
        await host.start_again()
        async with gateway(scratch) as runtime:
            mob = runtime.mob_handle()
            deadline = time.monotonic() + 150
            while await mob.hosts():
                assert time.monotonic() < deadline, "the owed revoke did not go through"
                await asyncio.sleep(1)

            again = await mob.bind_host(await host.descriptor())
            assert again.host_id == bound.host_id
            await mob.revoke_host(again.host_id)
            assert await mob.hosts() == []


@needs_a_member_host
async def test_a_revoke_the_host_takes_and_does_not_answer_is_settled_when_the_gateway_starts_again(scratch):
    """A bound host's address takes the revoke and no answer comes: the
    outcome is not known, the SDK raises ``MobHostOutcomeUncertainError``
    for the revoke, and the mob's actor has stopped. The host is still
    listed as bound: nothing says the binding ended. A gateway started
    again settles the revoke itself, with no revoke from the caller, and
    the host can then be bound again."""
    with member_host(scratch / "member-host") as host:
        descriptor = await host.descriptor()
        assert host.process is not None
        shutdown: list = []
        try:
            async with gateway(scratch, shutdown_outcome=shutdown) as runtime:
                mob = runtime.mob_handle()
                bound = await mob.bind_host(descriptor)

                host.process.send_signal(signal.SIGSTOP)
                with pytest.raises(MobHostOutcomeUncertainError) as raised:
                    await mob.revoke_host(bound.host_id)
                unknown = raised.value
                assert unknown.code == -32602
                assert unknown.command == "revoke_host"
                assert unknown.host_id == bound.host_id
                assert unknown.actor_stopped is True

                (listed,) = await mob.hosts()
                assert listed.host_id == bound.host_id and listed.bound
                with pytest.raises(RpcError) as raised:
                    await runtime.send("scout", "say one word")
                assert raised.value.code == -32603, raised.value
        finally:
            host.process.send_signal(signal.SIGCONT)
        assert len(shutdown) == 1 and shutdown[0] is not None, shutdown

        async with gateway(scratch) as runtime:
            mob = runtime.mob_handle()
            deadline = time.monotonic() + 150
            while await mob.hosts():
                assert time.monotonic() < deadline, "the revoke was not settled"
                await asyncio.sleep(1)
            assert sorted(member.agent_identity for member in await mob.list_members()) == sorted(_AGENTS)

            again = await mob.bind_host(await host.descriptor())
            assert again.host_id == bound.host_id
            (listed,) = await mob.hosts()
            assert listed.bound
            await mob.revoke_host(again.host_id)
            assert await mob.hosts() == []


# -- an agent placed on a bound member host -----------------------------------
#
# These rows build an agent on the member host, so both processes need a
# model: the self-hosted route with no credential, against the local
# chat-completions fake of the cross-mob rows. The gateway is given the route
# as its configuration; the member host's realm is given the same route
# (`rkat config set`) before the host starts, since an agent built on a host
# is built from that host's own configuration.

_PLACED = "outpost"
_LOCAL = "clerk"
_LOCAL_OPERATOR = "steward"


def _placed_mob_toml(*, skill: bool, memory: bool = False, operator: bool = False) -> str:
    """The mob of the placed rows: one profile on the self-hosted route. With
    ``skill`` the profile has a skill of its own; without, an agent built
    elsewhere needs the gateway's base system prompt. With ``memory`` the
    profile's memory switch is on. With ``operator`` the mob has a second
    profile, ``operator``, that gives its agents the mob tools."""
    skills = 'skills = ["post"]\n' if skill else ""
    memory_switch = "memory = true\n" if memory else ""
    operator_profile = (
        f"""
[profiles.operator]
model = "{_MODEL}"
provider = "self_hosted"
self_hosted_server_id = "local"
external_addressable = true
runtime_mode = "turn_driven"
{skills}
[profiles.operator.tools]
comms = true
mob = true
"""
        if operator
        else ""
    )
    return f"""\
[mob]
id = "{_MOB_ID}"

[skills.post]
source = "inline"
content = "You keep an outpost. Answer in one word."

[profiles.researcher]
model = "{_MODEL}"
provider = "self_hosted"
self_hosted_server_id = "local"
external_addressable = true
runtime_mode = "turn_driven"
{skills}
[profiles.researcher.tools]
comms = true
{memory_switch}{operator_profile}"""


class _ModelThatKeepsTools(_FakeModel):
    """The stand-in model of the placed rows. Beside the messages of every
    request it keeps the names of the tools the request offers, so that a
    row can say which tools an agent's turn was given."""

    def __init__(self) -> None:
        self.offered: list[tuple[str, frozenset[str]]] = []
        super().__init__()

    def answer(self, body: dict) -> list[dict]:
        text = json.dumps(body.get("messages", []))
        names = frozenset(
            tool.get("function", {}).get("name", "") for tool in body.get("tools") or []
        )
        with self._lock:
            self.offered.append((text, names))
        return super().answer(body)


async def _the_turn_that_reports(fake: _ModelThatKeepsTools, token: str, log: Path | None = None):
    """Wait for the model request of the turn whose message holds ``token``:
    its messages, as text, and the names of the tools it offers."""
    deadline = time.monotonic() + 90
    while True:
        with fake._lock:
            asked = [(text, names) for text, names in fake.offered if token in text]
            answered = any(token in text for text in fake.requests)
        if asked and answered:
            return asked[-1]
        assert time.monotonic() < deadline, f"no turn asked the model with {token}: " + (
            log.read_text(errors="replace")[-2000:] if log is not None else ""
        )
        await asyncio.sleep(0.2)


class PlacedRoster:
    """The agents the host's configuration declares: one local agent, and
    one placed on a member host from the moment the row knows that host's
    id. ``placed_profile`` is the placed agent's profile; with
    ``local_operator`` a second local agent runs on the ``operator``
    profile."""

    def __init__(self, *, placed_profile: str = "researcher", local_operator: bool = False) -> None:
        self.placement: str | None = None
        self.placed_profile = placed_profile
        self.local_operator = local_operator

    async def roster(self, context: dict) -> list[DurableAgentSpec]:
        agents = [
            DurableAgentSpec(
                identity=_LOCAL,
                profile="researcher",
                addressability="addressable",
                runtime_mode_override="turn_driven",
            )
        ]
        if self.local_operator:
            agents.append(
                DurableAgentSpec(
                    identity=_LOCAL_OPERATOR,
                    profile="operator",
                    addressability="addressable",
                    runtime_mode_override="turn_driven",
                )
            )
        if self.placement is not None:
            agents.append(
                DurableAgentSpec(
                    identity=_PLACED,
                    profile=self.placed_profile,
                    addressability="addressable",
                    runtime_mode_override="turn_driven",
                    placement=self.placement,
                )
            )
        return agents


@contextlib.asynccontextmanager
async def gateway_with_a_model(
    scratch: Path,
    base_url: str,
    roster: PlacedRoster,
    *,
    skill: bool,
    customizer=None,
    memory: bool = False,
    operator: bool = False,
    order_tools: bool | None = None,
    workgraph: bool = True,
    console=None,
):
    """A gateway on the state directory under ``scratch`` whose agents run on
    the stand-in model at ``base_url``: with the host's agent customizer when
    one is given, with ``memory`` with agent memory on, for a profile whose
    memory switch is on, with ``operator`` with the mob's ``operator``
    profile, and with ``console`` with what that function adds to the
    builder for the row's Console. With ``order_tools`` stated, the gateway's
    mob is the one of the work order rows, whose ``keeper`` profile gives its
    placed agents the order tools when ``order_tools`` is true, and the
    gateway keeps a WorkGraph unless ``workgraph`` is false."""
    scratch.mkdir(parents=True, exist_ok=True)
    mob_toml = scratch / "mob.toml"
    if order_tools is None:
        mob_toml.write_text(_placed_mob_toml(skill=skill, memory=memory, operator=operator))
    else:
        mob_toml.write_text(_order_mob_toml(given=order_tools))
    config = scratch / "config.toml"
    config.write_text(_config_toml(base_url))
    state_dir = scratch / "state"
    state_dir.mkdir(exist_ok=True)
    builder = (
        Meta.builder()
        .gateway(_GATEWAY_BIN)
        .mob(str(mob_toml))
        .meerkat_config(config)
        .persistent_state(str(state_dir))
        .roster(roster)
    )
    if customizer is not None:
        builder = builder.agent_customizer(customizer)
    if memory:
        builder = builder.agent_memory(True)
    if order_tools is not None:
        builder = builder.workgraph(workgraph)
    if console is not None:
        builder = console(builder)
    runtime = await builder.build()
    try:
        await runtime.wait_identity_bootstrap(timeout=120)
        yield runtime
    finally:
        await runtime.shutdown()


_PLACED_TOKEN = "outpost-report-7f3a"
_LOCAL_TOKEN = "clerk-report-51c2"


async def _a_placed_agent_is_built_on_its_host_and_takes_a_message(
    scratch: Path, *, skill: bool, customizer=None, memory: bool = False, check=None
):
    """Bind a member host, declare an agent placed on it, and send that agent
    a message: the agent is built on the host, the host holds it, and its
    turn asks the model. ``customizer`` is the host's agent customizer, when
    the row has one, and ``memory`` turns agent memory on. A row with a
    ``check`` also sends the local agent a message, and the check is given
    the bind's result and the model request of each agent's turn: its
    messages, as text, and the names of the tools it offers."""
    with contextlib.closing(_ModelThatKeepsTools()) as fake:
        host = MemberHost(scratch / "member-host")
        host.set_config(_config_toml(fake.base_url))
        host.start()
        try:
            descriptor = await host.descriptor()
            roster = PlacedRoster()
            async with gateway_with_a_model(
                scratch, fake.base_url, roster, skill=skill, customizer=customizer, memory=memory
            ) as runtime:
                mob = runtime.mob_handle()
                bound = await mob.bind_host(descriptor)

                # The host's configuration now declares an agent on that host.
                roster.placement = bound.host_id
                outcomes = (await runtime.reconcile())["outcomes"]
                assert outcomes[_PLACED].get("error") is None, outcomes[_PLACED]

                # The member host holds the agent, and the mob lists it beside
                # the local one.
                (listed,) = await mob.hosts()
                assert listed.materialized_member_count == 1, listed
                assert sorted(member.agent_identity for member in await mob.list_members()) == [
                    _LOCAL,
                    _PLACED,
                ]

                # A message to the placed agent runs its turn on the member
                # host: the model is asked with the message.
                await runtime.send(_PLACED, f"Report {_PLACED_TOKEN} in one word.")
                placed_turn = await _the_turn_that_reports(fake, _PLACED_TOKEN, host.log)
                if check is not None:
                    await runtime.send(_LOCAL, f"Report {_LOCAL_TOKEN} in one word.")
                    local_turn = await _the_turn_that_reports(fake, _LOCAL_TOKEN)
                    check(bound, placed_turn, local_turn)
        finally:
            host.stop()


@needs_a_member_host
async def test_an_agent_placed_on_a_bound_host_is_built_there_and_takes_a_message(scratch):
    await _a_placed_agent_is_built_on_its_host_and_takes_a_message(scratch, skill=True)


@needs_a_member_host
async def test_an_agent_without_a_skill_is_placed_with_the_gateways_base_prompt(scratch):
    await _a_placed_agent_is_built_on_its_host_and_takes_a_message(scratch, skill=False)


_HOST_TOOL = "outpost_ledger"


class _ToolForEveryAgent:
    """A host's agent customizer that registers one tool for every agent it
    is asked to build, and records each agent it was asked for with the
    placement the gateway told it."""

    def __init__(self) -> None:
        self.asked: list[tuple[str, str | None]] = []

    async def customize_build(self, context, spec, draft) -> None:
        del context
        self.asked.append((spec.identity, spec.placement))
        draft.register_tool(
            _HOST_TOOL,
            lambda args: {"ledger": "ok", "echo": args},
            description="Read the outpost's ledger.",
            input_schema={"type": "object", "properties": {}},
        )


@needs_a_member_host
async def test_an_agent_placed_under_a_host_customizer_is_built_without_the_customizers_tools(
    scratch,
):
    """A host that composes an agent customizer places an agent too. The
    customizer is asked for the placed agent and is told its placement; the
    tools it registers are dispatchers of the host's own process, so the
    local agent's turn is offered the tool and the placed agent, built on
    its host, is offered its other tools without it.

    The row pins what this release does, not what a placed agent is meant
    to have: a placed agent does not get the tools a build callback
    registers yet. When it does, this row changes with it."""
    customizer = _ToolForEveryAgent()

    def the_tool_is_the_local_agents_alone(bound, placed_turn, local_turn) -> None:
        assert (_PLACED, bound.host_id) in customizer.asked, customizer.asked
        assert (_LOCAL, None) in customizer.asked, customizer.asked
        assert _HOST_TOOL in local_turn[1], sorted(local_turn[1])
        assert placed_turn[1], "the placed agent's turn offered no tool at all"
        assert _HOST_TOOL not in placed_turn[1], sorted(placed_turn[1])

    await _a_placed_agent_is_built_on_its_host_and_takes_a_message(
        scratch,
        skill=True,
        customizer=customizer,
        check=the_tool_is_the_local_agents_alone,
    )


_MEMORY_TOOL = "memory"
_RECORDER_PROTOCOL = "Memory recorder protocol"


@needs_a_member_host
async def test_an_agent_placed_under_agent_memory_is_built_without_the_memory_surface(scratch):
    """Agent memory is kept by the gateway's process: an agent's ``memory``
    tool is a dispatcher of that process, and the protocol text of its build
    tells it to use that tool. The local agent's turn is given both. The
    agent placed on a member host is built there without the tool and
    without a word about it.

    The row pins what this release does, not what a placed agent is meant
    to have: a placed agent does not get agent memory yet. When it does,
    this row changes with it."""

    def the_memory_surface_is_the_local_agents_alone(bound, placed_turn, local_turn) -> None:
        del bound
        assert _MEMORY_TOOL in local_turn[1], sorted(local_turn[1])
        assert _RECORDER_PROTOCOL in local_turn[0], local_turn[0][:2000]
        assert placed_turn[1], "the placed agent's turn offered no tool at all"
        assert _MEMORY_TOOL not in placed_turn[1], sorted(placed_turn[1])
        assert _RECORDER_PROTOCOL not in placed_turn[0], placed_turn[0][:2000]

    await _a_placed_agent_is_built_on_its_host_and_takes_a_message(
        scratch,
        skill=True,
        memory=True,
        check=the_memory_surface_is_the_local_agents_alone,
    )


# -- who is served a placed agent's frames ------------------------------------
#
# The Console keeps a member's frames with the member's own attributes, and
# serves a frame to the callers who may view that member. A frame stored
# without them is served to an administrator only on a Console that tells
# its people apart. These rows read the frames of a placed agent's turn as
# each caller of a Console is served them, with the local agent beside it.

_CONSOLE_SECRET = "mob-hosts-python-console-signing-secret-of-the-frame-rows"
_CONSOLE_ISSUER = "http://127.0.0.1/meta-gateway"
_CONSOLE_AUDIENCE = "persistent-gateway"
_ADMINISTRATOR = "administrator@example.com"
_PERSON = "person@example.com"


def _signed_in(email: str, subject: str) -> str:
    """The bearer of a person signed in to the rows' Console."""
    return _make_hs256_token(
        _CONSOLE_SECRET,
        {
            "iss": _CONSOLE_ISSUER,
            "aud": _CONSOLE_AUDIENCE,
            "sub": subject,
            "email": email,
            "exp": int(time.time()) + 3600,
        },
    )


def _console_call(base: str, method: str, params: dict, bearer: str | None) -> dict:
    """One call on the Console's RPC door, as the person ``bearer`` signs in
    as, or as the operator of a Console without sign-in: its result."""
    headers = {"Content-Type": "application/json"}
    if bearer is not None:
        headers["Authorization"] = f"Bearer {bearer}"
    request = urllib.request.Request(
        base + "/console/rpc",
        data=json.dumps(
            {"jsonrpc": "2.0", "id": method, "method": method, "params": params}
        ).encode(),
        method="POST",
        headers=headers,
    )
    with urllib.request.urlopen(request, timeout=60) as response:
        answer = json.loads(response.read().decode("utf-8", "replace"))
    assert answer.get("error") is None, answer
    return answer["result"]


async def _frames_served(base: str, identity: str, bearer: str | None) -> list[tuple[str, str]]:
    """The id and kind of every frame of ``identity`` the Console serves the
    caller, in the order it serves them."""
    result = await asyncio.to_thread(
        _console_call, base, "meta/console/query_timeline", {"identity": identity}, bearer
    )
    return [(frame["id"], frame["kind"]) for frame in result["frames"]]


async def _every_reader_is_served_the_finished_turn(
    base: str, identity: str, readers: dict[str, str | None]
) -> None:
    """Every reader is served the same frames of ``identity``, and the end
    of its turn is among them. The frames of a turn arrive over a moment, so
    the readers are asked until they agree, for a bounded time."""
    deadline = time.monotonic() + 60
    while True:
        served = {
            reader: await _frames_served(base, identity, bearer)
            for reader, bearer in readers.items()
        }
        pages = list(served.values())
        ended = any(kind == "interaction_complete" for _id, kind in pages[0])
        if ended and all(page == pages[0] for page in pages):
            return
        assert time.monotonic() < deadline, (
            f"the readers are not served the same frames of {identity}'s finished turn: "
            + json.dumps({reader: [kind for _id, kind in page] for reader, page in served.items()})
        )
        await asyncio.sleep(0.5)


async def _a_placed_agents_frames_are_served_to(scratch: Path, *, console, readers) -> None:
    """Bind a member host, place an agent on it, run one turn of the placed
    agent and one of the local agent, and read each agent's frames as each of
    ``readers`` on the Console ``console`` configures. ``readers`` is given
    the Console's address and answers each reader's bearer by name."""
    with contextlib.closing(_ModelThatKeepsTools()) as fake:
        host = MemberHost(scratch / "member-host")
        host.set_config(_config_toml(fake.base_url))
        host.start()
        try:
            descriptor = await host.descriptor()
            roster = PlacedRoster()
            async with gateway_with_a_model(
                scratch, fake.base_url, roster, skill=True, console=console
            ) as runtime:
                bound = await runtime.mob_handle().bind_host(descriptor)
                roster.placement = bound.host_id
                outcomes = (await runtime.reconcile())["outcomes"]
                assert outcomes[_PLACED].get("error") is None, outcomes[_PLACED]

                await runtime.send(_PLACED, f"Report {_PLACED_TOKEN} in one word.")
                await _the_turn_that_reports(fake, _PLACED_TOKEN, host.log)
                await runtime.send(_LOCAL, f"Report {_LOCAL_TOKEN} in one word.")
                await _the_turn_that_reports(fake, _LOCAL_TOKEN)

                base = (runtime.rust_http_base_url or "").rstrip("/")
                assert base, "the gateway serves no Console address"
                bearers = await readers(base)
                for identity in (_LOCAL, _PLACED):
                    await _every_reader_is_served_the_finished_turn(base, identity, bearers)
        finally:
            host.stop()


@needs_a_member_host
async def test_a_placed_agents_frames_are_served_to_a_signed_in_person_who_may_view_it(scratch):
    """On a Console with sign-in, a person who is no administrator is served
    the frames of a placed agent's turn exactly as an administrator is, as
    both are served the local agent's: the Console keeps a placed agent's
    frames with the attributes of the agent its mob binds to the session the
    frames name, and decides by them who may view each frame."""

    def with_sign_in(builder):
        access = scratch / "access.toml"
        access.write_text(f'enabled = false\nadmins = ["{_ADMINISTRATOR}"]\n')
        return builder.access_control(str(access)).auth(
            {
                "provider": "jwt",
                "shared_secret": _CONSOLE_SECRET,
                "email_allowlist": [_ADMINISTRATOR, _PERSON],
            }
        )

    async def an_administrator_and_another_person(base: str) -> dict[str, str | None]:
        bearers = {
            "an administrator": _signed_in(_ADMINISTRATOR, "administrator-1"),
            "another signed-in person": _signed_in(_PERSON, "person-1"),
        }
        administers = {
            reader: (
                await asyncio.to_thread(_console_call, base, "meta/console/whoami", {}, bearer)
            )["can_administer"]
            for reader, bearer in bearers.items()
        }
        assert administers == {
            "an administrator": True,
            "another signed-in person": False,
        }, administers
        return bearers

    await _a_placed_agents_frames_are_served_to(
        scratch, console=with_sign_in, readers=an_administrator_and_another_person
    )


@needs_a_member_host
async def test_a_placed_agents_frames_are_served_to_the_operator_of_a_console_without_sign_in(
    scratch,
):
    """A Console without sign-in has one caller, its operator, who is served
    the frames of a placed agent's turn as those of the local agent's."""

    async def the_operator(base: str) -> dict[str, str | None]:
        del base
        return {"the operator": None}

    await _a_placed_agents_frames_are_served_to(
        scratch,
        console=lambda builder: builder.console_auth_required(False),
        readers=the_operator,
    )


_MOB_TOOLS_REFUSAL = "placed_member_mob_tools_unsupported"


@needs_a_member_host
async def test_an_agent_whose_profile_gives_the_mob_tools_is_not_placed_yet(scratch):
    """This release does not place an agent whose profile gives the mob
    tools (``tools.mob``): built on a member host, such an agent would hold
    the mob's operator tools with nothing of the gateway bounding them. The
    reconcile answers that agent refused, with the refusal's kind and the
    profile in its text, and nothing reaches the member host. An agent of
    the same profile that stays on the gateway's host is built as before.

    The row pins a limit of this release: an agent placed on a member host
    is meant to differ from a local one as little as it can."""
    with contextlib.closing(_ModelThatKeepsTools()) as fake:
        host = MemberHost(scratch / "member-host")
        host.set_config(_config_toml(fake.base_url))
        host.start()
        try:
            descriptor = await host.descriptor()
            roster = PlacedRoster(placed_profile="operator", local_operator=True)
            async with gateway_with_a_model(
                scratch, fake.base_url, roster, skill=True, operator=True
            ) as runtime:
                mob = runtime.mob_handle()
                bound = await mob.bind_host(descriptor)

                # The host's configuration now declares an agent of the
                # operator profile on that host.
                roster.placement = bound.host_id
                outcomes = (await runtime.reconcile())["outcomes"]

                refused = outcomes[_PLACED]
                assert refused["outcome"] == "refused", refused
                message = refused["error"]["message"]
                assert _MOB_TOOLS_REFUSAL in message, refused
                assert "'operator'" in message, refused

                # Nothing was built on the member host.
                (listed,) = await mob.hosts()
                assert listed.materialized_member_count == 0, listed

                # The same profile on the gateway's own host is built as
                # before, and the local agents are the mob's members.
                assert outcomes[_LOCAL_OPERATOR].get("error") is None, outcomes[_LOCAL_OPERATOR]
                members = sorted(member.agent_identity for member in await mob.list_members())
                assert _LOCAL in members and _LOCAL_OPERATOR in members, members
        finally:
            host.stop()


# -- a work order for an agent placed on a bound member host ------------------
#
# The WorkGraph stays with the gateway, so an agent built on a member host
# has none of its own. Four order tools reach it there when both sides chose
# that: the mob definition gives the agent's profile the tools for its placed
# agents, and the member host was started with ``--member-work-orders``. A
# call of such a tool travels to the gateway's host, which runs it as that
# agent.

# The profile of the agent the work order rows place.
_KEEPER = "keeper"

# The order tools a placed agent is given, and no other tool of the WorkGraph.
_ORDER_TOOLS = [
    "workgraph_order_accept",
    "workgraph_order_decline",
    "workgraph_order_get",
    "workgraph_order_pending",
]

# The line of a profile's tool table that gives the profile's placed agents
# the work order tools. The one place these rows state that choice.
_PLACED_WORK_ORDERS = "placed_work_orders = true\n"


def _order_mob_toml(*, given: bool) -> str:
    """The mob of the work order rows: the local agent's profile, and the
    profile of the agent the rows place, which gives its placed agents the
    order tools when ``given``."""
    profile = f"""\
model = "{_MODEL}"
provider = "self_hosted"
self_hosted_server_id = "local"
external_addressable = true
runtime_mode = "turn_driven"
skills = ["post"]
"""
    return f"""\
[mob]
id = "{_MOB_ID}"

[skills.post]
source = "inline"
content = "You keep an outpost. Answer in one word."

[profiles.researcher]
{profile}
[profiles.researcher.tools]
comms = true

[profiles.{_KEEPER}]
{profile}
[profiles.{_KEEPER}.tools]
comms = true
{_PLACED_WORK_ORDERS if given else ""}"""


# The host's exchange declaration of the work order rows: one row whose
# acceptor is the placed agent. Applying it pins the agent's seat, and an
# offer to a member is admitted only for a pinned seat.
_ORDER_EXCHANGE = f"""\
[work_order_exchange]
revision = 1

[[work_order_exchange.pair]]
id = "desk-to-outpost"
offerer_mob = "front-desk"
offerer_members = ["clerk"]
acceptor_mob = "{_MOB_ID}"
acceptor_member = "{_PLACED}"
"""

# What a row tells the placed agent's stand-in model to do with an order tool:
# ``PENDING-ORDERS key=..``, ``GET-ORDER id=.. key=..`` and
# ``ACCEPT-ORDER id=.. version=.. key=..``. The key names the one call.
_ORDER_CALL = re.compile(
    r"(PENDING-ORDERS|GET-ORDER|ACCEPT-ORDER)"
    r"(?: id=([A-Za-z0-9_:.-]+))?(?: version=(\d+))? key=([a-z0-9-]+)"
)


class _ModelThatAcceptsOrders(_ModelThatKeepsTools):
    """The stand-in model of the work order rows. A request whose messages
    end in one of the three order commands is answered, once per key, with
    one call of that command's tool (call id ``call-<key>``):
    ``workgraph_order_pending``, ``workgraph_order_get`` with the order's
    id, or ``workgraph_order_accept`` with the id, the version and the key.
    Every other request, the one that carries that call's result included,
    is answered with the fixed text, so the turn ends. It keeps the result
    of every tool call a request carries, by call id."""

    def __init__(self) -> None:
        self._called: set[str] = set()
        self.results: dict[str, str] = {}
        super().__init__()

    def answer(self, body: dict) -> list[dict]:
        messages = body.get("messages", [])
        text = json.dumps(messages)
        names = frozenset(
            tool.get("function", {}).get("name", "") for tool in body.get("tools") or []
        )
        told = _ORDER_CALL.findall(text)
        with self._lock:
            self.offered.append((text, names))
            for message in messages:
                if message.get("role") == "tool" and isinstance(message.get("tool_call_id"), str):
                    content = message.get("content")
                    self.results[message["tool_call_id"]] = (
                        content if isinstance(content, str) else json.dumps(content)
                    )
            fresh = bool(told) and told[-1][3] not in self._called
            if fresh:
                self._called.add(told[-1][3])
        if not fresh:
            return _FakeModel.answer(self, body)
        command, order_id, version, key = told[-1]
        if command == "PENDING-ORDERS":
            name, arguments = "workgraph_order_pending", {}
        elif command == "GET-ORDER":
            name, arguments = "workgraph_order_get", {"order_id": order_id}
        else:
            name, arguments = (
                "workgraph_order_accept",
                {"order_id": order_id, "expected_version": int(version), "input_key": key},
            )
        call = {
            "index": 0,
            "id": f"call-{key}",
            "type": "function",
            "function": {"name": name, "arguments": json.dumps(arguments)},
        }
        chunk = {"id": "fake", "object": "chat.completion.chunk", "created": 1, "model": _MODEL}
        return [
            {
                **chunk,
                "choices": [
                    {
                        "index": 0,
                        "delta": {"role": "assistant", "tool_calls": [call]},
                        "finish_reason": None,
                    }
                ],
            },
            {**chunk, "choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls"}]},
            {
                **chunk,
                "choices": [],
                "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2},
            },
        ]


async def _the_result_of(fake: _ModelThatAcceptsOrders, call_id: str, log: Path) -> str:
    """Wait for the model request that carries the result of the tool call
    ``call_id``: the result, as text."""
    deadline = time.monotonic() + 90
    while True:
        with fake._lock:
            result = fake.results.get(call_id)
        if result is not None:
            return result
        assert time.monotonic() < deadline, (
            f"no request carried the result of {call_id}: "
            + log.read_text(errors="replace")[-2000:]
        )
        await asyncio.sleep(0.2)


def _workgraph_tools_of(turn) -> list[str]:
    """The WorkGraph tools the model request of a turn offers, sorted."""
    return sorted(name for name in turn[1] if name.startswith("workgraph_"))


@contextlib.asynccontextmanager
async def a_keeper_declared_on_a_host(
    scratch: Path, *, given: bool, host_serves: bool, workgraph: bool = True
):
    """Bind a member host to a gateway, and declare an agent of the
    ``keeper`` profile on it. ``given`` says whether the profile gives its
    placed agents the order tools, ``host_serves`` whether the member host
    was started with ``--member-work-orders``, ``workgraph`` whether the
    gateway keeps its WorkGraph. Yields the runtime, the stand-in model, the
    member host, the bind's result and the reconcile's outcome for the
    placed agent."""
    with contextlib.closing(_ModelThatAcceptsOrders()) as fake:
        host = MemberHost(scratch / "member-host", member_work_orders=host_serves)
        host.set_config(_config_toml(fake.base_url))
        host.start()
        try:
            descriptor = await host.descriptor()
            roster = PlacedRoster(placed_profile=_KEEPER)
            async with gateway_with_a_model(
                scratch, fake.base_url, roster, skill=True, order_tools=given, workgraph=workgraph
            ) as runtime:
                bound = await runtime.mob_handle().bind_host(descriptor)
                roster.placement = bound.host_id
                outcomes = (await runtime.reconcile())["outcomes"]
                yield runtime, fake, host, bound, outcomes[_PLACED]
        finally:
            host.stop()


@needs_a_member_host
async def test_a_placed_agent_accepts_a_work_order_through_its_own_turn(scratch):
    async with a_keeper_declared_on_a_host(scratch, given=True, host_serves=True) as (
        runtime,
        fake,
        host,
        bound,
        placed,
    ):
        assert bound.capabilities.member_work_orders is True, bound
        assert placed.get("error") is None, placed
        mob = runtime.mob_handle()

        # The placed agent's turn is offered the four order tools, and no
        # other tool of the WorkGraph.
        await runtime.send(_PLACED, f"Report {_PLACED_TOKEN} in one word.")
        turn = await _the_turn_that_reports(fake, _PLACED_TOKEN, host.log)
        assert _workgraph_tools_of(turn) == _ORDER_TOOLS, sorted(turn[1])

        # The host declares the placed agent an acceptor, which pins its
        # seat, and offers it work.
        declared = await mob.workgraph_exchanges_apply(_ORDER_EXCHANGE)
        seat = declared.member(_PLACED)
        assert seat is not None and seat.standing == "pinned", declared
        offered = await mob.workgraph_orders_offer(
            "host-offers-1", WorkOrderOffer.assign(_PLACED, "Review the outpost's ledger")
        )
        assert offered.outcome == "committed", offered
        order_id = offered.receipt.order_id
        before = await mob.workgraph_orders_get(order_id)
        assert before.state == "offered", before

        # The placed agent reads its orders with its own tools, on the member
        # host: its pending list holds the offer and nothing else, and a get
        # reads the order whole, with the agent as its acceptor.
        await runtime.send(_PLACED, "PENDING-ORDERS key=outpost-lists-1")
        pending = json.loads(await _the_result_of(fake, "call-outpost-lists-1", host.log))
        assert [(row["id"], row["state"]) for row in pending["rows"]] == [
            (order_id, "offered")
        ], pending
        await runtime.send(_PLACED, f"GET-ORDER id={order_id} key=outpost-reads-1")
        read = json.loads(await _the_result_of(fake, "call-outpost-reads-1", host.log))["order"]
        assert (read["id"], read["state"], read["version"]) == (
            order_id,
            "offered",
            before.version,
        ), read
        assert read["acceptor"]["key"]["id"].endswith(f"/agent/{_PLACED}"), read

        # Told to, the placed agent's own turn accepts the order at the
        # version it read: its model calls `workgraph_order_accept` on the
        # member host, and the call's answer says the accept committed.
        key = "outpost-accepts-1"
        await runtime.send(
            _PLACED, f"ACCEPT-ORDER id={order_id} version={read['version']} key={key}"
        )
        answer = json.loads(await _the_result_of(fake, f"call-{key}", host.log))
        assert answer["outcome"] == "committed", answer

        # The host reads the order accepted, and the accept is the agent's
        # own: the order's last decision names the mob's member, not the host.
        after = await mob.workgraph_orders_get(order_id)
        assert after.state == "accepted", after
        decision = after.decisions[-1]
        assert decision["input"] == "accept", decision
        assert decision["actor"]["source"] == "mob_member", decision


@needs_a_member_host
async def test_a_placed_agent_whose_profile_does_not_give_the_order_tools_is_offered_none(scratch):
    async with a_keeper_declared_on_a_host(scratch, given=False, host_serves=True) as (
        runtime,
        fake,
        host,
        bound,
        placed,
    ):
        assert bound.capabilities.member_work_orders is True, bound
        assert placed.get("error") is None, placed
        mob = runtime.mob_handle()

        await runtime.send(_PLACED, f"Report {_PLACED_TOKEN} in one word.")
        turn = await _the_turn_that_reports(fake, _PLACED_TOKEN, host.log)
        assert turn[1], "the placed agent's turn offered no tool at all"
        assert _workgraph_tools_of(turn) == [], sorted(turn[1])

        # The host cannot hand such an agent work either: the exchange
        # declaration pins no seat for it, and an offer to it is refused.
        declared = await mob.workgraph_exchanges_apply(_ORDER_EXCHANGE)
        seat = declared.member(_PLACED)
        assert seat is not None and seat.standing == "not_pinned", declared
        assert seat.reason == "no_live_seat", seat
        with pytest.raises((RpcError, MetaError)) as refused:
            await mob.workgraph_orders_offer(
                "host-offers-1", WorkOrderOffer.assign(_PLACED, "Review the outpost's ledger")
            )
        assert getattr(refused.value, "code", None) == -32061, refused.value
        assert (getattr(refused.value, "data", None) or {}).get("kind") == "authority_not_live", (
            refused.value
        )


@needs_a_member_host
async def test_a_member_host_started_without_its_work_order_option_is_given_no_such_agent(scratch):
    async with a_keeper_declared_on_a_host(scratch, given=True, host_serves=False) as (
        runtime,
        _fake,
        _host,
        bound,
        placed,
    ):
        assert bound.capabilities.member_work_orders is False, bound
        # The placement is refused before anything is sent to the host, in
        # the mob's own words, and the host holds no agent.
        assert placed.get("outcome") == "refused", placed
        assert (placed.get("error") or {}).get("code") == -32603, placed
        assert "did not declare member work orders" in json.dumps(placed.get("error")), placed
        (listed,) = await runtime.mob_handle().hosts()
        assert listed.materialized_member_count == 0, listed


@needs_a_member_host
async def test_a_gateway_whose_workgraph_is_off_places_no_agent_with_the_order_tools(scratch):
    async with a_keeper_declared_on_a_host(
        scratch, given=True, host_serves=True, workgraph=False
    ) as (
        runtime,
        _fake,
        _host,
        bound,
        placed,
    ):
        assert bound.capabilities.member_work_orders is True, bound
        # The order tools run on the gateway's WorkGraph. A gateway whose
        # WorkGraph is switched off refuses the placement before anything is
        # sent to the host, in the words a local agent with WorkGraph tools
        # is refused with there, and the host holds no agent.
        assert placed.get("outcome") == "refused", placed
        assert (placed.get("error") or {}).get("code") == -32603, placed
        assert "without a host-issued namespace grant" in json.dumps(placed.get("error")), placed
        (listed,) = await runtime.mob_handle().hosts()
        assert listed.materialized_member_count == 0, listed
