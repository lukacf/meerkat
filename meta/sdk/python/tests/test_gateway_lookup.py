"""Where a plain run of this suite looks for a built ``rpc_gateway``.

Two Cargo wrappers build this tree, each into a target root of its own:
Meta's (``meta/scripts/repo-cargo``, what ``make -C meta`` runs) and the
repository's (``scripts/repo-cargo`` at the checkout's root). The files whose
rows look for a built gateway resolve it through ``gateway_lookup``, most of
them once, when the file is imported;
``test_wire_cross_mob_real_gateways._resolve_gateway_bin`` is that lookup as
most of those files share it.

These rows run that lookup with both wrappers' cache root under a temporary
home, so each wrapper's lane is an empty place of the row's own: a gateway is
"built" there by writing an executable file where that wrapper's build would
put one. No row starts a gateway.
"""
from __future__ import annotations

import os
import subprocess
import sys
from pathlib import Path

import pytest

from . import gateway_lookup
from . import test_wire_cross_mob_real_gateways as real_gateways

_SDK = Path(__file__).resolve().parents[1]
_META = _SDK.parents[1]
_METAS_WRAPPER = _META / "scripts" / "repo-cargo"
_ROOT_WRAPPER = _META.parent / "scripts" / "repo-cargo"
_BUILD_COMMAND = "./scripts/repo-cargo build -p meerkat-meta --bin rpc_gateway"

# What decides a wrapper's lane besides the home: a developer's or a CI job's
# own values must not move the row's lanes out of its temporary home.
_LANE_VARIABLES = (
    "META_GATEWAY_BIN", "CARGO_TARGET_DIR", "CARGO_HOME", "RUST_LANE_ID",
    "MEERKAT_AGENT_LANE", "CODEX_AGENT_ID", "GITHUB_ACTIONS", "GITHUB_JOB",
    "GITHUB_RUN_ID", "GITHUB_RUN_ATTEMPT",
)


