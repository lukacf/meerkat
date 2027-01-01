"""Windows team retention, loopback ownership and browser startup rollback."""
from contextlib import contextmanager
from dataclasses import replace
from hashlib import sha256
import os
import sys
from types import SimpleNamespace
from unittest.mock import AsyncMock, Mock, call

import pytest

from launchkit import local_team, windows_private_storage


@pytest.fixture
def team():
    content = b'{"id":"example"}\n'
    return local_team.SelectedTeam("example", 1, "demo", sha256(content).hexdigest(), content)


@pytest.fixture
def windows(tmp_path, monkeypatch):
    """Hold real files with simulated ACL checks on non-Windows builders."""
    held = []
    denied = set()
    folder = tmp_path / "local-teams"

    @contextmanager
    def directory(path, *, create):
        assert create == (path == folder)
        if path in denied:
            raise ValueError("untrusted")
        if create:
            path.mkdir(exist_ok=True)
        path.stat()
        held.append(path)
        try:
            yield path
        finally:
            assert held.pop() == path

    def read(path, *, limit):
        assert held == [tmp_path, folder] and path.parent == folder
        assert limit == local_team.MAX_TEAM_BYTES
        if path in denied or path.stat().st_size > limit:
            raise ValueError("untrusted")
        return path.read_bytes(), ()

    def create(path, content):
        assert held == [tmp_path, folder] and path.parent == folder
        assert path.suffix == ".pending"
        with path.open("xb") as stream:
            stream.write(content)

    def rename(source, target):
        assert held == [tmp_path, folder] and source.parent == target.parent == folder
        if target.exists():
            raise FileExistsError
        source.rename(target)

    monkeypatch.setattr(local_team, "_windows", SimpleNamespace(
        hold_private_directory=directory, read_private=read, create_private=create))
    monkeypatch.setattr(local_team, "os", SimpleNamespace(rename=rename))
    yield denied
    assert not held


def test_private_team_reuses_only_the_same_verified_bytes(tmp_path, windows, team):
    path = local_team.retained_file(tmp_path, team)
    assert path == tmp_path / "local-teams" / f"{team.digest}.team.json"
    assert path.read_bytes() == team.content
    before = path.stat()
    assert local_team.retained_file(tmp_path, team).stat().st_ino == before.st_ino
    for entry in (tmp_path, path.parent, path):
        windows.add(entry)
        with pytest.raises(ValueError, match="untrusted"):
            local_team.retained_file(tmp_path, team)
        windows.remove(entry)
    path.write_bytes(b"changed")
    with pytest.raises(ValueError, match="approved"):
        local_team.retained_file(tmp_path, team)
    assert path.read_bytes() == b"changed" and list(path.parent.iterdir()) == [path]


def test_invalid_selection_cannot_write_or_recreate_the_root(tmp_path, windows, team):
    for invalid in (replace(team, digest="../other"), replace(team, content=b"changed"),
                    replace(team, content=b"x" * (local_team.MAX_TEAM_BYTES + 1))):
        with pytest.raises(ValueError):
            local_team.retained_file(tmp_path, invalid)
    with pytest.raises(FileNotFoundError):
        local_team.retained_file(tmp_path / "missing", team)
    assert not list(tmp_path.iterdir())


@pytest.mark.parametrize("matching", [True, False])
def test_racing_team_publish_never_replaces_or_trusts_the_winner(tmp_path, windows, team, matching, monkeypatch):
    original = local_team.os.rename
    winner = team.content if matching else b"different"

    def race(staged, final):
        assert staged.read_bytes() == team.content
        final.write_bytes(winner)
        original(staged, final)

    monkeypatch.setattr(local_team.os, "rename", race)
    path = tmp_path / "local-teams" / f"{team.digest}.team.json"
    if matching:
        assert local_team.retained_file(tmp_path, team) == path
    else:
        with pytest.raises(ValueError, match="approved"):
            local_team.retained_file(tmp_path, team)
    assert list(path.parent.iterdir()) == [path] and path.read_bytes() == winner


