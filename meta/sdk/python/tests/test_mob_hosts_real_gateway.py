"""A mob's member hosts against a real gateway, through the Python SDK.

``test_mob_hosts.py`` pins the SDK's reading of the wire on a scripted
transport. These rows run the same calls through the shipping path, Python
SDK -> rpc_gateway -> Meta -> the mob, on a mob that keeps running: its
roster and every agent's session are the same before and after.

Two kinds of rows:

- Rows that need the gateway only. A bind to an address nothing listens on
  is refused and binds nothing; the mob then lists the host as
  ``requested`` and a revoke clears it. That is all three calls on a real
  gateway with no second process.
- Rows that need a member host: a second real process, ``rkat mob host``,
  whose binding descriptor the row reads from the file it wrote. A bind
  commits, the listing shows the host bound with what it declared, and a
  revoke ends the binding. A bind whose proof the host rejects, and one
  with a descriptor whose token was already used, bind nothing.

The gateway of every row logs at ``debug`` into a file, and keeps its home
under the row's scratch directory: the rows that hand it a bootstrap token
then search its log and every file it wrote for the token.

No row makes a model call.

What these rows do not show. A candidate launch's refusal: the SDK builder
starts no candidate launch, so that refusal is a row of the gateway's own
suite (``-32047``, ``candidate_launch``) and of ``test_mob_hosts.py`` (the
SDK's reading of it). A member placed on the bound host running a turn: the
member host would need a model. A bind or a revoke whose outcome is not
known (the host stops answering after the request left): the mob's actor
stops for it, which no row here drives.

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
import socket
import stat
import subprocess
import time
from pathlib import Path

import pytest

from meerkat_meta import MobBindHostResult, MobHostStatus, MobRevokeHostResult
from meerkat_meta.builder import Meta
from meerkat_meta.errors import RpcError
from meerkat_meta.identity_first_models import DurableAgentSpec


def _resolve_gateway_bin() -> str:
    override = os.environ.get("META_GATEWAY_BIN", "").strip()
    if override:
        return override
    repo_root = Path(__file__).resolve().parents[3]
    try:
        result = subprocess.run(
            [str(repo_root / "scripts" / "repo-cargo"), "--print-env", "CARGO_TARGET_DIR"],
            cwd=repo_root,
            check=True,
            capture_output=True,
            text=True,
        )
    except (OSError, subprocess.CalledProcessError):
        return ""
    for line in result.stdout.splitlines():
        if line.startswith("CARGO_TARGET_DIR="):
            target_dir = line.split("=", 1)[1].strip()
            if target_dir:
                return str(Path(target_dir) / "debug" / "rpc_gateway")
    return ""


_GATEWAY_BIN = _resolve_gateway_bin()
# The member host of the two-process rows: an `rkat` built from this tree.
_RKAT_BIN = os.environ.get("META_MEMBER_HOST_RKAT_BIN", "").strip()

pytestmark = [
    pytest.mark.skipif(
        not _GATEWAY_BIN or not os.path.isfile(_GATEWAY_BIN),
        reason=(
            f"Gateway binary not found at {_GATEWAY_BIN} - run: "
            "./scripts/repo-cargo build -p meerkat-meta --bin rpc_gateway"
        ),
    ),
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
async def gateway(scratch: Path):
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
        await runtime.shutdown()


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
    """A loopback address nothing listens on: a port the kernel just gave
    out and this process closed again."""
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as probe:
        probe.bind(("127.0.0.1", 0))
        port = probe.getsockname()[1]
    return f"tcp://127.0.0.1:{port}"


def _descriptor_of_no_host() -> dict:
    return {
        "kind": "host",
        "address": _closed_loopback_address(),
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
    scratch, caplog
):
    caplog.set_level(logging.DEBUG)
    async with gateway(scratch) as runtime:
        mob = runtime.mob_handle()
        before = await _the_mob_as_it_stands(runtime)

        with pytest.raises(RpcError) as raised:
            await mob.bind_host(_descriptor_of_no_host())
        refused = raised.value
        # The mob's own refusal of a host it could not reach, as Meerkat's
        # RPC answers it: invalid params, with the mob's message.
        assert refused.code == -32602, refused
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
        assert await _the_mob_as_it_stands(runtime) == before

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


async def test_a_mob_this_gateway_does_not_serve_is_refused_before_any_bind(scratch):
    """The calls reach the mob the handle names and no other: a handle for a
    mob the gateway does not serve is refused typed, and the launch's own
    mob is bound to nothing."""
    async with gateway(scratch) as runtime:
        elsewhere = runtime.mob("a-mob-this-gateway-does-not-serve")
        for call in (
            elsewhere.hosts(),
            elsewhere.bind_host(_descriptor_of_no_host()),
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
    """One ``rkat mob host`` process on a loopback port of the kernel's
    choosing, with its realm, its identity and its descriptor under ``home``."""

    def __init__(self, home: Path):
        self.home = home
        self.descriptor_path = home / "host-binding.json"
        self.log = home / "member-host.log"
        self.process: subprocess.Popen | None = None

    def start(self) -> None:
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
        self.process = subprocess.Popen(
            [
                _RKAT_BIN,
                "--state-root",
                str(self.home / "realms"),
                "--realm",
                "member-host-row",
                "--realm-backend",
                "sqlite",
                "mob",
                "host",
                "--listen-tcp",
                "127.0.0.1:0",
                "--identity-dir",
                str(self.home / "host-identity"),
                "--descriptor-out",
                str(self.descriptor_path),
            ],
            cwd=self.home,
            env=environment,
            stdin=subprocess.DEVNULL,
            stdout=self.log.open("wb"),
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
def member_host(home: Path):
    host = MemberHost(home)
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
