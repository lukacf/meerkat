"""Windows build selection and command preflight without running a native host."""
from contextlib import contextmanager
from importlib import util
import json
from pathlib import Path
import subprocess
import sys

import pytest


@pytest.fixture
def native(monkeypatch):
    monkeypatch.setattr(sys, "path", sys.path.copy())
    script = Path(__file__).resolve().parents[2] / "scripts/forge-windows-native.py"
    spec = util.spec_from_file_location("native", script)
    module = util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


@pytest.mark.parametrize("bad", [None, "manifest", "suffix", "duplicate", "missing", "test",
                                "split", "debug", "wrong-sha", "changed", "symlink"])
def test_release_build_selects_one_locked_toolset(native, tmp_path, monkeypatch, bad):
    sha = "a" * 40
    heads = iter(["b" * 40 if bad == "wrong-sha" else sha, "c" * 40 if bad == "changed" else sha])
    monkeypatch.setattr(native.producer, "revision", lambda: next(heads))
    monkeypatch.setattr(native.producer, "version", lambda: "1.2.3")
    monkeypatch.setenv("OPENAI_API_KEY", "test")
    folder = tmp_path / "with spaces" / native.TRIPLE / ("debug" if bad == "debug" else "release-meta")
    folder.mkdir(parents=True)
    bash = tmp_path / "bash.exe"
    bash.touch()
    messages = []
    for name, package in native.source.TARGETS.items():
        path = folder / (name + ".exe")
        if name == "meerkat-connect":
            if bad == "missing":
                continue
            if bad == "suffix":
                path = path.with_suffix("")
            if bad == "split":
                path = tmp_path / path.name
        path.write_bytes(name.encode())
        path.chmod(0o700)
        if bad == "symlink" and name == "rpc_gateway":
            path.rename(tmp_path / "original")
            try:
                path.symlink_to(tmp_path / "original")
            except OSError as error:
                if getattr(error, "winerror", None) == 1314:
                    pytest.skip("Windows symlink privilege unavailable")
                raise
        messages.append(dict(reason="compiler-artifact", target=dict(name=name, kind=["bin"]),
                             executable=str(path), profile=dict(test=bad == "test"),
                             manifest_path=str(native.source.ROOT / package / "Cargo.toml")))
    if bad == "duplicate":
        messages.append(messages[0])
    if bad == "manifest":
        messages[0]["manifest_path"] = "other/Cargo.toml"

    def run(command, *, cwd, env, stdout, check):
        assert bad != "wrong-sha" and check and cwd == native.producer.ROOT
        assert command[:4] == [bash, "--noprofile", "--norc", "scripts/repo-cargo"]
        assert "--locked" in command and "--no-default-features" in command
        assert command[-4:] == ["--profile", "release-meta", "--target", "x86_64-pc-windows-msvc"]
        assert "OPENAI_API_KEY" not in env
        for message in messages:
            print(json.dumps(message), file=stdout)

    selected = []
    monkeypatch.setattr(native.subprocess, "run", run)
    monkeypatch.setattr(native.tools, "prepare", lambda directory, hashes: selected.append((directory, hashes)))
    if bad:
        with pytest.raises(ValueError):
            native.build(bash, sha)
        return
    report = native.build(bash, sha)
    assert selected == [(folder, report["observed_sha256"])]
    assert report["commit"] == sha and report["version"] == "1.2.3"
    assert report["observed_sha256"].keys() == native.source.TARGETS.keys()


@pytest.mark.parametrize("missing", [None, "browser-control", "agent", "rpc_gateway", "meerkat-connect"])
def test_windows_commands_only_run_on_held_staged_exes(native, tmp_path, monkeypatch, missing):
    folder = tmp_path / "new scratch"
    pins = {}
    held = []
    checked = []

    @contextmanager
    def private(path, *, create, exclusive):
        assert create and exclusive and path == folder
        yield

    @contextmanager
    def staged(source, digests, *, stage_bin):
        assert digests is pins and stage_bin == folder / "bin" and source == tmp_path
        held.append(stage_bin)
        try:
            yield
        finally:
            held.pop()

    def run(command, *, env, cwd, stdin, timeout, check, **_):
        if command == [folder / "bin/meerkat-connect.exe", "--version"]:
            assert held == [folder / "bin"] and cwd == folder
            assert "OPENAI_API_KEY" not in env and check and timeout == 30 and stdin == subprocess.DEVNULL
            checked.append("meerkat-connect")
            version = b"1.2.2" if missing == "meerkat-connect" else b"1.2.3"
            return subprocess.CompletedProcess(command, 0, b"meerkat-connect " + version + b"\r\n")
        if command[1] == "--version":
            assert held == [folder / "bin"] and command == [folder / "bin/rpc_gateway.exe", "--version"]
            assert "OPENAI_API_KEY" not in env and check and timeout == 30 and stdin == subprocess.DEVNULL
            version = b"1.2.4" if missing == "rpc_gateway" else b"1.2.3"
            checked.append("rpc_gateway")
            return subprocess.CompletedProcess(command, 0,
                b"rpc_gateway " + version + b" (meerkat-meta SDK stdin-RPC gateway)\r\n")
        path, action, flag = command
        assert held == [path.parent] and cwd == folder
        assert path.name == ("meerkat-connect.exe" if action == "agent" else "meerkat-colony.exe")
        assert flag == "--help" and check and stdin == subprocess.DEVNULL and timeout == 30
        assert "OPENAI_API_KEY" not in env
        checked.append(action)
        if missing == action:
            raise subprocess.CalledProcessError(1, command)

    monkeypatch.setenv("OPENAI_API_KEY", "test")
    monkeypatch.setattr(native.producer, "version", lambda: "1.2.3")
    monkeypatch.setattr(native.tools.storage, "hold_private_directory", private)
    monkeypatch.setattr(native.tools, "staged", staged)
    monkeypatch.setattr(native.producer.subprocess, "run", run)
    if missing:
        with pytest.raises(ValueError, match=missing):
            native.rehearse(tmp_path, pins, folder)
    else:
        native.rehearse(tmp_path, pins, folder)
        assert checked == ["rpc_gateway", "meerkat-connect", "browser-models", "browser-plan", "browser-host", "browser-control", "agent"]
    assert not held
