"""Check the downloaded Forge launcher with inert files, before starting any native process."""

import hashlib
import importlib.util
import json
import os
from pathlib import Path
import platform
import subprocess
import sys
import tarfile
from types import SimpleNamespace

import pytest

from launchkit.guide_sdk import SELECTED_VERSION


SOURCE = Path(__file__).resolve().parents[1] / "release/colony"
TARGETS = {
    ("linux", "x86_64"): "linux-x86_64",
    ("linux", "aarch64"): "linux-arm64",
    ("darwin", "arm64"): "macos-arm64",
    ("darwin", "x86_64"): "macos-x86_64",
}
EXECUTABLES = ("meta-forge", "bin/rpc_gateway", "bin/meerkat-colony", "bin/meerkat-connect")
DATA = ("launch.py", "launchkit/__init__.py", "python/meerkat_meta/__init__.py",
        "web/freeform-animation.mjs", "web/dist/index.html", "web/dist/app.js", "web/dist/app.css",
        "pyproject.toml")


@pytest.mark.parametrize("fail_at", ["archive", "index", "checksums", "digest", "none"])
def test_download_instructions_stop_before_unpacking_on_verification_failure(tmp_path, fail_at):
    guide = (SOURCE / "README.md").read_text().split("## Verify and unpack", 1)[1]
    commands = guide.split("```sh\n", 1)[1].split("\n```", 1)[0]
    # Exercise the actual shell block without a GitHub account or network.
    base = "meerkat-connect-forge-1.2.3-linux-x86_64"
    archive = tmp_path / f"{base}.tar.gz"
    with tarfile.open(archive, "w:gz") as packed:
        folder = tarfile.TarInfo(base)
        folder.type = tarfile.DIRTYPE
        folder.mode = 0o700
        packed.addfile(folder)
    index = tmp_path / f"{base}-index.json"
    index.write_text("{}")
    (tmp_path / f"{base}.tar.gz.sha256").write_text("".join(
        f"{hashlib.sha256(file.read_bytes()).hexdigest()}  {file.name}\n" for file in (archive, index)))
    if fail_at == "digest":
        index.write_text("changed")
    gh = tmp_path / "gh"
    gh.write_text("""#!/bin/sh
case "$3" in
    *.tar.gz) test "$FAIL_AT" != archive ;;
    *-index.json) test "$FAIL_AT" != index ;;
    *.sha256) test "$FAIL_AT" != checksums ;;
    *) exit 1 ;;
esac
""")
    gh.chmod(0o700)
    result = subprocess.run(
        ["/bin/sh", "-c", commands], cwd=tmp_path, text=True, capture_output=True, timeout=10,
        env={"HOME": str(tmp_path), "PATH": f"{tmp_path}:{os.defpath}", "VERSION": "1.2.3",
             "TARGET": "linux-x86_64", "SOURCE_SHA": "a" * 40, "FAIL_AT": fail_at})
    assert (result.returncode == 0) == (fail_at == "none"), result.stderr
    assert bool(list(tmp_path.glob("meerkat-forge.*"))) == (fail_at == "none")


