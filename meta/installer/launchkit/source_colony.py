"""Install the Guide, colony host and Connect CLI from one trusted source checkout."""

from __future__ import annotations

import argparse
import asyncio
import hashlib
from importlib import metadata, util
import json
import os
from pathlib import Path
import shlex
import shutil
import stat
import subprocess
import sys
import tempfile

from . import bootstrap, guide_sdk
from .colony_shortcut import install_shortcut
from .cli.commands.host import child_environment
from .colony_guide import add_guide_host, guide_inputs
from .meta_host_startup import ExactFile, MAX_EXECUTABLE_BYTES
from .startup_state import saved_state_root


FORGE = Path(__file__).resolve().parents[1]
ROOT = FORGE.parents[1]
TARGETS = {
    "rpc_gateway": "meta/crates/meerkat-meta",
    "meerkat-colony": "connect/crates/meerkat-connect",
    "meerkat-connect": "connect/crates/meerkat-connect",
}


def checkout(git_program="git"):
    if ((FORGE / "standalone-manifest.json").exists() or not (ROOT / "scripts/repo-cargo").is_file()
            or os.environ.get("META_FORGE_APPLICATION_HOST_FACTORY")):
        raise ValueError("Use --colony in a clean Meerkat Git checkout without a packaged or custom "
                         "application host. See meta/installer/COLONY.md there.")
    spec = util.find_spec("meerkat_meta")
    if (spec is None or not spec.origin
            or Path(spec.origin).resolve().parent != ROOT / "meta/sdk/python/meerkat_meta"
            or metadata.version(guide_sdk.DISTRIBUTION) != guide_sdk.SELECTED_VERSION
            or not all((FORGE / "web/dist" / asset).is_file() for asset in ("index.html", "app.js", "app.css"))):
        raise ValueError("Prepare this checkout with bash start.sh --prepare-only in meta/installer.")
    # The Guide selection names a real Meta/Core source revision. Never
    # attribute local edits to the committed gateway.
    env = child_environment(os.environ, inherit_provider=False)
    def git(*args):
        return subprocess.check_output([git_program, *args], cwd=ROOT, env=env, text=True).strip()

    commit = git("rev-parse", "--verify", "HEAD")
    if git("status", "--porcelain", "--untracked-files=normal", "--", "crates", "meta/crates",
           "meta/sdk/python", "connect/crates", "Cargo.toml", "Cargo.lock"):
        raise ValueError("Use a committed Meta, Core and Connect checkout to identify the build.")
    return commit


def artifacts(lines, *, windows=False):
    suffix = ".exe" if windows else ""
    selected = {}
    for line in lines:
        message = json.loads(line)
        if message.get("reason") != "compiler-artifact" or not message.get("executable"):
            continue
        target = message["target"]
        name = target["name"]
        if name not in TARGETS:
            continue
        path = Path(message["executable"])
        if (name in selected or target["kind"] != ["bin"] or message["profile"]["test"]
                or message["manifest_path"] != str(ROOT / TARGETS[name] / "Cargo.toml")
                or not path.is_absolute() or path.name != name + suffix
                or not path.is_file() or path.is_symlink() or not os.access(path, os.X_OK)):
            raise ValueError("Unexpected colony build artifact.")
        selected[name] = path
    if selected.keys() != TARGETS.keys():
        raise ValueError("The build did not produce the Guide, colony host and Connect CLI.")
    return selected


def native_build_command(*, release):
    command = [ROOT / "scripts/repo-cargo", "build", "--locked", "--message-format=json-render-diagnostics",
               "-p", "meerkat-connect", "-p", "meerkat-meta", "--no-default-features",
               "--features", "meerkat-connect/colony-host,meerkat-connect/agent-cli",
               *[arg for name in TARGETS for arg in ("--bin", name)]]
    if release:
        command.extend(["--profile", "release-meta"])
    return command


def build(*, release=False):
    env = child_environment(os.environ, inherit_provider=False)
    env.update(CARGO_PROFILE_DEV_DEBUG="0", CARGO_INCREMENTAL="0")
    subprocess.run(["npm", "--prefix", "web", "run", "build", "--silent"], cwd=FORGE, env=env, check=True)
    command = native_build_command(release=release)
    with tempfile.TemporaryFile(mode="w+t") as messages:
        subprocess.run(command, check=True, cwd=ROOT, env=env, stdout=messages)
        messages.seek(0)
        return artifacts(messages)


def check_tools_directory(directory):
    info = directory.lstat()
    if (not stat.S_ISDIR(info.st_mode) or info.st_uid != os.getuid() or info.st_mode & 0o077
            or directory.resolve() != directory):
        raise ValueError("Use a private Forge tools directory.")


def retain(source, directory):
    # Cargo's output is mutable and can be hard-linked to the build cache.
    # Keep an independent private executable while a background colony runs.
    directory.mkdir(mode=0o700, parents=True, exist_ok=True)
    check_tools_directory(directory)
    with source.open("rb") as stream:
        before = os.fstat(stream.fileno())
        if (not stat.S_ISREG(before.st_mode) or before.st_uid != os.getuid()
                or not before.st_mode & stat.S_IXUSR or not 0 < before.st_size <= MAX_EXECUTABLE_BYTES):
            raise ValueError("Expected an owned executable of at most 1 GiB.")
        digest = hashlib.file_digest(stream, "sha256").hexdigest()
        path = directory / f"{source.name}-{digest}"
        if not path.exists():
            stream.seek(0)
            with tempfile.NamedTemporaryFile(dir=directory) as copy:
                while chunk := stream.read(1024 * 1024):
                    copy.write(chunk)
                copy.flush()
                os.fchmod(copy.fileno(), 0o500)
                os.fsync(copy.fileno())
                try:
                    os.link(copy.name, path)
                except FileExistsError:
                    pass
    selected = ExactFile(path, digest)
    selected.verify(executable=True)
    return selected


