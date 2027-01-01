"""Start a verified colony download. Authenticate the archive before unpacking."""

from __future__ import annotations

import sys

# A direct invocation without -I could resolve even argparse from the unpacked
# tree. Reject it before loading anything beyond the built-in interpreter.
if __name__ == "__main__" and not (sys.flags.isolated and sys.flags.no_site and sys.dont_write_bytecode):
    raise SystemExit("Run launch.py with CPython 3.12 -I -B -S.")

import argparse
import asyncio
from contextlib import ExitStack
import ctypes as c
import hashlib
from importlib import metadata
import json
import os
from pathlib import Path, PureWindowsPath
import platform
import re
import shlex
import stat
import struct
import subprocess
import sysconfig


TOOLS = {"bin/rpc_gateway", "bin/meerkat-connect", "bin/meerkat-colony"}
EXECUTABLES = TOOLS | {"meta-forge"}
WINDOWS_TOOLS = {name + ".exe" for name in TOOLS}
REQUIRED = {
    "launch.py", "launchkit/__init__.py", "python/meerkat_meta/__init__.py", "pyproject.toml",
    "web/freeform-animation.mjs", "web/dist/index.html", "web/dist/app.js", "web/dist/app.css",
}


def unique_object(pairs):
    result = dict(pairs)
    if len(result) != len(pairs):
        raise ValueError("Duplicate field in the colony manifest.")
    return result


def ordinary_windows_name(name):
    return (name.isprintable() and not name.endswith((" ", ".")) and not PureWindowsPath(name).is_reserved()
            and not any(char in name for char in '<>:"/\\|?*'))


