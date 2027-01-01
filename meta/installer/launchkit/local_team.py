"""Serve local Forge with a foreground terminal for opening accepted teams."""

from __future__ import annotations

import argparse
import asyncio
from concurrent.futures import Future
from contextlib import closing, nullcontext
from dataclasses import dataclass
import errno
import hashlib
import os
from pathlib import Path
import re
import shlex
import signal
import socket
import sys
from threading import Lock
from uuid import uuid4

from fastapi import HTTPException, Request

from .blueprint import ID, parse_blueprint_json
from .cli.client import DEFAULT_PORT
from .meta_host_startup import ExactFile
from .portable_team import UnsupportedTeam, export_team
from .projects import DraftConflict

if os.name == "nt":
    from . import windows_private_storage as _windows
else:
    _windows = None

MAX_TEAM_BYTES = 1 << 20


def check_size(content: bytes):
    if len(content) > MAX_TEAM_BYTES:
        raise UnsupportedTeam("This team exceeds the local review limit. Use the file handoff.")


def preview_check(plan) -> dict:
    """A compiler observation for the Guide. No provider or service readiness is inferred."""
    label = "Local colony export"
    try:
        check_size(export_team(plan))
    except UnsupportedTeam as error:
        return {"label": label, "status": "unavailable", "detail": str(error)}
    except ValueError:
        return {"label": label, "status": "unavailable",
                "detail": "Check the member requirements for the local handoff."}
    return {"label": label, "status": "available",
            "detail": "The team fits local review. Model settings and service reads still need destination checks."}


@dataclass(frozen=True)
class DailyDraft:
    """One unsaved suggestion for the native operator's existing calendar review."""

    flow: str
    time: str
    timezone: str

    @classmethod
    def parse(cls, value: object) -> DailyDraft:
        if (not isinstance(value, dict) or set(value) != {"flow", "time", "timezone"}
                or not all(isinstance(item, str) for item in value.values())):
            raise ValueError
        # Only transport bounded, separate command arguments. Core resolves
        # the zone and owns schedule validation, persistence and execution.
        if (not re.fullmatch(ID, value["flow"])
                or not re.fullmatch(r"(?:[01][0-9]|2[0-3]):[0-5][0-9]", value["time"])
                or not re.fullmatch(r"[A-Za-z][A-Za-z0-9/_+-]{0,127}", value["timezone"])
                or "" in value["timezone"].split("/")):
            raise ValueError
        return cls(**value)


@dataclass(frozen=True)
class SelectedTeam:
    identity: str
    version: int
    project: str
    digest: str
    content: bytes
    daily: DailyDraft | None = None


@dataclass(frozen=True)
class Finder:
    """Host choice shared by the terminal command and its browser preview."""

    model: str
    search: str

    def __post_init__(self):
        if not valid_model_id(self.model) or self.search not in ("model", "core", "exa"):
            raise ValueError("Choose one Finder model and search mode.")

    @classmethod
    def selected(cls, model: str | None, web_search: bool, exa_search: bool) -> Finder | None:
        if web_search and exa_search or (web_search or exa_search) and model is None:
            raise ValueError("Search requires a Finder model and one search route.")
        if model is None:
            return None
        return cls(model, "exa" if exa_search else "core" if web_search else "model")

    def arguments(self) -> list[str]:
        extra = {"model": [], "core": ["--web-search"], "exa": ["--exa-search"]}
        return ["--find-reads", self.model, *extra[self.search]]


class Terminal:
    """One foreground operator. A selection conveys no approval."""

    def __init__(self, finder: Finder | None = None):
        self._finder = finder
        self._lock = Lock()
        self._selection = Future()
        self._pending: SelectedTeam | None = None

    @property
    def finder(self) -> Finder | None:
        return self._finder

    @property
    def pending(self) -> SelectedTeam | None:
        with self._lock:
            return self._pending

    def offer(self, selected: SelectedTeam):
        with self._lock:
            if self._pending is not None:
                raise DraftConflict("Finish the current terminal review or close the running team first.")
            self._pending = selected

    def ready(self, selected: SelectedTeam):
        with self._lock:
            if self._pending is not selected:
                raise RuntimeError("Unexpected terminal selection.")
            self._selection.set_result(selected)

    async def take(self) -> SelectedTeam:
        with self._lock:
            selection = self._selection
        return await asyncio.shield(asyncio.wrap_future(selection))

    def finish(self, selected: SelectedTeam):
        with self._lock:
            if self._pending is not selected:
                raise RuntimeError("Unexpected terminal selection.")
            self._pending = None
            if self._selection.done():
                self._selection = Future()