@pytest.fixture(scope="module")
def launcher():
    spec = importlib.util.spec_from_file_location("colony_download", SOURCE / "launch.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


@pytest.fixture
def builder(monkeypatch):
    # The build script prepends the Forge source directory to sys.path.
    monkeypatch.setattr(sys, "path", sys.path.copy())
    script = SOURCE.parents[2] / "scripts/connect-forge-downloads.py"
    spec = importlib.util.spec_from_file_location("colony_builder", script)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def save_manifest(root, manifest):
    path = root / "manifest.json"
    path.write_text(json.dumps(manifest))
    path.chmod(0o600)


@pytest.fixture
def bundle(tmp_path):
    target = TARGETS.get((sys.platform, platform.machine()))
    if not target:
        pytest.skip("No colony download for this host")
    root = tmp_path.resolve() / "Forge download"
    root.mkdir(mode=0o700)
    manifest = {"schema": 1, "version": SELECTED_VERSION, "commit": "a" * 40,
                "target": target, "files": {}}
    for name in (*EXECUTABLES, *DATA):
        path = root / name
        for parent in reversed(Path(name).parents):
            (root / parent).mkdir(exist_ok=True, mode=0o700)
        data = (SOURCE / name).read_bytes() if name in ("meta-forge", "launch.py") else name.encode()
        path.write_bytes(data)
        path.chmod(0o700 if name in EXECUTABLES else 0o600)
        manifest["files"][name] = {"size": len(data), "sha256": hashlib.sha256(data).hexdigest()}
    save_manifest(root, manifest)
    return root, manifest


def test_complete_download_verifies_without_installation(launcher, bundle):
    root, manifest = bundle
    assert launcher.verify_bundle(root) == manifest
    assert {str(p.relative_to(root)) for p in root.rglob("*") if p.is_file()} == {
        *manifest["files"], "manifest.json"}


@pytest.mark.parametrize("name", [*EXECUTABLES, *DATA])
def test_required_file_cannot_be_removed_even_from_manifest(launcher, bundle, name):
    root, manifest = bundle
    (root / name).unlink()
    del manifest["files"][name]
    save_manifest(root, manifest)
    with pytest.raises(ValueError):
        launcher.verify_bundle(root)


@pytest.mark.parametrize("name", ["bin/rpc_gateway", "bin/meerkat-colony", "bin/meerkat-connect",
                                  "python/meerkat_meta/__init__.py", "web/dist/app.js"])
def test_equal_size_replacement_fails_verification(launcher, bundle, name):
    root, _ = bundle
    path = root / name
    path.write_bytes(b"x" * path.stat().st_size)
    with pytest.raises(ValueError):
        launcher.verify_bundle(root)


@pytest.mark.parametrize("problem", ["missing", "extra", "link", "hardlink", "directory-link",
                                     "not-executable", "writable-directory", "public-gateway"])
def test_changed_inventory_or_permissions_stop_launch(launcher, bundle, problem):
    root, _ = bundle
    path = root / "bin/rpc_gateway"
    outside = root.parent / "original"
    if problem == "missing":
        path.unlink()
    elif problem == "extra":
        (root / "python/unlisted.py").touch(mode=0o600)
    elif problem == "link":
        path.rename(outside)
        path.symlink_to(outside)
    elif problem == "hardlink":
        outside.hardlink_to(path)
    elif problem == "directory-link":
        path.parent.rename(outside)
        path.parent.symlink_to(outside, target_is_directory=True)
    elif problem == "not-executable":
        path.chmod(0o600)
    elif problem == "writable-directory":
        path.parent.chmod(0o777)
    else:
        path.chmod(0o755)
    with pytest.raises((ValueError, OSError)):
        launcher.verify_bundle(root)


@pytest.mark.parametrize(("field", "value"), [
    ("schema", True), ("schema", 2), ("version", "latest"), ("commit", "a" * 39),
    ("commit", "z" * 40), ("target", "unrecognized"), ("files", []), ("other", 1),
])
def test_invalid_manifest_fields_are_refused(launcher, bundle, field, value):
    root, manifest = bundle
    manifest[field] = value
    save_manifest(root, manifest)
    with pytest.raises(ValueError):
        launcher.verify_bundle(root)


@pytest.mark.parametrize("problem", ["size", "sha256", "missing-field", "duplicate-key", "broken-json"])
def test_bad_file_records_or_ambiguous_manifest_are_refused(launcher, bundle, problem):
    root, manifest = bundle
    record = manifest["files"]["bin/meerkat-connect"]
    if problem == "size":
        record["size"] += 1
    elif problem == "sha256":
        record["sha256"] = "0" * 64
    elif problem == "missing-field":
        del record["size"]
    save_manifest(root, manifest)
    path = root / "manifest.json"
    if problem == "duplicate-key":
        path.write_text('{"schema": 1, ' + path.read_text()[1:])
    elif problem == "broken-json":
        path.write_text("{")
    with pytest.raises(ValueError):
        launcher.verify_bundle(root)


@pytest.mark.parametrize("flags", [
    [], ["serve"], ["doctor"], ["--vers"], ["serve", "--colony", "--version"],
    ["serve", "--colony", "--port", "0"],
    ["serve", "--colony", "--port", "65536"], ["serve", "--colony", "--web-search"],
    ["serve", "--colony", "--exa-search"], ["serve", "--colony", "--prep"],
    ["serve", "--colony", "--find-reads", "model", "--web-search", "--exa-search"],
])
def test_invalid_cli_cannot_select_another_launch_path(launcher, flags):
    with pytest.raises(SystemExit) as exc:
        launcher.arguments(flags)
    assert exc.value.code == 2


def test_prepare_only_selects_colony_and_leaves_provider_inheritance_off(launcher, tmp_path):
    state = tmp_path / "state"
    args = launcher.arguments(["serve", "--colony", "--prepare-only", "--home", str(state)])
    assert args.colony and args.prepare_only and args.home == state
    assert args.port is None and not args.inherit_provider_env
    assert not state.exists()


def test_private_home_is_separate_from_the_download(launcher, bundle):
    root, _ = bundle
    state = root.parent / "state"
    assert launcher.private_home(root, state) == state
    assert state.stat().st_mode & 0o777 == 0o700
    alias = root.parent / "alias"
    alias.symlink_to(state, target_is_directory=True)
    for path in (root, root / "state", root.parent, alias):
        with pytest.raises(ValueError):
            launcher.private_home(root, path)
    assert not (root / "state").exists()
    state.chmod(0o755)
    with pytest.raises(ValueError):
        launcher.private_home(root, state)


def test_application_package_cannot_be_mixed_into_a_colony_download(launcher, bundle):
    root, manifest = bundle
    marker = root / "standalone-manifest.json"
    marker.write_bytes(b"{}")
    marker.chmod(0o600)
    manifest["files"][marker.name] = {"size": 2, "sha256": hashlib.sha256(b"{}").hexdigest()}
    save_manifest(root, manifest)
    with pytest.raises(ValueError):
        launcher.verify_bundle(root)


@pytest.mark.parametrize("name", ["../other", "/absolute", "web/./dist/app.js", "web\\dist\\app.js"])
def test_only_canonical_relative_manifest_paths_are_accepted(launcher, bundle, name):
    root, manifest = bundle
    manifest["files"][name] = manifest["files"]["web/dist/app.js"]
    save_manifest(root, manifest)
    with pytest.raises(ValueError, match="file name"):
        launcher.verify_bundle(root)


@pytest.mark.skipif(sys.version_info[:2] != (3, 12), reason="The download requires Python 3.12")
@pytest.mark.parametrize("problem", [None, "changed-file", "wrong-release", "wrong-sdk"])
def test_download_version_checks_release_without_starting_forge(bundle, problem):
    root, manifest = bundle
    home = root.parent / "unused home"
    sdk = "0.0.0" if problem == "wrong-sdk" else SELECTED_VERSION
    # Include just the Guide version and SDK metadata. The other files are
    # inert, so importing the application or running a native tool would fail.
    for name, data in {
        "launchkit/__init__.py": b"",
        "launchkit/guide_sdk.py": (SOURCE.parents[1] / "launchkit/guide_sdk.py").read_bytes(),
        f"python/meerkat_meta-{sdk}.dist-info/METADATA": f"Name: meerkat-meta\nVersion: {sdk}\n".encode(),
    }.items():
        path = root / name
        path.parent.mkdir(mode=0o700, exist_ok=True)
        path.write_bytes(data)
        path.chmod(0o600)
        manifest["files"][name] = {"size": len(data), "sha256": hashlib.sha256(data).hexdigest()}
    if problem == "wrong-release":
        manifest["version"] = "0.0.0"
    if problem == "changed-file":
        (root / "bin/meerkat-connect").write_bytes(b"changed")
    save_manifest(root, manifest)
    result = subprocess.run(
        [root / "meta-forge", "--version"], cwd=root.parent, stdin=subprocess.DEVNULL,
        capture_output=True, text=True, timeout=10,
        env={"PATH": os.defpath, "PYTHON_BIN": sys.executable, "HOME": str(home)})
    assert not home.exists()
    if problem:
        assert result.returncode != 0 and not result.stdout
        assert ("digest or size" if problem == "changed-file" else "SDK") in result.stderr
    else:
        assert result.returncode == 0, result.stderr
        assert result.stdout == (
            f"Meerkat Connect and Forge {SELECTED_VERSION} ({manifest['target']}, {manifest['commit']})\n")


@pytest.mark.skipif(sys.version_info[:2] != (3, 12), reason="The download requires Python 3.12")
@pytest.mark.parametrize("problem", ["missing-manifest", "missing-gateway"])
def test_shell_entry_refuses_incomplete_download_before_import_or_fallback(bundle, problem):
    root, _ = bundle
    home = root.parent / "state"
    alternate = root.parent / "rpc_gateway"
    if problem == "missing-manifest":
        (root / "manifest.json").rename(root / "standalone-manifest.json")
    else:
        (root / "bin/rpc_gateway").rename(alternate)
    result = subprocess.run(
        [root / "meta-forge", "serve", "--colony", "--prepare-only", "--home", home],
        cwd=root.parent, stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=10,
        env={"PATH": os.defpath, "PYTHON_BIN": sys.executable, "HOME": str(root.parent),
             "MOBKIT_GATEWAY_BIN": str(alternate), "PYTHONPATH": str(SOURCE.parents[1])})
    assert result.returncode != 0 and not result.stdout and not home.exists()
    assert "Traceback" not in result.stderr
    assert ("manifest.json" if problem == "missing-manifest" else "Missing colony files") in result.stderr


@pytest.mark.parametrize(("system", "machine"), [*TARGETS, ("win32", "AMD64"), ("linux", "riscv64")])
def test_builder_and_launcher_require_the_same_native_target(
        launcher, builder, bundle, monkeypatch, system, machine):
    root, manifest = bundle
    host = SimpleNamespace(platform=system, version_info=(3, 12), implementation=SimpleNamespace(name="cpython"))
    for module in (builder, launcher):
        monkeypatch.setattr(module, "sys", host)
        monkeypatch.setattr(module, "platform", SimpleNamespace(machine=lambda: machine))
    expected = TARGETS.get((system, machine))
    if expected:
        assert builder.target() == expected
    else:
        with pytest.raises(ValueError, match="Unsupported colony build platform"):
            builder.target()
    for target in (*TARGETS.values(), "windows-x86_64"):
        manifest["target"] = target
        save_manifest(root, manifest)
        if target == expected:
            assert launcher.verify_bundle(root) == manifest
        else:
            with pytest.raises(ValueError, match="operating system"):
                launcher.verify_bundle(root)


@pytest.mark.parametrize("problem", ["release", "sdk", "empty-model", "invalid-model"])
def test_prepare_refuses_mismatched_release_or_bad_research_before_creating_state(
        launcher, bundle, monkeypatch, problem):
    root, manifest = bundle
    home = root.parent / "state"
    flags = ["serve", "--colony", "--prepare-only", "--home", str(home)]
    if problem == "release":
        manifest["version"] = "0.0.0"
        save_manifest(root, manifest)
    if problem in ("release", "sdk"):
        message = "SDK"
    else:
        flags.append("--find-reads=" if problem == "empty-model" else "--find-reads=two words")
        message = "model ID"
    # Resolve SDK metadata independently of the developer's installed Python packages.
    version = "0.0.0" if problem == "sdk" else SELECTED_VERSION
    dist = root.parent / f"meerkat_meta-{version}.dist-info"
    dist.mkdir()
    (dist / "METADATA").write_text(f"Name: meerkat-meta\nVersion: {version}\n")
    monkeypatch.setattr(launcher, "__file__", str(root / "launch.py"))
    monkeypatch.syspath_prepend(root.parent)
    monkeypatch.setattr(os, "environ", {})
    monkeypatch.setattr(launcher, "private_home", lambda *args: pytest.fail("unexpected state creation"))
    with pytest.raises(ValueError, match=message):
        launcher.run(launcher.arguments(flags))


@pytest.mark.parametrize("option", ["-m", "-c"])
def test_download_workers_resolve_only_bundled_dependencies_and_keep_tree_clean(tmp_path, monkeypatch, option):
    from launchkit import owned_worker

    root = tmp_path / "Forge's download"
    libs = root / "python"
    libs.mkdir(parents=True)
    (libs / "worker_dependency.py").write_text("value = 42\n")
    (tmp_path / "worker_dependency.py").write_text("raise AssertionError('caller library')\n")
    probe = (
        "import sys, worker_dependency; "
        "assert sys.flags.isolated and sys.flags.no_site and sys.dont_write_bytecode; "
        "assert worker_dependency.value == 42; "
        "assert sys.argv[1:] == ['first argument', '--owned-stdin']"
    )
    (root / "worker_probe.py").write_text(probe)
    entry = "worker_probe" if option == "-m" else probe
    monkeypatch.setattr(owned_worker, "_worker_import_roots", ())
    args = (option, entry, "first argument", "--owned-stdin")
    assert owned_worker.worker_command(*args) == [sys.executable, *args]
    owned_worker.select_worker_import_roots(root)
    with pytest.raises(RuntimeError):
        owned_worker.select_worker_import_roots(tmp_path)
    subprocess.run(owned_worker.worker_command(*args), cwd=tmp_path, check=True,
                   env={"PYTHONPATH": str(tmp_path)}, timeout=15)
    assert not list(root.rglob("__pycache__"))


def test_download_checks_guide_selection_before_creating_state(launcher, bundle, monkeypatch):
    root, _ = bundle
    monkeypatch.setattr(launcher, "__file__", str(root / "launch.py"))
    monkeypatch.syspath_prepend(root.parent)
    monkeypatch.setattr(os, "environ", {})
    monkeypatch.setattr(launcher, "private_home", lambda *args: pytest.fail("unexpected state creation"))
    args = launcher.arguments(["serve", "--colony", "--prepare-only", "--guide-host",
                               "relative.toml", "anthropic", "claude-opus-5-5", "global:guide"])
    with pytest.raises(ValueError, match="XDG_CONFIG_HOME"):
        launcher.run(args)


@pytest.mark.parametrize("option", ["--terminal", "--inherit-provider-env", "--find-reads=model"])
def test_shortcut_does_not_retain_terminal_or_shell_permissions(launcher, option):
    with pytest.raises(SystemExit):
        launcher.arguments(["serve", "--colony", "--install-shortcut", option])


@pytest.mark.parametrize("option", ["--terminal", "--find-reads=model"])
def test_prebuilt_terminal_modes_reject_a_missing_tty(launcher, bundle, monkeypatch, option):
    root, _ = bundle
    monkeypatch.setattr(launcher, "__file__", str(root / "launch.py"))
    monkeypatch.setattr(sys, "path", sys.path.copy())
    monkeypatch.setattr(sys, "stdin", None)
    monkeypatch.setattr(os, "environ", {})
    with pytest.raises(ValueError, match="interactive terminal"):
        launcher.run(launcher.arguments(["serve", "--colony", option]))


@pytest.mark.parametrize("action", ["start", "reopen", "prepare", "install"])
def test_prebuilt_browser_launch_uses_verified_runtime_without_tty(launcher, bundle, monkeypatch, action):
    import launchkit
    from launchkit import bootstrap, colony_browser_session, local_team, owned_worker, startup_state
    from launchkit import colony_shortcut

    root, _ = bundle
    home = root.parent / "state"
    monkeypatch.chdir(root.parent)
    monkeypatch.setattr(launcher, "__file__", str(root / "launch.py"))
    monkeypatch.setattr(sys, "path", sys.path.copy())
    monkeypatch.setattr(sys, "stdin", None)
    monkeypatch.setattr(os, "environ", {"OPENAI_API_KEY": "withheld"})
    monkeypatch.setattr(startup_state, "configure_saved_state_root", lambda path: None)
    monkeypatch.setattr(launcher.metadata, "distributions", lambda **kw: [SimpleNamespace(version=SELECTED_VERSION)])
    monkeypatch.setattr(owned_worker, "select_worker_import_roots", lambda path: None)
    monkeypatch.setattr(bootstrap, "SelectedGuideRuntime", lambda **kw: kw)
    monkeypatch.setattr(bootstrap, "configure_selected_guide_runtime", lambda guide: None)
    monkeypatch.setitem(sys.modules, "meerkat_meta", SimpleNamespace(Meta=SimpleNamespace(builder=lambda: None)))
    monkeypatch.setattr(launchkit, "server", SimpleNamespace(STUDIO_ROOT=home, forge_release=lambda: True), raising=False)
    monkeypatch.setattr(launcher.subprocess, "run", lambda *a, **kw: None)
    calls = []

    def reopen(path):
        assert path == home
        calls.append("open")
        return action == "reopen"

    def programs(path, manifest):
        calls.append("check")
        return {name: SimpleNamespace(path=path / "bin" / name)
                for name in ("rpc_gateway", "meerkat-colony", "meerkat-connect")}

    def install(args, command, path):
        assert path == home
        assert command == [sys.executable, "-I", "-B", "-S", str(root / "launch.py"),
                           "serve", "--colony", "--home", str(home)]
        calls.append("install")

    async def serve(pin, config, port, **kw):
        assert pin.path == root / "bin/meerkat-colony" and config is None and port is None
        assert kw["browser_mode"] and "OPENAI_API_KEY" not in kw["colony_env"]
        calls.append("serve")

    monkeypatch.setattr(colony_browser_session, "reopen_colony_browser", reopen)
    monkeypatch.setattr(launcher, "check_programs", programs)
    monkeypatch.setattr(colony_shortcut, "install_shortcut", install)
    monkeypatch.setattr(local_team, "serve", serve)
    options = {"prepare": ["--prepare-only"], "install": ["--install-shortcut"]}.get(action, [])
    launcher.run(launcher.arguments(["serve", "--colony", "--home", str(home), *options]))
    assert calls == {"start": ["open", "check", "serve"], "reopen": ["open"], "prepare": ["check"],
                     "install": ["check", "install"]}[action]


@pytest.mark.parametrize("selection", ["missing", "directory", "not-executable", "relative"])
def test_invalid_interpreter_stops_before_shortcut_installation(bundle, selection):
    root, _ = bundle
    python = root.parent / "private-python"
    if selection == "directory":
        python.mkdir()
    elif selection == "not-executable":
        python.write_text("unused")
        python.chmod(0o600)
    elif selection == "relative":
        python = Path("private-python")
    home = root.parent / "state"
    result = subprocess.run(
        [root / "meta-forge", "serve", "--colony", "--install-shortcut", "--home", home],
        cwd=root.parent, capture_output=True, text=True, timeout=10,
        env={"PYTHON_BIN": str(python), "PATH": os.defpath, "HOME": str(root.parent)})
    assert result.returncode != 0 and not home.exists()
    assert "PYTHON_BIN" in result.stderr and "CPython 3.12" in result.stderr
    assert "private-python" not in result.stderr


@pytest.mark.parametrize(("failure", "reason"), [
    (PermissionError("private-path"), "refused"),
    (OSError("private-path"), "could not start"),
    (subprocess.CalledProcessError(1, ["private-path"], stderr=b"private-output"), "status 1"),
    (subprocess.CalledProcessError(-9, ["private-path"]), "signal 9"),
    (subprocess.TimeoutExpired(["private-path"], 30), "timed out"),
])
def test_native_probe_failure_identifies_the_tool_and_stops(launcher, bundle, monkeypatch, failure, reason):
    root, manifest = bundle
    probes = []

    def probe(command, **kwargs):
        probes.append(command[0].name)
        if len(probes) == 1:
            return subprocess.CompletedProcess(command, 0, f"rpc_gateway {SELECTED_VERSION}".encode())
        raise failure

    monkeypatch.setattr(launcher.subprocess, "run", probe)
    with pytest.raises(ValueError, match="meerkat-colony") as error:
        launcher.check_programs(root, manifest)
    assert probes == ["rpc_gateway", "meerkat-colony"]
    assert reason in str(error.value)
    assert "verified" in str(error.value) and "private-" not in str(error.value)


def test_no_arguments_select_the_same_verified_colony_launcher(bundle):
    root, _ = bundle
    probe = root.parent / "interpreter"
    probe.write_text('#!/bin/sh\nprintf "%s\\n" "$@"\n')
    probe.chmod(0o700)
    result = subprocess.run([root / "meta-forge"], stdin=subprocess.DEVNULL, check=True, text=True,
                            capture_output=True, env={"PYTHON_BIN": str(probe), "PATH": os.defpath})
    assert result.stdout.splitlines() == ["-I", "-B", "-S", str(root / "launch.py"), "serve", "--colony"]


@pytest.mark.parametrize("host,machine", list(TARGETS))
@pytest.mark.parametrize("bad_tool", ["meerkat-connect", "meerkat-colony", "rpc_gateway", None])
def test_smoke_checks_arch_before_launch(builder, tmp_path, monkeypatch, host, machine, bad_tool):
    # Use real tar extraction but intercept every external process, including
    # macOS lipo and codesign. No fixture is executable.
    python = SimpleNamespace(platform=host, version_info=(3, 12), implementation=SimpleNamespace(name="cpython"),
                             executable=sys.executable)
    monkeypatch.setattr(builder, "sys", python)
    monkeypatch.setattr(builder, "platform", SimpleNamespace(machine=lambda: machine))
    prefix = "fixture"
    root = tmp_path / prefix
    (root / "bin").mkdir(parents=True)
    tools = set(builder.source_colony.TARGETS)
    for name in tools:
        cpu = 62 if machine == "x86_64" else 183
        if name == bad_tool:
            cpu = 183 if cpu == 62 else 62
        header = b"\x7fELF\x02\x01\x01" + bytes(9) + b"\x03\x00" + cpu.to_bytes(2, "little") + bytes(44)
        (root / "bin" / name).write_bytes(header if host == "linux" else b"Mac fixture")
    archive = tmp_path / "tools.tar.gz"
    with tarfile.open(archive, "w:gz") as tar:
        tar.add(root, arcname=prefix)
    inspected, signed = set(), set()

    class LaunchReached(Exception):
        pass

    def intercept(cmd, **kwargs):
        assert kwargs["check"]
        if cmd[0] == "/usr/bin/lipo":
            name = Path(cmd[1]).name
            assert cmd[2:] == ["-verify_arch", machine]
            inspected.add(name)
            if name == bad_tool:
                raise subprocess.CalledProcessError(1, cmd)
        elif cmd[0] == "/usr/bin/codesign":
            assert "--verify" in cmd
            signed.add(Path(cmd[-1]).name)
        else:
            assert Path(cmd[0]).name == "meta-forge"
            raise LaunchReached

    monkeypatch.setattr(builder.subprocess, "run", intercept)
    if bad_tool:
        with pytest.raises(ValueError if host == "linux" else subprocess.CalledProcessError):
            builder.smoke(archive, tmp_path / "check", prefix)
    else:
        with pytest.raises(LaunchReached):
            builder.smoke(archive, tmp_path / "check", prefix)
        assert inspected == signed == (tools if host == "darwin" else set())


@pytest.mark.parametrize("wrong", ["connect", "forge", "dependency", None])
def test_download_version_matches_products(builder, tmp_path, monkeypatch, wrong):
    monkeypatch.setattr(builder, "ROOT", tmp_path)
    monkeypatch.setattr(builder, "SDK", tmp_path / "sdk")
    monkeypatch.setattr(builder, "FORGE", tmp_path / "forge")
    monkeypatch.setattr(builder.guide_sdk, "SELECTED_VERSION", "1.2.3")
    def selected(key):
        return "1.2.2" if key == wrong else "1.2.3"

    for path, body in {
        "Cargo.toml": '[workspace.package]\nversion = "1.2.3"',
        "sdk/pyproject.toml": '[project]\nversion = "1.2.3"',
        "connect/crates/meerkat-connect/Cargo.toml": f'[package]\nversion = "{selected("connect")}"',
        "forge/pyproject.toml": (f'[project]\nversion = "{selected("forge")}"\n'
                                 f'dependencies = ["meerkat-meta=={selected("dependency")}"]'),
    }.items():
        (tmp_path / path).parent.mkdir(parents=True, exist_ok=True)
        (tmp_path / path).write_text(body)
    if wrong:
        with pytest.raises(ValueError, match="share one version"):
            builder.version()
    else:
        assert builder.version() == "1.2.3"


@pytest.mark.parametrize("missing", ["browser-models", "browser-plan", "browser-host", "browser-control", "agent", None])
def test_staging_requires_the_native_browser_commands_before_packaging(builder, tmp_path, monkeypatch, missing):
    bundle = tmp_path / "download"
    binaries = {}
    for name in builder.source_colony.TARGETS:
        source = tmp_path / name
        source.write_bytes(b"inert")
        binaries[name] = source
    monkeypatch.setenv("OPENAI_API_KEY", "unused")
    seen = []

    monkeypatch.setattr(builder, "version", lambda: "1.2.3")

    def probe(command, **options):
        if command == [bundle / "bin/meerkat-connect", "--version"]:
            assert options["check"] and options["timeout"] == 30 and "OPENAI_API_KEY" not in options["env"]
            seen.append("version")
            return subprocess.CompletedProcess(command, 0, b"meerkat-connect 1.2.3\n")
        tool, action, flag = command
        assert tool == bundle / "bin" / ("meerkat-connect" if action == "agent" else "meerkat-colony")
        assert tool.read_bytes() == b"inert"
        assert flag == "--help" and options["check"] and options["timeout"] == 30
        assert options["stdin"] == subprocess.DEVNULL and "OPENAI_API_KEY" not in options["env"]
        seen.append(action)
        if action == missing:
            raise subprocess.CalledProcessError(2, command, stderr=b"private diagnostic")

    class ToolsReady(Exception):
        pass

    def next_stage(*args):
        raise ToolsReady

    monkeypatch.setattr(builder.subprocess, "run", probe)
    monkeypatch.setattr(builder, "tracked", next_stage)
    commands = ["version", "browser-models", "browser-plan", "browser-host", "browser-control", "agent"]
    if missing is None:
        with pytest.raises(ToolsReady):
            builder.stage(tmp_path, bundle, binaries, {"target": "linux-x86_64"})
        assert seen == commands
    else:
        with pytest.raises(ValueError, match=missing) as error:
            builder.stage(tmp_path, bundle, binaries, {"target": "linux-x86_64"})
        assert "private diagnostic" not in str(error.value)
        assert seen == commands[:commands.index(missing) + 1]


@pytest.mark.parametrize("target, signing_fails", [
    *((target, False) for target in TARGETS.values()),
    ("macos-arm64", True),
    ("macos-x86_64", True),
])
def test_stage_hashes_the_final_native_copies(builder, tmp_path, monkeypatch, target, signing_fails):
    # Stand in for the web and wheel builds. Exercise real copies and hashes.
    dist = tmp_path / "web/dist"
    (dist / "assets").mkdir(parents=True)
    for asset in ("index.html", "app.js", "app.css", "assets/meerkat-transparent.png"):
        (dist / asset).write_bytes(b"asset")
    monkeypatch.setattr(builder, "FORGE", tmp_path)
    monkeypatch.setattr(builder, "tracked", lambda *args: None)
    monkeypatch.setattr(builder, "dependencies", lambda *args: None)
    bundle = tmp_path / "bundle"
    binaries = {name: tmp_path / name for name in builder.source_colony.TARGETS}
    for path in binaries.values():
        path.write_bytes(b"original")
    signed = []

    # Browser command probes have their own staging tests above.
    monkeypatch.setattr(builder, "check_browser_commands", lambda root: None)

    def sign(cmd, *, check, timeout):
        tool = cmd[-1]
        assert cmd[:-1] == ["/usr/bin/codesign", "--force", "--sign", "-"]
        assert check and timeout > 0 and tool.parent == bundle / "bin"
        if signing_fails:
            raise subprocess.CalledProcessError(1, cmd)
        signed.append(tool.name)
        tool.write_bytes(b"signed")

    monkeypatch.setattr(builder.subprocess, "run", sign)
    if signing_fails:
        with pytest.raises(subprocess.CalledProcessError):
            builder.stage(tmp_path, bundle, binaries, {"target": target, "version": "1"})
        assert not (bundle / "manifest.json").exists()
        return
    builder.stage(tmp_path, bundle, binaries, {"target": target, "version": "1"})
    files = json.loads((bundle / "manifest.json").read_text())["files"]
    mac = target in ("macos-arm64", "macos-x86_64")
    assert sorted(signed) == (sorted(binaries) if mac else [])
    expected = b"signed" if mac else b"original"
    for name, path in binaries.items():
        assert path.read_bytes() == b"original"
        assert files[f"bin/{name}"] == {"sha256": hashlib.sha256(expected).hexdigest(), "size": len(expected)}
