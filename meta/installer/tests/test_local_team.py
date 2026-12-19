"""The local terminal receives a single accepted, compiler-owned team."""
import asyncio
import copy
from contextlib import contextmanager
import hashlib
import json
from pathlib import Path
import sqlite3
import sys
from types import SimpleNamespace

import httpx
import pytest

from launchkit import local_team, server
from launchkit.guide import GuideService
from launchkit.guide_models import REVIEW_TOPICS, conversation_message, starter_state
from launchkit.guide_store import GuideStore
from launchkit.portable_team import export_team


DAILY = {"flow": "briefing", "time": "08:30", "timezone": "Europe/Stockholm"}
ORIGIN = "http://127.0.0.1:8787"
EXAMPLE = Path(__file__).resolve().parents[1] / "examples/capability-requirements/team-of-two/briefing.json"


def browser(peer="127.0.0.1"):
    transport = httpx.ASGITransport(app=server.app, client=(peer, 1234))
    return httpx.AsyncClient(transport=transport, base_url=ORIGIN)


@pytest.fixture
async def client():
    async with browser() as client:
        client.headers["Origin"] = ORIGIN
        yield client


@pytest.fixture
def terminal(monkeypatch):
    terminal = local_team.Terminal()
    monkeypatch.setattr(server.app.state, "local_team_terminal", terminal, raising=False)
    return terminal


@pytest.fixture
def proposal(tmp_path, monkeypatch):
    store = GuideStore(tmp_path / "guide")
    monkeypatch.setattr(server, "guide", GuideService(store, SimpleNamespace()))
    monkeypatch.setattr("launchkit.guide.planner_capability", lambda: {"available": False})
    state = starter_state({})
    message = conversation_message("user", "Prepare launch briefings for me locally.", stage="purpose", action="answer")
    state["messages"].append(message)
    state["brief"]["facts"] = {
        topic: {"summary": f"Launch briefing {topic}", "status": "confirmed", "source_message_ids": [message["id"]]}
        for topic in REVIEW_TOPICS}
    state.update(stage="review", status="review", question=None, proposal=json.loads(EXAMPLE.read_bytes()))
    return store.create(state)


@pytest.fixture
async def accepted(client, proposal):
    response = await client.post(f"/api/guide/{proposal['id']}/apply", json={"version": proposal["version"]})
    assert response.status_code == 200, response.text
    saved = server.guide.store.get(proposal["id"])
    assert saved["status"] == "ready" and saved["proposal"] is None
    return saved


async def test_browser_acceptance_separates_local_review_from_application_packaging(client, proposal):
    server.guide.local_colony_browser = lambda: True
    response = await client.post(f"/api/guide/{proposal['id']}/apply", json={"version": proposal["version"]})
    assert response.status_code == 200
    state = server.guide.store.get(proposal["id"])
    assert (await server.guide.package_availability(state))["available"] is False
    message = state["messages"][-1]["text"]
    assert "Connect services or manage colony" in message and "when to deploy" in message
    assert "optional application package" in message
    assert "compatible host" not in message


def endpoint(state):
    return f"/api/guide/{state['id']}/local-team"


def selection(state):
    content = export_team(state["proposal"] or state["blueprint"])
    return {"version": state["version"], "sha256": hashlib.sha256(content).hexdigest()}


async def test_default_server_does_not_offer_a_terminal(client, accepted):
    assert "local_team_terminal" not in (await client.get("/api/workbench")).json()
    preview = await client.post("/api/blueprint/validate", json=accepted["blueprint"])
    assert preview.status_code == 200 and "local_team_terminal" not in preview.json()
    response = await client.post(endpoint(accepted), json=selection(accepted))
    assert response.status_code == 404


@pytest.mark.parametrize("mode, flags", [
    (None, []), ("model", []), ("core", ["--web-search"]), ("exa", ["--exa-search"]),
])
async def test_finder_preview_matches_terminal_without_changing_team(client, accepted, monkeypatch, mode, flags):
    model = "private-model-alias" if mode else None
    finder = local_team.Finder.selected(model, mode == "core", mode == "exa")
    terminal = local_team.Terminal(finder)
    monkeypatch.setattr(server.app.state, "local_team_terminal", terminal, raising=False)
    response = await client.post("/api/blueprint/validate", json=accepted["blueprint"])
    assert response.status_code == 200
    preview = response.json()
    if mode:
        assert preview["local_team_finder"] == mode
        assert model not in response.text
        assert terminal.finder.arguments() == ["--find-reads", model, *flags]
    else:
        assert "local_team_finder" not in preview
    assert preview["portable_team"].encode() == export_team(accepted["blueprint"])
    assert terminal.pending is None


