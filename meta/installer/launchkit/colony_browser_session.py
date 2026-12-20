"""A local Forge launch authenticates one browser tab for colony controls.

Only the launcher can request another tab. The Unix socket never carries a
credential. The OS opener receives only a private file URL.
"""

from __future__ import annotations

import asyncio
import fcntl
import hashlib
import os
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


def reopen_colony_browser(root: Path) -> bool:
    """From an installed launcher, ask the existing host for this home to open Forge."""
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as client:
        client.settimeout(5)
        try:
            client.connect(str(_directory(root) / "open.sock"))
        except (FileNotFoundError, ConnectionRefusedError):
            return False
        client.sendall(_REOPEN)
        if client.recv(1) != b"1":
            raise ValueError("The running Forge could not open the local browser.")
        return True


async def _open_file(path: Path) -> bool:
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


class ColonyBrowserSession:
    """One local serving loop. Reopening rotates the session on successful exchange."""

    def __init__(self, port: int, root: Path):
        if type(port) is not int or not 1 <= port <= 65535:
            raise ValueError("Choose a local Forge port.")
        self._root = root
        self._port = port
        self._host = "127.0.0.1" if port == 80 else f"127.0.0.1:{port}"
        self.origin = f"http://{self._host}"
        self._session = None
        self._ticket = None
        self._expiry = None
        self._page = None
        self._listener = None
        self._lock = None
        self._closed = False
        self._http = None

    async def open_when_ready(self, http):
        # A port already occupied by another program must never get our ticket.
        while not http.started and not http.should_exit and not self._closed:
            await asyncio.sleep(0.05)
        if self._closed or getattr(http, "should_exit", False):
            return
        self._http = http
        try:
            self._folder = _directory(self._root, create=True)
            # Serialize stale socket replacement against a second launch.
            self._lock = os.open(self._folder, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
            fcntl.flock(self._lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            self._listener = await asyncio.start_unix_server(
                self._reopen, path=self._folder / "open.sock", limit=32)
            if await self._launch():
                return
        except (OSError, ValueError):
            pass
        self.close()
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

    async def _launch(self):
        if self._closed:
            return False
        self._forget_ticket()
        ticket = self._ticket = secrets.token_urlsafe(32)
        try:
            with tempfile.NamedTemporaryFile(mode="w", dir=self._folder, suffix=".html", delete=False) as page:
                self._page = Path(page.name)
                page.write('<!doctype html><meta charset="utf-8"><meta name="referrer" content="no-referrer">'
                           f'<meta http-equiv="refresh" content="0;url={self.origin}/#forge-colony={ticket}">'
                           '<title>Opening Forge</title>Opening Forge...')
            self._deadline = time.monotonic() + _TICKET_SECONDS
            self._expiry = asyncio.get_running_loop().call_later(_TICKET_SECONDS, self._forget_ticket)
            if await _open_file(self._page):
                return True
        except OSError:
            pass
        if self._ticket == ticket:
            self._forget_ticket()
        return False

    def _forget_ticket(self):
        self._ticket = None
        if self._expiry is not None:
            self._expiry.cancel()
            self._expiry = None
        if self._page is not None:
            self._page.unlink(missing_ok=True)
            self._page = None

    def request_quit(self):
        # Fence posted actions and private reopens during Uvicorn's drain.
        # The launcher retains its home lock until the server has stopped.
        self._closed = True
        self._session = None
        self._http.should_exit = True

    def close(self):
        self._closed = True
        self._http = None
        self._session = None
        self._forget_ticket()
        if self._listener is not None:
            self._listener.close()
            (self._folder / "open.sock").unlink(missing_ok=True)
            self._listener = None
        if self._lock is not None:
            os.close(self._lock)
            self._lock = None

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
                or not self._ticket or time.monotonic() >= self._deadline
                or not secrets.compare_digest(self._ticket, token)):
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
