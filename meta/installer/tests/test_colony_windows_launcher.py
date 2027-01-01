"""Offline checks for the installed Windows launcher. No native tool is started."""
from contextlib import contextmanager, ExitStack
import ctypes as c
import hashlib
from importlib import util
import json
import os
from pathlib import Path, PureWindowsPath
import struct
import subprocess
import sys
from types import SimpleNamespace
from unittest.mock import Mock

import pytest

from launchkit import guide_sdk


SOURCE = Path(__file__).resolve().parents[1] / "release/colony/launch.py"
TOOLS = {"bin/rpc_gateway.exe", "bin/meerkat-connect.exe", "bin/meerkat-colony.exe"}
VERSION = guide_sdk.SELECTED_VERSION


@pytest.fixture
def launcher(monkeypatch):
    spec = util.spec_from_file_location("installed_forge", SOURCE)
    module = util.module_from_spec(spec)
    spec.loader.exec_module(module)
    monkeypatch.setattr(module, "sys", SimpleNamespace(
        platform="win32", path=sys.path.copy(), executable=sys.executable, stdin=None, stdout=None, stderr=None))
    monkeypatch.setattr(module, "sysconfig", SimpleNamespace(get_platform=lambda: "win-amd64"))
    monkeypatch.setattr(module, "platform", SimpleNamespace(machine=lambda: "AMD64"))
    return module


@pytest.fixture
def bundle(launcher, tmp_path, monkeypatch):
    root = tmp_path.resolve() / "installed app"
    manifest = dict(schema=1, version=VERSION, target="windows-x86_64", commit="a" * 40, files={})
    files = {"launch.py": SOURCE.read_bytes(), "launchkit/__init__.py": b"",
             "launchkit/guide_sdk.py": Path(guide_sdk.__file__).read_bytes(),
             f"python/meerkat_meta-{VERSION}.dist-info/METADATA": f"Name: meerkat-meta\nVersion: {VERSION}\n".encode()}
    for name in {*TOOLS, *files, "README.md", "pyproject.toml", "python/meerkat_meta/__init__.py",
                 "web/freeform-animation.mjs", "web/dist/index.html", "web/dist/app.js", "web/dist/app.css"}:
        data = files.get(name, name.encode())
        path = root / name
        path.parent.mkdir(exist_ok=True, parents=True)
        path.write_bytes(data)
        manifest["files"][name] = {"size": len(data), "sha256": hashlib.sha256(data).hexdigest()}
    (root / "manifest.json").write_text(json.dumps(manifest))
    monkeypatch.setattr(launcher, "__file__", str(root / "launch.py"))
    held = []

    class Inventory:
        def __init__(self, path, scope):
            assert path == root
            self.scope = scope
            self.pin(root, directory=True)

        def pin(self, path, *, directory=False):
            assert path.is_dir() == directory and not path.is_symlink()
            held.append(path)
            self.scope.callback(held.remove, path)

    monkeypatch.setattr(launcher, "WindowsInventory", Inventory)
    return root, manifest, held


def test_version_holds_the_entire_inventory_without_starting_or_creating_state(launcher, bundle, monkeypatch, capsys):
    root, manifest, held = bundle
    original = launcher.release_version

    def version(path, selected):
        assert path == root and selected == manifest
        assert set(held) == {root, *root.rglob("*")}
        assert launcher.sys.path[-2:] == [str(root), str(root / "python")]
        return original(path, selected)

    monkeypatch.setattr(launcher, "release_version", version)
    monkeypatch.setattr(launcher, "private_home", lambda *_: pytest.fail("unexpected state"))
    monkeypatch.setattr(subprocess, "run", lambda *_a, **_kw: pytest.fail("unexpected process"))
    launcher.run(launcher.arguments(["--version"]))
    assert capsys.readouterr().out == f"Meerkat Connect and Forge {VERSION} (windows-x86_64, {'a' * 40})\n"
    assert not held


