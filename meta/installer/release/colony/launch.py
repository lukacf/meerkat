"""Start a verified colony download. Authenticate the archive before unpacking."""

from __future__ import annotations

import argparse
import asyncio
import hashlib
from importlib import metadata
import json
import os
from pathlib import Path
import platform
import re
import shlex
import stat
import subprocess
import sys


EXECUTABLES = {"meta-forge", "bin/rpc_gateway", "bin/meerkat-connect", "bin/meerkat-colony"}
REQUIRED = EXECUTABLES | {
    "launch.py", "launchkit/__init__.py", "python/meerkat_meta/__init__.py", "pyproject.toml",
    "web/freeform-animation.mjs", "web/dist/index.html", "web/dist/app.js", "web/dist/app.css",
}


def unique_object(pairs):
    result = dict(pairs)
    if len(result) != len(pairs):
        raise ValueError("Duplicate field in the colony manifest.")
    return result


def checked_file(path, *, manifest=False, executable=False):
    descriptor = os.open(path, os.O_RDONLY | os.O_NONBLOCK | os.O_NOFOLLOW)
    with os.fdopen(descriptor, "rb") as stream:
        info = os.fstat(descriptor)
        modes = {0o500, 0o700} if executable else {0o400, 0o600}
        if (not stat.S_ISREG(info.st_mode) or info.st_nlink != 1 or info.st_uid != os.getuid()
                or stat.S_IMODE(info.st_mode) not in modes):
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
    """Check the entire extracted tree before importing any code from it."""
    if not root.is_absolute() or root.resolve(strict=True) != root:
        raise ValueError("Use the absolute, original colony folder without links.")
    manifest = checked_file(root / "manifest.json", manifest=True)
    if (type(manifest) is not dict or manifest.keys() != {"schema", "version", "commit", "target", "files"}
            or type(manifest["schema"]) is not int or manifest["schema"] != 1
            or not isinstance(manifest["version"], str)
            or not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", manifest["version"])
            or not isinstance(manifest["commit"], str) or not re.fullmatch("[0-9a-f]{40}", manifest["commit"])
            or type(manifest["files"]) is not dict or not REQUIRED <= manifest["files"].keys()):
        raise ValueError("Invalid or incomplete colony manifest.")
    # Resolve the host before importing anything from the unverified bundle.
    target = {
        ("linux", "x86_64"): "linux-x86_64",
        ("linux", "aarch64"): "linux-arm64",
        ("darwin", "arm64"): "macos-arm64",
        ("darwin", "x86_64"): "macos-x86_64",
    }.get((sys.platform, platform.machine()))
    if not target or manifest["target"] != target:
        raise ValueError("Choose the colony download for this operating system and CPU.")
    files = manifest["files"]
    directories = {root}
    for name, pin in files.items():
        relative = Path(name)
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
        if (directory not in directories or not stat.S_ISDIR(info.st_mode) or info.st_uid != os.getuid()
                or info.st_mode & 0o022):
            raise ValueError("Unexpected or writable colony directory.")
        for entry in directory.iterdir():
            name = entry.relative_to(root).as_posix()
            mode = entry.lstat().st_mode
            if stat.S_ISDIR(mode):
                pending.append(entry)
            elif name != "manifest.json":
                if not stat.S_ISREG(mode) or name not in files:
                    raise ValueError(f"Unexpected colony entry: {name!r}")
                if checked_file(entry, executable=name in EXECUTABLES) != files[name]:
                    raise ValueError(f"Colony file differs from its digest or size: {name!r}")
                seen.add(name)
    if seen != files.keys():
        raise ValueError("Missing colony files. Unpack a fresh copy of the verified download.")
    return manifest


def private_home(root: Path, requested: Path | None) -> Path:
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
    parser = argparse.ArgumentParser(prog="meta-forge", allow_abbrev=False,
        epilog="Use ./meta-forge --version to show the downloaded release, platform and source commit.",
        description="Run './meta-forge serve --colony' for the local Guide and browser setup. "
                    "For a single agent, run './bin/meerkat-connect agent --help'.")
    parser.add_argument("command", choices=["serve"])
    parser.add_argument("--colony", action="store_true", required=True, help="open the local colony in your browser")
    parser.add_argument("--terminal", action="store_true", help="review and run the team in this terminal")
    parser.add_argument("--install-shortcut", action="store_true",
                        help="check the download and install Meerkat Forge in your applications menu, then exit")
    parser.add_argument("--prepare-only", action="store_true", help="check the download without starting a team")
    parser.add_argument("--home", type=Path, help="private state folder (default: ~/.local/share/meerkat/forge-colony)")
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
        key = f"bin/{name}"
        pin = ExactFile(root / key, manifest["files"][key]["sha256"])
        pin.verify(executable=True)
        try:
            result = subprocess.run([pin.path, *options], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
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
    manifest = verify_bundle(root)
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
