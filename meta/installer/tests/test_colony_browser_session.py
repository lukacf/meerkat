"""Exercise the same private launcher, reopen socket and HTTP guard used by Forge."""

import asyncio
import re
from types import SimpleNamespace

import httpx
import pytest
from starlette.applications import Starlette
from starlette.responses import Response
from starlette.routing import Route

from launchkit import colony_browser_session as browser


ORIGIN = "http://127.0.0.1:8787"
SESSION = "/api/colony/session"
QUIT = SESSION + "/quit"
COLONY = "/api/guide/example/colony"
HEADER = "X-Forge-Colony"


async def guarded(request):
    return browser.guard_colony_request(request) or Response(status_code=204)


def client(owner, peer="127.0.0.1", origin=ORIGIN):
    app = Starlette(routes=[Route("/{path:path}", guarded, methods=["GET", "POST", "PUT"])])
    app.state.colony_browser = owner
    return httpx.AsyncClient(transport=httpx.ASGITransport(app=app, client=(peer, 1234)), base_url=origin)


@pytest.fixture
async def launcher(tmp_path, monkeypatch):
    pages = []

    async def desktop(path):
        assert path.stat().st_mode & 0o077 == path.parent.stat().st_mode & 0o077 == 0
        ticket = re.search(r'#forge-colony=([A-Za-z0-9_-]{43})"', path.read_text())[1]
        assert f'url={ORIGIN}/#forge-colony={ticket}"' in path.read_text()
        pages.append((path, ticket))
        return True

    monkeypatch.setattr(browser, "_open_file", desktop)
    owner = browser.ColonyBrowserSession(8787, tmp_path)
    try:
        assert not browser.reopen_colony_browser(tmp_path)
        await owner.open_when_ready(SimpleNamespace(started=True))
        yield owner, pages
    finally:
        owner.close()
        assert not browser.reopen_colony_browser(tmp_path)
        browser._directory(tmp_path).rmdir()


def headers(token):
    return {"Origin": ORIGIN, HEADER: token}


async def redeem(api, ticket):
    response = await api.post(SESSION, headers=headers(ticket))
    assert response.status_code == 200
    assert response.headers["cache-control"] == "no-store"
    assert "set-cookie" not in response.headers and ticket not in response.text
    token = response.json()["session"]
    assert re.fullmatch(r"[A-Za-z0-9_-]{43}", token)
    return token


async def test_one_use_exchange_get_post_and_close(launcher, capsys):
    owner, [(path, ticket)] = launcher
    async with client(owner) as api:
        assert (await api.get(COLONY, headers=headers(ticket))).status_code == 403
        token = await redeem(api, ticket)
        assert not path.exists()
        assert (await api.post(SESSION, headers=headers(ticket))).status_code == 403
        assert (await api.post(SESSION, headers=headers(token))).status_code == 403
        for endpoint in (COLONY, COLONY + "/providers"):
            assert (await api.get(endpoint, headers=headers(token))).status_code == 204
            assert (await api.get(endpoint, headers={HEADER: token, "Sec-Fetch-Site": "same-origin"})).status_code == 204
            assert (await api.post(endpoint, headers=headers(token))).status_code == 204
            assert (await api.put(endpoint, headers=headers(token))).status_code == 403
            assert (await api.get(endpoint, headers={"Origin": ORIGIN})).status_code == 403
        # A confused client must never forward a session to a proxied Console.
        assert (await api.get("/api/owned-console/guide/a/b", headers=headers(token))).status_code == 403
        assert (await api.get("/api/workbench")).status_code == 204
        owner.close()
        assert (await api.post(COLONY, headers=headers(token))).status_code == 403
    logs = "".join(capsys.readouterr())
    assert ticket not in logs and token not in logs


@pytest.mark.parametrize("extra", [
    [("Origin", ORIGIN), ("Origin", ORIGIN)], [("Origin", "null")], [],
    [("Origin", "http://127.0.0.1:5173")], [("Origin", "http://localhost:8787")],
    [("Origin", ORIGIN), ("Host", "127.0.0.1:8788")],
    [("Origin", ORIGIN), ("Host", "127.0.0.1:8787"), ("Host", "127.0.0.1:8787")],
    [("Origin", ORIGIN), ("Sec-Fetch-Site", "same-site")],
    [("Origin", ORIGIN), (HEADER, "1")],
])
async def test_rejects_ambiguous_and_foreign_requests_without_consuming_ticket(launcher, extra):
    owner, [(_, ticket)] = launcher
    async with client(owner) as api:
        denied = await api.post(SESSION, headers=[(HEADER, ticket), *extra])
        assert denied.status_code == 403 and ticket not in denied.text
        token = await redeem(api, ticket)
        for method in ("GET", "POST"):
            denied = await api.request(method, COLONY, headers=[(HEADER, token), *extra])
            assert denied.status_code == 403 and token not in denied.text