@pytest.mark.parametrize("problem", [
    "wrong-target", "other-python", "other-cpu", "missing", "changed", "unlisted", "hardlink", "unlisted-directory",
    *TOOLS, "meta-forge", "bin/meerkat-connect", "bin/other.dll", "x.EXE", "python/init.pth", "lib/CON.py",
    "lib/code.py:data", "lib./module.py", "Python/other.py", "LAUNCH.PY", "STANDALONE-MANIFEST.JSON",
])
def test_reject_before_import_or_state(launcher, bundle, monkeypatch, problem):
    root, manifest, held = bundle
    original = launcher.sys.path.copy()
    if problem == "other-python":
        launcher.sysconfig.get_platform = lambda: "win32"
    elif problem == "other-cpu":
        launcher.platform.machine = lambda: "ARM64"
    elif problem == "wrong-target":
        manifest["target"] = "linux-x86_64"
    elif problem == "missing":
        (root / "launchkit/guide_sdk.py").unlink()
    elif problem == "changed":
        (root / "bin/meerkat-connect.exe").write_bytes(b"changed")
    elif problem == "hardlink":
        (root.parent / "outside").hardlink_to(root / "manifest.json")
    elif problem == "unlisted":
        (root / "python/stray.py").touch()
    elif problem == "unlisted-directory":
        (root / "unlisted").mkdir()
    elif problem in TOOLS:
        (root / problem).unlink()
        del manifest["files"][problem]
    else:
        manifest["files"][problem] = manifest["files"]["launch.py"]
    (root / "manifest.json").write_text(json.dumps(manifest))
    monkeypatch.setattr(launcher, "_launch", lambda *_: pytest.fail("reached bundled imports"))
    with pytest.raises(ValueError):
        launcher.run(launcher.arguments(["serve", "--colony", "--prepare-only"]))
    assert not held and original == launcher.sys.path


@pytest.mark.parametrize("action", ["prepare", "shortcut", "failure", "reopen", "start"])
def test_prepared_browser_uses_private_home_and_only_held_tools(launcher, bundle, monkeypatch, action):
    import launchkit
    from launchkit import bootstrap, colony_browser_session, colony_shortcut, local_team, owned_worker, startup_state
    from launchkit import windows_launcher_storage, windows_private_storage
    from launchkit.meta_host_startup import ExactFile

    root, manifest, held = bundle
    home = root.parent / "Meerkat/forge-colony"
    monkeypatch.chdir(root.parent)
    monkeypatch.setattr(os, "environ", {"OPENAI_API_KEY": "excluded", "PYTHONPATH": "untrusted"})
    monkeypatch.setattr(windows_launcher_storage, "_local_app_data", lambda: root.parent)
    monkeypatch.setattr(windows_launcher_storage, "_require_local_drive", lambda _: None)
    monkeypatch.setattr(owned_worker, "_worker_import_roots", ())
    monkeypatch.setattr(bootstrap, "sys", launcher.sys)
    monkeypatch.setattr(bootstrap, "_selected_guide_runtime", None)
    monkeypatch.setitem(sys.modules, "meerkat_meta", SimpleNamespace(Meta=SimpleNamespace(builder=lambda: None)))
    monkeypatch.setattr(launchkit, "server", SimpleNamespace(STUDIO_ROOT=home, forge_release=lambda: True), raising=False)
    calls = []
    active = []

    @contextmanager
    def storage(path, *, create):
        assert path == home and create and root in held
        calls.append("home")
        yield home

    @contextmanager
    def pin(self):
        assert self.path in held
        assert self.sha256 == manifest["files"][self.path.relative_to(root).as_posix()]["sha256"]
        active.append(self.path)
        try:
            yield self.path
        finally:
            active.pop()

    def run(command, **kwargs):
        assert kwargs["check"] and "OPENAI_API_KEY" not in kwargs["env"] and "PYTHONPATH" not in kwargs["env"]
        if active:
            assert active == [command[0]] and command[0].suffix == ".exe"
            calls.append(command[0].name)
            if action == "failure":
                raise subprocess.TimeoutExpired(command, 30)
            return subprocess.CompletedProcess(command, 0, f"rpc_gateway {VERSION}\r\n".encode())
        assert kwargs["cwd"] == home and command[:5] == [sys.executable, "-I", "-B", "-S", "-c"]
        assert repr(str(root / "python")) in command[5] and "deployment_worker" in command[5]
        calls.append("worker")

    def shortcut(args, command, path):
        assert args.prepare_only and path == home
        assert command == [sys.executable, "-I", "-B", "-S", str(root / "launch.py"),
                           "serve", "--colony", "--home", str(home)]
        calls.append("shortcut")

    def reopen(path):
        assert path == home
        calls.append("reopen")
        return action == "reopen"

    async def serve(operator, config, port, **kwargs):
        assert kwargs["browser_mode"] and operator.path == root / "bin/meerkat-colony.exe"
        assert operator.path in held
        calls.append("start")

    monkeypatch.setattr(windows_private_storage, "hold_private_directory", storage)
    monkeypatch.setattr(startup_state, "configure_saved_state_root", lambda path: calls.append(path))
    def verify(self, *, executable):
        assert executable and self.path in held and self.path == root / "bin/rpc_gateway.exe"
        assert self.sha256 == manifest["files"]["bin/rpc_gateway.exe"]["sha256"]

    monkeypatch.setattr(ExactFile, "verify", verify)
    monkeypatch.setattr(ExactFile, "pinned_executable", pin)
    monkeypatch.setattr(subprocess, "run", run)
    monkeypatch.setattr(colony_browser_session, "reopen_colony_browser", reopen)
    monkeypatch.setattr(colony_shortcut, "install_shortcut", shortcut)
    monkeypatch.setattr(local_team, "serve", serve)
    flags = ["serve", "--colony"]
    if action in ("prepare", "failure", "shortcut"):
        flags += ["--install-shortcut" if action == "shortcut" else "--prepare-only"]
    if action == "failure":
        with pytest.raises(ValueError, match="timed out"):
            launcher.run(launcher.arguments(flags))
    else:
        launcher.run(launcher.arguments(flags))
    tools = ["rpc_gateway.exe", "meerkat-colony.exe", "meerkat-connect.exe"]
    assert calls == ["home", home, *{
        "prepare": [*tools, "worker"], "shortcut": [*tools, "worker", "shortcut"],
        "failure": tools[:1], "reopen": ["reopen"], "start": ["reopen", *tools, "start"],
    }[action]]
    assert not active and not held