@pytest.mark.parametrize("selection", [(None, True, False), (None, False, True),
                                       ("a", True, True), ("", False, False)])
def test_finder_rejects_inconsistent_launch_choices(selection):
    with pytest.raises(ValueError):
        local_team.Finder.selected(*selection)


@pytest.mark.parametrize("mode", ["local_colony_terminal", "local_colony_browser"])
async def test_guide_checks_the_same_export_as_local_review(accepted, tmp_path, monkeypatch, mode):
    from launchkit.architect import ArchitectService

    architect = ArchitectService(tmp_path)
    request = {"blueprint": accepted["blueprint"]}
    baseline = await architect.validate(request)
    assert baseline["valid"]
    architect.guide_context = {mode: True}
    local = await architect.validate(request)
    assert local["checks"][:-1] == baseline["checks"]
    assert local["checks"][-1]["label"] == "Local colony export"
    assert local["checks"][-1]["status"] == "available"
    incompatible = copy.deepcopy(request)
    incompatible["blueprint"]["agent_classes"][0]["tools"]["schedule"] = True
    checked = await architect.validate(incompatible)
    assert checked["valid"]
    assert checked["checks"][-1]["status"] == "unavailable"
    assert "native memory and declared service reads" in checked["checks"][-1]["detail"]
    monkeypatch.setattr(local_team, "MAX_TEAM_BYTES", 1)
    oversized = await architect.validate(request)
    assert oversized["valid"]
    assert oversized["checks"][-1]["status"] == "unavailable"
    assert "local review limit" in oversized["checks"][-1]["detail"]


async def test_terminal_gets_exact_reviewed_bytes_before_admission_ends(client, terminal, accepted, monkeypatch):
    assert (await client.get("/api/workbench")).json()["local_team_terminal"] is True
    preview = await client.post("/api/blueprint/validate", json=accepted["blueprint"])
    assert preview.status_code == 200 and preview.json()["local_team_terminal"] is True
    assert not preview.json()["package_availability"]["available"]
    assert terminal.pending is None
    store = server.guide.store
    admit = store.build_admission
    events = []

    @contextmanager
    def observe(identity):
        with admit(identity) as current:
            events.append("locked")
            yield current
            events.append(terminal.pending)

    def compile_saved(plan):
        assert plan == accepted["blueprint"]
        events.append("compile")
        return export_team(plan)

    monkeypatch.setattr(store, "build_admission", observe)
    monkeypatch.setattr(local_team, "export_team", compile_saved)
    request = {"version": accepted["version"], "sha256": preview.json()["portable_team_sha256"]}
    response = await client.post(endpoint(accepted), json=request)
    assert response.status_code == 202 and response.json() == {"status": "sent_to_terminal"}
    selected = terminal.pending
    assert selected is not None and events == ["locked", "compile", selected]
    assert (selected.identity, selected.version) == (accepted["id"], accepted["version"])
    assert selected.project == "launch-desk" and selected.digest == request["sha256"]
    assert selected.content == preview.json()["portable_team"].encode() == export_team(accepted["blueprint"])
    assert store.get(accepted["id"]) == accepted


async def test_daily_draft_is_bound_to_one_review_and_never_exported(client, terminal, accepted):
    path = endpoint(accepted)
    request = selection(accepted)
    for stale in ({"version": accepted["version"] + 1}, {"sha256": "0" * 64},
                  {"daily": {**DAILY, "flow": "unreviewed"}}):
        response = await client.post(path, json={**request, "daily": DAILY, **stale})
        assert response.status_code == 409 and terminal.pending is None
    response = await client.post(path, json={**request, "daily": DAILY})
    assert response.status_code == 202 and response.json() == {"status": "sent_to_terminal"}
    selected = await terminal.take()
    assert selected.daily == local_team.DailyDraft(**DAILY)
    assert selected.content == export_team(accepted["blueprint"])
    assert server.guide.store.get(accepted["id"]) == accepted
    assert (await client.post(path, json=request)).status_code == 409
    assert terminal.pending is selected
    terminal.finish(selected)
    assert (await client.post(path, json=request)).status_code == 202
    assert terminal.pending.daily is None


