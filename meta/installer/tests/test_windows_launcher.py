"""Exercise the Windows launcher protocol with real local message transport."""
import asyncio
from contextlib import contextmanager
import os
from pathlib import Path
import socket
import sys
import tempfile
from types import SimpleNamespace
from unittest.mock import Mock

import pytest

from launchkit import colony_browser_session as browser
from launchkit import windows_launcher as launcher


class LocalMessages:
    """Linux test transport. Each packet preserves one request or reply."""

    def __init__(self, path, server):
        endpoint = socket.socket(socket.AF_UNIX, socket.SOCK_SEQPACKET)
        try:
            endpoint.setblocking(False)
            if server:
                endpoint.bind(str(path))
                endpoint.listen()
                self.path = path
                self.listener = endpoint
                self.connection = None
            else:
                endpoint.connect(str(path))
                self.listener = None
                self.connection = endpoint
        except BaseException:
            endpoint.close()
            raise

    def connected(self):
        try:
            self.connection, _ = self.listener.accept()
        except BlockingIOError:
            return False
        self.connection.setblocking(False)
        return True

    def write(self, data):
        self.connection.sendall(data)

    def read(self):
        try:
            data = self.connection.recv(33)
        except BlockingIOError:
            return None
        if not data:
            raise BrokenPipeError()
        return data

    def reset(self):
        if self.connection:
            self.connection.close()
            self.connection = None

    def close(self):
        self.reset()
        if self.listener:
            self.listener.close()
            self.path.unlink()


@pytest.fixture
def transport(tmp_path, monkeypatch):
    """Use native pipes, handles and ACLs on Windows. Never open a real browser."""
    monkeypatch.setattr(launcher, "_POLL", 0.005)
    if os.name == "nt":
        monkeypatch.setattr(launcher.storage, "_local_app_data", lambda: tmp_path)
        yield
        return
    if not sys.platform.startswith("linux"):
        pytest.skip("Linux message transport or native Windows required")
    monkeypatch.setattr(browser, "os", SimpleNamespace(name="nt"))
    monkeypatch.setattr(launcher.storage, "user_sid", lambda: "test-user")

    @contextmanager
    def hold(root, *, create):
        assert create
        yield tmp_path

    monkeypatch.setattr(launcher.storage, "hold_private_directory", hold)
    with tempfile.TemporaryDirectory() as directory:
        def endpoint(name):
            return Path(directory) / name[-32:]
        monkeypatch.setattr(launcher.pipe, "listen", lambda name: LocalMessages(endpoint(name), True))
        monkeypatch.setattr(launcher.pipe, "connect", lambda name: LocalMessages(endpoint(name), False))
        yield


async def open_tab(root):
    return await asyncio.wait_for(asyncio.to_thread(browser.reopen_colony_browser, root), 7)


async def test_single_owner_and_only_browser_can_issue_a_page(transport, tmp_path, monkeypatch):
    pages = []

    async def desktop(page):
        assert page.is_file() and page.suffix == ".html"
        pages.append(page)
        return True

    monkeypatch.setattr(browser, "_open_file", desktop)
    home = tmp_path.resolve()
    assert not await open_tab(home)
    session = browser.ColonyBrowserSession(8787, home)
    http = SimpleNamespace(started=True, should_exit=False)
    try:
        await session.open_when_ready(http)
        assert not await open_tab(home / "another")
        with pytest.raises((OSError, ValueError)):
            launcher.WindowsLauncher(home)
        assert await open_tab(home)
        assert await open_tab(home)
        assert len(pages) == 3
        assert not pages[0].exists() and not pages[1].exists() and pages[2].exists()
        assert not http.should_exit
        session.request_quit()
        assert http.should_exit
        with pytest.raises((ValueError, OSError)):
            await open_tab(home)
        assert len(pages) == 3
        with pytest.raises((OSError, ValueError)):
            launcher.WindowsLauncher(home)
    finally:
        session.close()
    assert not pages[-1].exists()
    assert not await open_tab(home)


async def test_failed_initial_handoff_keeps_home_until_shutdown(transport, tmp_path, monkeypatch):
    async def refused(page):
        return False

    monkeypatch.setattr(browser, "_open_file", refused)
    http = SimpleNamespace(started=True, should_exit=False)
    session = browser.ColonyBrowserSession(8787, tmp_path)
    try:
        with pytest.raises(ValueError, match="could not open"):
            await session.open_when_ready(http)
        assert http.should_exit
        with pytest.raises((OSError, ValueError)):
            launcher.WindowsLauncher(tmp_path)
    finally:
        session.close()
    assert not await open_tab(tmp_path)


async def test_quit_while_reopening_cannot_reply_success(transport, tmp_path, monkeypatch):
    started, resume = asyncio.Event(), asyncio.Event()

    async def desktop(page):
        started.set()
        await resume.wait()
        return True

    monkeypatch.setattr(browser, "_open_file", desktop)
    session = browser.ColonyBrowserSession(8787, tmp_path)
    try:
        resume.set()
        await session.open_when_ready(SimpleNamespace(started=True))
        resume.clear()
        started.clear()
        task = asyncio.create_task(open_tab(tmp_path))
        await asyncio.wait_for(started.wait(), 3)
        session.request_quit()
        resume.set()
        with pytest.raises((OSError, ValueError)):
            await task
    finally:
        session.close()


