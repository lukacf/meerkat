"""A mob's member hosts against a real gateway, through the Python SDK.

``test_mob_hosts.py`` pins the SDK's reading of the wire on a scripted
transport. These rows run the same calls through the shipping path, Python
SDK -> rpc_gateway -> Meta -> the mob, on a mob that keeps running: its
agent holds the same session before and after.

Two kinds of rows:

- Rows that need the gateway only. A bind to an address nothing listens on
  is refused and binds nothing; the mob then lists the host as
  ``requested`` and a revoke clears it. That is all three calls on a real
  gateway with no second process.
- Rows that need a member host: a second real process, ``rkat mob host``,
  whose binding descriptor the row reads from the file it wrote. A bind
  commits, the listing shows the host bound with what it declared, and a
  revoke ends the binding.

No row makes a model call.

What these rows do not show. A candidate launch's refusal: the SDK builder
starts no candidate launch, so that refusal is a row of the gateway's own
suite (``-32047``, ``candidate_launch``) and of ``test_mob_hosts.py`` (the
SDK's reading of it). A member placed on the bound host running a turn: the
member host would need a model.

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

# A well-formed Ed25519 public key (the first test vector of RFC 8032), as a
# descriptor names a member host. Nothing here answers as that host.
_NO_HOSTS_KEY = "ed25519:11qYAYKxCrfVS/7TyWQHOg7hcvPapiMlrwIaaPcHURo="
# The bootstrap token of the rows that reach no host.
_TOKEN = "mob-host-bootstrap-token-python-41e7"


class Roster:
    """The agents the host's configuration declares: one, ``scout``."""

    async def roster(self, context: dict) -> list[DurableAgentSpec]:
        return [
            DurableAgentSpec(
                identity="scout",
                profile="researcher",
                addressability="addressable",
                runtime_mode_override="turn_driven",
            )
        ]


@contextlib.asynccontextmanager
async def gateway(tmp_path: Path):
    mob_toml = tmp_path / "mob.toml"
    mob_toml.write_text(_MOB_TOML)
    state_dir = tmp_path / "state"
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


async def _the_agents_binding(runtime) -> tuple:
    """What says the mob's agent is the one the launch seated: its session,
    its generation, its runtime id and its state."""
    status = await runtime.status("scout")
    assert status.session_id, status
    return (status.session_id, status.generation, status.agent_runtime_id, status.state)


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


def _files_holding(root: Path, needle: str) -> list[Path]:
    """The files under ``root`` whose bytes hold ``needle``."""
    wanted = needle.encode()
    return [
        path
        for path in root.rglob("*")
        if path.is_file() and wanted in path.read_bytes()
    ]


async def test_a_mob_without_hosts_lists_none(tmp_path):
    async with gateway(tmp_path) as runtime:
        assert await runtime.mob_handle().hosts() == []


async def test_a_bind_that_reaches_no_host_leaves_a_requested_host_that_a_revoke_clears(
    tmp_path,
):
    async with gateway(tmp_path) as runtime:
        mob = runtime.mob_handle()
        before = await _the_agents_binding(runtime)

        with pytest.raises(RpcError) as raised:
            await mob.bind_host(_descriptor_of_no_host())
        refused = raised.value
        assert refused.code != -32601, "the gateway serves the method"
        assert _TOKEN not in str(refused) and _TOKEN not in repr(refused.data)

        (host,) = await mob.hosts()
        assert isinstance(host, MobHostStatus)
        assert host.bind_phase == "requested" and not host.bound
        # Nothing was committed for the host, and nothing observed of it.
        assert host.endpoint is None
        assert host.authority_epoch is None
        assert host.capabilities is None
        assert host.materialized_member_count == 0
        assert await _the_agents_binding(runtime) == before

        revoked = await mob.revoke_host(host.host_id)
        assert revoked == MobRevokeHostResult(host_id=host.host_id, released_members=())
        assert await mob.hosts() == []
        assert await _the_agents_binding(runtime) == before

    # The gateway has stopped: nothing it stored holds the token.
    assert _files_holding(tmp_path / "state", _TOKEN) == []


async def test_a_mob_this_gateway_does_not_serve_is_refused_before_any_bind(tmp_path):
    """The calls reach the mob the handle names and no other: a handle for a
    mob the gateway does not serve is refused typed, and the launch's own
    mob is bound to nothing."""
    async with gateway(tmp_path) as runtime:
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
        }
        environment.update(
            HOME=str(self.home),
            XDG_CONFIG_HOME=str(self.home / "config"),
            XDG_STATE_HOME=str(self.home / "xdg-state"),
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
async def test_a_member_host_is_bound_listed_and_revoked_on_the_running_mob(tmp_path):
    with member_host(tmp_path / "member-host") as host:
        descriptor = await host.descriptor()
        # The host wrote its descriptor for its owner alone.
        assert stat.S_IMODE(host.descriptor_path.stat().st_mode) == 0o600
        token = descriptor["bootstrap_token"]

        async with gateway(tmp_path) as runtime:
            mob = runtime.mob_handle()
            before = await _the_agents_binding(runtime)
            assert await mob.hosts() == []

            bound = await mob.bind_host(descriptor)
            assert isinstance(bound, MobBindHostResult)
            assert bound.host_id
            assert bound.capabilities.protocol_min <= bound.capabilities.protocol_max
            assert bound.capabilities.engine_version
            assert token not in repr(bound)

            (listed,) = await mob.hosts()
            assert listed.host_id == bound.host_id
            assert listed.bind_phase == "bound" and listed.bound
            assert listed.endpoint == descriptor["address"]
            assert listed.authority_epoch == bound.authority_epoch
            assert listed.capabilities == bound.capabilities
            assert listed.materialized_member_count == 0
            # The mob was not recreated and its agent holds the same session.
            assert await _the_agents_binding(runtime) == before

            # The bind consumed the host's token: the host wrote a new one.
            assert (await host.descriptor(other_than=token))["bootstrap_token"] != token

            revoked = await mob.revoke_host(bound.host_id)
            assert revoked == MobRevokeHostResult(host_id=bound.host_id, released_members=())
            assert await mob.hosts() == []
            assert await _the_agents_binding(runtime) == before

        # The gateway has stopped: nothing it stored holds the token it was
        # given for the bind.
        assert _files_holding(tmp_path / "state", token) == []


@needs_a_member_host
async def test_a_revoked_host_binds_again_with_its_current_descriptor(tmp_path):
    """A revoke ends the binding and nothing else: the same host, with the
    descriptor it holds now, is bound to the same running mob again."""
    with member_host(tmp_path / "member-host") as host:
        first_descriptor = await host.descriptor()
        async with gateway(tmp_path) as runtime:
            mob = runtime.mob_handle()
            before = await _the_agents_binding(runtime)

            first = await mob.bind_host(first_descriptor)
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
            assert await _the_agents_binding(runtime) == before