@pytest.mark.skipif(os.name != "nt", reason="requires Windows file ACLs and hard links")
def test_native_team_file_remains_private_and_single_link(tmp_path, team):
    with windows_private_storage.hold_private_directory(tmp_path / "home", create=True) as root:
        path = local_team.retained_file(root, team)
        assert windows_private_storage.read_private(path, limit=len(team.content))[0] == team.content
        path.with_suffix(".link").hardlink_to(path)
        with pytest.raises(ValueError):
            local_team.retained_file(root, team)


@pytest.mark.parametrize("winerror", [10013, 10048])
def test_exclusive_loopback_uses_a_fallback_only_for_implicit_port(monkeypatch, winerror):
    conflict = OSError("occupied")
    conflict.winerror = winerror
    explicit, default, alternate = Mock(), Mock(), Mock()
    explicit.bind.side_effect = default.bind.side_effect = conflict
    sockets = SimpleNamespace(AF_INET=2, SOCK_STREAM=1, SOL_SOCKET=3, SO_EXCLUSIVEADDRUSE=4,
                              socket=Mock(side_effect=[explicit, default, alternate]))
    monkeypatch.setattr(local_team, "_windows", windows_private_storage)
    monkeypatch.setattr(local_team, "socket", sockets)
    with pytest.raises(ValueError, match="already in use"):
        local_team._browser_listener(5678)
    assert local_team._browser_listener(None) is alternate
    for sock, port in ((explicit, 5678), (default, local_team.DEFAULT_PORT), (alternate, 0)):
        assert sock.method_calls == [call.setsockopt(3, 4, 1), call.bind(("127.0.0.1", port)),
                                     call.listen() if sock is alternate else call.close()]


@pytest.mark.parametrize("early", [True, False])
async def test_browser_session_fences_reopens_and_releases_on_failure(tmp_path, windows, monkeypatch, early):
    import uvicorn
    from launchkit import browser_colony, colony_browser_session, colony_client

    order = []
    app = SimpleNamespace(state=SimpleNamespace())

    @contextmanager
    def listener(port):
        assert port is None
        try:
            yield SimpleNamespace(getsockname=lambda: ("127.0.0.1", 7654))
        finally:
            order.append("socket")

    def session(port, root):
        assert port == 7654 and root == tmp_path
        order.append("claim")
        return SimpleNamespace(open_when_ready=AsyncMock(), request_quit=lambda: order.append("fence"),
                               close=lambda: order.append("session"))

    async def models(client):
        assert client._env["META_FORGE_PORT"] == "7654"
        if early:
            raise RuntimeError("startup failed")
        return {}

    async def serve(http, *, sockets):
        assert sockets[0].getsockname() == ("127.0.0.1", 7654)
        raise RuntimeError("startup failed")

    async def close(host):
        order.append("drain")

    monkeypatch.setitem(sys.modules, "launchkit.server",
                        SimpleNamespace(STUDIO_ROOT=tmp_path, app=app, architect=SimpleNamespace()))
    monkeypatch.setattr(colony_browser_session, "require_browser_host", lambda: None)
    monkeypatch.setattr(colony_browser_session, "ColonyBrowserSession", session)
    monkeypatch.setattr(colony_client.ColonyClient, "guide_models", models)
    monkeypatch.setattr(browser_colony.BrowserColony, "close", close)
    monkeypatch.setattr(uvicorn.Server, "serve", serve)
    monkeypatch.setattr(local_team, "_browser_listener", listener)
    with pytest.raises(RuntimeError, match="startup failed"):
        await local_team.serve(tmp_path / "unused", None, None, colony_env={}, browser_mode=True)
    assert not vars(app.state)
    assert order == ["claim", *([] if early else ["fence", "drain"]), "session", "socket"]
