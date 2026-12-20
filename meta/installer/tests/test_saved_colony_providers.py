"""Authenticated cleanup of earlier colony model settings, independent of Guide history."""
import asyncio
import hashlib
import json
from pathlib import Path
import re
import secrets
from types import SimpleNamespace
from unittest.mock import AsyncMock

import httpx
import pytest

from launchkit import colony_providers, server
from launchkit.browser_colony import BrowserColony
from launchkit.colony_browser_session import ColonyBrowserSession
from launchkit.colony_client import ColonyClient
from launchkit.local_team import SelectedTeam
from launchkit.provider_settings import ProviderSettings


PATH = "/api/colony/saved-providers"
ORIGIN = "http://127.0.0.1:8787"


def team(version):
    definition = f'[profiles.writer]\nprovider = "openai"\n# revision {version}\n'
    content = json.dumps({"definition_toml": definition}).encode()
    return SelectedTeam("guide", version, "briefing", hashlib.sha256(content).hexdigest(), content)


@pytest.fixture
async def api(tmp_path, monkeypatch):
    owner = ColonyBrowserSession(8787, tmp_path)
    owner._session = secrets.token_urlsafe(32)
    native = ColonyClient(tmp_path, Path("unused"), None, colony_env={"HOME": str(tmp_path)})
    native.control = AsyncMock(side_effect=AssertionError("Cleanup must leave running hosts alone"))
    native.plan = AsyncMock(side_effect=AssertionError("Cleanup cannot launch teams"))
    browser = BrowserColony(native)
    monkeypatch.setattr(server, "STUDIO_ROOT", tmp_path)
    monkeypatch.setattr(server.app.state, "colony_browser", owner, raising=False)
    monkeypatch.setattr(server.app.state, "browser_colony", browser, raising=False)
    async with httpx.AsyncClient(transport=httpx.ASGITransport(app=server.app), base_url=ORIGIN,
                                 headers={"Origin": ORIGIN, "X-Forge-Colony": owner._session}) as http:
        yield SimpleNamespace(http=http, browser=browser, native=native, owner=owner)
    owner.close()
    await browser.close()
    native.control.assert_not_called()
    native.plan.assert_not_called()


async def test_list_and_remove_one_older_key_before_any_launch(api, tmp_path):
    ProviderSettings(tmp_path, environ={}).save("openai", "guide-only")
    await api.native.save_provider(team(1), "openai", "one-private-value")
    await api.native.save_provider(team(2), "openai", "another-private-value")
    assert not (tmp_path / "local-teams").exists()
    response = await api.http.get(PATH)
    assert response.status_code == 200 and response.headers["cache-control"] == "no-store"
    rows = response.json()["saved"]
    assert len(rows) == 2
    assert {row["sha256"] for row in rows} == {team(1).digest, team(2).digest}
    for row in rows:
        assert set(row) == {"sha256", "provider", "revision"}
        assert row["provider"] == "openai" and re.fullmatch("[0-9a-f]{64}", row["revision"])
    old, current = sorted(rows, key=lambda row: row["sha256"] == team(2).digest)
    removed = await api.http.post(PATH, json={**old, "remove": True})
    assert removed.json() == {"saved": [current]}
    assert (await api.http.post(PATH, json={**old, "remove": True})).status_code == 409
    assert not (await api.native.providers(team(1)))["providers"][0]["configured"]
    assert (await api.native.providers(team(2)))["providers"][0]["configured"]
    assert "guide-only" in (tmp_path / "provider-settings.json").read_text()
    assert not (tmp_path / "local-teams").exists()


async def test_replaced_key_survives_stale_removal_and_matching_review_is_retired_on_success(api):
    await api.native.save_provider(team(1), "openai", "old")
    stale, = (await api.http.get(PATH)).json()["saved"]
    await api.native.save_provider(team(1), "openai", "new")
    reviews = [SimpleNamespace(team=team(version), plan=SimpleNamespace(close=AsyncMock()))
               for version in (1, 1, 2)]
    api.browser._reviews.update(dict(enumerate(reviews)))
    assert (await api.http.post(PATH, json={**stale, "remove": True})).status_code == 409
    assert all(not review.plan.close.called for review in reviews)
    row, = (await api.http.get(PATH)).json()["saved"]
    assert row["revision"] != stale["revision"]
    assert (await api.http.post(PATH, json={**row, "remove": True})).json() == {"saved": []}
    assert list(api.browser._reviews.values()) == reviews[2:]
    for review in reviews[:2]:
        review.plan.close.assert_awaited_once()
    reviews[2].plan.close.assert_not_called()


async def test_refuses_other_operations_and_malformed_or_foreign_removals(api):
    await api.native.save_provider(team(1), "openai", "private")
    row, = (await api.http.get(PATH)).json()["saved"]
    removal = {**row, "remove": True}
    for extra in ({"remove": 1}, {"remove": False}, {"action": "deploy"}, {"api_key": "forbidden"},
                  {"provider": "../openai"}, {"provider": []}, {"sha256": "../"}, {"revision": None}):
        response = await api.http.post(PATH, json={**removal, **extra})
        assert response.status_code == 422 and "forbidden" not in response.text
    body = json.dumps(removal).replace('"remove": true', '"remove":false,"remove":true')
    assert (await api.http.post(PATH, content=body, headers={"content-type": "application/json"})).status_code == 422
    assert (await api.http.get(PATH + "?version=1")).status_code == 422
    assert (await api.http.post(PATH, content=json.dumps(removal))).status_code == 422
    for headers in ({"Origin": "http://localhost:8787"}, {"X-Forge-Colony": "x" * 43}):
        assert (await api.http.get(PATH, headers=headers)).status_code == 403
        assert (await api.http.post(PATH, json=removal, headers=headers)).status_code == 403
    assert (await api.http.get(PATH)).json() == {"saved": [row]}


async def test_pending_removal_rechecks_the_authenticated_session(api, monkeypatch):
    parsed = asyncio.Event()
    original = colony_providers.removal_selection

    def parse(*args):
        selected = original(*args)
        if selected:
            parsed.set()
        return selected

    monkeypatch.setattr(colony_providers, "removal_selection", parse)
    await api.native.save_provider(team(1), "openai", "private")
    row, = (await api.http.get(PATH)).json()["saved"]
    async with api.browser._lock:
        task = asyncio.create_task(api.http.post(PATH, json={**row, "remove": True}))
        await asyncio.wait_for(parsed.wait(), 2)
        api.owner._session = secrets.token_urlsafe(32)
    assert (await task).status_code == 403
    assert (await api.native.providers(team(1)))["providers"][0]["configured"]


async def test_replaced_directory_cannot_redirect_a_removal(api, tmp_path):
    await api.native.save_provider(team(1), "openai", "private")
    row, = (await api.http.get(PATH)).json()["saved"]
    path, = tmp_path.glob("colony-*-openai")
    original = tmp_path / "other"
    path.rename(original)
    path.symlink_to(original, target_is_directory=True)
    assert (await api.http.get(PATH)).status_code == 409
    assert (await api.http.post(PATH, json={**row, "remove": True})).status_code == 409
    assert (original / "provider-settings.json").exists()
