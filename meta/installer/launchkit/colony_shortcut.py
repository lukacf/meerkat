"""Install a per-user launcher for a prepared local Forge browser."""

from __future__ import annotations

import base64
import json
import os
from pathlib import Path
import platform
import plistlib
import shlex
import shutil
import stat
import subprocess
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
    machine = platform.machine()
    if machine in {"arm64", "x86_64"}:
        dispatch = ["/usr/bin/arch", f"-{machine}", *dispatch]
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


# The shell link launches the windowless sibling of the installer interpreter.
# Feed the console interpreter exactly its original argv with no terminal and
# real standard handles. launch.py rechecks the bundle and owns browser reopen.
_WINDOWS_DISPATCH = (
    "import base64,json,os,subprocess,sys;"
    "cmd,env=json.loads(base64.b64decode(sys.argv[1],validate=True));"
    "null=subprocess.DEVNULL;"
    "subprocess.Popen(cmd,env=os.environ|env,creationflags=subprocess.CREATE_NO_WINDOW,"
    "stdin=null,stdout=null,stderr=null)"
)

# Use the built-in Windows PowerShell 5.1 and Shell Link automation interface.
# All variable data is JSON on stdin. Neither installation nor click executes
# any part of a file name as shell or Python code.
_WINDOWS_LINK = r"""
$ErrorActionPreference = 'Stop'
$request = ConvertFrom-Json -InputObject ([Console]::In.ReadToEnd())
$user = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
$allowed = @($user, 'S-1-5-18', 'S-1-5-32-544')
function Assert-Private($path, $directory) {
    if ([IO.File]::GetAttributes($path) -band [IO.FileAttributes]::ReparsePoint) {
        throw 'Unexpected link'
    }
    $acl = if ($directory) { [IO.Directory]::GetAccessControl($path) }
           else { [IO.File]::GetAccessControl($path) }
    $raw = [Security.AccessControl.RawSecurityDescriptor]::new($acl.GetSecurityDescriptorBinaryForm(), 0)
    if ($raw.Owner.Value -ne $user -or $null -eq $raw.DiscretionaryAcl) {
        throw 'Expected an owned private path'
    }
    foreach ($entry in $raw.DiscretionaryAcl) {
        if ($entry.AceType -eq 'AccessDenied') { continue }
        if ($entry.AceType -ne 'AccessAllowed' -or $entry.SecurityIdentifier.Value -notin $allowed) {
            throw 'Unexpected access grant'
        }
    }
}
Assert-Private $request.folder $true
$shell = New-Object -ComObject WScript.Shell
if ($request.existing) {
    Assert-Private $request.existing $false
    $old = $shell.CreateShortcut($request.existing)
    if ($old.Description -cne $request.marker) { throw 'Unrelated shortcut' }
}
if ($request.staged) {
    Assert-Private ([IO.Path]::GetDirectoryName($request.staged)) $true
    $link = $shell.CreateShortcut($request.staged)
    $link.TargetPath = $request.target
    $link.Arguments = $request.arguments
    $link.WorkingDirectory = [IO.Path]::GetDirectoryName($request.target)
    $link.Description = $request.marker
    $link.Save()
    Assert-Private $request.staged $false
    $saved = $shell.CreateShortcut($request.staged)
    if ($saved.TargetPath -ne $request.target -or $saved.Arguments -cne $request.arguments -or
        $saved.Description -cne $request.marker) { throw 'Incomplete shortcut' }
}
"""


def _windows_programs() -> Path:
    import ctypes

    programs = ctypes.create_unicode_buffer(260)
    # CSIDL_PROGRAMS is the current user's Programs folder. Never use the
    # common Start menu or a path supplied through the installer's environment.
    if ctypes.windll.shell32.SHGetFolderPathW(None, 2, None, 0, programs) != 0:
        raise ValueError("Could not locate your Start menu Programs folder.")
    folder = Path(programs.value)
    if not folder.is_absolute() or ctypes.windll.kernel32.GetDriveTypeW(folder.anchor) != 3:
        raise ValueError("Use a Start menu Programs folder on a local fixed drive.")
    return folder