def selected_team(state, identity: str, version: int, digest: str, daily: DailyDraft | None = None) -> SelectedTeam:
    """Validate the exact accepted revision while the Guide store holds admission."""
    if (state.get("id") != identity or state.get("version") != version
            or state.get("status") != "ready" or state.get("proposal") is not None
            or (state.get("operation") or {}).get("status") == "running"):
        raise DraftConflict("Apply your design and review the current team again.")
    content = export_team(state["blueprint"])
    try:
        check_size(content)
    except UnsupportedTeam as error:
        raise DraftConflict(str(error)) from None
    if hashlib.sha256(content).hexdigest() != digest:
        raise DraftConflict("This review no longer matches the saved team.")
    project = state["blueprint"]["project"]["slug"]
    if daily and not any(flow["id"] == daily.flow for flow in state["blueprint"].get("flows", [])):
        raise DraftConflict("Choose a workflow from the current team.")
    return SelectedTeam(identity, version, project, digest, content, daily)


def _select(store, terminal: Terminal, identity: str, version: int, digest: str, daily: DailyDraft | None):
    # Never start a process under the saved Guide's writer reservation.
    reserved = None
    try:
        with store.build_admission(identity) as state:
            team = selected_team(state, identity, version, digest, daily)
            terminal.offer(team)
            reserved = team
    except BaseException:
        if reserved is not None:
            terminal.finish(reserved)
        raise
    terminal.ready(team)


async def send_to_terminal(request: Request, identity: str, store):
    terminal = getattr(request.app.state, "local_team_terminal", None)
    if terminal is None:
        raise HTTPException(404, "This Forge has no local team terminal.")
    if (not request.client or request.client.host != "127.0.0.1"
            or request.url.scheme != "http" or request.url.hostname != "127.0.0.1"
            or request.headers.getlist("origin") != [f"http://{request.url.netloc}"]):
        raise HTTPException(403, "Use the local Forge address printed in your terminal.")
    try:
        raw = await request.body()
        if len(raw) > 512 or request.headers.get("content-type", "").split(";")[0].strip().lower() != "application/json":
            raise ValueError
        body = parse_blueprint_json(raw)
        if (set(body) not in ({"version", "sha256"}, {"version", "sha256", "daily"})
                or type(body["version"]) is not int
                or body["version"] < 1 or not isinstance(body["sha256"], str)
                or not re.fullmatch("[0-9a-f]{64}", body["sha256"])):
            raise ValueError
        daily = DailyDraft.parse(body["daily"]) if "daily" in body else None
        store.identity(identity)
    except (ValueError, RecursionError):
        raise HTTPException(
            422, "Expected the saved version, reviewed team digest and optionally one daily start time."
        ) from None
    try:
        await asyncio.to_thread(_select, store, terminal, identity, body["version"], body["sha256"], daily)
    except DraftConflict as error:
        raise HTTPException(409, str(error)) from None
    except (ValueError, KeyError, TypeError, RecursionError):
        raise HTTPException(409, "Review the accepted portable team again.") from None
    return {"status": "sent_to_terminal"}


def _retain_windows(root: Path, path: Path, content: bytes):
    # Never recreate the original Forge home on a later browser command.
    with (_windows.hold_private_directory(root, create=False),
          _windows.hold_private_directory(path.parent, create=True)):
        try:
            saved, _ = _windows.read_private(path, limit=MAX_TEAM_BYTES)
        except FileNotFoundError:
            # A crash must not leave a partial export at its reviewed name.
            # On Windows rename publishes atomically and refuses replacement.
            pending = path.parent / f".team-{uuid4().hex}.pending"
            _windows.create_private(pending, content)
            try:
                os.rename(pending, path)
            except FileExistsError:
                pending.unlink()
            except BaseException:
                pending.unlink(missing_ok=True)
                raise
            saved, _ = _windows.read_private(path, limit=MAX_TEAM_BYTES)
        if saved != content:
            raise ValueError("Team bytes do not match the approved SHA-256.")