class WindowsInventory:
    """Before imports, pin the local tree and check the extractor's protected user-only ACLs.

    launchkit.windows_private_storage is itself part of the tree being checked.
    Use only the interpreter and system DLLs until all hashes have matched.
    """

    def __init__(self, root, held):
        self.held = held
        self.kernel = c.WinDLL("kernel32", use_last_error=True, winmode=0x800)
        self.security = c.WinDLL("advapi32", use_last_error=True, winmode=0x800)
        self.kernel.CreateFileW.restype = c.c_void_p
        self.kernel.LocalFree.restype = c.c_void_p
        if (not root.is_absolute() or not re.fullmatch(r"[A-Za-z]:", root.drive)
                or self.kernel.GetDriveTypeW(root.anchor) not in (2, 3, 6)):
            raise ValueError("Keep the colony download on a local Windows drive.")
        # TOKEN_QUERY and TokenUser. Retain the buffer containing the SID.
        token, size = c.c_void_p(), c.c_uint32()
        if not self.security.OpenProcessToken(c.c_void_p(-1), 8, c.byref(token)):
            raise c.WinError(c.get_last_error())
        try:
            if (self.security.GetTokenInformation(token, 1, None, 0, c.byref(size))
                    or c.get_last_error() != 122 or size.value < c.sizeof(c.c_void_p)):
                raise OSError("Could not identify the Windows user.")
            self.user = c.create_string_buffer(size.value)
            if not self.security.GetTokenInformation(token, 1, self.user, len(self.user), c.byref(size)):
                raise c.WinError(c.get_last_error())
        finally:
            self.kernel.CloseHandle(token)
        for parent in reversed(root.parents[:-1]):
            self.pin(parent, directory=True, private=False)
        self.pin(root, directory=True)

    def pin(self, path, *, directory=False, private=True):
        if not ordinary_windows_name(path.name):
            raise ValueError("Expected an ordinary Windows path.")
        # OPEN_EXISTING, OPEN_REPARSE_POINT. Directories need BACKUP_SEMANTICS
        # and list access so the no-delete share mask also pins ancestors.
        access, sharing, flags = (0x20081, 3, 0x02200000) if directory else (0x80000000, 1, 0x00200000)
        handle = c.c_void_p(self.kernel.CreateFileW(str(path), access, sharing, None, 3, flags, None))
        if handle.value == c.c_void_p(-1).value:
            raise c.WinError(c.get_last_error())
        self.held.callback(self.kernel.CloseHandle, handle)
        # FileAttributeTagInfo reports even non-name-surrogate reparse points.
        info = (c.c_uint32 * 2)()
        if (self.kernel.GetFileType(handle) != 1
                or not self.kernel.GetFileInformationByHandleEx(handle, 9, info, c.sizeof(info))
                or info[0] & stat.FILE_ATTRIBUTE_REPARSE_POINT or bool(info[0] & 0x10) != directory):
            raise ValueError("Expected an ordinary Windows disk entry without redirection.")
        if private:
            self._private(handle, directory)

    def _private(self, handle, directory):
        owner, acl, descriptor = c.c_void_p(), c.c_void_p(), c.c_void_p()
        # SE_FILE_OBJECT, OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION.
        status = self.security.GetSecurityInfo(handle, 1, 5, c.byref(owner), None,
                                               c.byref(acl), None, c.byref(descriptor))
        if status:
            raise c.WinError(status)
        try:
            control, revision, ace = c.c_uint16(), c.c_uint32(), c.c_void_p()
            # DACL present and protected. Exactly one user full-control ACE,
            # inheritable by both files and subdirectories on a folder.
            if (not descriptor or not owner or not acl
                    or not self.security.EqualSid(owner, c.c_void_p.from_buffer(self.user))
                    or not self.security.GetSecurityDescriptorControl(descriptor, c.byref(control), c.byref(revision))
                    or control.value & 0x1004 != 0x1004 or c.c_uint16.from_address(acl.value + 4).value != 1
                    or not self.security.GetAce(acl, 0, c.byref(ace)) or not ace):
                raise ValueError("Expected a protected Windows download owned by this user.")
            kind, flags, size, mask = struct.unpack("<BBHI", c.string_at(ace, 8))
            if (kind != 0 or flags != (3 if directory else 0) or size < 16 or mask != 0x1F01FF
                    or not self.security.EqualSid(owner, c.c_void_p(ace.value + 8))):
                raise ValueError("Expected a private Windows download accessible only to this user.")
        finally:
            self.kernel.LocalFree(descriptor)


def checked_file(path, *, manifest=False, executable=False, windows=None):
    if windows:
        windows.pin(path)
        source = path.open("rb")
    else:
        descriptor = os.open(path, os.O_RDONLY | os.O_NONBLOCK | os.O_NOFOLLOW)
        source = os.fdopen(descriptor, "rb")
    with source as stream:
        info = os.fstat(stream.fileno())
        modes = {0o500, 0o700} if executable else {0o400, 0o600}
        if (not stat.S_ISREG(info.st_mode) or info.st_nlink != 1
                or (not windows and (info.st_uid != os.getuid() or stat.S_IMODE(info.st_mode) not in modes))):
            raise ValueError(f"Expected a private, owned file with its original permissions: {path.name!r}")
        if manifest:
            if info.st_size > 16 * 1024 * 1024:
                raise ValueError("Oversized colony manifest.")
            result = json.loads(stream.read(16 * 1024 * 1024 + 1).decode("utf-8"), object_pairs_hook=unique_object)
        else:
            result = {"size": info.st_size, "sha256": hashlib.file_digest(stream, "sha256").hexdigest()}
        current = path.lstat()
        if (not os.path.samestat(info, current) or current.st_ctime_ns != info.st_ctime_ns
                or current.st_mtime_ns != info.st_mtime_ns or current.st_size != info.st_size):
            raise ValueError("A colony file changed during inspection.")
        return result


def verify_bundle(root: Path) -> dict:
    with ExitStack() as held:
        return _verify_bundle(root, held)


