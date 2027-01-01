"""Portable package controls. Native execution belongs to the Windows build job."""
import hashlib
from importlib import util
import json
from pathlib import Path
import subprocess
import sys
import tarfile

import pytest


@pytest.fixture
def native(monkeypatch):
    monkeypatch.setattr(sys, "path", sys.path.copy())
    path = Path(__file__).resolve().parents[2] / "scripts/forge-windows-native.py"
    spec = util.spec_from_file_location("windows_package", path)
    module = util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


SHA = "12" * 20
IDENTITY = {"target": "windows-x86_64", "commit": SHA, "schema": 1, "version": "1.2.3"}
PREFIX = "meerkat-connect-forge-1.2.3-windows-x86_64"


@pytest.mark.parametrize("error", ["sha", "tool", "worker", "prepare", "checkout", "archive", None])
def test_emit_only_after_reopening_checked_archive(tmp_path, native, monkeypatch, error):
    producer = native.producer
    bash = tmp_path / "Git" / "bash.exe"
    bash.parent.mkdir()
    bash.touch()
    output = tmp_path / "downloads"
    monkeypatch.setenv("RUNNER_TEMP", str(tmp_path))
    monkeypatch.setenv("OPENAI_API_KEY", "test")
    monkeypatch.setenv("PIP_INDEX_URL", "test")
    monkeypatch.setattr(native.platform, "machine", lambda: "AMD64")
    revisions = iter(["bad" if error == "sha" else SHA, "changed" if error == "checkout" else SHA])
    monkeypatch.setattr(producer, "revision", lambda: next(revisions))
    steps = []

    def build(selected, commit):
        assert selected == bash and commit == SHA
        steps.append("native")
        return {"version": "1.2.3", "commit": SHA, "observed_sha256": {"example": "unused"}}

    def stage(work, bundle, built, identity, env):
        assert identity == IDENTITY and built["commit"] == SHA
        assert bundle == work / PREFIX
        assert "OPENAI_API_KEY" not in env and "PIP_INDEX_URL" not in env
        installer = bundle / native.INSTALLER
        native.imports.load("unpack-forge-windows").standalone(installer)
        archive = work / (PREFIX + ".tar.gz")
        producer.pack(bundle, archive)
        steps.append("pack")
        return archive, ("0" * 64 if error == "tool" else producer.sha256(installer))

    def directory(path, **kwargs):
        from contextlib import nullcontext
        assert kwargs == {"create": True, "exclusive": True}
        path.mkdir()
        return nullcontext()

    def run(command, *, cwd, env, check, **kwargs):
        assert check and "OPENAI_API_KEY" not in env
        if command[0] == bash:
            assert cwd == producer.FORGE / "web"
            steps.append(command[-1])
            return
        assert command[:4] == [sys.executable, "-I", "-B", "-S"]
        assert kwargs["stdin"] == subprocess.DEVNULL
        program, *args = command[4:]
        root = cwd / "installed" / PREFIX
        if program.name == native.INSTALLER:
            assert program == cwd / native.INSTALLER
            archive = cwd / (PREFIX + ".tar.gz")
            assert args == [archive, "--destination", root.parent, "--sha256", producer.sha256(archive)]
            with tarfile.open(archive) as packed:
                assert packed.extractfile(PREFIX + "/" + program.name).read() == program.read_bytes()
            steps.append("unpack")
        elif program.name == "check-windows-worker-imports.py":
            assert args == [root]
            steps.append("worker")
        elif args == ["--version"]:
            assert program == root / "launch.py"
            steps.append("version")
            return subprocess.CompletedProcess(command, 0,
                f"Meerkat Connect and Forge 1.2.3 (windows-x86_64, {SHA})\r\n".encode())
        else:
            assert program == root / "launch.py"
            assert args == ["serve", "--colony", "--prepare-only", "--home", cwd / "state"]
            steps.append("prepare")
            if error == "archive":
                (cwd / (PREFIX + ".tar.gz")).write_bytes(b"changed")
        if steps[-1] == error:
            raise subprocess.CalledProcessError(1, command)
        return subprocess.CompletedProcess(command, 0, b"")

    monkeypatch.setattr(native, "build", build)
    monkeypatch.setattr(native, "stage_candidate", stage)
    monkeypatch.setattr(native.tools.storage, "hold_private_directory", directory)
    monkeypatch.setattr(native.subprocess, "run", run)
    if error:
        with pytest.raises((ValueError, subprocess.CalledProcessError)):
            native.package(bash, SHA, output)
        assert not output.exists()
        if error == "sha":
            assert not steps
        if error == "tool":
            assert steps[-1] == "pack"
        return
    native.package(bash, SHA, output)
    assert steps == ["--silent", "build", "native", "pack", "unpack", "version", "worker", "prepare"]
    archive = output / (PREFIX + ".tar.gz")
    index = output / (PREFIX + "-index.json")
    sums = output / (archive.name + ".sha256")
    assert set(output.iterdir()) == {archive, index, sums}
    assert json.loads(index.read_bytes()) == {**IDENTITY, "archive": archive.name, "python": "3.12",
                                             "size": archive.stat().st_size, "sha256": producer.sha256(archive)}
    assert sums.read_bytes() == b"".join(
        f"{hashlib.sha256(f.read_bytes()).hexdigest()}  {f.name}\n".encode() for f in (archive, index))


