"""Click the installed launcher in a temporary applications directory."""

from argparse import Namespace
import json
import os
from pathlib import Path
import platform
import plistlib
import shutil
import subprocess
import sys
import time

import pytest

from launchkit import colony_shortcut
from launchkit.colony_shortcut import install_shortcut


@pytest.fixture
def installation(tmp_path, monkeypatch):
    monkeypatch.setenv("HOME", str(tmp_path))
    monkeypatch.setenv("XDG_DATA_HOME", str(tmp_path / "data"))
    monkeypatch.setenv("XDG_CONFIG_HOME", str(tmp_path / "config"))
    monkeypatch.setenv("OPENAI_API_KEY", "shell-key-never-in-the-shortcut")
    return Namespace(port=8391, guide_host=[str(tmp_path / "guide.toml"), "openai", "gpt-5", "global:guide"],
                     colony_config=tmp_path / "team.toml")


@pytest.mark.parametrize("system", ["linux", "darwin"])
@pytest.mark.parametrize("python_name", ["python", "Python=3.12 %f $HOME"])
def test_click_launches_exact_arguments_without_a_terminal(installation, tmp_path, monkeypatch, system, python_name):
    if system == "linux" and not shutil.which("gio"):
        pytest.skip("No desktop application launcher")
    if system == "darwin" and sys.platform != "darwin":
        # Exercise the shell dispatch here. Only the macOS arch utility
        # accepts CPU-selection flags, which we check separately below.
        monkeypatch.setattr(platform, "machine", lambda: "test")
    monkeypatch.setattr(sys, "platform", system)
    home = tmp_path / """Forge's $HOME "name" `uname` %f \\ path"""
    # Use a symlink from the installer's PATH. The shortcut needs the real
    # executable even when the desktop has a different PATH.
    installer = tmp_path / "installer-tools"
    installer.mkdir()
    python = tmp_path / python_name
    python.symlink_to(sys.executable)
    selected = tmp_path / "trusted node=22 %f $HOME"
    selected.write_text("#!/bin/sh\nexit 1\n")
    selected.chmod(0o700)
    (installer / "node").symlink_to(selected)
    desktop_path = os.environ["PATH"]
    monkeypatch.setenv("PATH", str(installer) + os.pathsep + desktop_path)
    record = tmp_path / "report"
    script = tmp_path / "launch probe.py"
    script.write_text(
        'import json, os, sys\nfrom pathlib import Path\n'
        'if sys.argv[2] == "darwin": assert os.getsid(0) == os.getpid()\n'
        'Path(sys.argv[1]).write_text(json.dumps([sys.executable, os.environ["META_FORGE_HOME"], '
        'os.environ["XDG_CONFIG_HOME"], os.environ["MEERKAT_COLONY_NODE"], sys.argv[3:]]))\n')
    command = [str(python), "-I", "-B", "-S", str(script), str(record), system,
               "serve", "--colony", "--home", str(home)]
    path = install_shortcut(installation, command, home)
    assert install_shortcut(installation, command, home) == path
    if system == "linux":
        assert "Terminal=false" in path.read_text()
        file = path
        launch = ["gio", "launch", path]
    else:
        info = plistlib.loads((path / "Contents/Info.plist").read_bytes())
        file = path / "Contents/MacOS" / info["CFBundleExecutable"]
        launch = [file]
    assert "shell-key-never-in-the-shortcut" not in file.read_text()
    assert str(installer) not in file.read_text()
    monkeypatch.setenv("PATH", desktop_path)
    subprocess.run(launch, check=True, stdin=subprocess.DEVNULL, timeout=10)
    for _ in range(200):
        if record.exists() and record.stat().st_size:
            break
        time.sleep(.025)
    assert json.loads(record.read_text()) == [
        str(python), str(home), str(tmp_path / "config"), str(selected.resolve()),
        ["serve", "--colony", "--home", str(home), "--port", "8391", "--guide-host", *installation.guide_host,
         "--colony-config", str(installation.colony_config)]]


@pytest.mark.parametrize("system", ["linux", "darwin"])
def test_automatic_port_survives_shortcut_install(installation, tmp_path, monkeypatch, system):
    monkeypatch.setattr(sys, "platform", system)
    installation.port = None
    path = install_shortcut(installation, [sys.executable, "launch.py"], tmp_path)
    script = (path if system == "linux" else path / "Contents/MacOS/forge").read_text()
    assert "--port" not in script and "META_FORGE_PORT=" not in script