def _verify_bundle(root, held):
    """Check the entire extracted tree before importing any code from it."""
    windows = None
    if sys.platform == "win32":
        if (sysconfig.get_platform() != "win-amd64" or c.sizeof(c.c_void_p) != 8
                or platform.machine().lower() not in {"amd64", "x86_64"}):
            raise ValueError("Choose the colony download for this operating system and CPU.")
        windows = WindowsInventory(root, held)
    if not root.is_absolute() or root.resolve(strict=True) != root:
        raise ValueError("Use the absolute, original colony folder without links.")
    manifest = checked_file(root / "manifest.json", manifest=True, windows=windows)
    required = REQUIRED | (WINDOWS_TOOLS | {"README.md"} if windows else EXECUTABLES)
    if (type(manifest) is not dict or manifest.keys() != {"schema", "version", "commit", "target", "files"}
            or type(manifest["schema"]) is not int or manifest["schema"] != 1
            or not isinstance(manifest["version"], str)
            or not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", manifest["version"])
            or not isinstance(manifest["commit"], str) or not re.fullmatch("[0-9a-f]{40}", manifest["commit"])
            or type(manifest["files"]) is not dict or not required <= manifest["files"].keys()):
        raise ValueError("Invalid or incomplete colony manifest.")
    # Resolve the host before importing anything from the unverified bundle.
    target = "windows-x86_64" if windows else {
        ("linux", "x86_64"): "linux-x86_64",
        ("linux", "aarch64"): "linux-arm64",
        ("darwin", "arm64"): "macos-arm64",
        ("darwin", "x86_64"): "macos-x86_64",
    }.get((sys.platform, platform.machine()))
    if not target or manifest["target"] != target:
        raise ValueError("Choose the colony download for this operating system and CPU.")
    files = manifest["files"]
    directories = {root}
    aliases = {}
    for name, pin in files.items():
        relative = Path(name)
        if windows:
            if (any(not ordinary_windows_name(part) for part in name.split("/"))
                    or name.casefold() in {"manifest.json", "standalone-manifest.json", "meta-forge"}
                    or (name not in WINDOWS_TOOLS and (name.casefold().startswith("bin/")
                                                       or name.casefold().endswith((".exe", ".pth", ".pyc"))))):
                raise ValueError("Unexpected Windows colony file name.")
            for item in (relative, *relative.parents):
                key = item.as_posix()
                if aliases.setdefault(key.casefold(), key) != key:
                    raise ValueError("Ambiguous Windows colony file name.")
        if (not name.isprintable() or "\\" in name or relative.is_absolute() or ".." in relative.parts
                or relative.as_posix() != name or name in {".", "manifest.json", "standalone-manifest.json"}
                or type(pin) is not dict or pin.keys() != {"size", "sha256"}
                or type(pin["size"]) is not int or pin["size"] < 0
                or not isinstance(pin["sha256"], str) or not re.fullmatch("[a-f0-9]{64}", pin["sha256"])):
            raise ValueError("Invalid colony file name or digest.")
        directories.update(root / parent for parent in relative.parents)
    # Walk actual entries without following archive-supplied paths. Unlisted
    # files or folders could alter the modules resolved by Python.
    pending = [root]
    seen = set()
    while pending:
        directory = pending.pop()
        info = directory.lstat()
        if (directory not in directories or not stat.S_ISDIR(info.st_mode)
                or (not windows and (info.st_uid != os.getuid() or info.st_mode & 0o022))):
            raise ValueError("Unexpected or writable colony directory.")
        for entry in directory.iterdir():
            name = entry.relative_to(root).as_posix()
            mode = entry.lstat().st_mode
            if stat.S_ISDIR(mode):
                if windows:
                    windows.pin(entry, directory=True)
                pending.append(entry)
            elif name != "manifest.json":
                if not stat.S_ISREG(mode) or name not in files:
                    raise ValueError(f"Unexpected colony entry: {name!r}")
                if checked_file(entry, executable=name in EXECUTABLES, windows=windows) != files[name]:
                    raise ValueError(f"Colony file differs from its digest or size: {name!r}")
                seen.add(name)
    if seen != files.keys():
        raise ValueError("Missing colony files. Unpack a fresh copy of the verified download.")
    return manifest