def test_installed_visual_references_keep_their_hash_on_windows(monkeypatch):
    from launchkit.visualization_review import bundled_review_reference_context
    from launchkit.visualizer import REFERENCE_ROOT

    read = Path.read_text

    def western_locale(self, encoding=None, **kwargs):
        if self.parent == REFERENCE_ROOT:
            encoding = encoding or "cp1252"
        return read(self, encoding=encoding, **kwargs)

    monkeypatch.setattr(Path, "read_text", western_locale)
    assert bundled_review_reference_context()


@pytest.mark.parametrize("changed", [False, True])
def test_pack_holds_and_checks_fresh_executable_bytes(tmp_path, native, monkeypatch, changed):
    from contextlib import contextmanager

    bundle = tmp_path / PREFIX
    bundle.mkdir()
    producer = native.producer
    folder = tmp_path / "release-meta"
    folder.mkdir()
    hashes = {}
    for name in native.source.TARGETS:
        path = folder / (name + ".exe")
        path.write_bytes(name.encode())
        hashes[name] = producer.sha256(path)
    report = dict(directory=str(folder), observed_sha256=hashes, commit=SHA, version="1.2.3")
    steps = []

    def stage(builder, deps, work, dest, env):
        assert builder is producer and work == tmp_path and dest == bundle
        (dest / "launch.py").write_bytes(b"launcher")
        steps.append("dependencies")

    @contextmanager
    def hold(src, pins, *, stage_bin):
        assert src == folder and pins == hashes and stage_bin == bundle / "bin"
        stage_bin.mkdir()
        for path in src.iterdir():
            (stage_bin / path.name).write_bytes(path.read_bytes())
        steps.append("hold")
        try:
            yield
        finally:
            steps.append("release")

    def probe(root):
        assert root == bundle and steps[-1] == "hold"
        steps.append("probe")
        if changed:
            (root / "bin/rpc_gateway.exe").write_bytes(b"other")

    pack = producer.pack

    def pack_held(root, output):
        assert steps[-1] == "probe"
        pack(root, output)
        steps.append("pack")

    monkeypatch.setattr(native.imports, "stage", stage)
    monkeypatch.setattr(producer, "stage_assets", lambda root: steps.append("assets"))
    monkeypatch.setattr(native.tools, "staged", hold)
    monkeypatch.setattr(native, "probe", probe)
    monkeypatch.setattr(producer, "pack", pack_held)
    if changed:
        with pytest.raises(ValueError, match="changed before packaging"):
            native.stage_candidate(tmp_path, bundle, report, IDENTITY, {})
        assert not list(tmp_path.glob("*.tar.gz")) and steps[-1] == "release"
        return
    archive, digest = native.stage_candidate(tmp_path, bundle, report, IDENTITY, {})
    assert steps == ["dependencies", "assets", "hold", "probe", "pack", "release"]
    with tarfile.open(archive) as packed:
        manifest = json.loads(packed.extractfile(PREFIX + "/manifest.json").read())
        files = manifest.pop("files")
        assert manifest == IDENTITY and files[native.INSTALLER]["sha256"] == digest
        assert {key for key in files if key.startswith("bin/")} == {f"bin/{name}.exe" for name in hashes}
