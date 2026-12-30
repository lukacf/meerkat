"""Check rollback using the real private socket, without launching a desktop."""
import asyncio
from pathlib import Path

import pytest

from launchkit import colony_browser_session as browser
from test_colony_browser_session import COLONY, SESSION, client, headers, launcher, redeem


async def test_failed_reopen_keeps_current_tab_and_previous_pending_page(launcher, tmp_path, monkeypatch):
    owner, pages = launcher
    async with client(owner) as api:
        live = await redeem(api, pages[0][1])
        assert await asyncio.to_thread(browser.reopen_colony_browser, tmp_path)
        pending, ticket = pages[-1]
        attempted = []

        async def refused(path):
            attempted.append(path)
            return False

        monkeypatch.setattr(browser, "_open_file", refused)
        with pytest.raises(ValueError, match="could not open"):
            await asyncio.to_thread(browser.reopen_colony_browser, tmp_path)
        assert len(attempted) == 1 and not attempted[0].exists()
        assert pending.exists() and owner._page == pending
        assert (await api.get(COLONY, headers=headers(live))).status_code == 204
        await redeem(api, ticket)
        assert (await api.get(COLONY, headers=headers(live))).status_code == 403


async def test_reopen_cancellation_and_overlapping_attempt_do_not_orphan_pages(launcher, monkeypatch):
    owner, pages = launcher
    entered = asyncio.Event()

    async def stall(path):
        entered.set()
        await asyncio.Event().wait()

    monkeypatch.setattr(browser, "_open_file", stall)
    task = asyncio.create_task(owner._launch())
    await asyncio.wait_for(entered.wait(), 2)
    attempt = owner._page
    assert not await owner._launch()
    task.cancel()
    with pytest.raises(asyncio.CancelledError):
        await task
    assert not attempt.exists() and owner._page == pages[0][0]
    async with client(owner) as api:
        await redeem(api, pages[0][1])


async def test_missing_socket_during_drain_never_means_free_home(launcher, tmp_path):
    owner, _ = launcher
    owner.request_quit()
    (owner._folder / "open.sock").unlink()
    with pytest.raises(ValueError, match="starting or stopping"):
        await asyncio.to_thread(browser.reopen_colony_browser, tmp_path)
    owner.close()
    assert not browser.reopen_colony_browser(tmp_path)


async def test_close_preserves_replacement_files(launcher, tmp_path):
    owner, _ = launcher
    paths = [owner._page, owner._folder / "open.sock"]
    retired = []
    for path in paths:
        retired.append(path.rename(path.with_suffix(".old" + path.suffix)))
        path.write_text("successor")
    try:
        owner.close()
        assert all(path.read_text() == "successor" for path in paths)
    finally:
        for path in paths + retired:
            path.unlink(missing_ok=True)


async def test_cleanup_error_does_not_leave_home_held(launcher, tmp_path, monkeypatch):
    owner, _ = launcher
    page = owner._page
    socket = owner._folder / "open.sock"
    calls = []

    def held(path, **kwargs):
        calls.append(path)
        raise PermissionError

    with monkeypatch.context() as patch:
        patch.setattr(Path, "unlink", held)
        owner.close()
    assert calls == [page, socket]
    page.unlink()
    socket.unlink()
    assert not browser.reopen_colony_browser(tmp_path)


async def test_redeemed_attempt_is_never_rolled_back_after_late_failure(launcher, monkeypatch):
    owner, pages = launcher
    async with client(owner) as api:
        async def late_failure(path):
            await redeem(api, owner._pending.ticket)
            return False

        monkeypatch.setattr(browser, "_open_file", late_failure)
        assert not await owner._launch()
        assert owner._page is None and not pages[0][0].exists()
        assert (await api.post(SESSION, headers=headers(pages[0][1]))).status_code == 403


def test_ambiguous_reply_cannot_fall_back_to_fresh_start(tmp_path, monkeypatch):
    folder = browser._directory(tmp_path, create=True)
    try:
        class Client:
            def __enter__(self): return self
            def __exit__(self, *args): pass
            def settimeout(self, timeout): pass
            def connect(self, path): pass
            def sendall(self, data): pass
            def recv(self, size): return b""
        monkeypatch.setattr(browser.socket, "socket", lambda *args: Client())
        with pytest.raises(ValueError, match="could not open"):
            browser.reopen_colony_browser(tmp_path)
    finally:
        folder.rmdir()


async def test_initial_cancel_releases_endpoint_and_closes_partial_launch(tmp_path, monkeypatch):
    from types import SimpleNamespace
    entered = asyncio.Event()

    async def stall(path):
        entered.set()
        await asyncio.Event().wait()

    monkeypatch.setattr(browser, "_open_file", stall)
    owner = browser.ColonyBrowserSession(8787, tmp_path)
    opening = asyncio.create_task(owner.open_when_ready(SimpleNamespace(started=True)))
    await asyncio.wait_for(entered.wait(), 2)
    opening.cancel()
    with pytest.raises(asyncio.CancelledError):
        await opening
    assert not browser.reopen_colony_browser(tmp_path)
    browser._directory(tmp_path).rmdir()