def private_home(root: Path, requested: Path | None) -> Path:
    if sys.platform == "win32":
        from launchkit import windows_launcher_storage, windows_private_storage

        home = requested or (windows_launcher_storage._local_app_data() / "Meerkat/forge-colony")
        home = home.expanduser().absolute()
        windows_launcher_storage._require_local_drive(home)
        if (home.is_relative_to(root) or root.is_relative_to(home)
                or ".." in home.parts or home.resolve() != home):
            raise ValueError("Use a separate, original local Forge state folder without links.")
        with windows_private_storage.hold_private_directory(home, create=True):
            return home
    home = requested or (Path.home() / ".local/share/meerkat/forge-colony")
    home = home.expanduser()
    if home.is_symlink():
        raise ValueError("Choose the original Forge state directory, without a link.")
    home = home.resolve()
    if home.is_relative_to(root) or root.is_relative_to(home):
        raise ValueError("Keep --home and the colony download in separate folders.")
    home.mkdir(mode=0o700, parents=True, exist_ok=True)
    info = home.lstat()
    if not stat.S_ISDIR(info.st_mode) or info.st_uid != os.getuid() or info.st_mode & 0o077:
        raise ValueError("Use a private Forge state folder owned by this user (mode 0700).")
    return home


def arguments(argv):
    if argv == ["--version"]:
        return argparse.Namespace(command="version")
    windows = sys.platform == "win32"
    command = "python.exe -I -B -S launch.py" if windows else "./meta-forge"
    connect = r".\bin\meerkat-connect.exe" if windows else "./bin/meerkat-connect"
    parser = argparse.ArgumentParser(prog=command if windows else "meta-forge", allow_abbrev=False,
        epilog=f"Use {command} --version to show the downloaded release, platform and source commit.",
        description=f"Run '{command} serve --colony' for the local Guide and browser setup. "
                    f"For a single agent, run '{connect} agent --help'.")
    parser.add_argument("command", choices=["serve"])
    parser.add_argument("--colony", action="store_true", required=True, help="open the local colony in your browser")
    parser.add_argument("--terminal", action="store_true", help="review and run the team in this terminal")
    parser.add_argument("--install-shortcut", action="store_true",
                        help="check the download and install Meerkat Forge in your applications menu, then exit")
    parser.add_argument("--prepare-only", action="store_true", help="check the download without starting a team")
    parser.add_argument("--home", type=Path, help=(
        "private state folder in local application data by default" if windows
        else "private state folder (default: ~/.local/share/meerkat/forge-colony)"))
    parser.add_argument("--port", type=int, help="pin a loopback port (browser default: 8787 or a free port)")
    # The download must verify launchkit before importing any of it.
    parser.add_argument("--guide-host", nargs=4, metavar=("FILE", "PROVIDER", "MODEL", "REALM:BINDING"),
                        help="pin the Guide to a private Linux host config and named binding")
    parser.add_argument("--colony-config", type=Path, help="local model configuration for the team")
    parser.add_argument("--inherit-provider-env", action="store_true",
                        help="allow Forge and the colony to inherit provider credentials on this private computer")
    parser.add_argument("--find-reads", metavar="MODEL", help="use terminal review and offer Connect research")
    search = parser.add_mutually_exclusive_group()
    search.add_argument("--web-search", action="store_true", help="offer provider search for public queries")
    search.add_argument("--exa-search", action="store_true", help="offer Exa search for public queries")
    args = parser.parse_args(argv)
    if args.install_shortcut:
        if args.terminal or args.find_reads is not None or args.inherit_provider_env:
            parser.error("Install the browser shortcut without terminal review or shell credentials.")
        args.prepare_only = True
    if args.port is not None and not 1 <= args.port <= 65535:
        parser.error("Choose a port from 1 to 65535.")
    if (args.web_search or args.exa_search) and not args.find_reads:
        parser.error("Use --find-reads MODEL before enabling public search.")
    if args.colony_config is not None:
        if not args.colony_config.is_file():
            parser.error("Choose an existing model configuration for --colony-config.")
        args.colony_config = args.colony_config.resolve()
    return args