def retained_file(root: Path, team: SelectedTeam) -> Path:
    """Keep exact bytes so a later launch can run independently of Forge."""
    check_size(team.content)
    if not team.content or hashlib.sha256(team.content).hexdigest() != team.digest:
        raise ValueError("Team bytes do not match the approved SHA-256.")
    folder = root / "local-teams"
    path = folder / f"{team.digest}.team.json"
    if _windows is not None:
        _retain_windows(root, path, team.content)
        return path

    from .portable_distribution import publish_bytes, verify

    folder.mkdir(mode=0o700, parents=True, exist_ok=True)
    if folder.is_symlink() or folder.stat().st_uid != os.getuid() or folder.stat().st_mode & 0o077:
        raise ValueError("Expected a private local team directory.")
    try:
        publish_bytes(team.content, path)
    except FileExistsError:
        verify(path, team.digest)
    return path


async def _stop_operator(process: asyncio.subprocess.Process):
    # Ctrl-C normally reached this foreground child too. Give the native
    # operator time to withdraw a hold and drain its scheduler. On a direct
    # parent shutdown, request that cleanup before escalating.
    for request, timeout in ((None, 3), (signal.SIGINT, 20), (signal.SIGTERM, 5)):
        if process.returncode is not None:
            return
        if request is not None:
            try:
                process.send_signal(request)
            except ProcessLookupError:
                break
        try:
            await asyncio.wait_for(process.wait(), timeout)
            return
        except TimeoutError:
            pass
    if process.returncode is None:
        try:
            process.kill()
        except ProcessLookupError:
            pass
    await process.wait()


async def operate(terminal: Terminal, root: Path, operator: Path | ExactFile, config: Path | None,
                  read_catalog: tuple[Path, str] | None = None, playtest_runner: Path | None = None,
                  *, colony_env: dict[str, str] | None = None):
    """Only the local process owner supplies the executable, settings and terminal."""
    if colony_env is None:
        from .cli.commands.host import child_environment
        colony_env = child_environment(os.environ, inherit_provider=False)
    while True:
        team = await terminal.take()
        try:
            path = await asyncio.to_thread(retained_file, root, team)
            if isinstance(operator, ExactFile):
                await asyncio.to_thread(operator.verify, executable=True)
                executable = operator.path
            else:
                executable = operator
            args = [executable, "open", path, "--review-local", team.project, team.digest]
            if config is not None:
                args.extend(["--meerkat-config", config])
            if read_catalog is not None:
                args.extend(["--read-catalog", *read_catalog])
            if playtest_runner is not None:
                args.extend(["--playtest-runner", playtest_runner])
            if terminal.finder is not None:
                args.extend(terminal.finder.arguments())
            if team.daily is not None:
                args.extend(["--review-daily", team.daily.time, team.daily.timezone, team.daily.flow])
            print(f"Forge setup {team.identity} · revision {team.version}\nTeam file {str(path)!r}", flush=True)
            process = await asyncio.create_subprocess_exec(*args, env=colony_env)
            try:
                code = await process.wait()
            except asyncio.CancelledError:
                await _stop_operator(process)
                raise
            print(f"Team operator exited with status {code}. Choose Review team JSON in Forge to open again.", flush=True)
            if code:
                print("To retry independently of Forge, use this command with your original reviewed settings "
                      "and any external --add-reads and --add-reads-sha256 pairs.", flush=True)
                print(shlex.join([str(executable), "open", str(path)]), flush=True)
        except (OSError, ValueError) as error:
            print(f"Could not open the local team. Check the selected operator and private team directory. {error!r}",
                  file=sys.stderr, flush=True)
        finally:
            terminal.finish(team)


