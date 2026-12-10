"""The SDK build selects Cargo's executable without discovering a gateway or launching one."""
from __future__ import annotations

import json
from pathlib import Path
import subprocess
import sys

import pytest


SDK = Path(__file__).resolve().parents[1]
SCRIPT = SDK / "scripts" / "built_gateway.py"
MANIFEST = SDK.parents[1] / "crates" / "meerkat-meta" / "Cargo.toml"


def artifact(binary, *, manifest=MANIFEST, name="rpc_gateway", test=False):
    return {"reason": "compiler-artifact", "manifest_path": str(manifest),
            "target": {"name": name, "kind": ["bin"]}, "profile": {"test": test},
            "executable": str(binary), "fresh": True}


@pytest.fixture
def reported_build(tmp_path):
    # Stand in for the wrapper, not the artifact: paths in the report are data.
    wrapper = tmp_path / "build.py"
    wrapper.write_text(
        "from pathlib import Path\nimport sys\n"
        "assert sys.argv[3:] == ['build', '-p', 'meerkat-meta', '--bin', 'rpc_gateway', "
        "'--locked', '--message-format=json-render-diagnostics']\n"
        "sys.stdout.buffer.write(Path(sys.argv[1]).read_bytes())\n"
        "sys.exit(int(sys.argv[2]))\n", encoding="utf-8",
    )

    def run(rows, status=0):
        messages = tmp_path / "messages.jsonl"
        messages.write_text("".join(json.dumps(row) + "\n" for row in rows), encoding="utf-8")
        return subprocess.run(
            [sys.executable, "-I", str(SCRIPT), sys.executable, "-I", str(wrapper), str(messages), str(status)],
            cwd=tmp_path, capture_output=True, text=True, check=False,
        )

    return run


def executable(path):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.touch(mode=0o700)
    return path


def test_only_the_reported_gateway_of_this_package_is_selected(tmp_path, reported_build):
    stale = executable(tmp_path / "target/debug/rpc_gateway")
    built = executable(tmp_path / "target/explicit target/debug/rpc_gateway")
    result = reported_build([
        artifact(stale, manifest=tmp_path / "other" / "Cargo.toml"),
        artifact(stale, test=True), artifact(stale, name="other"), artifact(built),
        {"reason": "build-finished", "success": True},
    ])
    assert result.returncode == 0, result.stderr
    assert result.stdout.splitlines() == [str(built)]


@pytest.mark.parametrize("case", ["missing", "ambiguous", "absent_file", "relative", "failed_build"])
def test_no_path_is_handed_to_pytest_on_an_incomplete_build(tmp_path, reported_build, case):
    stale = executable(tmp_path / "target/debug/rpc_gateway")
    built = executable(tmp_path / "target/triple/debug/rpc_gateway")
    rows = {
        "missing": [], "ambiguous": [artifact(built), artifact(stale)],
        "absent_file": [artifact(tmp_path / "absent")], "relative": [artifact(stale.relative_to(tmp_path))],
        "failed_build": [artifact(built)],
    }[case]
    result = reported_build(rows, status=1 if case == "failed_build" else 0)
    assert result.returncode != 0
    assert result.stdout == ""
