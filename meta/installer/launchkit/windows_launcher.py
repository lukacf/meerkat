"""Windows transport for reopening an existing Forge browser session.

The single first-instance pipe is the home lock. It stays open between
requests and during HTTP drain. The browser session alone opens pages and
handles their expiry and exchange. No path or credential crosses this pipe.
"""
from __future__ import annotations

import asyncio
from contextlib import ExitStack, closing
from pathlib import Path
import time

from . import windows_launcher_pipe as pipe
from . import windows_launcher_storage as storage


_POLL = 0.05
_BUSY = 231  # ERROR_PIPE_BUSY
_TIMEOUT = 5.0


def _name(root: Path) -> str:
    return "\\\\.\\pipe\\meerkat-forge-" + storage.home_key(root)


def _client(name):
    deadline = time.monotonic() + _TIMEOUT
    busy = False
    while True:
        try:
            return pipe.connect(name)
        except FileNotFoundError:
            if busy:
                raise ValueError("The existing Forge stopped responding.") from None
            # Only an exclusive acquisition proves there was no other owner.
            # A racing startup or a denial must not be treated as absence.
            pipe.listen(name).close()
            return None
        except OSError as exc:
            if getattr(exc, "winerror", None) != _BUSY or time.monotonic() >= deadline:
                raise
            busy = True
            time.sleep(_POLL)


def reopen(root: Path, request: bytes) -> bool:
    client = _client(_name(root))
    if client is None:
        return False
    with closing(client):
        # Never retry a sent request, even if its acknowledgement was lost.
        client.write(request)
        deadline = time.monotonic() + _TIMEOUT
        while time.monotonic() < deadline:
            response = client.read()
            if response is not None:
                if response == b"1":
                    return True
                break
            time.sleep(_POLL)
    raise ValueError("The running Forge could not confirm opening the local browser.")


class WindowsLauncher:
    def __init__(self, root: Path):
        with ExitStack() as held:
            name = _name(root)
            self.folder = held.enter_context(storage.hold_private_directory(root, create=True))
            if name != _name(root):
                raise ValueError("The Forge home changed during startup.")
            # Publish the endpoint only after storage is ready.
            self._server = held.enter_context(closing(pipe.listen(name)))
            self._held = held.pop_all()
        self._task = None

    def serve(self, request, launch, on_failure):
        # Start after the first page handoff. All subsequent launches run
        # serially on the HTTP loop, just like the session's ticket exchange.
        self._task = asyncio.create_task(self._run(request, launch, on_failure))

    async def _read(self, timeout):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            data = self._server.read()
            if data is not None:
                return data
            await asyncio.sleep(_POLL)
        return None

    async def _run(self, request, launch, on_failure):
        try:
            while True:
                if not self._server.connected():
                    await asyncio.sleep(_POLL)
                    continue
                try:
                    if await self._read(2) == request:
                        opened = await launch()
                        self._server.write(b"1" if opened else b"0")
                        # DisconnectNamedPipe discards unread output. Give the
                        # client time to read and close, with a bounded wait.
                        await self._read(2)
                    else:
                        self._server.write(b"0")
                except (BrokenPipeError, ValueError):
                    pass
                self._server.reset()
                await asyncio.sleep(0)
        except asyncio.CancelledError:
            raise
        except Exception:
            # A broken listener cannot authorize a second host. Ask HTTP to
            # stop and retain the exclusive handle until close after drain.
            on_failure()

    def close(self):
        if self._task is not None:
            self._task.cancel()
            self._task = None
        self._held.close()