def prepare(guide_host=None, *, installed_build=None, installed_git=None):
    route = guide_inputs(guide_host)
    commit = checkout(installed_git) if installed_git else checkout()
    directory = saved_state_root(FORGE / ".studio") / "colony-tools"
    if installed_build is None:
        print("Building the Guide, colony host and Connect CLI from this checkout…", flush=True)
        outputs = build()
        if checkout() != commit:
            raise ValueError("The checkout changed during the build. Start again with a stable revision.")
        gateway, operator, connect = (retain(outputs[name], directory) for name in TARGETS)
    else:
        # A desktop launch needs neither npm nor the Rust toolchain in PATH.
        # Recheck the checkout and the exact private copies chosen at installation.
        revision, *digests = installed_build
        if revision != commit:
            raise ValueError("This checkout changed. Install the Meerkat Forge shortcut again.")
        check_tools_directory(directory)
        gateway, operator, connect = (
            ExactFile(directory / f"{name}-{digest}", digest)
            for name, digest in zip(TARGETS, digests, strict=True))
        for pin in (gateway, operator, connect):
            pin.verify(executable=True)
    guide = bootstrap.SelectedGuideRuntime(gateway=gateway, version=guide_sdk.SELECTED_VERSION,
        core_version=guide_sdk.declared_core_version(), meta_source=commit, core_source=commit, foreground_terminal=True,
        **route)
    return guide, operator, connect


def main():
    from .local_team import serve, valid_model_id

    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--prepare-only", action="store_true")
    parser.add_argument("--terminal", action="store_true")
    parser.add_argument("--install-shortcut", action="store_true")
    parser.add_argument("--installed-git", type=Path, help=argparse.SUPPRESS)
    parser.add_argument("--installed-build", nargs=4, help=argparse.SUPPRESS)
    parser.add_argument("--port", type=int)
    add_guide_host(parser)
    parser.add_argument("--colony-config", type=Path)
    parser.add_argument("--find-reads")
    search = parser.add_mutually_exclusive_group()
    search.add_argument("--web-search", action="store_true")
    search.add_argument("--exa-search", action="store_true")
    args = parser.parse_args()
    if args.installed_git is not None and (not args.installed_build or not args.installed_git.is_absolute()):
        parser.error("Install the Forge shortcut again to select Git.")
    if args.colony_config is not None and (not args.colony_config.is_absolute() or not args.colony_config.is_file()):
        parser.error("Choose an existing local model configuration for the colony.")
    if args.port is not None and not 1 <= args.port <= 65535:
        parser.error("Choose a port from 1 to 65535.")
    if ((args.find_reads is not None and not valid_model_id(args.find_reads))
            or (args.web_search or args.exa_search) and not args.find_reads):
        parser.error("Choose one model ID for Connect research.")
    browser = not args.terminal and args.find_reads is None
    if args.install_shortcut and not browser:
        parser.error("Install the browser shortcut without terminal review.")
    streams = (sys.stdin, sys.stdout, sys.stderr)
    if not browser and not args.prepare_only and not all(stream and stream.isatty() for stream in streams):
        parser.error("Use an interactive terminal for local colony review.")
    if browser:
        from .colony_browser_session import reopen_colony_browser, require_browser_host
        try:
            require_browser_host()
        except ValueError as exc:
            parser.error(str(exc))
    os.umask(0o077)
    os.chdir(FORGE)
    try:
        if args.installed_build is not None:
            # The shortcut invokes this module directly in the installed venv.
            allowed = child_environment(os.environ, inherit_provider=False)
            for key in set(os.environ) - allowed.keys():
                del os.environ[key]
        home = saved_state_root(FORGE / ".studio")
        if browser and not (args.prepare_only or args.install_shortcut) and reopen_colony_browser(home):
            print("Opened the existing Forge for this home with its original settings.")
            return
        guide, operator, connect = prepare(args.guide_host, installed_build=args.installed_build,
                                           installed_git=args.installed_git)
        if args.install_shortcut:
            # A desktop PATH may omit Homebrew or the user's Git installation.
            # Keep only this executable, never the shell's search path.
            git = shutil.which("git")
            if not git:
                raise ValueError("Install Git before preparing the Forge shortcut.")
            command = [sys.executable, "-B", "-I", "-m", "launchkit.source_colony",
                       "--installed-git", os.path.abspath(git), "--installed-build",
                       guide.meta_source, guide.gateway.sha256, operator.sha256, connect.sha256]
            path = install_shortcut(args, command, home)
            print(f"Open Meerkat Forge from your applications. Installed {path}")
            return
        if args.prepare_only:
            print(f"Prepared Core/Meta {guide.version} from {guide.meta_source}. No team started.")
            for name, pin in (("GATEWAY", guide.gateway), ("COLONY", operator), ("CONNECT", connect)):
                print(f"{name}={shlex.quote(str(pin.path))}")
            return
        bootstrap.configure_selected_guide_runtime(guide)
        asyncio.run(serve(operator, args.colony_config, args.port, find_reads=args.find_reads,
                          web_search=args.web_search, exa_search=args.exa_search, browser_mode=browser))
    except KeyboardInterrupt:
        pass
    except (OSError, ValueError, bootstrap.GatewayInstallError, subprocess.CalledProcessError,
            metadata.PackageNotFoundError) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
