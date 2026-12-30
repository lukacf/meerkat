"""Install a per-user launcher for a prepared local Forge browser."""

from __future__ import annotations

import os
from pathlib import Path
import platform
import plistlib
import shlex
import shutil
import stat
import sys
import tempfile


_MARKER = "# Installed by meta-forge serve --colony --install-shortcut\n"


def _folder(path: Path):
    if not path.is_absolute():
        raise ValueError("Choose an absolute applications directory.")
    path.mkdir(mode=0o700, exist_ok=True, parents=True)
    info = path.lstat()
    if not stat.S_ISDIR(info.st_mode) or info.st_uid != os.getuid():
        raise ValueError(f"Use an applications directory you own without a symbolic link at {str(path)!r}.")
    if info.st_mode & 0o022:
        raise ValueError(
            f"The applications directory {str(path)!r} has mode {stat.S_IMODE(info.st_mode):04o}. "
            "Remove write access for the group and others before installing the shortcut."
        )


def _publish(path: Path, content: str, *, header: str):
    # Upgrades can replace our launcher. Leave existing user applications,
    # symlinks and other unrelated files untouched.
    prefix = (header + _MARKER).encode()
    try:
        info = path.lstat()
    except FileNotFoundError:
        info = None
    if info is not None:
        if (not stat.S_ISREG(info.st_mode) or info.st_uid != os.getuid() or info.st_mode & 0o022
                or info.st_nlink != 1):
            raise ValueError("Check the existing Meerkat Forge shortcut before installing.")
        with path.open("rb") as current:
            if current.read(len(prefix)) != prefix:
                raise ValueError("A different application already uses the Meerkat Forge shortcut.")
    with tempfile.TemporaryDirectory(dir=path.parent) as directory:
        staged = Path(directory) / "launcher"
        staged.write_bytes(prefix + content.encode())
        staged.chmod(0o700)
        if info is None:
            os.link(staged, path)
        else:
            os.replace(staged, path)


def _desktop_arg(arg: str) -> str:
    # Desktop Entry Exec quoting has two stages. Escape the argument's
    # metacharacters first, then encode backslashes for the desktop file.
    value = "".join("\\" + c if c in '"`$\\' else c for c in arg)
    return '"' + value.replace("\\", "\\\\").replace("%", "%%") + '"'


def _linux(command):
    base = os.environ.get("XDG_DATA_HOME") or Path.home() / ".local/share"
    folder = Path(base) / "applications"
    _folder(folder)
    path = folder / "ai.rkat.Forge.desktop"
    _publish(path, "Type=Application\nName=Meerkat Forge\nTerminal=false\n"
             "Categories=Development;\nExec=" + " ".join(map(_desktop_arg, command)) + "\n",
             header="[Desktop Entry]\n")
    return path


def _mac(command):
    folder = Path.home() / "Applications"
    _folder(folder)
    app = folder / "Meerkat Forge.app"
    info = plistlib.dumps({"CFBundleIdentifier": "ai.rkat.Forge", "CFBundleExecutable": "forge",
                            "CFBundleName": "Meerkat Forge", "CFBundlePackageType": "APPL",
                            "LSUIElement": True})
    # Launch Services may clean up the app's process group at exit.
    # Wait for an independent session before exiting the app so another
    # click can reopen the same host. Keep launcher arguments out of code.
    dispatch = [sys.executable, "-I", "-B", "-S", "-c",
                "import subprocess, sys\nsubprocess.Popen(sys.argv[1:], start_new_session=True)"]
    # A script-only .app can open via Rosetta. A universal Python must
    # load the same native wheels as the interpreter that installed them.
    if platform.machine() == "arm64":
        dispatch = ["/usr/bin/arch", "-arm64", *dispatch]
    script = "exec " + shlex.join([*dispatch, *command]) + " </dev/null >/dev/null 2>&1\n"
    if app.exists() or app.is_symlink():
        for directory in (app, app / "Contents", app / "Contents/MacOS"):
            if not directory.exists():
                raise ValueError("Check the existing Meerkat Forge application before installing.")
            _folder(directory)
        plist = app / "Contents/Info.plist"
        if plist.is_symlink() or not plist.is_file() or plist.read_bytes() != info:
            raise ValueError("A different application already uses the Meerkat Forge name.")
        _publish(app / "Contents/MacOS/forge", script, header="#!/bin/sh\n")
    else:
        with tempfile.TemporaryDirectory(dir=folder) as directory:
            staged = Path(directory) / app.name
            for item in (staged, staged / "Contents", staged / "Contents/MacOS"):
                item.mkdir(mode=0o700)
            (staged / "Contents/Info.plist").write_bytes(info)
            _publish(staged / "Contents/MacOS/forge", script, header="#!/bin/sh\n")
            staged.rename(app)
    return app


def install_shortcut(args, command: list[str], home: Path):
    """Only trusted launcher arguments belong here. Never copy the shell environment."""
    environment = [f"META_FORGE_HOME={home}"]
    # A desktop launch may not inherit the installer's Node search path.
    # Retain only the executable. No package code or version probe runs here.
    search = os.pathsep.join(folder for folder in os.get_exec_path() if os.path.isabs(folder))
    node = shutil.which("node", path=search) if search else None
    if node:
        selected = os.path.realpath(node)
        if selected.isprintable():
            environment.append(f"MEERKAT_COLONY_NODE={selected}")
    command = list(command)
    if args.port is not None:
        environment.append(f"META_FORGE_PORT={args.port}")
        command.extend(["--port", str(args.port)])
    if args.guide_host is not None:
        environment.append(f"XDG_CONFIG_HOME={os.environ['XDG_CONFIG_HOME']}")
        command.extend(["--guide-host", *args.guide_host])
    if args.colony_config is not None:
        command.extend(["--colony-config", str(args.colony_config)])
    if "=" in command[0]:
        # env treats an executable containing '=' as another assignment.
        # Keep the exact interpreter (including venv links) and all arguments positional.
        command = ["/bin/sh", "-c", 'exec "$@"', "forge", *command]
    command = ["/usr/bin/env", *environment, *command]
    if any(not value.isprintable() for value in command):
        raise ValueError("Use paths without control characters for the Forge shortcut.")
    if sys.platform == "darwin":
        return _mac(command)
    if sys.platform == "linux":
        return _linux(command)
    raise ValueError("The Forge shortcut requires Linux or macOS.")