def _windows_shell(**settings):
    import ctypes

    system = ctypes.create_unicode_buffer(32768)
    if not 0 < ctypes.windll.kernel32.GetSystemDirectoryW(system, len(system)) < len(system):
        raise ValueError("Could not locate Windows PowerShell.")
    program = Path(system.value) / "WindowsPowerShell/v1.0/powershell.exe"
    try:
        subprocess.run([program, "-NoLogo", "-NoProfile", "-NonInteractive", "-Command", _WINDOWS_LINK],
                       input=json.dumps(settings).encode("ascii"), check=True, cwd=program.parent,
                       creationflags=subprocess.CREATE_NO_WINDOW, timeout=30,
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    except (OSError, subprocess.SubprocessError):
        raise ValueError("Check Windows PowerShell, the private Start menu Programs folder "
                         "and any existing Meerkat Forge shortcut.") from None


def _windows_entry(path: Path, *, directory=False):
    info = path.lstat()
    valid = stat.S_ISDIR(info.st_mode) if directory else stat.S_ISREG(info.st_mode) and info.st_nlink == 1
    if not valid or getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT:
        raise ValueError("Check the existing Meerkat Forge shortcut and its Start menu folder.")
    return info


def _windows(command, environment):
    python = Path(command[0])
    target = python.with_name("pythonw.exe")
    if (not python.is_absolute() or python.name.lower() != "python.exe" or "%" in str(target)
            or not target.is_file() or target.resolve(strict=True) != target):
        raise ValueError("Use CPython 3.12 with pythonw.exe alongside python.exe.")
    folder = _windows_programs()
    if not folder.is_absolute() or folder.resolve(strict=True) != folder or "%" in str(folder):
        raise ValueError("Use a local Start menu Programs folder without links or percent signs.")
    _windows_entry(folder, directory=True)
    path = folder / "Meerkat Forge.lnk"
    try:
        previous = _windows_entry(path)
    except FileNotFoundError:
        previous = None
    settings = dict(folder=str(folder), existing=str(path) if previous else None, marker=_MARKER.strip())
    _windows_shell(**settings)
    # Percent-delimited strings can expand inside a .lnk. Encode even the
    # trusted paths as positional data. This payload must contain no secrets.
    overrides = dict(setting.split("=", 1) for setting in environment)
    data = base64.b64encode(json.dumps([command, overrides]).encode("ascii")).decode("ascii")
    arguments = subprocess.list2cmdline(["-I", "-B", "-S", "-c", _WINDOWS_DISPATCH, data])
    with tempfile.TemporaryDirectory(dir=folder) as directory:
        staged = Path(directory) / path.name
        _windows_shell(**settings, staged=str(staged), target=str(target), arguments=arguments)
        _windows_entry(staged)
        if previous is None:
            # Windows rename fails if another application claimed the name.
            staged.rename(path)
        else:
            current = _windows_entry(path)
            if not os.path.samestat(previous, current) or previous.st_mtime_ns != current.st_mtime_ns:
                raise ValueError("The existing Meerkat Forge shortcut changed during installation.")
            staged.replace(path)
    return path


def install_shortcut(args, command: list[str], home: Path):
    """Only trusted launcher arguments belong here. Never copy the shell environment."""
    environment = [f"META_FORGE_HOME={home}"]
    # A desktop launch may not inherit the installer's Node search path.
    # Retain only the executable. No package code or version probe runs here.
    search = os.pathsep.join(folder for folder in os.get_exec_path() if os.path.isabs(folder))
    if sys.platform == "win32":
        # Windows shutil.which may implicitly search the working directory
        # or select a .cmd wrapper. Only retain an explicit node.exe.
        node = next((str(path) for base in os.get_exec_path() if Path(base).is_absolute()
                     if (path := Path(base) / "node.exe").is_file()), None)
    else:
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
    if any(not value.isprintable() for value in [*environment, *command]):
        raise ValueError("Use paths without control characters for the Forge shortcut.")
    if sys.platform == "win32":
        return _windows(command, environment)
    if "=" in command[0]:
        # env treats an executable containing '=' as another assignment.
        # Keep the exact interpreter (including venv links) and all arguments positional.
        command = ["/bin/sh", "-c", 'exec "$@"', "forge", *command]
    command = ["/usr/bin/env", *environment, *command]
    if sys.platform == "darwin":
        return _mac(command)
    if sys.platform == "linux":
        return _linux(command)
    raise ValueError("The Forge shortcut requires Linux, macOS or Windows.")