def test_group_writable_applications_directory_identifies_folder_and_permissions(installation, tmp_path, monkeypatch):
    monkeypatch.setattr(sys, "platform", "linux")
    folder = tmp_path / "data/applications"
    folder.mkdir(parents=True)
    folder.chmod(0o775)
    with pytest.raises(ValueError) as error:
        install_shortcut(installation, [sys.executable, "launch.py"], tmp_path)
    assert str(folder) in str(error.value)
    assert "0775" in str(error.value)
    assert "group" in str(error.value)
    assert folder.stat().st_mode & 0o777 == 0o775
    assert not list(folder.iterdir())


def test_shortcut_ignores_relative_node_and_works_without_node(installation, tmp_path, monkeypatch):
    monkeypatch.setattr(sys, "platform", "linux")
    monkeypatch.chdir(tmp_path)
    (tmp_path / "node").write_text("#!/bin/sh\nexit 1\n")
    (tmp_path / "node").chmod(0o700)
    monkeypatch.setenv("PATH", ".")
    path = install_shortcut(installation, [sys.executable, "launch.py"], tmp_path)
    assert "MEERKAT_COLONY_NODE" not in path.read_text()


@pytest.mark.parametrize("system", ["linux", "darwin"])
def test_shortcut_cannot_replace_an_unrelated_application(installation, tmp_path, monkeypatch, system):
    monkeypatch.setattr(sys, "platform", system)
    command = [sys.executable, "launch.py"]
    path = install_shortcut(installation, command, tmp_path)
    entry = path if system == "linux" else path / "Contents/MacOS/forge"
    entry.write_text("other application")
    with pytest.raises(ValueError):
        install_shortcut(installation, command, tmp_path)
    assert entry.read_text() == "other application"
    other = tmp_path / "other"
    entry.rename(other)
    entry.symlink_to(other)
    with pytest.raises(ValueError):
        install_shortcut(installation, command, tmp_path)
    assert other.read_text() == "other application"


def test_refuse_desktop_file_control_characters(installation, tmp_path):
    with pytest.raises(ValueError):
        install_shortcut(installation, [sys.executable, "launch.py"], tmp_path / "bad\nExec=another")


@pytest.mark.parametrize("machine", ["arm64", "x86_64"])
def test_mac_launch_preserves_installer_wheel_architecture(installation, tmp_path, monkeypatch, machine):
    import shlex

    monkeypatch.setattr(sys, "platform", "darwin")
    monkeypatch.setattr(platform, "machine", lambda: machine)
    path = install_shortcut(installation, [sys.executable, "launch.py"], tmp_path)
    script = (path / "Contents/MacOS/forge").read_text()
    assert shlex.split(script, comments=True)[:4] == ["exec", "/usr/bin/arch", f"-{machine}", sys.executable]


@pytest.fixture
def windows_installation(tmp_path, monkeypatch, installation):
    installation.guide_host = None
    folder = tmp_path / "Start Menu" / "Programs"
    folder.mkdir(parents=True)
    monkeypatch.setattr(colony_shortcut, "_windows_programs", lambda: folder)
    python = tmp_path / "Python 3.12" / "python.exe"
    python.parent.mkdir()
    python.touch()
    python.with_name("pythonw.exe").touch()
    home = tmp_path / "Forge's & %TEMP% $name = 測試"
    command = [str(python), "-I", "-B", "-S", str(tmp_path / "launch.py"), "serve", "--colony", "--home", str(home)]
    monkeypatch.setattr(sys, "platform", "win32")
    return folder, command, home


