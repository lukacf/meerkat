"""A run of this suite that is given its gateway leaves nothing under the
caller's homes.

``conftest.py`` gives the process of a run homes of its own before a test
module is imported (``run_homes``). Every gateway a row starts takes them,
and keeps its sessions' comms key pairs under them: before, a run left the
key pairs of its gateways under the caller's home. With no gateway named,
the lookup of a built one still asks the Cargo wrappers under the caller's
homes, and the repository's wrapper makes its lane directory there
(``gateway_lookup``).

- Three rows without a gateway: the process's homes are the run's own; the
  lookup of a built gateway still reads the caller's homes, and a home a row
  set itself; leaving puts the caller's values back and removes the run's
  homes.
- Two rows against a real gateway. One starts a gateway as most files of the
  suite do, with the SDK's own transport and no environment of its own, and
  finds the agent's key pair under the run's homes. The other runs that row
  as a run of its own, started under homes it made for it, and finds those
  homes empty afterwards: they stand for a caller's.

Run:
    META_GATEWAY_BIN=<path to an rpc_gateway> PYTHONPATH=sdk/python \
        python3 -m pytest sdk/python/tests/test_run_homes.py -q
"""
from __future__ import annotations

import json
import os
import subprocess
import sys
from pathlib import Path

import pytest

from meerkat_meta.identity_first_models import DispatchInput

from . import gateway_lookup, run_homes
from .test_connector_key_pair_real_gateway import _IDENTITY, _gateway, _running
from .test_wire_cross_mob_real_gateways import _GATEWAY_BIN, _NO_GATEWAY, _FakeModel

_SDK = Path(__file__).resolve().parents[1]

_needs_a_gateway = pytest.mark.skipif(
    not (_GATEWAY_BIN and os.path.isfile(_GATEWAY_BIN)),
    reason=_NO_GATEWAY,
)


def test_the_process_of_a_run_has_homes_of_its_own():
    root = run_homes.root()
    assert root is not None and root.is_dir()
    started = run_homes.as_started(os.environ)
    for name in run_homes.HOMES:
        own = Path(os.environ[name])
        assert own.is_dir() and own.parent == root, name
        assert started.get(name) != os.environ[name], name


def test_the_lookup_of_a_built_gateway_reads_the_callers_homes_and_a_rows_own(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
):
    # A home this row sets itself, as the rows of the lookup do.
    own_cache = str(tmp_path / "cache")
    monkeypatch.setenv("XDG_CACHE_HOME", own_cache)
    monkeypatch.delenv(gateway_lookup.VARIABLE, raising=False)
    asked: list[dict[str, str]] = []

    def no_root(wrapper, directory, environ) -> str:
        del wrapper, directory
        asked.append(dict(environ))
        return ""

    monkeypatch.setattr(gateway_lookup, "_target_root", no_root)
    assert not gateway_lookup.find_gateway().found
    assert asked, "the lookup asked no wrapper"
    root = run_homes.root()
    for environ in asked:
        assert environ["XDG_CACHE_HOME"] == own_cache
        for name in run_homes.HOMES:
            if name in environ:
                assert root not in Path(environ[name]).parents, name


def test_leaving_puts_the_callers_values_back_and_removes_the_homes():
    # A process of its own: this one's homes stay as they are for its rows.
    program = (
        "import json, os\n"
        "from tests import run_homes\n"
        "before = dict(os.environ)\n"
        "run_homes.enter()\n"
        "root = run_homes.root()\n"
        "inside = [os.environ[name] for name in run_homes.HOMES]\n"
        "run_homes.enter()\n"
        "same = root == run_homes.root()\n"
        "run_homes.leave()\n"
        "print(json.dumps({\n"
        "    'own homes inside': all(os.path.dirname(home) == str(root) for home in inside),\n"
        "    'a second enter changes nothing': same,\n"
        "    'the same environment afterwards': dict(os.environ) == before,\n"
        "    'the homes are removed': not root.exists() and run_homes.root() is None,\n"
        "}))\n"
    )
    run = subprocess.run(
        [sys.executable, "-c", program], cwd=_SDK, capture_output=True, text=True, check=False,
    )
    assert run.returncode == 0, run.stderr
    said = json.loads(run.stdout)
    assert said and all(said.values()), said


def _key_pairs() -> set[Path]:
    """The key pair directories under those homes of this process that are
    the run's own. A home that is not the run's is not read: a caller's can
    hold millions of them."""
    root = run_homes.root()
    own = {
        name: os.environ[name]
        for name in run_homes.HOMES
        if root is not None and root in Path(os.environ.get(name, "")).parents
    }
    return {
        entry
        for place in run_homes.key_pair_roots(own)
        if place.is_dir()
        for entry in place.iterdir()
        if entry.is_dir()
    }


_ROW = "test_a_gateway_started_as_most_files_start_it_keeps_its_key_pair_under_the_runs_homes"


@_needs_a_gateway
@pytest.mark.asyncio
@pytest.mark.timeout(120)
async def test_a_gateway_started_as_most_files_start_it_keeps_its_key_pair_under_the_runs_homes(tmp_path):
    before = _key_pairs()
    fake = _FakeModel()
    # The SDK's own transport and no environment of the row's: the gateway
    # takes this process's.
    async with _running(fake, lambda: _gateway(tmp_path, fake.base_url)) as runtime:
        admitted = await runtime.dispatch(
            _IDENTITY, DispatchInput.connector("an input for the agent"), track_turn=True
        )
        assert admitted.turn_ticket, admitted.turn_unavailable
    assert run_homes.root() is not None, "this process has the caller's homes, not homes of the run's own"
    assert _key_pairs() - before, "the gateway kept no key pair under the run's homes"


@_needs_a_gateway
@pytest.mark.timeout(300)
def test_a_run_started_under_other_homes_leaves_them_empty(tmp_path: Path):
    # The homes a caller would have. The run below is started under them as
    # this run was started under its caller's, and gives itself its own.
    callers = tmp_path / "callers"
    environment = dict(os.environ)
    for name in run_homes.HOMES:
        home = callers / name.lower()
        home.mkdir(parents=True)
        environment[name] = str(home)
    # The gateway this run resolved, by name: a lookup under those homes
    # would ask the Cargo wrappers, and one of them makes its lane there.
    environment[gateway_lookup.VARIABLE] = _GATEWAY_BIN
    run = subprocess.run(
        [sys.executable, "-m", "pytest", f"tests/{Path(__file__).name}::{_ROW}", "-q", "-p", "no:cacheprovider"],
        cwd=_SDK, env=environment, capture_output=True, text=True, check=False, timeout=240,
    )
    left = sorted(
        path.relative_to(callers).as_posix() for path in callers.rglob("*") if path.parent != callers
    )
    assert not left, f"{len(left)} paths were left under the homes the run was started under: {left[:10]}"
    assert run.returncode == 0, run.stdout + run.stderr
    assert "1 passed" in run.stdout.splitlines()[-1], run.stdout
