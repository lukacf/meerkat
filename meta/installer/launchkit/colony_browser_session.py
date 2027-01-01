"""A local Forge launch authenticates one browser tab for colony controls.

Only the launcher can request another tab. Neither the Unix socket nor the
Windows pipe carries a credential. The OS opener receives only a private file URL.
"""

from __future__ import annotations

import asyncio
from contextlib import suppress
from dataclasses import dataclass
import hashlib
import os
from os import fstat
from os.path import samestat
from pathlib import Path
import re
import secrets
import socket
import stat
import sys
import tempfile
import time

from starlette.requests import Request
from starlette.responses import JSONResponse


_SESSION_PATH = "/api/colony/session"
_QUIT_PATH = _SESSION_PATH + "/quit"
_HEADER = "x-forge-colony"
_TICKET_SECONDS = 120
_REOPEN = b"open-forge\n"
_DESKTOP_ENV = (
    "HOME", "USER", "LOGNAME", "LANG", "DISPLAY", "WAYLAND_DISPLAY", "XAUTHORITY",
    "DBUS_SESSION_BUS_ADDRESS", "XDG_CURRENT_DESKTOP", "XDG_RUNTIME_DIR", "DESKTOP_SESSION",
    "XDG_SESSION_TYPE", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_DATA_DIRS",
)


def require_browser_host():
    if os.name == "nt":
        # Probe the same process token and storage APIs used for the private
        # launcher before importing the server or restoring Guide settings.
        try:
            from .windows_launcher_storage import user_sid

            if sys.platform == "win32" and not hasattr(os, "startfile"):
                raise OSError("The Windows desktop opener is unavailable.")
            user_sid()
        except (AttributeError, ImportError, OSError) as exc:
            raise ValueError("Use a supported Linux or macOS desktop, or Windows with private launcher storage.") from exc
        return None
    if os.name != "posix" or not hasattr(socket, "AF_UNIX") or not hasattr(asyncio, "start_unix_server"):
        raise ValueError("This host cannot open Forge in a browser. Use a supported Linux or macOS desktop.")
    try:
        import fcntl
    except ImportError:
        raise ValueError("Forge browser launch requires local directory locking.") from None
    return fcntl


def _directory(root: Path, *, create=False) -> Path:
    # Keep the socket within the macOS sun_path limit even for long home paths.
    key = hashlib.sha256(os.fsencode(root.resolve())).hexdigest()[:32]
    folder = Path("/tmp").resolve() / f"forge-{os.getuid()}-{key}"
    if create:
        folder.mkdir(mode=0o700, exist_ok=True)
    info = folder.lstat()
    if not stat.S_ISDIR(info.st_mode) or info.st_uid != os.getuid() or info.st_mode & 0o077:
        raise ValueError("Forge requires a private local launcher directory.")
    return folder