async def test_daily_draft_takes_only_one_time_zone_and_workflow(client, terminal, accepted):
    path = endpoint(accepted)
    request = selection(accepted)
    for draft in (None, True, [], [DAILY], {}, {"flow": "briefing"},
                  *({**DAILY, key: value} for key, value in [
                      ("params", {}), ("confirm", True), ("flow", "--help"), ("flow", "briefing other"),
                      ("playtest_runner", sys.executable), ("playtest", True),
                      ("find_reads", "model"), ("web_search", True), ("exa_search", True),
                      ("timezone", None), ("timezone", "A//B"), ("timezone", "A/"),
                      ("timezone", "--read-catalog"), ("timezone", "UTC\n/quit"),
                      ("timezone", "a" * 129), ("time", "8:30"), ("time", "24:00"), ("time", "00:60"),
                      ("time", "08:30:00"), ("time", "08:30\n"), ("time", 830)])):
        response = await client.post(path, json={**request, "daily": draft})
        assert response.status_code == 422 and terminal.pending is None
    duplicate = json.dumps({**request, "daily": DAILY}).replace('"time":', '"time":"07:00","time":')
    response = await client.post(path, content=duplicate, headers={"Content-Type": "application/json"})
    assert response.status_code == 422 and terminal.pending is None


async def test_terminal_size_limit_applies_to_both_preview_and_admission(client, terminal, accepted, monkeypatch):
    plan = accepted["blueprint"]
    monkeypatch.setattr(local_team, "MAX_TEAM_BYTES", len(export_team(plan)) - 1)
    preview = await client.post("/api/blueprint/validate", json=plan)
    assert preview.status_code == 200 and "local_team_terminal" not in preview.json()
    assert preview.json()["portable_team_sha256"] == selection(accepted)["sha256"]
    assert "local review limit" in preview.json()["local_team_unavailable"]
    response = await client.post(endpoint(accepted), json=selection(accepted))
    assert response.status_code == 409 and terminal.pending is None


async def test_nonportable_saved_plan_cannot_reuse_an_older_review(client, terminal, accepted):
    request = selection(accepted)
    accepted["blueprint"]["agent_classes"][0]["tools"]["schedule"] = True
    saved = server.guide.store.save(accepted, accepted["version"])
    preview = await client.post("/api/blueprint/validate", json=saved["blueprint"])
    assert preview.status_code == 200 and "portable_team" not in preview.json()
    assert "local_team_terminal" not in preview.json()
    assert "native memory and declared service reads" in preview.json()["local_team_unavailable"]
    response = await client.post(endpoint(saved), json={**request, "version": saved["version"]})
    assert response.status_code == 409 and terminal.pending is None


async def test_pending_and_open_team_exclude_another_guide_until_finished(client, terminal, accepted):
    second = server.guide.store.create(accepted)

    async def send(state):
        return (await client.post(endpoint(state), json=selection(state))).status_code

    assert await send(accepted) == 202
    first = terminal.pending
    assert await send(second) == 409 and terminal.pending is first
    assert await asyncio.wait_for(terminal.take(), timeout=1) is first
    assert await send(second) == 409 and terminal.pending is first
    terminal.finish(first)
    assert terminal.pending is None
    assert await send(second) == 202 and terminal.pending.identity == second["id"]


async def test_an_unaccepted_proposal_cannot_send(client, terminal, proposal):
    response = await client.post(endpoint(proposal), json=selection(proposal))
    assert response.status_code == 409 and terminal.pending is None


async def test_new_proposal_blocks_even_a_matching_previously_accepted_team(client, terminal, accepted):
    revised = server.guide.store.save({**accepted, "proposal": accepted["blueprint"]}, accepted["version"])
    response = await client.post(endpoint(revised), json=selection(revised))
    assert response.status_code == 409 and terminal.pending is None