async def test_no_proxy_override_query_body_or_remote_exchange(launcher):
    owner, [(_, ticket)] = launcher
    async with client(owner, peer="192.0.2.1") as remote, client(owner) as api, \
            client(owner, origin="http://127.0.0.1:9999") as wrong_port:
        spoof = {**headers(ticket), "Host": "127.0.0.1:8787", "X-Forwarded-For": "127.0.0.1"}
        for other in (remote, wrong_port):
            assert (await other.post(SESSION, headers=spoof)).status_code == 403
        assert (await api.get(SESSION, headers=headers(ticket))).status_code == 403
        assert (await api.post(SESSION + "?extra=1", headers=headers(ticket))).status_code == 403
        assert (await api.post(SESSION, headers=headers(ticket), json={})).status_code == 403
        assert (await api.post(SESSION, headers=headers("x" * 43))).status_code == 403
        token = await redeem(api, ticket)
        assert (await remote.get(COLONY, headers=headers(token))).status_code == 403
        assert (await remote.get("/api/workbench")).status_code == 403


async def test_private_reopen_rotates_session_only_on_redemption(launcher, tmp_path):
    owner, pages = launcher
    async with client(owner) as api:
        original = await redeem(api, pages[0][1])
        assert not browser.reopen_colony_browser(tmp_path / "other-home")
        assert await asyncio.to_thread(browser.reopen_colony_browser, tmp_path)
        assert (await api.get(COLONY, headers=headers(original))).status_code == 204
        assert await asyncio.to_thread(browser.reopen_colony_browser, tmp_path)
        assert len(pages) == 3 and not pages[1][0].exists()
        assert (await api.post(SESSION, headers=headers(pages[1][1]))).status_code == 403
        renewed = await redeem(api, pages[2][1])
        assert (await api.get(COLONY, headers=headers(original))).status_code == 403
        assert (await api.get(COLONY, headers=headers(renewed))).status_code == 204


async def test_expired_ticket_is_deleted_and_cannot_be_reused(launcher, tmp_path, monkeypatch):
    owner, pages = launcher
    monkeypatch.setattr(browser, "_TICKET_SECONDS", 0)
    assert await asyncio.to_thread(browser.reopen_colony_browser, tmp_path)
    await asyncio.sleep(0)
    async with client(owner) as api:
        for path, ticket in pages:
            assert not path.exists()
            assert (await api.post(SESSION, headers=headers(ticket))).status_code == 403


async def test_failed_binding_does_not_open_browser(tmp_path, monkeypatch):
    async def unexpected(_):
        pytest.fail("Opened the browser before binding the local socket")

    monkeypatch.setattr(browser, "_open_file", unexpected)
    owner = browser.ColonyBrowserSession(8787, tmp_path)
    await owner.open_when_ready(SimpleNamespace(started=False, should_exit=True))
    owner.close()
    assert not browser.reopen_colony_browser(tmp_path)


@pytest.mark.parametrize("platform, opener", [("linux", "/usr/bin/xdg-open"), ("darwin", "/usr/bin/open")])
async def test_desktop_process_gets_only_a_file_uri_and_display_environment(tmp_path, monkeypatch, platform, opener):
    monkeypatch.setattr(browser.sys, "platform", platform)
    path = tmp_path / "launch.html"

    async def wait():
        return 0

    async def spawn(command, uri, **kwargs):
        assert command == opener
        assert uri == path.as_uri()
        env = kwargs["env"]
        assert env["DISPLAY"] == ":2"
        assert all(key not in env for key in ("BROWSER", "OPENAI_API_KEY", "RKAT_GH_TOKEN", "PRIVATE_PROVIDER"))
        return SimpleNamespace(wait=wait)

    monkeypatch.setenv("DISPLAY", ":2")
    for key in ("BROWSER", "OPENAI_API_KEY", "RKAT_GH_TOKEN", "PRIVATE_PROVIDER"):
        monkeypatch.setenv(key, "never-forward")
    monkeypatch.setattr(asyncio, "create_subprocess_exec", spawn)
    assert await browser._open_file(path)


def test_reopen_refuses_shared_or_linked_runtime_directories(tmp_path):
    folder = browser._directory(tmp_path, create=True)
    try:
        folder.chmod(0o755)
        with pytest.raises(ValueError):
            browser.reopen_colony_browser(tmp_path)
    finally:
        folder.rmdir()
    folder.symlink_to(tmp_path, target_is_directory=True)
    try:
        with pytest.raises(ValueError):
            browser.reopen_colony_browser(tmp_path)
    finally:
        folder.unlink()


