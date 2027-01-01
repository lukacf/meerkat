"""Windows colony session ownership and ticket handoff, without a desktop."""
from contextlib import nullcontext
import json
import os
import re
from types import SimpleNamespace
from unittest.mock import AsyncMock, Mock

import pytest
from starlette.requests import Request

from launchkit import colony_browser_session as browser
from launchkit import windows_launcher as launcher
from launchkit import windows_private_storage as private


@pytest.fixture
def windows(tmp_path, monkeypatch):
    """Keep the native pipe and ACL checks when running on Windows."""
    monkeypatch.setattr(launcher.storage, "_local_app_data", lambda: tmp_path)
    if os.name != "nt":
        monkeypatch.setattr(browser, "os", SimpleNamespace(name="nt", startfile=Mock()))
        monkeypatch.setattr(browser, "sys", SimpleNamespace(platform="win32"))
        monkeypatch.setattr(launcher.storage, "user_sid", lambda: "S-1-5-21-101-102-103-1001")
        monkeypatch.setattr(launcher.storage, "hold_private_directory", lambda root, *, create: nullcontext(tmp_path))
        monkeypatch.setattr(launcher.pipe, "listen", lambda name: Mock(connected=lambda: False))

        def create_page(path, content):
            with path.open("xb") as stream:
                stream.write(content)

        monkeypatch.setattr(private, "create_private", create_page)
    desktop = AsyncMock(return_value=True)
    monkeypatch.setattr(browser, "_open_file", desktop)
    return desktop


def test_unavailable_account_never_claims_or_reopens(windows, monkeypatch, tmp_path):
    monkeypatch.setattr(launcher.storage, "user_sid", Mock(side_effect=PermissionError()))
    connect = Mock()
    listen = Mock()
    monkeypatch.setattr(launcher.pipe, "connect", connect)
    monkeypatch.setattr(launcher.pipe, "listen", listen)
    with pytest.raises(ValueError, match="private launcher"):
        browser.reopen_colony_browser(tmp_path)
    with pytest.raises(ValueError, match="private launcher"):
        browser.ColonyBrowserSession(8787, tmp_path)
    connect.assert_not_called()
    listen.assert_not_called()
    windows.assert_not_awaited()


def test_unconfirmed_owner_cannot_trigger_a_fresh_start(windows, monkeypatch, tmp_path):
    listen = Mock()
    monkeypatch.setattr(launcher.pipe, "listen", listen)
    monkeypatch.setattr(launcher.pipe, "connect", Mock(side_effect=PermissionError()))
    with pytest.raises(ValueError, match="could not confirm"):
        browser.reopen_colony_browser(tmp_path)
    listen.assert_not_called()
    windows.assert_not_awaited()


async def test_pipe_claim_precedes_http_and_survives_aborted_start(windows, tmp_path, monkeypatch):
    listen = Mock(wraps=launcher.pipe.listen)
    monkeypatch.setattr(launcher.pipe, "listen", listen)
    session = browser.ColonyBrowserSession(8787, tmp_path)
    try:
        listen.assert_called_once_with(launcher._name(tmp_path))
        owner = session._windows
        assert owner._task is None
        await session.open_when_ready(SimpleNamespace(started=False, should_exit=True))
        assert session._windows is owner and owner._task is None
        windows.assert_not_awaited()
        if os.name == "nt":
            with pytest.raises(ValueError):
                browser.ColonyBrowserSession(8787, tmp_path)
    finally:
        session.close()
    replacement = browser.ColonyBrowserSession(8787, tmp_path)
    replacement.close()


def guarded(session, path, token, origin):
    return browser.guard_colony_request(Request({
        "type": "http", "scheme": "http", "method": "POST", "path": path,
        "app": SimpleNamespace(state=SimpleNamespace(colony_browser=session)),
        "server": ("127.0.0.1", 8787), "client": ("127.0.0.1", 55555), "query_string": b"",
        "headers": [(b"host", b"127.0.0.1:8787"), (b"origin", origin.encode()),
                    (b"x-forge-colony", token.encode())],
    }))


async def test_private_page_requires_exchange_and_is_fenced_on_shutdown(windows, tmp_path, monkeypatch):
    create = Mock(wraps=private.create_private)
    monkeypatch.setattr(private, "create_private", create)
    session = browser.ColonyBrowserSession(8787, tmp_path)
    http = SimpleNamespace(started=True, should_exit=False)
    try:
        await session.open_when_ready(http)
        page, content = create.call_args.args
        windows.assert_awaited_once_with(page)
        assert page.parent == session._windows.folder and page.suffix == ".html"
        if os.name == "nt":
            assert private.read_private(page, limit=1024)[0] == content
        ticket = re.search(r"http://127[.]0[.]0[.]1:8787/#forge-colony=([A-Za-z0-9_-]{43})", content.decode())[1]
        endpoint = browser._SESSION_PATH
        control = "/api/guide/demo/colony"
        assert guarded(session, control, ticket, session.origin).status_code == 403
        assert guarded(session, endpoint, ticket, "http://localhost:8787").status_code == 403
        exchange = guarded(session, endpoint, ticket, session.origin)
        token = json.loads(exchange.body)["session"]
        assert not page.exists()
        assert guarded(session, endpoint, ticket, session.origin).status_code == 403
        assert guarded(session, control, token, session.origin) is None
        session.request_quit()
        assert http.should_exit and session._windows is not None
        assert guarded(session, control, token, session.origin).status_code == 403
    finally:
        session.close()


async def test_no_public_page_fallback_if_acl_is_denied(windows, tmp_path, monkeypatch):
    monkeypatch.setattr(private, "create_private", Mock(side_effect=ValueError("untrusted file")))
    session = browser.ColonyBrowserSession(8787, tmp_path)
    http = SimpleNamespace(started=True, should_exit=False)
    try:
        with pytest.raises(ValueError, match="could not open"):
            await session.open_when_ready(http)
        windows.assert_not_awaited()
        assert http.should_exit and session._page is None
        assert session._windows is not None
    finally:
        session.close()