async def test_version_and_digest_each_bind_the_saved_design(client, terminal, accepted):
    path = endpoint(accepted)
    request = selection(accepted)
    store = server.guide.store
    changed = store.get(accepted["id"])
    changed["blueprint"]["flows"][0]["steps"][0]["prompt"] = "Summarize only the latest updates."
    current = store.save(changed, accepted["version"])
    for stale in (request, {**request, "version": current["version"]},
                  {**selection(current), "version": accepted["version"]}):
        response = await client.post(path, json=stale)
        assert response.status_code == 409 and terminal.pending is None
    assert (await client.post(path, json=selection(current))).status_code == 202
    assert terminal.pending.content == export_team(current["blueprint"])


async def test_running_guide_or_contended_store_cannot_send(client, terminal, accepted):
    store = server.guide.store
    with sqlite3.connect(store.root / "guided-setups.sqlite3") as writer:
        writer.execute("BEGIN IMMEDIATE")
        response = await client.post(endpoint(accepted), json=selection(accepted))
        assert response.status_code == 409 and terminal.pending is None
    store.save_operation(accepted["id"], {"status": "running"})
    response = await client.post(endpoint(accepted), json=selection(accepted))
    assert response.status_code == 409 and terminal.pending is None


@pytest.mark.parametrize(("peer", "origin"), [
    ("127.0.0.1", None), ("127.0.0.1", "http://127.0.0.1:5173"),
    ("127.0.0.1", "http://localhost:8787"), ("192.0.2.1", ORIGIN),
])
async def test_handoff_needs_same_origin_and_loopback_peer(terminal, accepted, peer, origin):
    async with browser(peer) as client:
        headers = {"Origin": origin} if origin else {}
        response = await client.post(endpoint(accepted), headers=headers, json=selection(accepted))
        assert response.status_code == 403 and terminal.pending is None


async def test_only_strict_unambiguous_json_selection_is_accepted(client, terminal, accepted):
    request = selection(accepted)
    path = endpoint(accepted)
    for change in ({"version": True}, {"version": str(request["version"])}, {"sha256": "invalid"},
                   {"blueprint": accepted["blueprint"]}, {"project": "other"},
                   {"read_catalog": ["catalog.json", "a" * 64]},
                   {"playtest_runner": sys.executable}, {"playtest": True},
                   {"find_reads": "model"}, {"web_search": True}, {"exa_search": True}):
        response = await client.post(path, json={**request, **change})
        assert response.status_code == 422 and terminal.pending is None
    raw = json.dumps(request)
    response = await client.post(path, content=raw[:-1], headers={"Content-Type": "application/json"})
    assert response.status_code == 422 and terminal.pending is None
    for key in request:
        duplicate = json.dumps({key: request[key]})[:-1] + "," + raw[1:]
        response = await client.post(path, content=duplicate, headers={"Content-Type": "application/json"})
        assert response.status_code == 422 and terminal.pending is None
    response = await client.post(path, content=raw, headers={"Content-Type": "text/plain"})
    assert response.status_code == 422 and terminal.pending is None


async def test_release_failed_after_reservation_does_not_dispatch(client, terminal, accepted, monkeypatch):
    from launchkit.projects import DraftConflict

    original = server.guide.store.build_admission

    @contextmanager
    def broken(identity):
        with original(identity) as state:
            yield state
            assert terminal.pending is not None
            raise DraftConflict("Interrupted handoff.")

    waiter = asyncio.create_task(terminal.take())
    try:
        with monkeypatch.context() as patch:
            patch.setattr(server.guide.store, "build_admission", broken)
            result = await client.post(endpoint(accepted), json=selection(accepted))
            assert result.status_code == 409 and terminal.pending is None
            await asyncio.sleep(0)
            assert not waiter.done()
        result = await client.post(endpoint(accepted), json=selection(accepted))
        assert result.status_code == 202
        assert await asyncio.wait_for(waiter, 2) is terminal.pending
    finally:
        waiter.cancel()