@pytest.mark.parametrize("port", [8391, None])
def test_windows_shortcut_replays_only_selected_settings(windows_installation, installation, monkeypatch, tmp_path, port):
    import base64
    import shlex

    folder, command, home = windows_installation
    installation.port = port
    monkeypatch.chdir(tmp_path)
    (tmp_path / "node.exe").touch()
    tools = tmp_path / "tools"
    tools.mkdir()
    (tools / "node.exe").touch()
    monkeypatch.setenv("PATH", "." + os.pathsep + str(tools))
    settings = []

    def shell(**request):
        if "staged" in request:
            settings.append(request)
            Path(request["staged"]).write_text(request["marker"])

    monkeypatch.setattr(colony_shortcut, "_windows_shell", shell)
    for _ in range(2):
        assert install_shortcut(installation, command, home) == folder / "Meerkat Forge.lnk"
    first, second = settings
    assert first["existing"] is None
    assert second["existing"] == str(folder / "Meerkat Forge.lnk")
    assert first["target"] == str(Path(command[0]).with_name("pythonw.exe"))
    assert first["arguments"] == second["arguments"] and "%" not in first["arguments"]
    # The fixed dispatch has no backslashes or embedded quotes, and its
    # only input is positional base64, so this subset splits identically.
    args = shlex.split(first["arguments"])
    assert args[:4] == ["-I", "-B", "-S", "-c"]
    assert "shell-key-never-in-the-shortcut" not in str(base64.b64decode(args[5]))
    monkeypatch.setattr(sys, "argv", ["-c", args[5]])
    monkeypatch.setattr(subprocess, "CREATE_NO_WINDOW", 0x08000000, raising=False)
    calls = []
    monkeypatch.setattr(subprocess, "Popen", lambda cmd, **kwargs: calls.append((cmd, kwargs)))
    exec(args[4], {})
    (actual, kwargs), = calls
    options = ["--port", str(port)] if port else []
    assert actual == [*command, *options, "--colony-config", str(installation.colony_config)]
    expected = dict(os.environ, META_FORGE_HOME=str(home), MEERKAT_COLONY_NODE=str(tools / "node.exe"))
    if port:
        expected["META_FORGE_PORT"] = str(port)
    assert kwargs == dict(env=expected, creationflags=0x08000000, stdin=subprocess.DEVNULL,
                          stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


@pytest.mark.parametrize("problem", ["missing-pythonw", "directory", "hardlink", "shared", "unrelated"])
def test_windows_refuses_unsafe_install(windows_installation, installation, monkeypatch, tmp_path, problem):
    folder, command, home = windows_installation
    path = folder / "Meerkat Forge.lnk"
    calls = []

    def shell(**request):
        calls.append(request)
        raise ValueError("Windows denied access")

    monkeypatch.setattr(colony_shortcut, "_windows_shell", shell)
    if problem == "missing-pythonw":
        Path(command[0]).with_name("pythonw.exe").unlink()
    elif problem == "directory":
        path.mkdir()
    elif problem == "hardlink":
        other = tmp_path / "other"
        other.write_text("other")
        path.hardlink_to(other)
    elif problem == "unrelated":
        path.write_text("other")
    with pytest.raises(ValueError):
        install_shortcut(installation, command, home)
    assert len(calls) == int(problem in {"shared", "unrelated"})
    if problem in {"unrelated", "hardlink"}:
        assert path.read_text() == "other"
    elif problem == "directory":
        assert path.is_dir()
    else:
        assert not path.exists()


@pytest.mark.skipif(os.name != "nt", reason="needs a Windows desktop and CPython 3.12")
def test_windows_native_shortcut_click_and_reopen(installation, tmp_path, monkeypatch):
    folder = tmp_path / "Programs"
    folder.mkdir(mode=0o700)
    monkeypatch.setattr(colony_shortcut, "_windows_programs", lambda: folder)
    installation.guide_host = None
    home = tmp_path / "Forge & %TEMP% $name = 測試"
    home.mkdir()
    probe = tmp_path / "launch.py"
    probe.write_text(
        'import json, os, sys\nfrom pathlib import Path\n'
        'home = Path(os.environ["META_FORGE_HOME"])\n'
        'output = home / ("reopened" if (home / "opened").exists() else "opened")\n'
        'stage = home / "temp"\nstage.write_text(json.dumps(sys.argv[1:]))\nstage.rename(output)\n')
    command = [sys.executable, "-I", "-B", "-S", str(probe), "serve", "--colony", "--home", str(home)]
    for action in ("opened", "reopened"):
        path = install_shortcut(installation, command, home)
        os.startfile(path)
        record = home / action
        for _ in range(200):
            if record.exists():
                break
            time.sleep(.05)
        assert json.loads(record.read_text()) == [
            *command[5:], "--port", "8391", "--colony-config", str(installation.colony_config)]
    path.write_bytes(b"other application")
    with pytest.raises(ValueError):
        install_shortcut(installation, command, home)
    assert path.read_bytes() == b"other application"