async def test_concurrent_exchange_admits_exactly_one_tab(launcher):
    owner, [(_, ticket)] = launcher
    async with client(owner) as api:
        replies = await asyncio.gather(*(api.post(SESSION, headers=headers(ticket)) for _ in range(2)))
        assert sorted(reply.status_code for reply in replies) == [200, 403]


async def test_second_launcher_cannot_take_over_an_active_home(launcher, tmp_path):
    _, pages = launcher
    other = browser.ColonyBrowserSession(8788, tmp_path)
    with pytest.raises(ValueError, match="could not open"):
        await other.open_when_ready(SimpleNamespace(started=True))
    assert await asyncio.to_thread(browser.reopen_colony_browser, tmp_path)
    assert len(pages) == 2


async def test_failed_desktop_open_releases_ticket_and_socket(tmp_path, monkeypatch):
    async def unavailable(path):
        raise OSError("private desktop error")

    monkeypatch.setattr(browser, "_open_file", unavailable)
    owner = browser.ColonyBrowserSession(8787, tmp_path)
    with pytest.raises(ValueError, match="could not open") as error:
        await owner.open_when_ready(SimpleNamespace(started=True))
    assert "private" not in str(error.value)
    assert not browser.reopen_colony_browser(tmp_path)
    browser._directory(tmp_path).rmdir()


async def test_quit_rechecks_the_session_after_reading_the_body(launcher, tmp_path, monkeypatch):
    from launchkit import server

    owner, pages = launcher
    transport = httpx.ASGITransport(app=server.app, client=("127.0.0.1", 1234))
    async with httpx.AsyncClient(transport=transport, base_url=ORIGIN) as api:
        assert (await api.post(QUIT, headers={"Origin": ORIGIN}, json={})).status_code == 404
        monkeypatch.setattr(server.app.state, "colony_browser", owner, raising=False)
        monkeypatch.setattr(server.app.state, "browser_colony", object(), raising=False)
        original = await redeem(api, pages[0][1])
        assert (await api.post(QUIT, json={})).status_code == 403
        assert (await api.get(QUIT, headers=headers(original))).status_code == 403
        assert (await api.post(QUIT, headers={HEADER: original}, json={})).status_code == 403
        for options in ({"content": b"{}"}, {"params": {"extra": "1"}, "json": {}},
                        {"json": {"stop": True}}, {"json": []}):
            assert (await api.post(QUIT, headers=headers(original), **options)).status_code == 422

        rotated = None

        async def body():
            nonlocal rotated
            yield b"{"
            assert await asyncio.to_thread(browser.reopen_colony_browser, tmp_path)
            rotated = await redeem(api, pages[1][1])
            yield b"}"

        response = await api.post(QUIT, headers={**headers(original), "Content-Type": "application/json"},
                                  content=body())
        assert rotated and response.status_code == 403
        assert (await api.post(QUIT, headers=headers(original), json={})).status_code == 403
        assert not getattr(owner._http, "should_exit", False)
        reply = await api.post(QUIT, headers=headers(rotated), json={})
        assert reply.status_code == 200 and reply.json() == {"quitting": True}
        assert reply.headers["cache-control"] == "no-store"
        assert owner._http.should_exit
        assert (await api.post(QUIT, headers=headers(rotated), json={})).status_code == 403
        with pytest.raises(ValueError, match="could not open"):
            await asyncio.to_thread(browser.reopen_colony_browser, tmp_path)


@pytest.mark.parametrize("desktop_available", [False, True])
async def test_browser_server_exits_on_quit_or_failed_desktop_launch(tmp_path, monkeypatch, desktop_available):
    import socket
    import uvicorn
    from launchkit import local_team, server

    # Block the preferred port. The browser must receive the origin of
    # the actual loopback socket, including when another app owns the default.
    ticket = asyncio.get_running_loop().create_future()
    serve = uvicorn.Server.serve

    async def serve_bound(http, *, sockets):
        http.config.lifespan = "off"
        await serve(http, sockets=sockets)

    async def desktop(path):
        match = re.search(r"(http://127[.]0[.]0[.]1:[0-9]+)/#forge-colony=([A-Za-z0-9_-]{43})", path.read_text())
        ticket.set_result(match.groups())
        return desktop_available

    monkeypatch.setattr(server, "STUDIO_ROOT", tmp_path)
    monkeypatch.setattr(uvicorn.Server, "serve", serve_bound)
    monkeypatch.setattr(browser, "_open_file", desktop)
    with socket.create_server(("127.0.0.1", 0)) as occupied:
        port = occupied.getsockname()[1]
        monkeypatch.setattr(local_team, "DEFAULT_PORT", port)
        with pytest.raises(ValueError, match="already in use"):
            await local_team.serve(tmp_path / "unused", None, port, browser_mode=True)
        assert not ticket.done()
        serving = asyncio.create_task(local_team.serve(tmp_path / "unused", None, None, browser_mode=True))
        try:
            async with asyncio.timeout(10):
                if desktop_available:
                    origin, code = await ticket
                    assert origin != f"http://127.0.0.1:{port}"
                    async with httpx.AsyncClient(base_url=origin, trust_env=False, headers={"Origin": origin}) as api:
                        session = await api.post(SESSION, headers={HEADER: code})
                        token = session.json()["session"]
                        result = await api.post(QUIT, headers={HEADER: token}, json={})
                        assert result.status_code == 200 and result.json() == {"quitting": True}
                    await serving
                else:
                    with pytest.raises(ValueError, match="could not open"):
                        await serving
        finally:
            serving.cancel()
            await asyncio.gather(serving, return_exceptions=True)
    assert not hasattr(server.app.state, "colony_browser") and not hasattr(server.app.state, "browser_colony")
    assert not browser.reopen_colony_browser(tmp_path)
    browser._directory(tmp_path).rmdir()