def test_windows_home_is_separate_before_creation(launcher, bundle, monkeypatch):
    from launchkit import windows_launcher_storage, windows_private_storage

    root, _, _ = bundle
    monkeypatch.setattr(windows_launcher_storage, "_require_local_drive", lambda _: None)
    monkeypatch.setattr(windows_private_storage, "hold_private_directory",
                        lambda *_a, **_kw: pytest.fail("unexpected state creation"))
    for path in (root, root.parent, root / "state", root.parent / "else" / ".." / "state"):
        with pytest.raises(ValueError):
            launcher.private_home(root, path)


def test_windows_gateway_never_reuses_posix_metadata(launcher, monkeypatch):
    from launchkit import bootstrap
    from launchkit.meta_host_startup import ExactFile, CustodyError

    program = ExactFile(PureWindowsPath(r"C:\bin\rpc_gateway.exe"), "a" * 64)
    observations = []

    def verify(self, *, executable):
        assert self is program and executable
        observations.append(self)
        if len(observations) == 3:
            raise CustodyError("changed bytes")

    monkeypatch.setattr(bootstrap, "sys", launcher.sys)
    monkeypatch.setattr(ExactFile, "verify", verify)
    runtime = bootstrap.SelectedGuideRuntime(program, VERSION, VERSION, "a" * 40, "b" * 40)
    runtime.recheck(verify_gateway=True)
    with pytest.raises(CustodyError, match="changed bytes"):
        runtime.recheck()
    object.__setattr__(runtime, "gateway", ExactFile(program.path, "b" * 64))
    with pytest.raises(CustodyError, match="original byte pin"):
        runtime.recheck()
    assert observations == [program] * 3