def _listen_loopback(port: int) -> socket.socket:
    address = ("127.0.0.1", port)
    if _windows is None:
        return socket.create_server(address)
    listener = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    try:
        listener.setsockopt(socket.SOL_SOCKET, socket.SO_EXCLUSIVEADDRUSE, 1)
        try:
            listener.bind(address)
        except OSError as error:
            # Winsock may report WSAEACCES for a port another exclusive
            # listener owns, or WSAEADDRINUSE for a regular bind conflict.
            if getattr(error, "winerror", None) in (10013, 10048):
                raise OSError(errno.EADDRINUSE, "Local port unavailable.") from error
            raise
        listener.listen()
        return listener
    except BaseException:
        listener.close()
        raise


def _browser_listener(port: int | None) -> socket.socket:
    # Keep the selected socket through startup. Checking availability and
    # binding again could give a different application the browser handoff.
    try:
        return _listen_loopback(DEFAULT_PORT if port is None else port)
    except OSError as error:
        if error.errno != errno.EADDRINUSE:
            raise
        if port is not None:
            raise ValueError(f"Local port {port} is already in use. Choose another --port or omit it.") from error
    return _listen_loopback(0)


async def serve(operator: Path | ExactFile, config: Path | None, port: int | None, read_catalog: tuple[Path, str] | None = None,
                playtest_runner: Path | None = None, find_reads: str | None = None, web_search: bool = False,
                exa_search: bool = False, *, colony_env: dict[str, str] | None = None,
                browser_mode: bool = False):
    # Importing the server restores Guide settings into the process. The
    # colony keeps the operator's original, separately selected credentials.
    colony_env = dict(os.environ if colony_env is None else colony_env)
    if browser_mode:
        from .colony_browser_session import ColonyBrowserSession, require_browser_host
        require_browser_host()
    import uvicorn
    from .server import STUDIO_ROOT, app

    def server_for(selected_port):
        return uvicorn.Server(uvicorn.Config(app, host="127.0.0.1", port=selected_port, proxy_headers=False,
                                             access_log=False, log_level="warning", timeout_graceful_shutdown=20))

    if browser_mode:
        if any((read_catalog, playtest_runner, find_reads, web_search, exa_search)):
            raise ValueError("These setup options require the terminal operator.")
        from .browser_colony import BrowserColony
        from .colony_client import ColonyClient, ColonyError
        from .server import architect

        home = _windows.hold_private_directory(STUDIO_ROOT, create=False) if _windows is not None else nullcontext()
        with (home, _browser_listener(port) as listener,
              closing(ColonyBrowserSession(listener.getsockname()[1], STUDIO_ROOT)) as session):
            port = listener.getsockname()[1]
            colony_env["META_FORGE_PORT"] = str(port)
            http = server_for(port)
            client = ColonyClient(STUDIO_ROOT, operator, config, colony_env=colony_env)
            try:
                models = await client.guide_models()
            except ColonyError:
                # Older hosts can still manage deployments. Never substitute a
                # different model for a saved selection we cannot check.
                models = {}
            host = BrowserColony(client)

            def browser_opened(task):
                # Failure to open the browser must not leave an inaccessible server.
                if not task.cancelled() and task.exception() is not None:
                    http.should_exit = True

            opening = asyncio.create_task(session.open_when_ready(http))
            try:
                opening.add_done_callback(browser_opened)
                architect.guide_model_choices = models
                app.state.colony_browser = session
                app.state.browser_colony = host
                await http.serve(sockets=[listener])
                if opening.done():
                    await opening
            finally:
                # Fence reopens immediately, keeping the launcher claimed
                # until all in-flight browser work has drained.
                session.request_quit()
                opening.cancel()
                await asyncio.gather(opening, return_exceptions=True)
                if getattr(app.state, "colony_browser", None) is session:
                    del app.state.colony_browser
                if getattr(app.state, "browser_colony", None) is host:
                    del app.state.browser_colony
                    architect.guide_model_choices = None
                await host.close()
        return

    if port is None:
        port = DEFAULT_PORT
    http = server_for(port)
    terminal = Terminal(Finder.selected(find_reads, web_search, exa_search))
    app.state.local_team_terminal = terminal
    print(f"Open http://127.0.0.1:{port} and review a saved team. Leave this terminal open.", flush=True)
    worker = asyncio.create_task(operate(terminal, STUDIO_ROOT, operator, config, read_catalog, playtest_runner,
                                         colony_env=colony_env))
    # A failed receiver must never leave the browser offering a dead terminal.
    def receiver_stopped(_):
        http.should_exit = True

    worker.add_done_callback(receiver_stopped)
    try:
        await http.serve()
    finally:
        del app.state.local_team_terminal
        worker.cancel()
        try:
            await worker
        except asyncio.CancelledError:
            pass