def _claim_directory(folder):
    fcntl = require_browser_host()
    descriptor = os.open(folder, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        fcntl.flock(descriptor, fcntl.LOCK_EX | fcntl.LOCK_NB)
        held = os.fstat(descriptor)
        if (held.st_uid != os.getuid() or held.st_mode & 0o077
                or not os.path.samestat(held, folder.lstat())):
            raise ValueError("Forge requires a private local launcher directory.")
        return descriptor
    except BaseException:
        os.close(descriptor)
        raise


def _remove_owned(path, identity):
    # Invalidate in memory first. A desktop may still hold the temporary
    # file open. Failed cleanup must not prevent release of other resources.
    with suppress(OSError):
        if samestat(path.lstat(), identity):
            path.unlink()


def reopen_colony_browser(root: Path) -> bool:
    """From an installed launcher, ask the existing host for this home to open Forge."""
    require_browser_host()
    if os.name == "nt":
        from .windows_launcher import reopen
        try:
            return reopen(root, _REOPEN)
        except OSError as exc:
            # A transport failure never establishes that the home is free.
            raise ValueError("Forge could not confirm the local Windows launcher. Reopen Forge shortly.") from exc
    try:
        folder = _directory(root)
    except FileNotFoundError:
        return False
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as client:
        client.settimeout(5)
        try:
            client.connect(str(folder / "open.sock"))
        except (FileNotFoundError, ConnectionRefusedError):
            # A starting or draining owner can hold the home without a
            # listener. Only an unclaimed home permits a fresh start.
            try:
                os.close(_claim_directory(folder))
            except BlockingIOError:
                raise ValueError("Forge is starting or stopping. Reopen it shortly.") from None
            return False
        client.sendall(_REOPEN)
        if client.recv(1) != b"1":
            raise ValueError("The running Forge could not open the local browser.")
        return True


def _open_windows_file(path: Path) -> bool:
    # ShellExecute can start a new browser process. Run it under a clean
    # environment without mutating the environment of the serving loop.
    import subprocess

    if (not path.is_absolute() or not re.fullmatch(r"[A-Za-z]:", path.drive)
            or path.suffix.lower() != ".html" or not sys.executable):
        return False
    keys = ("SystemRoot", "WINDIR", "USERPROFILE", "LOCALAPPDATA", "APPDATA", "TEMP", "TMP")
    env = {key: os.environ[key] for key in keys if key in os.environ}
    if not env.get("SystemRoot"):
        return False
    try:
        opened = subprocess.run(
            [sys.executable, "-I", "-S", "-c",
             "import os, sys; os.startfile(sys.argv[1], 'open')", path.as_uri()],
            env=env, creationflags=subprocess.CREATE_NO_WINDOW, timeout=3,
            stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        )
    except (OSError, subprocess.TimeoutExpired):
        # An uncertain handoff must never cause a second launch.
        return False
    return opened.returncode == 0


async def _open_file(path: Path) -> bool:
    if sys.platform == "win32":
        return await asyncio.to_thread(_open_windows_file, path)

    # Do not pass the Guide's model credentials, shell-selected BROWSER or
    # provider configuration to the desktop or any of its child processes.
    env = {key: os.environ[key] for key in _DESKTOP_ENV if key in os.environ}
    env["PATH"] = os.defpath
    command = "/usr/bin/open" if sys.platform == "darwin" else "/usr/bin/xdg-open"
    null = asyncio.subprocess.DEVNULL

    async def spawn(*args):
        return await asyncio.create_subprocess_exec(
            *args, path.as_uri(), env=env, stdin=null, stdout=null, stderr=null, start_new_session=True)

    try:
        process = await spawn(command)
    except FileNotFoundError:
        # Some Linux desktops have GIO without the optional xdg-utils package.
        # Never retry an opener that started and may already have delivered the file.
        if sys.platform != "linux":
            raise
        process = await spawn("/usr/bin/gio", "open")
    try:
        return await asyncio.wait_for(process.wait(), 1) == 0
    except TimeoutError:
        # Some desktop openers stay alive for the lifetime of the browser.
        return True


@dataclass(eq=False, repr=False)
class _LaunchPage:
    path: Path
    identity: os.stat_result
    ticket: str
    deadline: float
    expiry: asyncio.TimerHandle | None = None
    retired: bool = False

    def retire(self):
        if self.retired:
            return
        self.retired = True
        if self.expiry is not None:
            self.expiry.cancel()
            self.expiry = None
        _remove_owned(self.path, self.identity)


class ColonyBrowserSession:
    """One local serving loop. Reopening rotates the session on successful exchange."""

    def __init__(self, port: int, root: Path):
        require_browser_host()
        if type(port) is not int or not 1 <= port <= 65535:
            raise ValueError("Choose a local Forge port.")
        self._root = root
        self._port = port
        self._host = "127.0.0.1" if port == 80 else f"127.0.0.1:{port}"
        self.origin = f"http://{self._host}"
        self._session = None
        self._pending = None
        self._opening = False
        self._endpoint = None
        self._listener = None
        self._lock = None
        self._closed = False
        self._http = None
        self._windows = None
        if os.name == "nt":
            from .windows_launcher import WindowsLauncher

            # Claim the private page directory and first pipe instance before
            # serving HTTP. Only issue pages after this listener is ready.
            try:
                self._windows = WindowsLauncher(root)
            except OSError as exc:
                raise ValueError("Forge could not claim the local Windows launcher. Reopen Forge shortly.") from exc
            self._folder = self._windows.folder

    async def open_when_ready(self, http):
        # A port already occupied by another program must never get our ticket.
        while not http.started and not http.should_exit and not self._closed:
            await asyncio.sleep(0.05)
        if self._closed or getattr(http, "should_exit", False):
            return
        self._http = http
        if self._windows is not None:
            await self._open_windows()
            return
        try:
            self._folder = _directory(self._root, create=True)
            self._lock = _claim_directory(self._folder)
            endpoint = self._folder / "open.sock"
            # Manage cleanup here so only our own endpoint is retired.
            options = {"cleanup_socket": False} if sys.version_info >= (3, 13) else {}
            self._listener = await asyncio.start_unix_server(
                self._reopen, path=endpoint, limit=32, **options)
            self._endpoint = endpoint.lstat()
            if await self._launch():
                return
        except (OSError, ValueError):
            pass
        except BaseException:
            self.close()
            raise
        self.close()
        raise ValueError("Forge could not open a browser. Reopen Forge from the local desktop.")

    async def _open_windows(self):
        try:
            if await self._launch():
                self._windows.serve(_REOPEN, self._launch, self.request_quit)
                return
        except (OSError, ValueError):
            pass
        except BaseException:
            self.request_quit()
            raise
        # Keep exclusive ownership while HTTP drains, even on failed startup.
        self.request_quit()
        raise ValueError("Forge could not open a browser. Reopen Forge from the local desktop.")

    async def _reopen(self, reader, writer):
        try:
            if await asyncio.wait_for(reader.readline(), 2) == _REOPEN:
                writer.write(b"1" if await self._launch() else b"0")
                await writer.drain()
        except (OSError, ValueError):
            pass
        finally:
            writer.close()

    @property
    def _page(self):
        return self._pending.path if self._pending is not None else None

    async def _launch(self):
        if self._closed or self._opening:
            return False
        self._opening = True
        previous = self._pending
        attempt = None
        handed_off = False
        try:
            ticket = secrets.token_urlsafe(32)
            content = ('<!doctype html><meta charset="utf-8"><meta name="referrer" content="no-referrer">'
                       f'<meta http-equiv="refresh" content="0;url={self.origin}/#forge-colony={ticket}">'
                       '<title>Opening Forge</title>Opening Forge...')
            if sys.platform == "win32":
                from .windows_private_storage import create_private

                path = self._folder / f"{secrets.token_hex(16)}.html"
                create_private(path, content.encode("utf-8"))
                attempt = _LaunchPage(path, path.lstat(), ticket, time.monotonic() + _TICKET_SECONDS)
            else:
                with tempfile.NamedTemporaryFile(mode="w", dir=self._folder, suffix=".html", delete=False) as page:
                    attempt = _LaunchPage(Path(page.name), fstat(page.fileno()), ticket,
                                          time.monotonic() + _TICKET_SECONDS)
                    page.write(content)
            self._pending = attempt
            attempt.expiry = asyncio.get_running_loop().call_later(_TICKET_SECONDS, self._expire, attempt)
            handed_off = await _open_file(attempt.path)
            return handed_off and not self._closed
        except (OSError, ValueError):
            return False
        finally:
            self._opening = False
            # Never restore a consumed page, extend a deadline or undo an
            # exchange that already completed while the desktop was opening.
            if attempt is not None and not handed_off:
                if self._pending is attempt:
                    self._pending = None
                    if not self._closed and previous is not None and time.monotonic() < previous.deadline:
                        self._pending = previous
                attempt.retire()
            if previous is not None and self._pending is not previous:
                previous.retire()

    def _expire(self, page):
        if self._pending is page:
            self._pending = None
        page.retire()

    def _forget_ticket(self):
        if self._pending is not None:
            self._expire(self._pending)

    def request_quit(self):
        # Fence posted actions and private reopens during Uvicorn's drain.
        # The launcher retains its home lock until the server has stopped.
        self._closed = True
        self._session = None
        self._forget_ticket()
        if self._http is not None:
            self._http.should_exit = True

    def close(self):
        self._closed = True
        self._http = None
        self._session = None
        if self._windows is not None:
            launcher, self._windows = self._windows, None
            try:
                self._forget_ticket()
            finally:
                launcher.close()
            return
        self._forget_ticket()
        try:
            if self._listener is not None:
                listener, self._listener = self._listener, None
                listener.close()
                if self._endpoint is not None:
                    _remove_owned(self._folder / "open.sock", self._endpoint)
        finally:
            if self._lock is not None:
                descriptor, self._lock = self._lock, None
                os.close(descriptor)

    def _local(self, request):
        return (not self._closed and request.client is not None and request.client.host == "127.0.0.1"
                and request.scope["scheme"] == "http"
                and request.scope.get("server") == ("127.0.0.1", self._port)
                and request.headers.getlist("host") == [self._host]
                and request.headers.getlist("origin") in ([], [self.origin]))

    def _same_origin(self, request):
        origins = request.headers.getlist("origin")
        sites = request.headers.getlist("sec-fetch-site")
        return (sites in ([], ["same-origin"])
                and (origins == [self.origin] or
                     request.method == "GET" and not origins and sites == ["same-origin"]))

    def _exchange(self, request, token):
        if (request.method != "POST" or request.scope.get("query_string")
                or request.headers.getlist("content-length") not in ([], ["0"])
                or "transfer-encoding" in request.headers
                or self._pending is None or time.monotonic() >= self._pending.deadline
                or not secrets.compare_digest(self._pending.ticket, token)):
            return _denied()
        # No await between validating and consuming the ticket on the serving loop.
        self._forget_ticket()
        self._session = secrets.token_urlsafe(32)
        return _reply({"session": self._session})


def _reply(data, status=200):
    return JSONResponse(data, status_code=status, headers={
        "Cache-Control": "no-store", "Referrer-Policy": "no-referrer", "X-Content-Type-Options": "nosniff"})


def _denied():
    return _reply({"detail": "Reopen Forge from your local launcher to use colony controls."}, 403)


def guard_colony_request(request: Request) -> JSONResponse | None:
    """Run before reading a body or dispatching to a handler, including proxies."""
    path = request.scope["path"]
    owner = getattr(request.app.state, "colony_browser", None)
    if type(owner) is ColonyBrowserSession and path.startswith("/api/") and not owner._local(request):
        return _denied()
    if (path not in (_SESSION_PATH, _QUIT_PATH, "/api/colony/saved-providers")
            and not re.fullmatch(r"/api/guide/[^/]+/colony(?:/.*)?", path)):
        return _denied() if _HEADER in request.headers else None
    if type(owner) is not ColonyBrowserSession:
        return _reply({"detail": "Local colony controls are unavailable."}, 404)
    tokens = request.headers.getlist(_HEADER)
    if not owner._same_origin(request) or len(tokens) != 1 or not re.fullmatch(r"[A-Za-z0-9_-]{43}", tokens[0]):
        return _denied()
    if path == _SESSION_PATH:
        return owner._exchange(request, tokens[0])
    methods = ("POST",) if path == _QUIT_PATH else ("GET", "POST")
    if request.method not in methods or not owner._session or not secrets.compare_digest(owner._session, tokens[0]):
        return _denied()
    return None