def check_programs(root, manifest):
    from launchkit.cli.commands.host import child_environment
    from launchkit.meta_host_startup import ExactFile

    programs = {}
    for name, options in (("rpc_gateway", ["--version"]), ("meerkat-colony", ["open", "--help"]),
                          ("meerkat-connect", ["agent", "--help"])):
        key = f"bin/{name}.exe" if sys.platform == "win32" else f"bin/{name}"
        pin = ExactFile(root / key, manifest["files"][key]["sha256"])
        try:
            with pin.pinned_executable() as executable:
                result = subprocess.run([executable, *options], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                                        stderr=subprocess.PIPE, timeout=30, check=True,
                                        env=child_environment(os.environ, inherit_provider=False))
        except (OSError, subprocess.SubprocessError) as error:
            if isinstance(error, PermissionError):
                reason = "The operating system refused to run it."
            elif isinstance(error, subprocess.TimeoutExpired):
                reason = "The check timed out after 30 seconds."
            elif isinstance(error, subprocess.CalledProcessError) and error.returncode < 0:
                reason = f"The program stopped on signal {-error.returncode}."
            elif isinstance(error, subprocess.CalledProcessError):
                reason = f"The program exited with status {error.returncode}."
            else:
                reason = "The program could not start."
            raise ValueError(
                f"Forge could not verify {name}. {reason} "
                "Check the download matches your system and unpack the verified archive "
                "into a new private folder. If your system blocks the program, stop and "
                "check with your administrator."
            ) from None
        if name == "rpc_gateway" and result.stdout.split()[:2] != [b"rpc_gateway", manifest["version"].encode()]:
            raise ValueError("The gateway version differs from the downloaded release.")
        programs[name] = pin
    return programs


def release_version(root, manifest):
    from launchkit import guide_sdk

    version = manifest["version"]
    clients = metadata.distributions(name=guide_sdk.DISTRIBUTION, path=[str(root / "python")])
    if (guide_sdk.declared_core_version() != version or guide_sdk.SELECTED_VERSION != version
            or [client.version for client in clients] != [version]):
        raise ValueError("The Guide and bundled Meta SDK must match the downloaded release.")
    return version


def run(args):
    root = Path(__file__).absolute().parent
    with ExitStack() as held:
        manifest = _verify_bundle(root, held)
        _launch(args, root, manifest)