@pytest.mark.parametrize("first, expected", [(None, True), (1, False)])
async def test_gio_opens_only_when_the_linux_desktop_lacks_xdg_open(tmp_path, monkeypatch, first, expected):
    monkeypatch.setattr(browser.sys, "platform", "linux")
    path = tmp_path / "launch page.html"
    calls = []

    async def spawn(*args, **kwargs):
        calls.append(args)
        if len(calls) == 1 and first is None:
            raise FileNotFoundError

        async def wait():
            return first or 0

        return SimpleNamespace(wait=wait)

    monkeypatch.setattr(asyncio, "create_subprocess_exec", spawn)
    assert await browser._open_file(path) is expected
    assert calls[0] == ("/usr/bin/xdg-open", path.as_uri())
    assert calls[1:] == ([("/usr/bin/gio", "open", path.as_uri())] if expected else [])


@pytest.mark.parametrize("outcome", ["ok", "refused", "missing", "timeout"])
async def test_windows_opens_local_page_once_with_isolated_environment(monkeypatch, outcome):
    import subprocess
    from pathlib import PureWindowsPath

    path = PureWindowsPath("C:/Users/Zoë/AppData/Local/Forge & Co/page #1.html")
    monkeypatch.setattr(browser.sys, "platform", "win32")
    monkeypatch.setattr(subprocess, "CREATE_NO_WINDOW", 0x08000000, raising=False)
    monkeypatch.setenv("SystemRoot", "C:\\Windows")
    for key in ("OPENAI_API_KEY", "BROWSER", "PRIVATE_PROVIDER", "PYTHONPATH", "RKAT_GH_TOKEN"):
        monkeypatch.setenv(key, "never-forward")
    calls = []

    def run(argv, **kwargs):
        calls.append(argv)
        assert argv[:4] == [browser.sys.executable, "-I", "-S", "-c"]
        assert argv[5:] == [path.as_uri()]
        assert "os.startfile(sys.argv[1]" in argv[4]
        assert kwargs["creationflags"] == subprocess.CREATE_NO_WINDOW
        assert not kwargs.get("shell")
        assert kwargs["timeout"] < 5
        assert all(kwargs[k] == subprocess.DEVNULL for k in ("stdin", "stdout", "stderr"))
        assert kwargs["env"]["SystemRoot"] == "C:\\Windows"
        assert "never-forward" not in kwargs["env"].values()
        if outcome == "missing":
            raise FileNotFoundError
        if outcome == "timeout":
            raise subprocess.TimeoutExpired(argv, kwargs["timeout"])
        return SimpleNamespace(returncode=int(outcome != "ok"))

    monkeypatch.setattr(subprocess, "run", run)
    assert await browser._open_file(path) is (outcome == "ok")
    assert len(calls) == 1


@pytest.mark.parametrize("name", ["relative.html", "//host/share/page.html", "C:/apps/launch.exe"])
def test_windows_opener_requires_a_local_html_file(monkeypatch, name):
    import subprocess
    from pathlib import PureWindowsPath

    monkeypatch.setenv("SystemRoot", "C:\\Windows")
    monkeypatch.setattr(subprocess, "run", lambda *a, **kw: pytest.fail("unexpected opener"))
    assert not browser._open_windows_file(PureWindowsPath(name))


def test_windows_opener_does_not_inherit_environment_if_system_root_is_missing(monkeypatch):
    import subprocess
    from pathlib import PureWindowsPath

    monkeypatch.delenv("SystemRoot", raising=False)
    monkeypatch.setattr(subprocess, "run", lambda *a, **kw: pytest.fail("unexpected opener"))
    assert not browser._open_windows_file(PureWindowsPath("C:/Forge/page.html"))