async def test_retained_review_is_private_and_cannot_replace_a_changed_file(tmp_path, client, terminal, accepted):
    assert (await client.post(endpoint(accepted), json=selection(accepted))).status_code == 202
    team = await terminal.take()
    path = local_team.retained_file(tmp_path, team)
    assert path.name == f"{team.digest}.team.json" and path.read_bytes() == team.content
    assert path.stat().st_mode & 0o077 == path.parent.stat().st_mode & 0o077 == 0
    inode = path.stat().st_ino
    assert local_team.retained_file(tmp_path, team).stat().st_ino == inode
    path.write_bytes(b"changed")
    with pytest.raises(ValueError):
        local_team.retained_file(tmp_path, team)
    assert path.read_bytes() == b"changed"
    path.parent.chmod(0o755)
    with pytest.raises(ValueError, match="private"):
        local_team.retained_file(tmp_path, team)


@pytest.fixture
def command_line(tmp_path, monkeypatch):
    monkeypatch.chdir(tmp_path)
    tty = SimpleNamespace(isatty=lambda: True)
    monkeypatch.setattr(local_team, "sys", SimpleNamespace(stdin=tty, stdout=tty, stderr=tty))
    monkeypatch.setattr(sys, "argv", ["launchkit.local_team", "--operator", sys.executable])
    return sys.argv


@pytest.mark.parametrize("with_catalog", [False, True])
@pytest.mark.parametrize("with_daily", [False, True])
@pytest.mark.parametrize(("with_runner", "research"), [
    (False, []), (True, []), (False, ["--find-reads", "local/private-model:v2"]),
    (True, ["--find-reads", "local/private-model:v2", "--web-search"]),
    (True, ["--find-reads", "local/private-model:v2", "--exa-search"]),
])
def test_local_operator_arguments(command_line, tmp_path, proposal, monkeypatch, with_catalog, with_daily,
                                  with_runner, research):
    import uvicorn

    config = tmp_path / "settings.toml"
    config.touch()
    command_line.extend(["--meerkat-config", config.name])
    catalog = tmp_path / "private catalog.json"
    # Only the operator interprets this file and verifies its pin on a new deployment.
    pin = "ab" * 32
    if with_catalog:
        catalog.write_text("operator input")
        command_line.extend(["--read-catalog", catalog.name, pin])
    runner = tmp_path / "private playtest runner"
    if with_runner:
        runner.touch(mode=0o700)
        command_line.extend(["--playtest-runner", str(runner)])
    command_line.extend(research)
    monkeypatch.setattr(server, "STUDIO_ROOT", tmp_path)
    launched = []
    done = asyncio.Event()

    monkeypatch.setenv("OPENAI_API_KEY", "explicit-shell-value")
    monkeypatch.delenv("ANTHROPIC_API_KEY", raising=False)

    async def start(*args, env):
        assert env["OPENAI_API_KEY"] == "explicit-shell-value"
        assert "ANTHROPIC_API_KEY" not in env
        launched.append(args)

        async def wait():
            done.set()
            return 0

        return SimpleNamespace(wait=wait)

    async def select(_server):
        monkeypatch.setenv("OPENAI_API_KEY", "changed-in-guide")
        monkeypatch.setenv("ANTHROPIC_API_KEY", "saved-in-guide")
        async with browser() as client:
            client.headers["Origin"] = ORIGIN
            result = await client.post(f"/api/guide/{proposal['id']}/apply", json={"version": proposal["version"]})
            assert result.status_code == 200
            accepted = result.json()
            preview = await client.post("/api/blueprint/validate", json=accepted["blueprint"])
            assert preview.json()["local_team_terminal"] is True
            request = selection(accepted)
            if with_daily:
                request["daily"] = DAILY
            response = await client.post(endpoint(accepted), json=request)
            assert response.status_code == 202
            for reply in (result, preview, response):
                assert catalog.name not in reply.text and pin not in reply.text
                assert runner.name not in reply.text and "playtest_runner" not in reply.text
                assert "local/private-model:v2" not in reply.text
                assert "--web-search" not in reply.text and "--exa-search" not in reply.text
            await asyncio.wait_for(done.wait(), 2)

    monkeypatch.setattr(uvicorn.Server, "serve", select)
    monkeypatch.setattr(asyncio, "create_subprocess_exec", start)
    local_team.main()
    digest = selection(proposal)["sha256"]
    retained = tmp_path / "local-teams" / f"{digest}.team.json"
    expected = [Path(sys.executable).resolve(), "open", retained, "--review-local", "launch-desk", digest,
                "--meerkat-config", config]
    if with_catalog:
        expected.extend(["--read-catalog", catalog, pin])
    if with_runner:
        expected.extend(["--playtest-runner", runner.resolve()])
    expected.extend(research)
    if with_daily:
        expected.extend(["--review-daily", "08:30", "Europe/Stockholm", "briefing"])
    assert launched == [tuple(expected)]
    assert runner.name.encode() not in retained.read_bytes()
    assert b"local/private-model:v2" not in retained.read_bytes()