def _launch(args, root, manifest):
    # Isolated Python excludes caller and site packages. Do not process any
    # startup hooks when adding the verified dependencies.
    sys.path.extend([str(root), str(root / "python")])
    if args.command == "version":
        version = release_version(root, manifest)
        print(f"Meerkat Connect and Forge {version} ({manifest['target']}, {manifest['commit']})")
        return
    from launchkit import bootstrap
    from launchkit.cli.commands.host import child_environment
    from launchkit.startup_state import configure_saved_state_root

    allowed = child_environment(os.environ, inherit_provider=args.inherit_provider_env)
    for key in set(os.environ) - allowed.keys():
        del os.environ[key]
    for key in ("MOBKIT_LAUNCH_HOME", "MOBKIT_GATEWAY_BIN", "META_RPC_REQUEST",
                "META_FORGE_APPLICATION_HOST_FACTORY", "PYTHONPATH", "PYTHONHOME"):
        os.environ.pop(key, None)
    browser = not args.terminal and args.find_reads is None
    streams = (sys.stdin, sys.stdout, sys.stderr)
    if not browser and not args.prepare_only and not all(stream and stream.isatty() for stream in streams):
        raise ValueError("Use an interactive terminal for local colony review.")
    from launchkit import local_team
    from launchkit.colony_guide import guide_inputs
    route = guide_inputs(args.guide_host)
    if args.find_reads is not None and not local_team.valid_model_id(args.find_reads):
        raise ValueError("Choose one model ID for Connect research.")
    version = release_version(root, manifest)
    home = private_home(root, args.home)
    os.environ["META_FORGE_HOME"] = str(home)
    if args.port is None:
        os.environ.pop("META_FORGE_PORT", None)
    else:
        os.environ["META_FORGE_PORT"] = str(args.port)
    configure_saved_state_root(home)
    os.chdir(root)
    if browser and not args.prepare_only:
        from launchkit.colony_browser_session import reopen_colony_browser
        if reopen_colony_browser(home):
            print("Opened the existing Forge for this home with its original settings.")
            return
    programs = check_programs(root, manifest)
    commit = manifest["commit"]
    guide = bootstrap.SelectedGuideRuntime(gateway=programs["rpc_gateway"], version=version,
        core_version=version, meta_source=commit, core_source=commit, foreground_terminal=True, **route)
    bootstrap.configure_selected_guide_runtime(guide)

    # Import the server only after selecting its runtime, credentials and state.
    colony_env = dict(os.environ)
    from launchkit import owned_worker, server
    owned_worker.select_worker_import_roots(root)
    from meerkat_meta import Meta
    if not callable(Meta.builder) or not server.forge_release() or server.STUDIO_ROOT != home:
        raise ValueError("The bundled Forge server was unable to initialize.")
    if args.prepare_only:
        # The sample trial, implementation and deployment run in fresh
        # interpreters. Check their complete imports without starting work.
        probe = ("from launchkit import rehearsal_worker, implementation_worker, deployment_worker; "
                 "from meerkat_meta import Meta")
        subprocess.run(owned_worker.worker_command("-c", probe), cwd=home, check=True,
                       env=child_environment(os.environ, inherit_provider=False), timeout=45)
        verify_bundle(root)
        if args.install_shortcut:
            from launchkit.colony_shortcut import install_shortcut
            command = [sys.executable, "-I", "-B", "-S", str(root / "launch.py"), "serve", "--colony",
                       "--home", str(home)]
            path = install_shortcut(args, command, home)
            print(f"Open Meerkat Forge from your applications. Installed {path}")
            return
        print(f"Prepared Core/Meta {version} from {commit}. No team started.")
        for label, name in (("GATEWAY", "rpc_gateway"), ("COLONY", "meerkat-colony"), ("CONNECT", "meerkat-connect")):
            print(f"{label}={shlex.quote(str(programs[name].path))}")
        return
    asyncio.run(local_team.serve(programs["meerkat-colony"], args.colony_config, args.port,
                                 find_reads=args.find_reads, web_search=args.web_search, exa_search=args.exa_search,
                                 colony_env=colony_env, browser_mode=browser))


def main():
    if (sys.implementation.name != "cpython" or sys.version_info[:2] != (3, 12)
            or not (sys.flags.isolated and sys.flags.no_site and sys.dont_write_bytecode)):
        if sys.platform == "win32":
            raise SystemExit("Run Windows x64 CPython 3.12 with -I -B -S launch.py.")
        raise SystemExit("Run ./meta-forge with CPython 3.12. Set PYTHON_BIN to its absolute path.")
    os.umask(0o077)
    try:
        run(arguments(sys.argv[1:]))
    except KeyboardInterrupt:
        pass
    except (OSError, ValueError, RuntimeError, ImportError, subprocess.SubprocessError) as error:
        raise SystemExit(f"meta-forge: {error}") from None


if __name__ == "__main__":
    main()