@pytest.fixture
def temporary_home(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> Path:
    """Both wrappers' cache root under a home of the row's own."""
    # The repository's wrapper asks rustup for the pinned toolchain's
    # version: keep rustup reading the toolchains it has, not an empty home.
    rustup_home = os.environ.get("RUSTUP_HOME") or str(Path.home() / ".rustup")
    for name in _LANE_VARIABLES:
        monkeypatch.delenv(name, raising=False)
    home = tmp_path / "home"
    home.mkdir()
    monkeypatch.setenv("HOME", str(home))
    monkeypatch.setenv("XDG_CACHE_HOME", str(tmp_path / "cache"))
    monkeypatch.setenv("RUSTUP_HOME", rustup_home)
    return tmp_path


def _lane_gateway(wrapper: Path) -> Path:
    """Where a build with ``wrapper`` puts the gateway, in the row's home."""
    printed = subprocess.run(
        [str(wrapper), "--print-env"], cwd=wrapper.parents[1],
        check=True, capture_output=True, text=True,
    ).stdout
    targets = [line.split("=", 1)[1] for line in printed.splitlines() if line.startswith("CARGO_TARGET_DIR=")]
    assert len(targets) == 1 and targets[0], printed
    return Path(targets[0]) / "debug" / "rpc_gateway"


def _built(path: Path) -> Path:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
    path.chmod(0o755)
    return path


def test_the_two_wrappers_build_into_lanes_of_their_own(temporary_home: Path) -> None:
    metas, roots = _lane_gateway(_METAS_WRAPPER), _lane_gateway(_ROOT_WRAPPER)
    assert metas != roots
    for lane in (metas, roots):
        assert temporary_home in lane.parents, lane


def test_a_gateway_built_with_metas_wrapper_is_found(temporary_home: Path) -> None:
    gateway = _built(_lane_gateway(_METAS_WRAPPER))
    assert real_gateways._resolve_gateway_bin() == str(gateway)


def test_a_gateway_built_with_the_root_wrapper_is_found(temporary_home: Path) -> None:
    gateway = _built(_lane_gateway(_ROOT_WRAPPER))
    assert real_gateways._resolve_gateway_bin() == str(gateway)


def test_metas_lane_is_looked_at_before_the_root_wrappers(temporary_home: Path) -> None:
    metas = _built(_lane_gateway(_METAS_WRAPPER))
    _built(_lane_gateway(_ROOT_WRAPPER))
    assert real_gateways._resolve_gateway_bin() == str(metas)


def test_the_variable_wins_over_both_lanes(temporary_home: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    _built(_lane_gateway(_METAS_WRAPPER))
    _built(_lane_gateway(_ROOT_WRAPPER))
    named = _built(temporary_home / "named" / "rpc_gateway")
    monkeypatch.setenv("META_GATEWAY_BIN", str(named))
    assert real_gateways._resolve_gateway_bin() == os.path.realpath(named)


def test_a_named_path_that_is_wrong_is_not_replaced_by_a_built_gateway(
    temporary_home: Path, monkeypatch: pytest.MonkeyPatch,
) -> None:
    _built(_lane_gateway(_METAS_WRAPPER))
    _built(_lane_gateway(_ROOT_WRAPPER))
    absent = temporary_home / "named" / "absent"
    monkeypatch.setenv("META_GATEWAY_BIN", str(absent))
    assert real_gateways._resolve_gateway_bin() == os.path.realpath(absent)


def test_a_run_that_finds_no_gateway_says_where_it_looked_and_how_to_build_one(temporary_home: Path) -> None:
    lanes = [_lane_gateway(_METAS_WRAPPER), _lane_gateway(_ROOT_WRAPPER)]
    # A run of its own: the rows resolve their gateway when their file is
    # imported, and this process imported it with the caller's home.
    run = subprocess.run(
        [sys.executable, "-m", "pytest", "tests/test_wire_cross_mob_real_gateways.py",
         "-q", "-rs", "-p", "no:cacheprovider"],
        cwd=_SDK, capture_output=True, text=True, check=False,
    )
    assert run.returncode == 0, run.stdout + run.stderr
    skipped = [line for line in run.stdout.splitlines() if line.startswith("SKIPPED")]
    assert skipped, run.stdout
    for line in skipped:
        for lane in lanes:
            assert str(lane) in line, line
        assert _BUILD_COMMAND in line, line


def test_a_quiet_run_says_in_its_summary_where_it_looked(temporary_home: Path) -> None:
    lanes = [_lane_gateway(_METAS_WRAPPER), _lane_gateway(_ROOT_WRAPPER)]
    # Without -rs a skipped row prints no reason: one line of the run's
    # summary does, before pytest's own totals.
    run = subprocess.run(
        [sys.executable, "-m", "pytest", "tests/test_wire_cross_mob_real_gateways.py",
         "-q", "-p", "no:cacheprovider"],
        cwd=_SDK, capture_output=True, text=True, check=False,
    )
    assert run.returncode == 0, run.stdout + run.stderr
    printed = run.stdout.splitlines()
    said = [line for line in printed if line.startswith("rpc_gateway for the rows that look for one: ")]
    assert len(said) == 1, run.stdout
    for lane in lanes:
        assert str(lane) in said[0], said[0]
    assert _BUILD_COMMAND in said[0], said[0]
    totals = [number for number, line in enumerate(printed) if " skipped in " in line]
    assert totals and printed.index(said[0]) < totals[-1], run.stdout


def test_the_line_names_the_gateway_and_the_wrapper_that_built_it(temporary_home: Path) -> None:
    built = _built(_lane_gateway(_ROOT_WRAPPER))
    assert gateway_lookup.find_gateway().report_line() == (
        f"rpc_gateway for the rows that look for one: {built} (built with the repository's wrapper)"
    )


def test_some_files_take_a_named_path_as_written_and_an_empty_variable_as_unset(
    temporary_home: Path, monkeypatch: pytest.MonkeyPatch,
) -> None:
    built = _built(_lane_gateway(_ROOT_WRAPPER))
    monkeypatch.setenv("META_GATEWAY_BIN", "  ")
    assert gateway_lookup.find_gateway_as_written().path == str(built)
    monkeypatch.setenv("META_GATEWAY_BIN", "elsewhere/rpc_gateway")
    named = gateway_lookup.find_gateway_as_written()
    assert (named.path, named.found) == ("elsewhere/rpc_gateway", False)
    assert named.missing_reason() == "META_GATEWAY_BIN names no rpc_gateway file: elsewhere/rpc_gateway"


def _unrunnable(path: Path) -> Path:
    """A file where a build would put the gateway, without leave to run it."""
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text("not a program\n", encoding="utf-8")
    path.chmod(0o644)
    return path


def test_a_file_that_cannot_be_run_does_not_hide_the_other_lanes_gateway(temporary_home: Path) -> None:
    unrunnable = _unrunnable(_lane_gateway(_METAS_WRAPPER))
    gateway = _built(_lane_gateway(_ROOT_WRAPPER))
    found = gateway_lookup.find_gateway()
    assert (found.path, found.source) == (str(gateway), "the repository's wrapper")
    assert [path for _, path in found.looked_at] == [str(unrunnable), str(gateway)]
    assert found.report_line() == (
        f"rpc_gateway for the rows that look for one: {gateway} (built with the repository's wrapper)"
    )


def test_a_lane_whose_only_file_cannot_be_run_holds_no_gateway(temporary_home: Path) -> None:
    unrunnable = _unrunnable(_lane_gateway(_METAS_WRAPPER))
    absent = _lane_gateway(_ROOT_WRAPPER)
    nothing = gateway_lookup.find_gateway()
    assert (nothing.path, nothing.found) == ("", False)
    reason = nothing.missing_reason()
    assert f"there is no executable file at {unrunnable} (Meta's wrapper) or {absent} (the repository's wrapper)" in reason
    assert nothing.report_line() == f"rpc_gateway for the rows that look for one: none. {reason}"


def test_with_cargo_target_dir_set_the_line_names_the_variable_and_no_wrapper(
    temporary_home: Path, monkeypatch: pytest.MonkeyPatch,
) -> None:
    # Both wrappers build into CARGO_TARGET_DIR when it is set, so a gateway
    # found there says nothing about which of them built it.
    shared = temporary_home / "shared-target"
    monkeypatch.setenv("CARGO_TARGET_DIR", str(shared))
    place = shared / "debug" / "rpc_gateway"
    nothing = gateway_lookup.find_gateway()
    assert nothing.looked_at == (("CARGO_TARGET_DIR", str(place)),)
    assert f"there is no executable file at {place} (CARGO_TARGET_DIR)." in nothing.missing_reason()
    built = _built(place)
    assert gateway_lookup.find_gateway().report_line() == (
        f"rpc_gateway for the rows that look for one: {built} (under CARGO_TARGET_DIR)"
    )


def test_two_more_files_start_a_built_gateway(temporary_home: Path) -> None:
    # These two files took a gateway from the variable alone. With a built
    # one in a lane their rows start it: here it is a file that exits at
    # once, so the rows fail, and none of them is skipped.
    _built(_lane_gateway(_ROOT_WRAPPER))
    run = subprocess.run(
        [sys.executable, "-m", "pytest", "tests/test_init_protocol_real_gateway.py",
         "tests/test_customizer_tools_real_gateway.py", "-q", "-rs", "-p", "no:cacheprovider"],
        cwd=_SDK, capture_output=True, text=True, check=False,
    )
    assert run.returncode == 1, run.stdout + run.stderr
    assert not [line for line in run.stdout.splitlines() if line.startswith("SKIPPED")], run.stdout
    assert "4 failed" in run.stdout.splitlines()[-1], run.stdout