def valid_model_id(value: str) -> bool:
    return (bool(value) and not value.startswith("-") and value.isprintable()
            and not any(char.isspace() for char in value) and len(value.encode("utf-8")) <= 256)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--operator", type=Path, required=True, help="Trusted meerkat-colony executable.")
    parser.add_argument("--meerkat-config", type=Path, help="Local model settings for the team operator.")
    parser.add_argument("--read-catalog", nargs=2, action="append", metavar=("FILE", "SHA256"),
                        help="Local read catalog and its SHA-256. The operator verifies it for new deployments.")
    parser.add_argument("--playtest-runner", type=Path, action="append", metavar="ABSOLUTE_EXECUTABLE",
                        help="Trusted local playtest executable for the terminal operator.")
    parser.add_argument("--find-reads", action="append", metavar="MODEL",
                        help="Let the terminal operator request research on missing startup reads with this model.")
    search = parser.add_mutually_exclusive_group()
    search.add_argument("--web-search", action="count", default=0,
                        help="Allow Core web search for terminal research requests. Requires --find-reads.")
    search.add_argument("--exa-search", action="count", default=0,
                        help="Ask Exa once for public evidence per confirmed request. Requires --find-reads.")
    parser.add_argument("--port", type=int, default=8787)
    args = parser.parse_args()
    if not sys.stdin.isatty() or not sys.stdout.isatty() or not sys.stderr.isatty():
        parser.error("Use a trusted interactive terminal for local team review.")
    if not 1 <= args.port <= 65535:
        parser.error("Choose a local TCP port from 1 to 65535.")
    operator = args.operator.resolve()
    config = args.meerkat_config.resolve() if args.meerkat_config else None
    if not operator.is_file() or not os.access(operator, os.X_OK):
        parser.error("Choose an executable meerkat-colony file.")
    if config is not None and not config.is_file():
        parser.error("Choose a local model configuration file.")
    read_catalog = None
    if args.read_catalog:
        if len(args.read_catalog) != 1:
            parser.error("Supply only one --read-catalog FILE SHA256 pair.")
        filename, digest = args.read_catalog[0]
        if not re.fullmatch("[0-9a-f]{64}", digest):
            parser.error("Use 64 lowercase hexadecimal digits for the read catalog SHA-256.")
        try:
            catalog = Path(filename).resolve(strict=True)
        except (OSError, RuntimeError):
            parser.error("Choose an existing local read catalog file.")
        if not catalog.is_file():
            parser.error("Choose a regular file for the read catalog.")
        read_catalog = (catalog, digest)
    playtest_runner = None
    if args.playtest_runner:
        if len(args.playtest_runner) != 1:
            parser.error("Supply only one --playtest-runner ABSOLUTE_EXECUTABLE.")
        runner = args.playtest_runner[0]
        if not runner.is_absolute():
            parser.error("Use an absolute path for --playtest-runner.")
        try:
            playtest_runner = runner.resolve(strict=True)
        except (OSError, RuntimeError, ValueError):
            parser.error("Choose an existing local playtest runner.")
        if not playtest_runner.is_file() or not os.access(playtest_runner, os.X_OK):
            parser.error("Choose an executable file for --playtest-runner.")
    find_reads = None
    if args.find_reads:
        if len(args.find_reads) != 1:
            parser.error("Supply only one --find-reads MODEL.")
        find_reads = args.find_reads[0]
        if not valid_model_id(find_reads):
            parser.error("Use one visible model ID without whitespace, up to 256 UTF-8 bytes.")
    if args.web_search > 1 or args.exa_search > 1:
        parser.error("Supply the search flag only once.")
    if (args.web_search or args.exa_search) and find_reads is None:
        parser.error("--web-search and --exa-search each require --find-reads MODEL.")
    try:
        asyncio.run(serve(operator, config, args.port, read_catalog, playtest_runner, find_reads,
                          bool(args.web_search), bool(args.exa_search)))
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