@pytest.mark.parametrize("flags", [
    ["--web-search"], ["--find-reads"], ["--find-reads", ""], ["--find-reads", "a b"],
    ["--find-reads", "a\tb"], ["--find-reads", "model\n"], ["--find-reads", "a\x7fb"],
    ["--find-reads", "m\u200bodel"], ["--find-reads", "é" * 129], ["--find-reads=--web-search"],
    ["--find-reads", "model", "--find-reads", "other"],
    ["--find-reads", "model", "--web-search", "--web-search"],
    ["--exa-search"], ["--find-reads", "model", "--exa-search", "--exa-search"],
    ["--find-reads", "model", "--exa-search", "--web-search"],
])
def test_cli_rejects_invalid_research_flags_before_serving(command_line, monkeypatch, flags):
    command_line.extend(flags)
    monkeypatch.setattr(local_team, "serve", lambda *args: pytest.fail("Unexpected server start"))
    with pytest.raises(SystemExit) as stopped:
        local_team.main()
    assert stopped.value.code == 2


@pytest.mark.parametrize("case", ["missing-argument", "relative", "absent", "directory", "non-executable", "repeat"])
def test_cli_rejects_invalid_playtest_runner_before_serving(command_line, tmp_path, monkeypatch, case):
    runner = tmp_path / "runner"
    runner.touch(mode=0o600 if case == "non-executable" else 0o700)
    arguments = {
        "missing-argument": [],
        "relative": [runner.name],
        "absent": [str(tmp_path / "missing")],
        "directory": [str(tmp_path)],
        "non-executable": [str(runner)],
        "repeat": [str(runner), "--playtest-runner", str(runner)],
    }
    command_line.extend(["--playtest-runner", *arguments[case]])
    monkeypatch.setattr(local_team, "serve", lambda *args: pytest.fail("Unexpected server start"))
    with pytest.raises(SystemExit) as stopped:
        local_team.main()
    assert stopped.value.code == 2


@pytest.mark.parametrize("pair", [
    ["missing", "a" * 64], [".", "a" * 64], ["catalog.json"], ["catalog.json", "a" * 63],
    ["catalog.json", "A" * 64], ["catalog.json", "g" * 64],
    ["catalog.json", "a" * 64, "--read-catalog", "catalog.json", "b" * 64],
])
def test_cli_rejects_invalid_read_catalog_before_serving(command_line, monkeypatch, pair):
    Path("catalog.json").touch()
    command_line.extend(["--read-catalog", *pair])
    monkeypatch.setattr(local_team, "serve", lambda *args: pytest.fail("Unexpected server start"))
    with pytest.raises(SystemExit) as stopped:
        local_team.main()
    assert stopped.value.code == 2


async def test_download_uses_the_environment_from_before_guide_startup(tmp_path, monkeypatch):
    import uvicorn

    received = asyncio.Event()
    initial = {"PATH": "/bin"}
    monkeypatch.setenv("OPENAI_API_KEY", "saved-in-guide")

    async def receive(*args, colony_env):
        assert colony_env == {"PATH": "/bin"}
        received.set()
        await asyncio.Event().wait()

    async def serve_http(_server):
        initial["OPENAI_API_KEY"] = "late-change"
        await asyncio.wait_for(received.wait(), 2)

    monkeypatch.setattr(uvicorn.Server, "serve", serve_http)
    monkeypatch.setattr(local_team, "operate", receive)
    await local_team.serve(tmp_path / "operator", None, 8787, colony_env=initial)