async def test_bad_message_is_never_a_launch(transport, tmp_path, monkeypatch):
    opened = []

    async def desktop(page):
        opened.append(page)
        return True

    monkeypatch.setattr(browser, "_open_file", desktop)
    session = browser.ColonyBrowserSession(8787, tmp_path)
    try:
        await session.open_when_ready(SimpleNamespace(started=True))
        with pytest.raises((OSError, ValueError)):
            await asyncio.to_thread(launcher.reopen, tmp_path, b"unknown\n")
        assert len(opened) == 1
        assert await open_tab(tmp_path)
        assert len(opened) == 2
    finally:
        session.close()


def test_no_implicit_fresh_start_after_ambiguous_delivery(monkeypatch, tmp_path):
    monkeypatch.setattr(launcher, "_name", lambda _: "home")
    listen = Mock(side_effect=AssertionError("unexpected new owner"))
    monkeypatch.setattr(launcher.pipe, "listen", listen)
    busy = OSError()
    busy.winerror = 231
    connect = Mock(side_effect=[busy, FileNotFoundError()])
    monkeypatch.setattr(launcher.pipe, "connect", connect)
    with pytest.raises(ValueError):
        launcher.reopen(tmp_path, browser._REOPEN)
    for outcome in (b"0", b"11", BrokenPipeError(), None):
        client = Mock()
        client.read.side_effect = outcome if isinstance(outcome, Exception) else None
        client.read.return_value = outcome
        monkeypatch.setattr(launcher, "_TIMEOUT", 0.01)
        connect = Mock(return_value=client)
        monkeypatch.setattr(launcher.pipe, "connect", connect)
        with pytest.raises((OSError, ValueError)):
            launcher.reopen(tmp_path, browser._REOPEN)
        connect.assert_called_once_with("home")
        client.write.assert_called_once_with(b"open-forge\n")
        client.close.assert_called_once()
    listen.assert_not_called()


async def test_pipe_released_even_if_removing_the_page_fails(transport, tmp_path, monkeypatch):
    async def desktop(page):
        return True

    monkeypatch.setattr(browser, "_open_file", desktop)
    session = browser.ColonyBrowserSession(8787, tmp_path)
    await session.open_when_ready(SimpleNamespace(started=True))
    page = session._page
    with monkeypatch.context() as local:
        local.setattr(session, "_forget_ticket", Mock(side_effect=OSError("locked page")))
        with pytest.raises(OSError, match="locked page"):
            session.close()
    assert not await open_tab(tmp_path)
    session.close()
    assert not page.exists()


async def test_listener_failure_fences_the_owner_until_close(transport, tmp_path, monkeypatch):
    async def desktop(page):
        return True

    monkeypatch.setattr(browser, "_open_file", desktop)
    http = SimpleNamespace(started=True, should_exit=False)
    session = browser.ColonyBrowserSession(8787, tmp_path)
    try:
        await session.open_when_ready(http)
        listener = session._windows
        monkeypatch.setattr(listener._server, "connected", Mock(side_effect=OSError()))
        await asyncio.wait_for(listener._task, 2)
        assert http.should_exit
        with pytest.raises((ValueError, OSError)):
            launcher.WindowsLauncher(tmp_path)
    finally:
        session.close()
    assert not await open_tab(tmp_path)


def test_moving_home_or_unavailable_storage_never_publishes_endpoint(monkeypatch, tmp_path):
    for moved in (False, True):
        listen = Mock()
        monkeypatch.setattr(launcher.pipe, "listen", listen)
        monkeypatch.setattr(launcher, "_name", Mock(side_effect=["original", "changed"]))

        @contextmanager
        def directory(root, *, create):
            if not moved:
                raise OSError("no local storage")
            yield tmp_path

        monkeypatch.setattr(launcher.storage, "hold_private_directory", directory)
        with pytest.raises(ValueError if moved else OSError):
            launcher.WindowsLauncher(tmp_path)
        listen.assert_not_called()


async def test_rejected_reopen_preserves_earlier_page(transport, tmp_path, monkeypatch):
    pages = []

    async def desktop(page):
        pages.append(page)
        return len(pages) == 1

    monkeypatch.setattr(browser, "_open_file", desktop)
    session = browser.ColonyBrowserSession(8787, tmp_path)
    try:
        await session.open_when_ready(SimpleNamespace(started=True, should_exit=False))
        with pytest.raises(ValueError, match="could not confirm"):
            await open_tab(tmp_path)
        assert len(pages) == 2
        assert session._page == pages[0] and pages[0].exists()
        assert not pages[1].exists()
    finally:
        session.close()
    assert not pages[0].exists()