@pytest.mark.parametrize("problem", [
    None, "remote", "ancestor-link", "file-link", "owner", "unprotected", "extra-ace", "inherited", "other-user",
])
def test_windows_preimport_handles_and_acl(launcher, monkeypatch, problem):
    kernel, security = Mock(), Mock()
    kernel.GetDriveTypeW.return_value = 4 if problem == "remote" else 3
    kernel.GetFileType.return_value = 1
    kernel.CreateFileW.side_effect = [10, 11, 12]
    root = PureWindowsPath(r"C:\parent\Forge")
    acl = c.create_string_buffer(struct.pack("<BBHHH", 2, 0, 32, 2 if problem == "extra-ace" else 1, 0))
    ace = c.create_string_buffer(24)
    handle = None

    def token(process, rights, out):
        assert rights == 8
        out._obj.value = 4
        return True

    def information(token, kind, buffer, length, size):
        assert token.value == 4 and kind == 1
        size._obj.value = 64
        if not length:
            return False
        c.c_void_p.from_buffer(buffer).value = 42
        return True

    def attributes(current, kind, out, size):
        nonlocal handle
        handle = current.value
        assert kind == 9 and size == 8
        out[0] = 0x10 if handle in (10, 11) else 0
        if (problem, handle) in {("ancestor-link", 10), ("file-link", 12)}:
            out[0] |= 0x400
        return True

    def descriptor(current, kind, requested, owner, group, dacl, sacl, out):
        assert kind == 1 and requested == 5 and current.value in (11, 12)
        out._obj.value = 77
        owner._obj.value = 42
        dacl._obj.value = c.addressof(acl)
        return 0

    def control(source, out, revision):
        out._obj.value = 4 if problem == "unprotected" else 0x1004
        return True

    def entry(dacl, index, out):
        assert index == 0
        flags = 3 if handle == 11 else 0
        struct.pack_into("<BBHI", ace, 0, 0, flags | (16 if problem == "inherited" else 0), 24, 0x1F01FF)
        out._obj.value = c.addressof(ace)
        return True

    def same(owner, sid):
        assert owner.value == 42 and sid.value in (42, c.addressof(ace) + 8)
        return problem != ("owner" if sid.value == 42 else "other-user")

    monkeypatch.setattr(c, "WinDLL", lambda name, **_kw: {"kernel32": kernel, "advapi32": security}[name],
                        raising=False)
    monkeypatch.setattr(c, "get_last_error", lambda: 122, raising=False)
    security.OpenProcessToken.side_effect = token
    security.GetTokenInformation.side_effect = information
    kernel.GetFileInformationByHandleEx.side_effect = attributes
    security.GetSecurityInfo.side_effect = descriptor
    security.GetSecurityDescriptorControl.side_effect = control
    security.GetAce.side_effect = entry
    security.EqualSid.side_effect = same

    def check():
        with ExitStack() as held:
            inventory = launcher.WindowsInventory(root, held)
            inventory.pin(root / "launch.py")
            assert [call.args[0].value for call in kernel.CloseHandle.call_args_list] == [4]
            assert [call.args for call in kernel.CreateFileW.call_args_list] == [
                (str(path), 0x20081, 3, None, 3, 0x02200000, None) for path in [root.parent, root]
            ] + [(str(root / "launch.py"), 0x80000000, 1, None, 3, 0x00200000, None)]

    if problem:
        with pytest.raises(ValueError):
            check()
    else:
        check()
    assert kernel.LocalFree.call_count == security.GetSecurityInfo.call_count
    assert [call.args[0].value for call in kernel.CloseHandle.call_args_list] == (
        [] if problem == "remote" else [4, *reversed(range(10, 10 + kernel.CreateFileW.call_count))])


@pytest.mark.skipif(sys.platform != "win32" or sys.version_info[:2] != (3, 12), reason="Native Windows CPython 3.12")
def test_private_installed_version_without_site_or_native_probes(bundle):
    from launchkit import windows_private_storage as storage

    source, manifest, _ = bundle
    root = source.parent / "private app"
    with storage.hold_private_directory(root, create=True, exclusive=True):
        for name in ("manifest.json", *manifest["files"]):
            with storage.hold_private_directory((root / name).parent, create=True):
                storage.create_private(root / name, (source / name).read_bytes())
    command = [sys.executable, "-I", "-B", "-S", str(root / "launch.py"), "--version"]
    result = subprocess.run(command, cwd=root.parent, check=True, capture_output=True, text=True, timeout=30)
    assert result.stdout == f"Meerkat Connect and Forge {VERSION} (windows-x86_64, {'a' * 40})\n"
    (root / "bin/meerkat-connect.exe").write_bytes(b"edited")
    result = subprocess.run(command, cwd=root.parent, capture_output=True, text=True, timeout=30)
    assert result.returncode != 0 and not result.stdout and "digest or size" in result.stderr


def test_direct_entry_checks_isolation_before_local_imports(bundle):
    root, _, _ = bundle
    (root / "argparse.py").write_text("raise AssertionError('loaded local module')\n")
    result = subprocess.run([sys.executable, "-B", "-S", root / "launch.py", "--version"], cwd=root,
                            stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=10)
    assert result.returncode != 0 and not result.stdout
    assert "CPython 3.12 -I -B -S" in result.stderr and "loaded local module" not in result.stderr
