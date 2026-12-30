"""Click the installed launcher in a temporary applications directory."""

from argparse import Namespace
import json
import os
import plistlib
import shutil
import subprocess
import sys
import time

import pytest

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


def test_mac_launch_preserves_apple_silicon_wheel_architecture(installation, tmp_path, monkeypatch):
    import platform
    import shlex

    monkeypatch.setattr(sys, "platform", "darwin")
    monkeypatch.setattr(platform, "machine", lambda: "arm64")
    path = install_shortcut(installation, [sys.executable, "launch.py"], tmp_path)
    script = (path / "Contents/MacOS/forge").read_text()
    assert shlex.split(script, comments=True)[:4] == ["exec", "/usr/bin/arch", "-arm64", sys.executable]
