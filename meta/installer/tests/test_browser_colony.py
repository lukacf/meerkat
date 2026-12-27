"""Browser selections are bound to saved Guide bytes and one native launch."""
import asyncio
from contextlib import contextmanager
import hashlib
import json
from pathlib import Path
import re
from types import SimpleNamespace
from unittest.mock import AsyncMock
from uuid import uuid4

from fastapi import FastAPI, Request
import httpx
import pytest

from launchkit import browser_colony
from launchkit.colony_client import ColonyError, LaunchExit
from launchkit.guide_store import GuideStore
from launchkit.portable_team import export_team


ORIGIN = "http://127.0.0.1:8787"
EXAMPLE = Path(__file__).resolve().parents[1] / "examples/capability-requirements/team-of-two/briefing.json"


@pytest.fixture
async def api(tmp_path):
    store = GuideStore(tmp_path)
    state = store.create({"blueprint": json.loads(EXAMPLE.read_bytes()), "status": "ready"})
    content = export_team(state["blueprint"])
    selection = {"version": 1, "sha256": hashlib.sha256(content).hexdigest()}

    exited = LaunchExit()

    async def launch(identifier, *, before_launch):
        await before_launch()
        return exited

    plan = SimpleNamespace(services={"required": [], "ready": False}, closed=False,
                           setup=AsyncMock(), deploy=AsyncMock(side_effect=launch), close=AsyncMock())
    client = SimpleNamespace(plan=AsyncMock(return_value=plan), control=AsyncMock(return_value={"status": "absent"}))
    app = FastAPI()
    app.state.browser = browser_colony.BrowserColony(client)

    @app.api_route("/{identity}", methods=["POST", "GET"])
    async def colony(request: Request, identity: str):
        return await browser_colony.handle(request, identity, store, app.state.browser, ORIGIN)

    async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url=ORIGIN) as http:
        async def post(action, **data):
            return await http.post(state["id"], json={**selection, "action": action, **data})

        async def get():
            return await http.get(state["id"], params=selection)

        yield SimpleNamespace(store=store, state=state, selection=selection, content=content, client=client,
                              plan=plan, post=post, get=get, http=http, app=app, exited=exited)
    await app.state.browser.close()


async def test_plan_and_setup_only_show_current_review_and_native_result(api):
    assert (await api.get()).json() == {**api.selection, "status": "idle"}
    api.client.plan.assert_not_called()
    review = (await api.post("plan")).json()
    assert review == {**api.selection, "status": "review", "review_id": review["review_id"],
                      "team": api.content.decode(), "services": api.plan.services}
    assert api.client.plan.await_args.args[0].content == api.content
    assert (await api.get()).json() == (await api.post("plan")).json() == review
    api.client.plan.assert_awaited_once()

    async def setup(command):
        api.plan.services = {"required": [], "ready": True}
        return {"services": api.plan.services, "result": {"preview": "for this request only"}}

    api.plan.setup.side_effect = setup
    command = {"action": "prepare", "bindings": [{"kind": "text", "text": "private"}]}
    assert (await api.post("setup", review_id=str(uuid4()), command=command)).status_code == 409
    result = await api.post("setup", review_id=review["review_id"], command=command)
    api.plan.setup.assert_awaited_once_with(command)
    assert result.json() == {**review, "services": api.plan.services, "result": {"preview": "for this request only"}}
    assert (await api.get()).json() == {**review, "services": api.plan.services}
    assert (await api.post("cancel", review_id=review["review_id"])).json()["status"] == "idle"
    api.plan.close.assert_awaited_once()
    assert (await api.post("deploy", review_id=review["review_id"])).status_code == 409
    api.plan.deploy.assert_not_called()
    assert api.store.get(api.state["id"]) == api.state


async def test_service_input_check_only_relays_the_current_saved_server_selection(api):
    review = (await api.post("plan")).json()
    command = {"action": "account", "command": "verify_inputs",
               "server": "connect-1", "confirm": "check connect-1"}
    for extra in ({"url": "https://other.example"}, {"public_arguments": {}}, {"grant": True}):
        response = await api.post("setup", review_id=review["review_id"], command={**command, **extra})
        assert response.status_code == 422
    assert (await api.post("control", instance=str(uuid4()), command=command)).status_code == 422
    assert (await api.post("setup", review_id=str(uuid4()), command=command)).status_code == 409
    api.plan.setup.assert_not_called()
    result = {"message": "The current tool list matches the approved operation and inputs."}
    api.plan.setup.return_value = {"result": result}
    response = await api.post("setup", review_id=review["review_id"], command=command)
    assert response.json() == {**review, "result": result}
    api.plan.setup.assert_awaited_once_with(command)
    assert (await api.get()).json() == review
    api.plan.deploy.assert_not_called()
    assert api.store.get(api.state["id"]) == api.state


async def test_extend_read_only_relays_a_scope_to_the_current_setup(api):
    review = (await api.post("plan")).json()
    review_id = review["review_id"]
    scope = {"member": "editor:main", "operation": "issues.read",
             "resource": "launch-issues", "purpose": "check-blockers"}
    command = {"action": "extend_read", **scope}
    for key in scope:
        incomplete = {k: v for k, v in command.items() if k != key}
        for invalid in (incomplete, {**command, key: []}):
            assert (await api.post("setup", review_id=review_id, command=invalid)).status_code == 422
    for extra in ({"tool": "mine"}, {"operator_reviewed": False}, {"bindings": []},
                  {"grant": True}, {"confirm": "apply 1"}):
        assert (await api.post("setup", review_id=review_id, command={**command, **extra})).status_code == 422
    assert (await api.post("control", instance=str(uuid4()), command=command)).status_code == 422
    assert (await api.post("setup", review_id=str(uuid4()), command=command)).status_code == 409
    api.plan.setup.assert_not_called()
    api.plan.setup.return_value = {"result": {}}
    response = await api.post("setup", review_id=review_id, command=command)
    assert response.json() == {**review, "result": {}}
    api.plan.setup.assert_awaited_once_with(command)
    api.plan.deploy.assert_not_called()
    assert api.store.get(api.state["id"]) == api.state


async def test_software_inspection_and_installation_require_distinct_host_actions(api):
    plan_id = (await api.post("plan")).json()["review_id"]
    inspect = {"action": "inspect_package", "tool": "report", "publisher": "maps",
               "license": "MIT", "source": "https://example.org/documentation",
               "operation": "lookup", "archive_url": "https://example.org/maps.mcpb",
               "archive_sha256": "a" * 64, "pin": "a" * 64, "input_schema_json": '{"type":"object"}',
               "confirm": "example.org"}
    install = {"action": "install_package", "review_id": str(uuid4()), "review_sha256": "b" * 64,
               "confirm": "install and allow launch"}
    for command in ({**inspect, "mirror_base64": None}, {**inspect, "mirror_base64": ""},
                    {**inspect, "mirror_base64": "x" * 699_053}, {**inspect, "pin": None}, {**inspect, "archive_sha256": "BAD"},
                    {**inspect, "node": "/bin/node"}, {**install, "argv": []},
                    {**install, "review_id": "other"}, {**install, "review_sha256": "bad"},
                    {**install, "confirm": True}, {**install, "grant": "report"}):
        assert (await api.post("setup", review_id=plan_id, command=command)).status_code == 422
    api.plan.setup.assert_not_called()
    api.plan.setup.return_value = {"services": api.plan.services, "result": {}}
    for command in (inspect, {**inspect, "mirror_base64": "YWJj"}, install):
        assert (await api.post("setup", review_id=plan_id, command=command)).status_code == 200
        api.plan.setup.assert_awaited_with(command)
    api.plan.setup.reset_mock()
    api.client.control.return_value = {"status": "running", "launch": str(uuid4()), "instance": str(uuid4())}
    for command in (inspect, install):
        assert (await api.post("setup", review_id=plan_id, command=command)).status_code == 409
    api.plan.setup.assert_not_called()
    api.plan.deploy.assert_not_called()


async def test_package_listing_only_relays_explicit_steps_to_an_inactive_host(api):
    review = (await api.post("plan")).json()
    plan_id = review["review_id"]
    preview = {"action": "preview_package_listing", "tool": "report", "publisher": "maps",
               "license": "MIT", "source": "https://example.org/documentation",
               "archive_url": "https://example.org/maps.mcpb", "archive_sha256": "a" * 64,
               "pin": "a" * 64, "confirm": "example.org"}
    listing = {"action": "list_package_tools", "review_id": str(uuid4()), "review_sha256": "b" * 64,
               "confirm": "launch once to list tools"}
    select = {"action": "select_package_tool", "review_id": str(uuid4()), "review_sha256": "c" * 64,
              "operation": "lookup"}
    for command, invalid in (
        (preview, [{"operation": "lookup"}, {"input_schema_json": "{}"}, {"mirror_base64": None},
                   {"mirror_base64": ""}, {"mirror_base64": "x" * 699_053}, {"pin": "bad"},
                   {"archive_sha256": "A" * 64}]),
        (listing, [{"confirm": "install and allow launch"}, {"confirm": True}, {"argv": []},
                   {"review_id": "bad"}, {"review_sha256": "bad"}, {"operation": "lookup"}]),
        (select, [{"operation": []}, {"input_schema_json": "{}"}, {"confirm": "install and allow launch"},
                  {"review_id": "bad"}, {"review_sha256": "bad"}, {"grant": True}]),
    ):
        for patch in invalid:
            assert (await api.post("setup", review_id=plan_id, command={**command, **patch})).status_code == 422
        for field in command:
            incomplete = {key: value for key, value in command.items() if key != field}
            assert (await api.post("setup", review_id=plan_id, command=incomplete)).status_code == 422
        assert (await api.post("setup", review_id=str(uuid4()), command=command)).status_code == 409
    assert (await api.post("control", instance=str(uuid4()), command=preview)).status_code == 422
    for command in (listing, select):
        assert (await api.post("control", instance=str(uuid4()), command=command)).status_code == 409
    api.plan.setup.assert_not_called()

    for command in (preview, {**preview, "mirror_base64": "YWJj"}, listing, select):
        result = {"message": "Host response for " + command["action"]}
        api.plan.setup.return_value = {"services": api.plan.services, "result": result}
        response = await api.post("setup", review_id=plan_id, command=command)
        assert response.json() == {**review, "result": result}
        api.plan.setup.assert_awaited_once_with(command)
        api.plan.setup.reset_mock()

    api.client.control.return_value = {"status": "running", "launch": str(uuid4()), "instance": str(uuid4())}
    for command in (preview, listing, select):
        assert (await api.post("setup", review_id=plan_id, command=command)).status_code == 409
    api.plan.setup.assert_not_called()
    api.plan.deploy.assert_not_called()
    assert api.store.get(api.state["id"]) == api.state


async def test_finder_confirmation_only_references_the_native_preview(api):
    review = (await api.post("plan")).json()
    plan_id = review["review_id"]
    preview = {"action": "finder_preview", "model": "gpt-6.1-sol", "mode": "web", "need": "public transit"}
    query = {"action": "finder_query", "review_id": str(uuid4()), "confirm": "find"}
    registry = {"action": "registry", "keyword": "transit", "confirm": "search"}
    for extra in ({"after": None}, {"after": 2}, {"after": "A" * 64}, {"after": "a" * 63},
                  {"cursor": "remote"}, {"url": "https://other.example/"}):
        assert (await api.post("setup", review_id=plan_id, command={**registry, **extra})).status_code == 422
    for command in ({**preview, "provider": "other"}, {**preview, "mode": True},
                    {**query, "need": "changed"}, {**query, "mode": "exa"}, {**query, "confirm": True}):
        assert (await api.post("setup", review_id=plan_id, command=command)).status_code == 422
    api.plan.setup.assert_not_called()
    api.plan.setup.return_value = {"services": api.plan.services, "result": {}}
    for command in (preview, query, registry, {**registry, "after": "a" * 64}):
        assert (await api.post("setup", review_id=plan_id, command=command)).status_code == 200
        api.plan.setup.assert_awaited_with(command)
    assert "public transit" not in (await api.get()).text
    api.plan.deploy.assert_not_called()
    assert api.store.get(api.state["id"]) == api.state


def _invalid_package_ids():
    digest = "ab01" * 16
    record = {"id": digest, "archive_url": "https://example.org/transit.mcpb"}
    return (None, digest, [], [f"{n:064x}" for n in range(17)], [digest, digest], [record], [None], [1],
            ["a" * 63], ["a" * 65], ["g" * 64], ["A" * 64], ["a" * 64 + "\n"])


async def test_package_finder_only_accepts_distinct_registry_ids(api):
    review = (await api.post("plan")).json()
    ids = [f"{n:064x}" for n in reversed(range(16))]
    preview = {"action": "finder_packages", "tool": "departures", "model": "gpt-6.1-sol",
               "need": "show departures", "package_ids": ids}

    async def setup(**changes):
        return await api.post("setup", review_id=review["review_id"], command={**preview, **changes})

    record = {"id": ids[0], "archive_url": "https://example.org/transit.mcpb"}
    for invalid in _invalid_package_ids():
        assert (await setup(package_ids=invalid)).status_code == 422
    for extra in ({"packages": [record]}, {"url": record["archive_url"]}, {"records": [record]}):
        assert (await setup(**extra)).status_code == 422
    assert (await api.post("setup", review_id=str(uuid4()), command=preview)).status_code == 409
    api.plan.setup.assert_not_called()

    api.plan.setup.return_value = {"result": {}}
    assert (await setup()).json() == {**review, "result": {}}
    api.plan.setup.assert_awaited_once_with(preview)


@pytest.mark.parametrize("action,source", [
    ("finder_select", {"url": "https://transit.example/mcp"}),
    ("finder_draft", {"url": "https://transit.example/mcp", "operation": "departures",
                      "definition_sha256": "01af" * 16}),
    ("finder_packages", {"tool": "departures", "package_ids": ["ab01" * 16]}),
    ("finder_installed_draft", {"tool": "departures", "receipt_sha256": "ab01" * 16}),
])
async def test_inspected_finder_previews_require_separate_confirmation(api, action, source):
    review = (await api.post("plan")).json()

    async def setup(command):
        return await api.post("setup", review_id=review["review_id"], command=command)

    preview = {"action": action, "model": "gpt-6.1-sol", "need": "show departures from Central", **source}
    for field in source.keys() & {"definition_sha256", "receipt_sha256"}:
        for digest in ("a" * 63, "a" * 65, "A" * 64, "g" * 64, "a" * 64 + "\n"):
            assert (await setup({**preview, field: digest})).status_code == 422
    for field in {"url", "operation", "definition_sha256", "receipt_sha256", "tool"} - source.keys():
        assert (await setup({**preview, field: "a" * 64})).status_code == 422
    for key in preview:
        assert (await setup({k: v for k, v in preview.items() if k != key})).status_code == 422
        assert (await setup({**preview, key: []})).status_code == 422
    for extra in ({"schema": {}}, {"operations": []}, {"settings": {}}, {"mode": "web"},
                  {"provider": "other"}, {"arguments": {}}, {"confirm": "find"},
                  {"input_schema_json": "{}"}, {"public_arguments": {}}):
        assert (await setup({**preview, **extra})).status_code == 422
    assert (await api.post("control", instance=str(uuid4()), command=preview)).status_code == 422
    assert (await api.post("setup", review_id=str(uuid4()), command=preview)).status_code == 409
    api.plan.setup.assert_not_called()

    finder_id = str(uuid4())
    result = {"finder": {"review_id": finder_id}}
    if action == "finder_installed_draft":
        result["finder"].update(mode="installed_draft", model=preview["model"], provider="openai",
                                need=preview["need"], operation="list_departures",
                                receipt_sha256=source["receipt_sha256"], input_schema_json='{"type":"object"}')
    api.plan.setup.return_value = {"result": result}
    assert (await setup(preview)).json() == {**review, "result": result}
    api.plan.setup.assert_awaited_once_with(preview)
    assert (await api.get()).json() == review

    query = {"action": "finder_query", "review_id": finder_id}
    assert (await setup(query)).status_code == 422
    query["confirm"] = "find"
    for key in preview.keys() - {"action"}:
        assert (await setup({**query, key: preview[key]})).status_code == 422
    api.plan.setup.assert_awaited_once_with(preview)
    draft = action in ("finder_draft", "finder_installed_draft")
    result = {"public_arguments": {"station": "Central"}} if draft else {}
    api.plan.setup.return_value = {"result": result}
    assert (await setup(query)).json() == {**review, "result": result}
    api.plan.setup.assert_awaited_with(query)
    assert (await api.get()).json() == review
    api.plan.deploy.assert_not_called()
    assert api.store.get(api.state["id"]) == api.state


async def test_request_shape_does_not_select_a_process_or_authority(api):
    for changes in [
        {"version": True}, {"version": 0}, {"version": "1"}, {"version": 2**63},
        {"sha256": " "}, {"sha256": False}, {"state_dir": "/tmp"},
        {"operator": "echo"}, {"command": {}}, {"review_id": str(uuid4())},
    ]:
        assert (await api.post("plan", **changes)).status_code == 422
    for action in ("setup", "deploy", "cancel", "control", "stop", "status", "console", [], None):
        assert (await api.post(action)).status_code == 422
    for command in ({"action": "console", "origin": ORIGIN}, {"action": "status"}, {"action": "stop"},
                    {"action": "controls", "grant": True}, {"action": "prepare", "bindings": []},
                    {"action": "confirm", "review_id": "x", "instance": "other"}):
        assert (await api.post("control", instance=str(uuid4()), command=command)).status_code == 422
    for command in ({"action": "console"}, {"action": "deploy"}, {"action": "prepare", "bindings": {}},
                    {"action": "registry", "keyword": "a"}, {"action": "discover", "url": "a", "confirm": True}):
        assert (await api.post("setup", review_id=str(uuid4()), command=command)).status_code == 422

    url = api.state["id"]
    for query in ("?version=1", "?version=1&version=1&sha256=" + api.selection["sha256"],
                  "?version=01&sha256=" + api.selection["sha256"], "?token=x"):
        assert (await api.http.get(url + query)).status_code == 422
    assert (await api.http.get("invalid")).status_code == 422
    body = json.dumps({**api.selection, "action": "setup", "review_id": str(uuid4()),
                       "command": {"action": "prepare", "bindings": [{"kind": "text"}]}})
    for data in (body.replace('"kind":', '"kind":"duplicate","kind":'),
                 body.replace('"text"', 'NaN'), " " * 1_000_001):
        assert (await api.http.post(url, content=data, headers={"Content-Type": "application/json"})).status_code == 422
    assert (await api.http.post(url, content=body)).status_code == 422
    api.client.plan.assert_not_called()
    api.client.control.assert_not_called()


async def test_saved_guide_rechecked_before_setup_and_deploy(api):
    assert (await api.post("plan", sha256="0" * 64)).status_code == 409
    assert (await api.post("plan", version=2)).status_code == 409
    api.client.plan.assert_not_called()
    review_id = (await api.post("plan")).json()["review_id"]
    api.store.save_operation(api.state["id"], {"status": "running"})
    assert (await api.post("deploy", review_id=review_id)).status_code == 409
    api.store.save_operation(api.state["id"], {"status": "completed"})
    api.store.save(api.state, 1)
    assert (await api.get()).status_code == 409
    for version in (1, 2):
        assert (await api.post("deploy", version=version, review_id=review_id)).status_code == 409
        assert (await api.post("setup", version=version, review_id=review_id,
                               command={"action": "prepare", "bindings": []})).status_code == 409
    api.plan.setup.assert_not_called()
    api.plan.deploy.assert_not_called()


async def _deploy(api):
    review_id = (await api.post("plan")).json()["review_id"]
    first, second = await asyncio.gather(*(api.post("deploy", review_id=review_id) for _ in range(2)))
    assert sorted([first.status_code, second.status_code]) == [200, 409]
    api.plan.deploy.assert_awaited_once()
    assert (await api.get()).json() == {**api.selection, "status": "starting"}
    assert (await api.post("plan")).status_code == 409
    return {"status": "running", "launch": api.plan.deploy.await_args.args[0], "instance": str(uuid4()),
            "generation": str(uuid4()), "private": "must not reach browser"}


async def test_registry_search_reaches_only_the_selected_running_instance(api):
    host = await _deploy(api)
    instance = host["instance"]
    command = {"action": "registry", "keyword": "maps", "confirm": "search"}
    api.client.control.reset_mock()
    for invalid in ({"keyword": []}, {"confirm": True}, {"after": None}, {"after": "c" * 63},
                    {"after": "X" * 64}, {"endpoint": "https://example.org"}, {"member": "reader"}):
        assert (await api.post("control", instance=instance, command={**command, **invalid})).status_code == 422
    assert (await api.post("control", instance=instance, command={"action": "registry", "keyword": "maps"})).status_code == 422
    api.client.control.assert_not_called()
    api.client.control.return_value = host
    assert (await api.post("control", instance=str(uuid4()), command=command)).status_code == 409
    api.client.control.assert_awaited_once_with(api.selection["sha256"], {"action": "status"})
    for extra in ({}, {"after": "b" * 64}):
        reply = {"listings": [], "registry_remaining": 3}
        api.client.control.side_effect = [host, reply]
        response = await api.post("control", instance=instance, command={**command, **extra})
        assert response.json() == reply
        api.client.control.assert_awaited_with(api.selection["sha256"], {**command, **extra}, instance)
    assert api.store.get(api.state["id"]) == api.state


async def test_setup_inspection_uses_the_planner_inventory_without_an_id(api):
    review = (await api.post("plan")).json()
    inspect = {"action": "inspect", "url": "https://maps.example/mcp", "operation": "lookup"}
    invalid = {**inspect, "inventory_id": str(uuid4())}
    assert (await api.post("setup", review_id=review["review_id"], command=invalid)).status_code == 422
    api.plan.setup.assert_not_called()
    api.plan.setup.return_value = {"result": {"operation": "lookup"}}
    response = await api.post("setup", review_id=review["review_id"], command=inspect)
    assert response.json() == {**review, "result": {"operation": "lookup"}}
    api.plan.setup.assert_awaited_once_with(inspect)


async def test_running_finder_rejects_unreviewed_inputs_before_contacting_the_host(api):
    identifier = "12345678-abcd-4def-8123-0123456789ab"
    question = {"model": "gpt-6.1-sol", "need": "show departures"}
    preview = {"action": "finder_preview", "mode": "keywords", **question}
    select = {"action": "finder_select", "url": "https://transit.example/mcp", "inventory_id": identifier, **question}
    packages = {"action": "finder_packages", "package_ids": ["ab01" * 16], **question}
    draft = {**select, "action": "finder_draft", "operation": "departures", "definition_sha256": "ab01" * 16}
    query = {"action": "finder_query", "review_id": identifier, "confirm": "find"}
    instance = str(uuid4())

    async def reject(command):
        assert (await api.post("control", instance=instance, command=command)).status_code == 422

    for command in (preview, select, packages, draft, query):
        for field in command:
            await reject({k: v for k, v in command.items() if k != field})
            for invalid in (True, [], " "):
                await reject({**command, field: invalid})
        for field, value in {**preview, **packages, **draft, **query}.items():
            if field not in command:
                await reject({**command, field: value})
        for extra in ({"provider": "openai"}, {"schema": {}}, {"input_schema_json": "{}"}, {"inventory": []},
                      {"operations": ["departures"]}, {"public_arguments": {}}, {"grant": True}):
            await reject({**command, **extra})
        for key in command.keys() & {"inventory_id", "review_id"}:
            for invalid in (identifier.upper(), identifier.replace("-", ""), identifier.replace("-4def", "-1def"),
                            identifier.replace("-8123", "-7123"), "00000000-0000-0000-0000-000000000000"):
                await reject({**command, key: invalid})
    for mode in ("suggest", "web", "exa", "select", "draft", "packages", "installed_draft", "Keywords"):
        await reject({**preview, "mode": mode})
    for invalid in ("é" * 129, "extra ", "two\nlines"):
        await reject({**preview, "need": invalid})
        await reject({**packages, "need": invalid})
    for invalid in _invalid_package_ids():
        await reject({**packages, "package_ids": invalid})
    for extra in ({"tool": "departures"}, {"selection_id": identifier}, {"packages": [{"name": "transit"}]},
                  {"archive_url": "https://example.org/transit.mcpb"}):
        await reject({**packages, **extra})
    for invalid in ("a" * 63, "A" * 64, "g" * 64):
        await reject({**draft, "definition_sha256": invalid})
    for invalid in ("Find", "find ", "search"):
        await reject({**query, "confirm": invalid})
    for command in (select, packages, draft):
        assert (await api.post("setup", review_id=str(uuid4()), command=command)).status_code == 422
    api.client.control.assert_not_called()
    api.plan.setup.assert_not_called()


@pytest.mark.parametrize("action,answer", [
    ("finder_preview", {"keywords": ["transit"]}),
    ("finder_select", {"lead": {"operation": "departures"}}),
    ("finder_packages", {"package": {"name": "org.example/transit", "version": "1.0.0",
                                     "archive_url": "https://example.org/transit.mcpb", "archive_sha256": "ab" * 32},
                         "rationale": "Lists departures."}),
    ("finder_draft", {"public_arguments": {"station": "Montréal"}}),
])
async def test_running_finder_requires_separate_confirmation_on_the_selected_instance(api, action, answer):
    host = await _deploy(api)
    model = "gpt-6.1-sol"
    source = {"url": "https://transit.example/mcp", "inventory_id": str(uuid4())}
    fields = {
        "finder_preview": {"mode": "keywords"},
        "finder_select": source,
        "finder_packages": {"package_ids": ["ab01" * 16]},
        "finder_draft": {**source, "operation": "departures", "definition_sha256": "ab01" * 16},
    }
    preview = {"action": action, "model": model, "need": "départs de Montréal", **fields[action]}
    review = {"finder": {"review_id": str(uuid4()), "provider": "openai", "model": model, "need": preview["need"]}}
    if action == "finder_packages":
        review["finder"].update(mode="packages", packages=[answer["package"]])
    query = {"action": "finder_query", "review_id": review["finder"]["review_id"], "confirm": "find"}

    async def control(command):
        return await api.post("control", instance=host["instance"], command=command)

    controls = {"finder_models": [model], "finder_providers": {model: "openai"}, "live_package_finder": True}
    api.client.control.side_effect = [host, controls]
    assert (await control({"action": "controls"})).json() == controls
    for command in (preview, query):
        for status in ({**host, "instance": str(uuid4())}, {**host, "status": "stopping"}):
            api.client.control.reset_mock()
            api.client.control.side_effect = [status]
            assert (await control(command)).status_code == 409
            api.client.control.assert_awaited_once_with(api.selection["sha256"], {"action": "status"})
    for command, reply in ((preview, review), (query, answer), (query, {"error": "Review the public question again."})):
        api.client.control.reset_mock()
        api.client.control.side_effect = [host, reply]
        assert (await control(command)).json() == reply
        assert api.client.control.await_count == 2
        api.client.control.assert_awaited_with(api.selection["sha256"], command, host["instance"])
    api.plan.setup.assert_not_called()
    assert api.store.get(api.state["id"]) == api.state


@pytest.mark.parametrize("action", ["discover", "inspect"])
async def test_public_preview_only_relays_the_selected_running_host_request(api, action):
    host = await _deploy(api)
    instance = host["instance"]
    url = "https://maps.example/mcp"
    discover = {"action": "discover", "url": url, "confirm": "inspect maps.example"}
    inventory_id = "12345678-abcd-4def-8123-0123456789ab"
    inspect = {"action": "inspect", "url": url, "operation": "lookup", "inventory_id": inventory_id}
    command = discover if action == "discover" else inspect
    api.client.control.reset_mock()

    async def control(request):
        return await api.post("control", instance=instance, command=request)

    for field in command:
        incomplete = {key: value for key, value in command.items() if key != field}
        assert (await control(incomplete)).status_code == 422
        assert (await control({**command, field: True})).status_code == 422
    for extra in ({"preview_public": True}, {"account": "mine"}, {"input_schema": {}},
                  {"public_arguments": {}}, {"grant": True}, {"after": "b" * 64}):
        assert (await control({**command, **extra})).status_code == 422
    if action == "inspect":
        for invalid in ("", "invalid", inventory_id.upper(), inventory_id.replace("-", ""),
                        "{" + inventory_id + "}", inventory_id.replace("-4def", "-1def"),
                        inventory_id.replace("-8123", "-7123"), "00000000-0000-0000-0000-000000000000"):
            assert (await control({**inspect, "inventory_id": invalid})).status_code == 422
    else:
        assert (await control({**discover, "inventory_id": inventory_id})).status_code == 422
    assert (await control({**discover, **inspect, "action": action})).status_code == 422
    assert (await control({**discover, "action": "lookup_account"})).status_code == 422
    api.client.control.assert_not_called()

    for status in ({**host, "instance": str(uuid4())}, {**host, "status": "stopping"}):
        api.client.control.return_value = status
        assert (await control(command)).status_code == 409
        api.client.control.assert_awaited_once_with(api.selection["sha256"], {"action": "status"})
        api.client.control.reset_mock()

    result = ({"url": url, "operations": ["lookup"], "inventory_id": inventory_id} if action == "discover"
              else {"url": url, "operation": "lookup", "input_schema": {"type": "object"}})
    for reply in ({"error": "Search the registry again."}, result):
        api.client.control.side_effect = [host, reply]
        assert (await control(command)).json() == reply
        api.client.control.assert_awaited_with(api.selection["sha256"], command, instance)
    api.plan.setup.assert_not_called()
    assert api.store.get(api.state["id"]) == api.state


async def test_live_lookup_needs_explicit_domain_confirmation_and_leaves_no_saved_account(api):
    host = await _deploy(api)
    instance = host["instance"]
    url = "https://maps.example/mcp"
    lookup = {"action": "lookup_account", "url": url, "confirm": "sign in maps.example"}
    api.client.control.reset_mock()
    for patch in ({"confirm": "sign in other.example"}, {"confirm": True}, {"account": "other"},
                  {"token": "private"}, {"callback": "other"}, {"inputs": []}, {"grant": True},
                  {"url": "https://user:pass@maps.example/"}, {"url": url + "?token=private"},
                  {"url": url + "#private"}, {"url": "http://maps.example/"}):
        response = await api.post("control", instance=instance, command={**lookup, **patch})
        assert response.status_code == 422 and "private" not in response.text
    api.client.control.assert_not_called()

    api.client.control.return_value = host
    assert (await api.post("control", instance=str(uuid4()), command=lookup)).status_code == 409
    api.client.control.assert_awaited_once_with(api.selection["sha256"], {"action": "status"})
    result = {"url": url, "account": "verified-operator", "operations": ["get_map"]}
    api.client.control.side_effect = [host, result, host]
    assert (await api.post("control", instance=instance, command=lookup)).json() == result
    api.client.control.assert_awaited_with(api.selection["sha256"], lookup, instance)
    assert "verified-operator" not in (await api.get()).text
    api.plan.setup.assert_not_called()
    assert api.store.get(api.state["id"]) == api.state


async def test_live_account_review_relays_only_one_public_descriptor_to_the_running_host(api):
    host = await _deploy(api)
    instance = host["instance"]
    command = {"action": "add_account_read", "member": "editor:main", "read_operation": "places.read",
               "resource": "venue", "purpose": "check-location"}
    call = {"account": "verified-operator", "operation": "get_map", "confirm": "read",
            "public_arguments": {"region": "west", "open": False, "number": 42}}
    oauth = {**call, "kind": "oauth", "url": "https://maps.example/mcp"}
    pin = {"identity": {"publisher": "example", "name": "maps", "version": "1"},
           "strategy": "hosted", "library_digest": "a" * 64}
    hosted = {**call, "kind": "hosted", "hosted": pin}
    app = {"app_id": "A123", "client_id": "123.456", "callback_port": 3118, "browser_prompt": True}
    slack = {"kind": "slack", "account": "T123:U456", "channel": "C789", "limit": 20, "slack": app,
             "confirm": "read"}
    api.client.control.reset_mock()

    async def control(request):
        return await api.post("control", instance=instance, command=request)

    request = {**command, "binding_json": json.dumps(oauth)}
    assert (await api.post("setup", review_id=str(uuid4()), command=request)).status_code == 422
    for field in request:
        assert (await control({k: v for k, v in request.items() if k != field})).status_code == 422
        assert (await control({**request, field: True})).status_code == 422
    for extra in ({"server": "mine"}, {"tool": "mine"}, {"grant": True}, {"confirm": "apply"},
                  {"client_secret": "private"}, {"bindings": [oauth]},
                  {"public_search": {"parameter": "query", "phrases": ["C++ guide"]}}):
        assert (await control({**request, **extra})).status_code == 422
    for invalid in (
        {**oauth, "confirm": "login"}, {**oauth, "kind": "public"}, {**oauth, "access_token": "private"},
        {**oauth, "url": "https://maps.example/?token=private"}, {**oauth, "public_arguments": {"x": {}}},
        {**hosted, "hosted": {**pin, "identity": {**pin["identity"], "secret": "private"}}},
        {**slack, "slack": {**app, "secret_file": "/private"}}, {**slack, "slack": {**app, "client_secret": "private"}},
        {**slack, "slack": {**app, "browser_prompt": False}}, {**slack, "slack": {**app, "browser_prompt": 1}},
        {**slack, "slack": {**app, "callback_port": True}}, {**slack, "limit": False},
    ):
        response = await control({**command, "binding_json": json.dumps(invalid)})
        assert response.status_code == 422 and "private" not in response.text
    raw = json.dumps(oauth)
    limit = raw.ljust(16 * 1024)
    for invalid in ("", "null", "[]", raw + "{}", raw.replace("42", "42, \"number\": 1"),
                    raw.replace("42", "1e999"), raw.replace("west", r"\ud800"), limit + " "):
        assert (await control({**command, "binding_json": invalid})).status_code == 422
    api.client.control.assert_not_called()

    for status in ({**host, "instance": str(uuid4())}, {**host, "status": "stopping"}):
        api.client.control.return_value = status
        assert (await control(request)).status_code == 409
        api.client.control.assert_awaited_once_with(api.selection["sha256"], {"action": "status"})
        api.client.control.reset_mock()
    for binding in (limit, json.dumps(hosted), json.dumps(slack)):
        request = {**command, "binding_json": binding}
        review = {"review_id": str(uuid4()), "details": {"operation": "add_account_read"}}
        api.client.control.side_effect = [host, review]
        assert (await control(request)).json() == review
        assert api.client.control.await_count == 2
        api.client.control.assert_awaited_with(api.selection["sha256"], request, instance)
        api.client.control.reset_mock()
    api.plan.setup.assert_not_called()
    assert api.store.get(api.state["id"]) == api.state


async def test_live_package_commands_require_separate_selection_launch_and_install(api):
    host = await _deploy(api)
    instance = host["instance"]
    begin = {"action": "begin_live_package", "member": "editor:main", "read_operation": "places.read",
             "resource": "venue", "purpose": "check-location"}
    preview = {"action": "preview_package_listing", "selection_id": str(uuid4()), "tool": "report",
               "publisher": "maps", "license": "MIT", "source": "https://example.org/documentation",
               "archive_url": "https://example.org/maps.mcpb", "archive_sha256": "a" * 64,
               "pin": "a" * 64, "confirm": "example.org"}
    inspect = {**preview, "action": "inspect_package", "operation": "lookup", "input_schema_json": "{}"}
    listing = {"action": "list_package_tools", "review_id": str(uuid4()), "review_sha256": "b" * 64,
               "confirm": "launch once to list tools"}
    npm_preview = {"action": "preview_npm_listing", "selection_id": preview["selection_id"], "tool": preview["tool"],
                   "npm_package_id": "ab01" * 16, "confirm": "registry.npmjs.org"}
    npm_listing = {**listing, "action": "list_npm_package_tools", "review_id": str(uuid4()), "pin": "ef02" * 16}
    select = {"action": "select_package_tool", "review_id": str(uuid4()), "review_sha256": "c" * 64,
              "operation": "lookup"}
    install = {"action": "install_package", "review_id": str(uuid4()), "review_sha256": "d" * 64,
               "confirm": "install and allow launch"}
    api.client.control.reset_mock()

    async def control(command):
        return await api.post("control", instance=instance, command=command)

    for command in (begin, preview, inspect, npm_preview, npm_listing):
        assert (await api.post("setup", review_id=str(uuid4()), command=command)).status_code == 422
    for command in (npm_preview, npm_listing):
        for key in command.keys() & {"npm_package_id", "review_sha256", "pin"}:
            for invalid in ("a" * 63, "a" * 65, "A" * 64, "g" * 64, "a" * 64 + "\n", "sha256:" + "a" * 64):
                assert (await control({**command, key: invalid})).status_code == 422
        for key in command.keys() & {"selection_id", "review_id"}:
            for invalid in ("bad", "12345678-aaaa-1abc-8123-123456789abc", "12345678-AAAA-4ABC-8123-123456789ABC"):
                assert (await control({**command, key: invalid})).status_code == 422
        for extra in ({"package": "@example/maps"}, {"package_version": "1.0.0"}, {"archive_url": "https://example.org"},
                      {"mirror_base64": "YWJj"}, {"argv": []}, {"node": "/bin/node"}, {"operation": "lookup"}):
            assert (await control({**command, **extra})).status_code == 422
    for command, invalid in (
        (begin, [{"tool": "mine"}, {"selection_id": str(uuid4())}]),
        (preview, [{"selection_id": "bad"}, {"pin": "bad"}, {"mirror_base64": ""}, {"operation": "lookup"}]),
        (inspect, [{"selection_id": "bad"}, {"archive_sha256": "A" * 64}, {"mirror_base64": "x" * 699_053}]),
        (listing, [{"review_id": "bad"}, {"confirm": install["confirm"]}, {"selection_id": str(uuid4())},
                   {"pin": npm_listing["pin"]}]),
        (npm_preview, [{"confirm": "registry.npmjs.org "}, {"confirm": listing["confirm"]},
                       {"tool": " "}, {"tool": "@example/maps"}, {"tool": "x" * 65},
                       {"pin": npm_listing["pin"]}, {"review_id": npm_listing["review_id"]}]),
        (npm_listing, [{"confirm": install["confirm"]}, {"confirm": npm_preview["confirm"]},
                       {"selection_id": npm_preview["selection_id"]}, {"npm_package_id": npm_preview["npm_package_id"]}]),
        (select, [{"review_sha256": "bad"}, {"input_schema_json": "{}"}, {"argv": []}]),
        (install, [{"review_id": "bad"}, {"confirm": listing["confirm"]}, {"node": "/bin/node"}]),
    ):
        for field in command:
            incomplete = {key: value for key, value in command.items() if key != field}
            assert (await control(incomplete)).status_code == 422
            assert (await control({**command, field: True})).status_code == 422
        for extra in [*invalid, {"grant": True}]:
            assert (await control({**command, **extra})).status_code == 422
    api.client.control.assert_not_called()

    for command in (begin, preview, listing, npm_preview, npm_listing, select, install, {**inspect, "mirror_base64": "YWJj"}):
        api.client.control.return_value = {**host, "instance": str(uuid4())}
        assert (await control(command)).status_code == 409
        api.client.control.assert_awaited_once_with(api.selection["sha256"], {"action": "status"})
        api.client.control.reset_mock()
        reply = {"message": "Host response for " + command["action"]}
        api.client.control.side_effect = [host, reply]
        assert (await control(command)).json() == reply
        assert api.client.control.await_count == 2
        api.client.control.assert_awaited_with(api.selection["sha256"], command, instance)
        api.client.control.reset_mock(side_effect=True)
    api.plan.setup.assert_not_called()
    assert api.store.get(api.state["id"]) == api.state


@pytest.mark.parametrize("action", ["add_public_read", "add_installed_read"])
async def test_live_read_relays_only_a_bound_request_for_host_review(api, action):
    host = await _deploy(api)
    instance = host["instance"]
    identifier = "12345678-abcd-4def-8123-0123456789ab"
    command = {"action": action, "member": "editor:main", "read_operation": "places.read",
               "resource": "venue", "purpose": "check-location",
               "arguments_json": '{ "place": "Zürich", "id": 18446744073709551615 }'}
    if action == "add_public_read":
        id_field, digest_field = "inventory_id", "definition_sha256"
        command.update(url="https://maps.example/mcp", operation="lookup", result_kib="8")
    else:
        id_field, digest_field = "selection_id", "receipt_sha256"
        command.update(raw_operation="lookup")
    command.update({id_field: identifier, digest_field: "abcd" * 16})
    api.client.control.reset_mock()

    async def control(request):
        return await api.post("control", instance=instance, command=request)

    assert (await api.post("setup", review_id=str(uuid4()), command=command)).status_code == 422
    for field in command:
        incomplete = {key: value for key, value in command.items() if key != field}
        assert (await control(incomplete)).status_code == 422
        assert (await control({**command, field: 8})).status_code == 422
    for invalid in (identifier.upper(), identifier.replace("-", ""), identifier.replace("-4def", "-1def")):
        assert (await control({**command, id_field: invalid})).status_code == 422
    for digest in ("a" * 63, "a" * 65, "A" * 64, "g" * 64, "a" * 64 + "\n", "sha256:" + "a" * 64):
        assert (await control({**command, digest_field: digest})).status_code == 422
    limit = '{"x":"' + "é" * 8188 + '"}'
    assert len(limit.encode()) == 16 * 1024
    for invalid in ({}, "", "null", "[]", "42", "{}{}", '{"x":1,"x":2}', r'{"a":[{"x":1,"\u0078":2}]}',
                    '{"x":NaN}', '{"x":1e999}', r'{"x":"\ud800"}', limit + " "):
        assert (await control({**command, "arguments_json": invalid})).status_code == 422
    for extra in ({"grant": True}, {"grant_window": "1h"}, {"tool": "other"}, {"identity": "other:main"},
                  {"public_arguments": {}}, {"review_id": str(uuid4())}, {"confirm": "apply"}):
        assert (await control({**command, **extra})).status_code == 422
    if action == "add_installed_read":
        search = {"parameter": "query", "phrases": ["C++ guide"]}
        assert (await control({**command, "public_search": search})).status_code == 422
    api.client.control.assert_not_called()

    for status in ({**host, "instance": str(uuid4())}, {**host, "status": "stopping"}):
        api.client.control.return_value = status
        assert (await control(command)).status_code == 409
        api.client.control.assert_awaited_once_with(api.selection["sha256"], {"action": "status"})
        api.client.control.reset_mock()

    offer = {"review_id": str(uuid4()), "details": {"operation": action}}
    for request, reply in ((command, offer), ({**command, "arguments_json": limit}, {"error": "Review again."})):
        api.client.control.side_effect = [host, reply]
        assert (await control(request)).json() == reply
        assert api.client.control.await_count == 2
        api.client.control.assert_awaited_with(api.selection["sha256"], request, instance)
        api.client.control.reset_mock()
    api.plan.setup.assert_not_called()
    assert api.store.get(api.state["id"]) == api.state


async def test_live_public_search_relays_only_exact_choices_for_host_review(api):
    host = await _deploy(api)
    instance = host["instance"]
    search = {"parameter": "query", "phrases": ["Rust 1.91", "C++ guide", "azure_linux-v2"]}
    command = {"action": "add_public_read", "member": "editor:main", "read_operation": "docs.read",
               "resource": "docs", "purpose": "check-release", "inventory_id": str(uuid4()),
               "url": "https://docs.example/mcp", "operation": "lookup", "definition_sha256": "ab" * 32,
               "arguments_json": '{ "locale": "en-US" }', "result_kib": "16", "public_search": search}
    api.client.control.reset_mock()

    async def control(**changes):
        return await api.post("control", instance=instance, command={**command, **changes})

    for invalid in (None, "registry suggestion", [], {}, {"parameter": "query"}, {"phrases": ["guide"]},
                    {**search, "grant": True}):
        assert (await control(public_search=invalid)).status_code == 422
    for parameter in (False, "", "1query", "a" * 65, "bad name", "locale"):
        assert (await control(public_search={**search, "parameter": parameter})).status_code == 422
    for phrases in ("guide", [], [False], [[]], ["x", "x"], list("123456789"), [""], ["x" * 121],
                    [" a"], ["a "], ["a  b"], ["a\nb"], ["a -b"], ["a/b"], ["é"]):
        assert (await control(public_search={**search, "phrases": phrases})).status_code == 422
    body = json.dumps({**api.selection, "action": "control", "instance": instance, "command": command})
    duplicate = body.replace('"parameter":', '"parameter":"other","parameter":')
    response = await api.http.post(api.state["id"], content=duplicate, headers={"Content-Type": "application/json"})
    assert response.status_code == 422
    fixed = {f"arg{i}": i for i in range(15)}
    assert (await control(arguments_json=json.dumps({**fixed, "other": 1}))).status_code == 422
    assert (await control(confirm="apply")).status_code == 422
    api.client.control.assert_not_called()

    api.client.control.return_value = {**host, "instance": str(uuid4())}
    assert (await control()).status_code == 409
    api.client.control.assert_awaited_once_with(api.selection["sha256"], {"action": "status"})
    limit = {"parameter": "q" * 64, "phrases": ["x" * 120, *list("1234567")]}
    for changes in ({}, {"arguments_json": json.dumps(fixed), "public_search": limit}):
        request = {**command, **changes}
        offer = {"review_id": str(uuid4()), "details": {"public_search": request["public_search"]}}
        api.client.control.side_effect = [host, offer]
        assert (await control(**changes)).json() == offer
        api.client.control.assert_awaited_with(api.selection["sha256"], request, instance)
    api.plan.setup.assert_not_called()
    assert api.store.get(api.state["id"]) == api.state


async def test_retire_live_read_relays_only_a_selection_for_a_fresh_running_host_review(api):
    host = await _deploy(api)
    instance = host["instance"]
    command = {"action": "retire_live_read", "identity": "editor:main", "tool": "live_minutes"}
    api.client.control.reset_mock()

    async def control(request):
        return await api.post("control", instance=instance, command=request)

    assert (await api.post("setup", review_id=str(uuid4()), command=command)).status_code == 422
    for field in command:
        assert (await control({k: v for k, v in command.items() if k != field})).status_code == 422
        for invalid in (True, "", " "):
            assert (await control({**command, field: invalid})).status_code == 422
    for extra in ({"grant_id": str(uuid4())}, {"review_id": str(uuid4())}, {"confirm": "apply"},
                  {"can_retire": True}, {"source": {}}, {"row_sha256": "0" * 64}, {"replacement": "other"}):
        assert (await control({**command, **extra})).status_code == 422
    api.client.control.assert_not_called()

    api.client.control.return_value = {**host, "instance": str(uuid4())}
    assert (await control(command)).status_code == 409
    api.client.control.assert_awaited_once_with(api.selection["sha256"], {"action": "status"})
    api.client.control.reset_mock()
    offer = {"review_id": str(uuid4()), "details": {"operation": command["action"]}}
    api.client.control.side_effect = [host, offer]
    assert (await control(command)).json() == offer
    assert api.client.control.await_count == 2
    api.client.control.assert_awaited_with(api.selection["sha256"], command, instance)
    api.plan.setup.assert_not_called()
    assert api.store.get(api.state["id"]) == api.state


async def test_run_inputs_only_reads_from_the_selected_running_instance(api):
    host = await _deploy(api)
    selection = {"run_id": str(uuid4()), "flow": "daily_brief-2", "definition_digest": "sha256:" + "a" * 64}
    command = {"action": "run_inputs", **selection}
    instance = host["instance"]
    api.client.control.reset_mock()
    assert (await api.post("setup", review_id=str(uuid4()), command=command)).status_code == 422
    for field in selection:
        incomplete = {key: value for key, value in command.items() if key != field}
        assert (await api.post("control", instance=instance, command=incomplete)).status_code == 422
    for invalid in ({"run_id": str(uuid4()).replace("-", "")}, {"run_id": 1}, {"run_id": "unknown"},
                    {"run_id": "00000000-0000-0000-0000-000000000000"}, {"run_id": "ABCD1234-1234-1234-1234-123456789012"},
                    {"flow": ""}, {"flow": "Other"}, {"flow": "a" * 41}, {"flow": "a/b"},
                    {"definition_digest": "a" * 64}, {"definition_digest": "sha256:" + "A" * 64},
                    {"definition_digest": "sha256:" + "0" * 63}, {"definition_digest": "sha256:" + "z" * 64},
                    {"params_json": "{}"}, {"review_id": str(uuid4())}, {"confirm": "yes"}):
        assert (await api.post("control", instance=instance, command={**command, **invalid})).status_code == 422
    assert (await api.post("control", version=2, instance=instance, command=command)).status_code == 409
    api.client.control.assert_not_called()

    api.client.control.return_value = host
    assert (await api.post("control", instance=str(uuid4()), command=command)).status_code == 409
    api.client.control.assert_awaited_once_with(api.selection["sha256"], {"action": "status"})
    api.client.control.reset_mock()
    reply = {**selection, "params_json": '{"id":18446744073709551615}'}
    api.client.control.side_effect = [host, reply]
    response = await api.post("control", instance=instance, command=command)
    assert response.json() == reply
    assert api.client.control.await_count == 2
    api.client.control.assert_awaited_with(api.selection["sha256"], command, instance)
    assert api.store.get(api.state["id"]) == api.state


async def test_revise_build_relays_only_a_selection_and_feedback_for_separate_host_review(api):
    host = await _deploy(api)
    instance = host["instance"]
    command = {"action": "revise_build", "flow": "daily_arcade", "run_id": str(uuid4()), "step": "design",
               "member": "designer:main", "resource": "prototype", "purpose": "playtest",
               "content_sha256": "0abc" * 16, "feedback": " " + "é" * 2047 + "\n"}
    api.client.control.reset_mock()

    async def control(request):
        return await api.post("control", instance=instance, command=request)

    assert (await api.post("setup", review_id=str(uuid4()), command=command)).status_code == 422
    for field in command:
        incomplete = {key: value for key, value in command.items() if key != field}
        assert (await control(incomplete)).status_code == 422
        assert (await control({**command, field: []})).status_code == 422
        assert (await control({**command, field: " "})).status_code == 422
    for digest in ("a" * 63, "a" * 65, "A" * 64, "g" * 64, "a" * 64 + "\n", "sha256:" + "a" * 64):
        assert (await control({**command, "content_sha256": digest})).status_code == 422
    for invalid in ({"run_id": "00000000-0000-0000-0000-000000000000"}, {"run_id": str(uuid4()).replace("-", "")},
                    {"flow": "other/flow"}, {"step": "other/step"}, {"feedback": ""}, {"feedback": " \t\n"},
                    {"feedback": command["feedback"] + "x"}, {"filename": "build.html"}, {"local_file": "/other"},
                    {"html": "<html>"}, {"source_html": "<html>"}, {"params_json": "{}"}, {"params": {}},
                    {"effective_params_json": "{}"}, {"private_revision": {}},
                    {"access": "grant"}, {"grant": True}, {"review_id": str(uuid4())}, {"confirm": True}):
        assert (await control({**command, **invalid})).status_code == 422
    api.client.control.assert_not_called()
    api.client.control.return_value = host
    assert (await api.post("control", instance=str(uuid4()), command=command)).status_code == 409
    api.client.control.assert_awaited_once_with(api.selection["sha256"], {"action": "status"})

    revision = {key: value for key, value in command.items() if key not in ("action", "flow")}
    revision["source_html"] = "<html>From the host</html>"
    offer = {"review_id": str(uuid4()), "summary": "Run this workflow once.",
             "details": {"operation": "revise_build", "flow": command["flow"],
                         "effective_params_json": json.dumps({"private_revision": revision})}}
    api.client.control.reset_mock()
    api.client.control.side_effect = [host, offer]
    assert (await control(command)).json() == offer
    assert api.client.control.await_count == 2
    api.client.control.assert_awaited_with(api.selection["sha256"], command, instance)

    confirm = {"action": "confirm", "review_id": offer["review_id"]}
    assert (await control({**confirm, "feedback": "Changed"})).status_code == 422
    receipt = {"message": "Run started."}
    api.client.control.side_effect = [host, receipt]
    assert (await control(confirm)).json() == receipt
    api.client.control.assert_awaited_with(api.selection["sha256"], confirm, instance)
    assert api.store.get(api.state["id"]) == api.state


WRITE_ROUTE = {"action": "add_write_route", "member": "writer:main", "operation": "ticket.create",
               "resource": "team/board", "purpose": "report-bugs", "identity": "reader:main",
               "tool": "issues", "raw_operation": "create_issue", "confirm": "inspect issues.example"}
PUBLIC_WRITE_ROUTE = {**{key: value for key, value in WRITE_ROUTE.items() if key not in ("identity", "tool")},
                      "url": "https://issues.example:8443/mcp"}
WRITE_REVIEW = {"action": "review_write", "proposal_id": "abcd" * 16}
WRITE_REJECT = {**WRITE_REVIEW, "action": "reject_write"}


async def test_write_commands_reject_browser_arguments_destinations_and_approval_overrides(api):
    instance = str(uuid4())

    async def reject(command):
        response = await api.post("control", instance=instance, command=command)
        assert response.status_code == 422 and "private" not in response.text

    for command in (WRITE_ROUTE, PUBLIC_WRITE_ROUTE, WRITE_REVIEW, WRITE_REJECT,
                    {"action": "confirm", "review_id": str(uuid4())},
                    {"action": "cancel", "review_id": str(uuid4())}):
        assert (await api.post("setup", review_id=str(uuid4()), command=command)).status_code == 422
        for field in command:
            await reject({key: value for key, value in command.items() if key != field})
            await reject({**command, field: True})
        for extra in ({"url": "https://other.example/"}, {"server": "other"}, {"account": "private"},
                      {"arguments_json": "{}"}, {"arguments": {"text": "private"}}, {"request_id": str(uuid4())},
                      {"input_schema": {}}, {"definition_sha256": "a" * 64}, {"access_token": "private"},
                      {"grant": True}, {"approved": True}, {"execute": True}):
            await reject({**command, **extra})
    for key in WRITE_ROUTE.keys() - {"action", "confirm"}:
        for value in ("", " ", "a/b/", "a//b", "a/../b", "a/./b", "_id", "id\n", "x" * 193):
            await reject({**WRITE_ROUTE, key: value})
    for operation in ("create/issue", "create@issue", "x" * 129):
        await reject({**WRITE_ROUTE, "raw_operation": operation})
    for url in ("", "not a URL", "https://other.example/", "http://issues.example/", "https://issues.example:443/",
                "https://ISSUES.example/", "https://issues.example/../mcp", "https://user:private@issues.example/",
                "https://issues.example/?token=private", "https://issues.example/#private",
                "https://issues.example/" + "a" * 2048):
        await reject({**PUBLIC_WRITE_ROUTE, "url": url})
    for domain in ("127.0.0.1", "[::1]", "mcp.slack.com", "mcp.slack.com."):
        await reject({**PUBLIC_WRITE_ROUTE, "url": "https://" + domain + "/mcp", "confirm": "inspect " + domain})
    for extra in ({"identity": "other"}, {"tool": "other"}, {"identity": "reader:main", "tool": "issues"}):
        await reject({**PUBLIC_WRITE_ROUTE, **extra})
    for phrase in ("", "approve", "inspect https://issues.example", "inspect issues.example:443", "inspect x\n"):
        await reject({**WRITE_ROUTE, "confirm": phrase})
    for command in (WRITE_REVIEW, WRITE_REJECT):
        for invalid in ("a" * 63, "a" * 65, "A" * 64, "g" * 64, "a" * 64 + "\n", "sha256:" + "a" * 64):
            await reject({**command, "proposal_id": invalid})
        for extra in ({"review_id": str(uuid4())}, {"confirm": "write"}, {"member": "other"}, {"tool": "other"}):
            await reject({**command, **extra})
    for action in ("confirm", "cancel"):
        for invalid in (WRITE_REVIEW["proposal_id"], str(uuid4()).replace("-", ""), "00000000-0000-0000-0000-000000000000"):
            await reject({"action": action, "review_id": invalid})
        await reject({"action": action, "review_id": str(uuid4()), "proposal_id": WRITE_REVIEW["proposal_id"]})
    api.client.control.assert_not_called()
    api.plan.setup.assert_not_called()


@pytest.mark.parametrize("command", [
    WRITE_ROUTE, PUBLIC_WRITE_ROUTE, WRITE_REVIEW, WRITE_REJECT,
    {**WRITE_ROUTE, "identity": "writer:main", "tool": "slack", "confirm": "inspect mcp.slack.com"},
])
async def test_write_review_and_decision_are_separate_and_bound_to_the_live_host(api, command):
    host = await _deploy(api)
    instance = host["instance"]
    details = {"operation": command["action"]}
    receipt = {"message": "Host decision"}
    if "proposal_id" in command:
        details.update(proposal_id=command["proposal_id"], request_id="issue-7", arguments_json='{"body":"private"}')
        receipt["write_receipt"] = {"request_id": details["request_id"], "digest": command["proposal_id"],
                                    "status": "rejected" if command == WRITE_REJECT else "acknowledged"}
    offer = {"review_id": str(uuid4()), "details": details}
    cancel = {"action": "cancel", "review_id": offer["review_id"]}
    expired = {"action": "confirm", "review_id": offer["review_id"]}
    fresh = {**offer, "review_id": str(uuid4())}
    confirm = {"action": "confirm", "review_id": fresh["review_id"]}

    async def control(request):
        return await api.post("control", instance=instance, command=request)

    for request in (command, confirm, cancel):
        for status in ({**host, "instance": str(uuid4())}, {**host, "status": "stopping"}):
            api.client.control.reset_mock()
            api.client.control.side_effect = [status]
            assert (await control(request)).status_code == 409
            api.client.control.assert_awaited_once_with(api.selection["sha256"], {"action": "status"})

    for request, result in ((command, offer), (cancel, {"message": "Review cancelled."}),
                            (expired, {"error": "Expired."}), (command, fresh), (confirm, receipt)):
        api.client.control.reset_mock()
        api.client.control.side_effect = [host, result]
        assert (await control(request)).json() == result
        assert api.client.control.await_count == 2
        api.client.control.assert_awaited_with(api.selection["sha256"], request, instance)
    # A transport failure leaves the decision with the host. Never retry it.
    api.client.control.reset_mock()
    api.client.control.side_effect = [host, ColonyError("Outcome unconfirmed.")]
    assert (await control(confirm)).status_code == 409
    assert api.client.control.await_count == 2
    api.client.control.assert_awaited_with(api.selection["sha256"], confirm, instance)
    api.plan.setup.assert_not_called()
    assert api.store.get(api.state["id"]) == api.state


@pytest.mark.parametrize("operation", ["verify_inputs", "slack_history"])
async def test_account_review_relays_only_the_reviewed_selection(api, operation):
    host = await _deploy(api)
    api.client.control.reset_mock()
    command = {"action": "review", "operation": operation, "identity": "editor:main", "tool": "calendar"}
    for field in ("server", "url", "account", "public_arguments", "grant_window", "can_verify_inputs",
                  "channel_id", "message_ts", "cursor", "can_read_slack_history"):
        response = await api.post("control", instance=host["instance"], command={**command, field: "override"})
        assert response.status_code == 422
    api.client.control.assert_not_called()
    offer = {"review_id": str(uuid4()), "details": {"operation": operation}}
    api.client.control.side_effect = [host, offer]
    response = await api.post("control", instance=host["instance"], command=command)
    assert response.json() == offer
    api.client.control.assert_awaited_with(api.selection["sha256"], command, host["instance"])


async def test_grant_windows_relay_only_the_selected_review_and_confirm_by_id(api):
    host = await _deploy(api)
    grant = {"action": "review", "operation": "grant", "identity": "editor:main", "tool": "release_calendar"}
    windows = ["1h", "8h", "24h"]

    async def relay(command, reply):
        api.client.control.side_effect = [host, reply]
        response = await api.post("control", instance=host["instance"], command=command)
        assert response.json() == reply
        api.client.control.assert_awaited_with(api.selection["sha256"], command, host["instance"])

    await relay({"action": "controls"}, {"grant_windows": windows})
    for window in [*windows, None]:
        # Omitting the field preserves the host's ten-minute default.
        selected = {"grant_window": window} if window else {}
        review_id = str(uuid4())
        await relay({**grant, **selected}, {"review_id": review_id, "details": {"operation": "grant", **selected}})
        await relay({"action": "confirm", "review_id": review_id}, {"message": "Granted"})


async def test_invalid_grant_windows_never_reach_the_host(api):
    grant = {"action": "review", "operation": "grant", "identity": "editor:main", "tool": "release_calendar"}
    invalid = [{**grant, "grant_window": value}
               for value in (None, False, 1, ["1h"], {}, "", "10m", "2h", "1H", " 8h", "24h ")]
    for command in ({**grant, "grant_id": str(uuid4())}, {**grant, "duration_ms": "3600000"},
                    {**grant, "operation": "revoke", "grant_id": str(uuid4())},
                    {**grant, "operation": "login"}, {**grant, "operation": "respawn"},
                    {"action": "controls"}, {"action": "confirm", "review_id": str(uuid4())},
                    {"action": "cancel", "review_id": str(uuid4())}):
        invalid.append({**command, "grant_window": "1h"})
    for command in invalid:
        assert (await api.post("control", instance=str(uuid4()), command=command)).status_code == 422
    api.client.control.assert_not_called()


async def test_reattach_after_edit_is_bound_to_launch_and_live_instance(api):
    host = await _deploy(api)
    api.store.save({**api.state, "status": "review", "proposal": api.state["blueprint"]}, 1)
    await api.app.state.browser.close()
    api.app.state.browser = browser_colony.BrowserColony(api.client)
    assert (await api.http.get(api.state["id"])).json() == {"deployments": [api.selection]}
    other = api.store.create({"blueprint": api.state["blueprint"], "status": "ready"})
    assert (await api.http.get(other["id"])).json() == {"deployments": []}
    api.client.control.return_value = {**host, "launch": str(uuid4())}
    assert (await api.get()).json() == {**api.selection, "status": "unavailable"}
    assert (await api.post("stop", instance=host["instance"])).status_code == 409
    api.client.control.return_value = host
    assert (await api.get()).json() == {**api.selection, "status": "running", "instance": host["instance"]}
    assert (await api.http.post(other["id"], json={**api.selection, "action": "stop",
                                                   "instance": host["instance"]})).status_code == 409
    assert (await api.post("plan")).status_code == 409
    assert (await api.post("stop_for_setup", instance=host["instance"])).status_code == 409
    assert not api.app.state.browser._stopping
    assert (await api.post("control", instance=str(uuid4()), command={"action": "console"})).status_code == 409

    output = {"run_id": str(uuid4()), "step": "edit", "resource": "brief", "member": "editor", "purpose": "share"}
    for invalid in ("invalid", 42, output["run_id"].replace("-", "")):
        lookup = {"action": "run_status", "run_id": invalid}
        assert (await api.post("control", instance=host["instance"], command=lookup)).status_code == 422
    history = {"action": "recent_public_reads", "identity": "researcher:main"}
    fingerprints = {**history, "action": "public_read_fingerprints"}
    for command in (history, fingerprints):
        for extra in ({"session_id": str(uuid4())}, {"offset": 0}, {"tool": "any"}, {"identity": 123},
                      {"text": "no workbook here"}, {"text_sha256": "a" * 64}):
            assert (await api.post("control", instance=host["instance"], command={**command, **extra})).status_code == 422
    for name in ("delivery", "publish", "run_status", "run_results"):
        command = {**output, "action": name, "path": "/private"}
        assert (await api.post("control", instance=host["instance"], command=command)).status_code == 422
    read = {"action": "review", "identity": "editor:main", "tool": "release_calendar"}
    check = {**read, "action": "check_installation"}
    for extra in ({"path": "other"}, {"receipt_sha256": "a" * 64}, {"operation": "grant"},
                  {"public_arguments": {}}, {"identity": 13}, {"tool": None}):
        assert (await api.post("control", instance=host["instance"], command={**check, **extra})).status_code == 422
    revoke = {**read, "operation": "revoke", "grant_id": str(uuid4())}
    for invalid in ({**read, "operation": "revoke"}, {**revoke, "grant_id": ""},
                    {**revoke, "grant_id": 12}, {**revoke, "operation": "grant"},
                    {**revoke, "operation": "respawn"}, {**revoke, "target": "another"}):
        assert (await api.post("control", instance=host["instance"], command=invalid)).status_code == 422
    once = {"action": "run_once", "flow": "briefing"}
    for extra in ({"method": "meta/run_flow"}, {"params_json": {}}, {"time": "12:00"},
                  {"review_id": str(uuid4())}, {"member": "another:main"}, {"flow": 1}):
        assert (await api.post("control", instance=host["instance"], command={**once, **extra})).status_code == 422
    assert (await api.post("control", instance=str(uuid4()), command=once)).status_code == 409
    # Preserve the original JSON, including duplicates, for the host's strict parser.
    for command in (history, fingerprints, check, revoke, {**read, "operation": "grant"}, once, {**once, "params_json": '{"text":"a","text":"b"}'},
                    {"action": "delivery", **output}, {"action": "publish", **output},
                    {"action": "run_status", "run_id": output["run_id"]},
                    {"action": "run_results", "run_id": output["run_id"]},
                    {"action": "console"}, {"action": "controls"}, {"action": "confirm", "review_id": str(uuid4())},
                    {"action": "daily", "time": "09:45", "timezone": "Europe/Stockholm", "flow": "briefing",
                     "params_json": '{"a":1,"a":2}'}):
        api.client.control.side_effect = [host, {"result": "native"}]
        response = await api.post("control", instance=host["instance"], command=command)
        assert response.json() == {"result": "native"}
        forwarded = {**command, "origin": ORIGIN} if command["action"] == "console" else command
        api.client.control.assert_awaited_with(api.selection["sha256"], forwarded, host["instance"])


async def _after_stop(api):
    async with asyncio.timeout(2):
        while (status := (await api.get()).json())["status"] == "stopping":
            await asyncio.sleep(0)
        return status


async def test_deployment_view_retains_an_open_setup_for_the_same_team(api):
    host = await _deploy(api)
    api.client.control.side_effect = [host, {"status": "stopped", "instance": host["instance"]}]
    assert (await api.post("stop", instance=host["instance"])).json()["status"] == "stopping"
    await asyncio.gather(*api.app.state.browser._stopping.values())
    api.client.control.side_effect = None
    assert (await api.get()).json()["status"] == "stopped"

    query = {**api.selection, "view": "deployment"}
    review = (await api.post("plan")).json()
    assert review["status"] == "review"
    response = await api.http.get(api.state["id"], params=query)
    assert response.json() == {**api.selection, "status": "stopped", "setup_pending": True}
    assert (await api.get()).json() == review
    api.client.control.return_value = host
    assert (await api.http.get(api.state["id"], params=query)).json() == {
        **api.selection, "status": "running", "instance": host["instance"], "setup_pending": True}
    assert (await api.get()).json() == review
    assert (await api.post("stop_for_setup", instance=host["instance"])).status_code == 409
    assert not api.app.state.browser._stopping
    api.plan.close.assert_not_called()
    api.plan.setup.assert_not_called()
    assert (await api.post("cancel", review_id=review["review_id"])).json()["status"] == "idle"


async def test_deployment_view_requires_exact_launch_and_keeps_historical_status(api):
    identity = api.state["id"]
    query = {**api.selection, "view": "deployment"}
    assert (await api.http.get(identity, params=query)).status_code == 409
    api.client.control.assert_not_called()
    host = await _deploy(api)
    other = api.store.create({"blueprint": api.state["blueprint"], "status": "ready"})
    api.store.save(api.state, 1)
    api.client.control.reset_mock()
    for guide, params in ((other["id"], query), (identity, {**query, "version": 2}),
                          (identity, {**query, "sha256": "0" * 64})):
        assert (await api.http.get(guide, params=params)).status_code == 409
    api.client.control.assert_not_called()
    api.client.control.return_value = host
    expected = {**api.selection, "status": "running", "instance": host["instance"]}
    assert (await api.http.get(identity, params=query)).json() == expected
    api.client.control.return_value = {"status": "absent"}
    assert (await api.post("plan", version=2)).json()["status"] == "review"
    api.client.control.return_value = host
    assert (await api.http.get(identity, params=query)).json() == expected
    api.client.control.return_value = {**host, "launch": str(uuid4())}
    assert (await api.http.get(identity, params=query)).json() == {**api.selection, "status": "unavailable"}


async def test_deployment_view_neither_advertises_nor_removes_a_closed_setup(api):
    host = await _deploy(api)
    identity = api.state["id"]
    api.client.control.return_value = host
    assert (await api.get()).json()["status"] == "running"
    api.client.control.return_value = {"status": "absent"}
    assert (await api.post("plan")).json()["status"] == "review"
    review = api.app.state.browser._reviews[identity]
    api.plan.closed = True
    response = await api.http.get(identity, params={**api.selection, "view": "deployment"})
    assert response.json()["status"] == "unconfirmed" and "setup_pending" not in response.json()
    assert api.app.state.browser._reviews[identity] is review


async def test_deployment_view_is_only_for_an_exact_management_get(api, authenticated):
    http, endpoint = authenticated
    query = {**api.selection, "view": "deployment"}
    for params in ({"view": "deployment"}, {**query, "view": ""}, {**query, "view": "review"},
                   {**query, "extra": "x"}, [*query.items(), ("view", "deployment")],
                   [*query.items(), ("view", "review")], [*query.items(), ("version", 1)]):
        assert (await http.get(endpoint, params=params)).status_code == 422
    assert (await http.get(endpoint + "/providers", params=query)).status_code == 422
    assert (await http.post(endpoint, json={**query, "action": "plan"})).status_code == 422
    response = await http.post(endpoint, params={"view": "deployment"}, json={**api.selection, "action": "plan"})
    assert response.status_code == 422
    api.client.control.assert_not_called()
    api.client.plan.assert_not_called()


@pytest.mark.parametrize("action", ["stop", "stop_for_setup"])
async def test_stop_waits_for_native_status_without_holding_browser_request(api, action):
    host = await _deploy(api)
    stop = asyncio.Event()
    stopped = asyncio.Event()

    async def control(digest, command, instance=None):
        assert digest == api.selection["sha256"]
        if command == {"action": "status"}:
            return {"status": "absent"} if stopped.is_set() else host
        assert command == {"action": "stop"} and instance == host["instance"]
        await stop.wait()
        stopped.set()
        return {"status": "stopped", "instance": instance}

    api.client.control.side_effect = control
    assert (await api.post(action, instance=host["instance"], public_search="sensitive")).status_code == 422
    response = await asyncio.wait_for(api.post(action, instance=host["instance"]), 2)
    assert response.json() == {**api.selection, "status": "stopping"}
    assert (await api.get()).json()["status"] == "stopping"
    assert (await api.post("stop", instance=host["instance"])).status_code == 409
    stop.set()
    await asyncio.wait_for(stopped.wait(), 2)
    assert (await _after_stop(api))["status"] == "stopped"
    await api.app.state.browser.close()
    api.app.state.browser = browser_colony.BrowserColony(api.client)
    assert (await api.get()).json()["status"] == "stopped"
    # A later launch has no receipt, even if an earlier launch stopped cleanly.
    api.plan.deploy.reset_mock()
    await _deploy(api)
    await api.app.state.browser.close()
    api.app.state.browser = browser_colony.BrowserColony(api.client)
    assert (await api.get()).json()["status"] == "unconfirmed"


async def test_transport_failure_never_exposes_process_details(api):
    api.client.control.side_effect = ColonyError("unconfirmed")
    assert (await api.get()).json() == {**api.selection, "status": "unavailable"}
    api.client.control.side_effect = None
    api.client.plan.side_effect = OSError("private process details")
    response = await api.post("plan")
    assert response.status_code == 409 and "private" not in response.text


@pytest.mark.parametrize("closed", [False, True])
async def test_setup_refusal_or_lost_reply_recovers_through_status(api, closed):
    review = (await api.post("plan")).json()
    command = {"action": "lookup_account", "url": "https://maps.example/mcp", "confirm": "sign in maps.example"}

    async def lookup(command):
        api.plan.closed = closed
        raise ColonyError("private process details" if closed else "Sign in again.")

    api.plan.setup.side_effect = lookup
    response = await api.post("setup", review_id=review["review_id"], command=command)
    assert "private process details" not in response.text
    if closed:
        assert response.status_code == 502
        assert "confirm" in response.json()["detail"]
        assert (await api.get()).json() == {**api.selection, "status": "idle"}
        assert (await api.post("deploy", review_id=review["review_id"])).status_code == 409
    else:
        assert response.status_code == 409 and response.json()["detail"] == "Sign in again."
        assert (await api.get()).json() == review
    api.plan.setup.assert_awaited_once_with(command)
    api.plan.deploy.assert_not_called()


async def test_native_refusal_cannot_create_a_deployment(api):
    review = (await api.post("plan")).json()
    api.plan.deploy.side_effect = ColonyError("Finish setup first.")
    response = await api.post("deploy", review_id=review["review_id"])
    assert response.status_code == 409
    assert (await api.get()).json() == review
    assert (await api.http.get(api.state["id"])).json() == {"deployments": []}


async def test_edit_during_native_approval_prevents_launch(api):
    review = (await api.post("plan")).json()

    async def launch(identifier, *, before_launch):
        api.store.save(api.state, 1)
        await before_launch()
        pytest.fail("Stale approval must not reach host startup")

    api.plan.deploy.side_effect = launch
    assert (await api.post("deploy", review_id=review["review_id"])).status_code == 409
    assert (await api.http.get(api.state["id"])).json() == {"deployments": []}


@pytest.fixture
async def authenticated(api, monkeypatch):
    from launchkit import colony_browser_session, server

    session = colony_browser_session.ColonyBrowserSession(8787, api.store.root)
    ticket = None

    async def opener(path):
        nonlocal ticket
        ticket = re.search(r"#forge-colony=([A-Za-z0-9_-]{43})", path.read_text())[1]
        return True

    monkeypatch.setattr(colony_browser_session, "_open_file", opener)
    monkeypatch.setattr(server.app.state, "colony_browser", session, raising=False)
    monkeypatch.setattr(server.app.state, "browser_colony", api.app.state.browser, raising=False)
    monkeypatch.setattr(server, "guide", SimpleNamespace(store=api.store))
    endpoint = f"/api/guide/{api.state['id']}/colony"
    try:
        await session.open_when_ready(SimpleNamespace(started=True))
        transport = httpx.ASGITransport(app=server.app, client=("127.0.0.1", 1234))
        async with httpx.AsyncClient(transport=transport, base_url=ORIGIN, headers={"Origin": ORIGIN}) as http:
            assert (await http.post(endpoint, json={**api.selection, "action": "plan"})).status_code == 403
            assert (await http.get(endpoint + "/providers", params=api.selection)).status_code == 403
            exchange = await http.post("/api/colony/session", headers={"X-Forge-Colony": ticket})
            assert exchange.status_code == 200
            http.headers["X-Forge-Colony"] = exchange.json()["session"]
            yield http, endpoint
    finally:
        session.close()


async def test_authenticated_server_routes_bound_review_to_console(api, authenticated):
    http, endpoint = authenticated
    response = await http.post(endpoint, json={**api.selection, "action": "plan"})
    assert response.headers["cache-control"] == "no-store"
    review_id = response.json()["review_id"]
    decision = {**api.selection, "review_id": review_id}
    api.plan.setup.return_value = {"result": {}}
    response = await http.post(endpoint, json={**decision, "action": "setup", "command": {"action": "skip"}})
    assert response.json()["review_id"] == review_id
    api.plan.setup.assert_awaited_once_with({"action": "skip"})
    response = await http.post(endpoint, json={**decision, "action": "deploy"})
    assert response.json()["status"] == "starting"
    instance = str(uuid4())
    host = {"status": "running", "instance": instance, "launch": api.plan.deploy.await_args.args[0]}
    handoff = {"action": "http://127.0.0.1:3000/admit", "ticket": "private"}
    api.client.control.side_effect = [host, host, handoff]
    status = await http.get(endpoint, params=api.selection)
    assert status.json() == {**api.selection, "status": "running", "instance": instance}
    response = await http.post(endpoint, json={**api.selection, "action": "control", "instance": instance,
                                               "command": {"action": "console"}})
    api.client.control.assert_awaited_with(api.selection["sha256"], {"action": "console", "origin": ORIGIN}, instance)
    assert response.json() == handoff and response.headers["cache-control"] == "no-store"


async def test_model_edit_retires_only_obsolete_review_of_this_guide(api, authenticated):
    http, endpoint = authenticated
    url = endpoint + "/providers"
    identity = api.state["id"]
    settings = {"host_configured": False, "providers": []}
    api.client.providers = AsyncMock(return_value=settings)
    api.client.save_provider = AsyncMock(return_value=settings)
    stale = (await api.post("plan")).json()
    api.store.save(api.state, 1)  # new Guide revision, identical exported bytes
    current = {**api.selection, "version": 2}
    edit = {**current, "provider": "openai", "api_key": "private"}
    assert (await http.get(url, params=current)).status_code == 200
    assert (await http.post(url, json={**edit, "version": 1})).status_code == 409
    assert (await http.post(url, json={**edit, "sha256": "0" * 64})).status_code == 409
    api.plan.close.assert_not_called()
    api.client.save_provider.assert_not_called()

    assert (await http.post(url, json=edit)).json() == {**current, **settings}
    api.plan.close.assert_awaited_once()
    assert identity not in api.app.state.browser._reviews
    api.client.save_provider.assert_awaited_once()
    assert (await api.post("deploy", version=2, review_id=stale["review_id"])).status_code == 409
    api.plan.deploy.assert_not_called()

    other = api.store.create({"blueprint": api.state["blueprint"], "status": "ready"})
    assert (await api.http.post(other["id"], json={**api.selection, "action": "plan"})).status_code == 200
    assert (await http.post(url, json=edit)).status_code == 409
    api.plan.close.assert_awaited_once()
    api.client.save_provider.assert_awaited_once()


async def test_private_destination_provider_route(api, authenticated):
    http, endpoint = authenticated
    url = endpoint + "/providers"
    row = {"provider": "openai", "configured": True, "editable": True, "source": "saved"}
    api.client.providers = AsyncMock(return_value={"host_configured": False, "providers": [row]})
    private = {"host_configured": False, "providers": [{**row, "api_key": "private"}], "secret": "private"}
    api.client.save_provider = AsyncMock(return_value=private)
    api.client.remove_provider = AsyncMock(return_value=private)
    expected = {**api.selection, "host_configured": False, "providers": [row]}
    assert (await http.get(url)).status_code == 422
    assert (await http.get(url, params=api.selection)).json() == expected
    team = api.client.providers.await_args.args[0]
    assert team.content == api.content
    body = {**api.selection, "provider": "openai"}
    save = {**body, "api_key": "private"}
    for data in ({}, body, {**body, "remove": 1}, {**save, "remove": True}, {**save, "provider": "OTHER"},
                 {**save, "api_key": 5}, {**save, "api_key": ""}, {**save, "api_key": "x" * 40_000}):
        response = await http.post(url, json=data)
        assert response.status_code == 422 and "private" not in response.text
    assert (await http.post(url, json={**save, "version": 2})).status_code == 409
    assert (await http.post(url, json={**save, "sha256": "0" * 64})).status_code == 409
    api.client.save_provider.assert_not_called()
    response = await http.post(url, json=save)
    assert response.json() == expected and response.headers["cache-control"] == "no-store"
    api.client.save_provider.assert_awaited_once_with(team, "openai", "private")
    assert (await http.post(url, json={**body, "remove": True})).json() == expected
    api.client.remove_provider.assert_awaited_once_with(team, "openai")
    assert api.store.get(api.state["id"]) == api.state
    await api.post("plan")
    assert (await http.post(url, json=save)).status_code == 409
    host = await _deploy(api)
    assert (await http.post(url, json=save)).status_code == 409
    for status in (host, {**host, "status": "stopping"}, {"status": "unavailable"}):
        api.client.control.return_value = status
        assert (await http.post(url, json=save)).status_code == 409
    api.client.save_provider.assert_awaited_once()


async def test_authenticated_provider_changes_are_private_to_the_destination(api, authenticated, monkeypatch):
    from launchkit.colony_client import ColonyClient

    http, endpoint = authenticated
    url = endpoint + "/providers"
    root = api.store.root
    client = ColonyClient(root, root / "unused", None, colony_env={"HOME": str(root)})
    monkeypatch.setattr(client, "control", api.client.control)
    monkeypatch.setattr(api.app.state.browser, "_client", client)
    current = await http.get(url, params=api.selection)
    [row] = current.json()["providers"]
    assert row["editable"] and not row["configured"]
    body = {**api.selection, "provider": row["provider"]}
    saved = await http.post(url, json={**body, "api_key": "test-destination-only"})
    assert saved.json()["providers"] == [{**row, "configured": True, "source": "saved"}]
    assert "test-destination-only" not in saved.text
    assert not (root / "provider-settings.json").exists()
    assert api.store.get(api.state["id"]) == api.state
    removed = await http.post(url, json={**body, "remove": True})
    assert removed.json() == current.json()


async def test_startup_waits_for_host_and_rechecks_after_early_exit(api):
    host = await _deploy(api)
    api.client.control.side_effect = ColonyError("Busy")
    assert (await api.get()).json()["status"] == "starting"
    api.exited.set()
    assert (await api.get()).json()["status"] == "unavailable"
    api.client.control.side_effect = None
    assert (await api.get()).json()["status"] == "failed"
    api.client.control.return_value = host
    assert (await api.get()).json()["status"] == "running"


async def test_late_host_still_owns_its_launch_after_poll_deadline(api):
    host = await _deploy(api)
    start = api.app.state.browser._starting[api.selection["sha256"]]
    start.deadline = 0
    status = (await api.get()).json()
    assert status["status"] == "unavailable" and "still running" in status["detail"]
    assert (await api.post("plan")).status_code == 409
    api.client.control.return_value = host
    assert (await api.get()).json()["status"] == "running"
    assert not api.app.state.browser._starting


@pytest.mark.parametrize(("code", "message"), [
    (41, "launch receipt"), (42, "model settings"), (43, "service setup"),
    (44, "changed after review"), (-9, "exited"), (1, "exited"), (0, "exited"),
])
async def test_launch_hints_require_an_exited_process_and_absent_host(api, code, message):
    host = await _deploy(api)
    api.exited.returncode = code
    assert (await api.get()).json()["status"] == "starting"
    api.exited.set()
    status = (await api.get()).json()
    assert status["status"] == "failed" and message in status["detail"]
    api.client.control.return_value = host
    confirmed = (await api.get()).json()
    assert confirmed["status"] == "running" and "detail" not in confirmed


async def test_deploy_cannot_replace_a_host_that_started_during_review(api):
    review = (await api.post("plan")).json()
    api.client.control.return_value = {"status": "running", "launch": str(uuid4()), "instance": str(uuid4())}
    assert (await api.post("deploy", review_id=review["review_id"])).status_code == 409
    api.plan.deploy.assert_not_called()
    assert (await api.http.get(api.state["id"])).json() == {"deployments": []}


@pytest.mark.parametrize("reply", [
    ColonyError("Lost the stop response"), {"status": "stopped"}, {"status": "stopped", "instance": str(uuid4())},
    {"status": "stopping"}, {"error": "no confirmation"},
])
async def test_absent_host_without_exact_stop_receipt_is_unconfirmed_and_recoverable(api, reply):
    host = await _deploy(api)
    api.client.control.side_effect = [host, reply]
    assert (await api.post("stop", instance=host["instance"])).json()["status"] == "stopping"
    await asyncio.gather(*api.app.state.browser._stopping.values())
    api.client.control.side_effect = None
    assert (await api.get()).json()["status"] == "unconfirmed"
    await api.app.state.browser.close()
    api.app.state.browser = browser_colony.BrowserColony(api.client)
    assert (await api.get()).json()["status"] == "unconfirmed"
    assert (await api.post("plan")).json()["status"] == "review"
    api.plan.deploy.assert_awaited_once()


async def test_failed_stop_allows_retry_only_for_running_instance(api):
    host = await _deploy(api)
    api.client.control.return_value = host
    api.client.control.side_effect = [host, ColonyError("not confirmed")]
    await api.post("stop", instance=host["instance"])
    await asyncio.gather(*api.app.state.browser._stopping.values())
    api.client.control.side_effect = None
    result = (await api.get()).json()
    assert result["status"] == "running" and "not confirmed" in result["detail"]
    assert (await api.post("stop", instance=str(uuid4()))).status_code == 409
    api.client.control.side_effect = [host, {"status": "stopped", "instance": host["instance"]}]
    assert (await api.post("stop", instance=host["instance"])).json()["status"] == "stopping"
    await asyncio.gather(*api.app.state.browser._stopping.values())
    api.client.control.side_effect = None
    api.client.control.return_value = {"status": "absent"}
    assert (await api.get()).json()["status"] == "stopped"


async def test_same_version_operation_at_launch_record_fences_deployment(api, monkeypatch):
    review = (await api.post("plan")).json()
    database = api.store._database

    @contextmanager
    def concurrent_operation():
        GuideStore(api.store.root).save_operation(api.state["id"], {"status": "running"})
        with database() as db:
            yield db

    monkeypatch.setattr(api.store, "_database", concurrent_operation)
    assert (await api.post("deploy", review_id=review["review_id"])).status_code == 409
    assert (await api.http.get(api.state["id"])).json() == {"deployments": []}


def _other_team(api):
    blueprint = api.state["blueprint"]
    alternate = {**blueprint, "project": {**blueprint["project"], "slug": "other-desk"}}
    other = api.store.create({"blueprint": alternate, "status": "ready"})
    selection = {"version": 1, "sha256": hashlib.sha256(export_team(alternate)).hexdigest()}
    return other, selection


async def test_pending_host_command_does_not_hold_up_another_team_or_stop(api):
    host = await _deploy(api)
    other, selection = _other_team(api)
    entered, finish = asyncio.Event(), asyncio.Event()

    async def control(digest, command, instance=None):
        if command["action"] == "status":
            return host if digest == api.selection["sha256"] else {"status": "absent"}
        if command["action"] == "stop":
            return {"status": "stopped", "instance": instance}
        entered.set()
        await finish.wait()
        return {"result": "done"}

    api.client.control.side_effect = control
    task = asyncio.create_task(api.post("control", instance=host["instance"],
                                       command={"action": "confirm", "review_id": str(uuid4())}))
    try:
        async with asyncio.timeout(2):
            await entered.wait()
            assert (await api.http.get(other["id"], params=selection)).json()["status"] == "idle"
            assert (await api.post("stop", instance=host["instance"])).json()["status"] == "stopping"
    finally:
        finish.set()
        result = await task
    assert result.json() == {"result": "done"}
    await asyncio.gather(*api.app.state.browser._stopping.values())


@pytest.mark.parametrize("cancel_lookup", [False, True])
async def test_pending_startup_login_allows_another_deployment_to_stop(api, cancel_lookup):
    host = await _deploy(api)
    other, selection = _other_team(api)
    entered, finish, stopped = asyncio.Event(), asyncio.Event(), asyncio.Event()

    async def control(digest, command, instance=None):
        if command["action"] == "status":
            return host if digest == api.selection["sha256"] and not stopped.is_set() else {"status": "absent"}
        assert digest == api.selection["sha256"] and command == {"action": "stop"} and instance == host["instance"]
        stopped.set()
        return {"status": "stopped", "instance": instance}

    async def lookup(command):
        entered.set()
        try:
            await finish.wait()
        except asyncio.CancelledError:
            # A cancelled native exchange retires the planner.
            api.plan.closed = True
            await api.plan.close()
            raise
        return {"result": {"account": "verified-operator"}}

    api.client.control.side_effect = control
    api.plan.setup.side_effect = lookup
    review = (await api.http.post(other["id"], json={**selection, "action": "plan"})).json()
    decision = {**selection, "review_id": review["review_id"]}
    command = {"action": "lookup_account", "url": "https://maps.example/mcp", "confirm": "sign in maps.example"}
    async with asyncio.timeout(3), asyncio.TaskGroup() as tasks:
        login = tasks.create_task(api.http.post(other["id"], json={**decision, "action": "setup", "command": command}))
        await entered.wait()
        # Closing that review must still wait for the native exchange.
        cancel = tasks.create_task(api.http.post(other["id"], json={**decision, "action": "cancel"}))
        query = {**api.selection, "view": "deployment"}
        status = (await api.http.get(api.state["id"], params=query)).json()
        assert status == {**api.selection, "status": "running", "instance": host["instance"]}
        assert (await api.get()).json() == status
        assert (await api.post("stop", instance=host["instance"])).json()["status"] == "stopping"
        assert (await _after_stop(api))["status"] == "stopped"
        assert not login.done() and not cancel.done()
        api.plan.close.assert_not_called()
        if cancel_lookup:
            login.cancel()
            with pytest.raises(asyncio.CancelledError):
                await login
            assert (await cancel).status_code == 409
        else:
            finish.set()
            assert (await login).json() == {**review, "result": {"account": "verified-operator"}}
            assert (await cancel).json()["status"] == "idle"
        api.plan.close.assert_awaited_once()
        assert other["id"] not in api.app.state.browser._reviews


async def test_queued_cancel_precedes_deploy_when_setup_finishes_during_another_status(api):
    other, selection = _other_team(api)
    review = (await api.post("plan")).json()
    command = {"action": "lookup_account", "url": "https://maps.example/mcp", "confirm": "sign in maps.example"}
    entered, finish = asyncio.Event(), asyncio.Event()
    polling, release = asyncio.Event(), asyncio.Event()
    cancelling, deploying = asyncio.Event(), asyncio.Event()

    async def lookup(command):
        entered.set()
        await finish.wait()
        return {"result": {}}

    async def control(digest, command):
        if digest == selection["sha256"]:
            polling.set()
            await release.wait()
        return {"status": "absent"}

    async def decide(action, started):
        # Run to the first suspension in request() before the test resumes.
        started.set()
        return await api.post(action, review_id=review["review_id"])

    api.client.control.side_effect = control
    api.plan.setup.side_effect = lookup
    async with asyncio.timeout(3), asyncio.TaskGroup() as tasks:
        login = tasks.create_task(api.post("setup", review_id=review["review_id"], command=command))
        await entered.wait()
        cancel = tasks.create_task(decide("cancel", cancelling))
        await cancelling.wait()
        status = tasks.create_task(api.http.get(other["id"], params=selection))
        await polling.wait()
        deploy = tasks.create_task(decide("deploy", deploying))
        await deploying.wait()
        finish.set()
        assert (await login).status_code == 200
        assert not cancel.done() and not deploy.done()
        release.set()
        assert (await status).json()["status"] == "idle"
    assert cancel.result().json()["status"] == "idle"
    assert deploy.result().status_code == 409
    api.plan.close.assert_awaited_once()
    api.plan.deploy.assert_not_called()


async def test_close_drains_stop_queued_behind_host_poll_when_setup_finishes(api):
    host = await _deploy(api)
    browser = api.app.state.browser
    other, selection = _other_team(api)
    review = (await api.http.post(other["id"], json={**selection, "action": "plan"})).json()
    command = {"action": "lookup_account", "url": "https://maps.example/mcp", "confirm": "sign in maps.example"}
    entered, finish = asyncio.Event(), asyncio.Event()
    polling, release = asyncio.Event(), asyncio.Event()
    stopping, closing = asyncio.Event(), asyncio.Event()

    async def lookup(command):
        entered.set()
        await finish.wait()
        return {"result": {}}

    async def control(digest, command, instance=None):
        if command["action"] == "status":
            polling.set()
            await release.wait()
            return host
        assert command["action"] == "stop"
        await asyncio.Future()

    async def stop():
        stopping.set()
        return await api.post("stop", instance=host["instance"])

    async def close():
        closing.set()
        await browser.close()

    api.plan.setup.side_effect = lookup
    api.client.control.side_effect = control
    async with asyncio.timeout(3), asyncio.TaskGroup() as tasks:
        login = tasks.create_task(api.http.post(other["id"], json={
            **selection, "action": "setup", "review_id": review["review_id"], "command": command}))
        await entered.wait()
        poll = tasks.create_task(api.get())
        await polling.wait()
        queued = tasks.create_task(stop())
        await stopping.wait()
        shutdown = tasks.create_task(close())
        await closing.wait()
        finish.set()
        assert (await login).status_code == 200
        assert not shutdown.done() and not queued.done()
        release.set()
        assert (await poll).json()["status"] == "running"
    assert queued.result().json()["status"] == "stopping"
    assert not browser._stopping and not browser._reviews
    api.plan.close.assert_awaited_once()
    assert (await api.post("stop", instance=host["instance"])).status_code == 409
    assert not browser._stopping


async def test_closing_forge_during_stop_preserves_uncertainty(api):
    host = await _deploy(api)
    entered = asyncio.Event()

    async def control(digest, command, instance=None):
        if command["action"] == "status":
            return host
        entered.set()
        await asyncio.Future()

    api.client.control.side_effect = control
    assert (await api.post("stop", instance=host["instance"])).json()["status"] == "stopping"
    await asyncio.wait_for(entered.wait(), 2)
    await api.app.state.browser.close()
    api.app.state.browser = browser_colony.BrowserColony(api.client)
    api.client.control.side_effect = None
    assert (await api.get()).json()["status"] == "unconfirmed"

async def test_setup_account_lookup_never_binds_or_persists_the_reply(api):
    plan_id = (await api.post("plan")).json()["review_id"]
    command = {"action": "lookup_account", "url": "https://maps.example/mcp", "confirm": "sign in maps.example"}
    for patch in ({"account": "other"}, {"callback": "other"}, {"confirm": True}, {"operation": "read"}, {"inputs": []}):
        assert (await api.post("setup", review_id=plan_id, command={**command, **patch})).status_code == 422
    api.plan.setup.assert_not_called()
    result = {
        "url": command["url"],
        "account": "verified-operator",
        "operations": ["get_map"],
        "inputs": [{"operation": "get_map", "fields": [{"name": "map_region", "type": "string", "required": True}]}],
    }
    api.plan.setup.return_value = {"services": api.plan.services, "result": result}
    response = await api.post("setup", review_id=plan_id, command=command)
    assert response.status_code == 200 and response.json()["result"] == result
    api.plan.setup.assert_awaited_once_with(command)
    api.plan.deploy.assert_not_called()
    saved = (await api.get()).text
    assert "verified-operator" not in saved and "map_region" not in saved
    assert api.store.get(api.state["id"]) == api.state


async def test_studio_controls_relay_only_owner_inputs_to_running_host(api):
    host = await _deploy(api)
    instance = host["instance"]
    start = {"action": "studio_start", "listen": "127.0.0.1:0", "days": 1, "max_releases": 8,
             "sample_per_arm": 20, "min_lift_bps": 1000}
    rollback = {"action": "studio_rollback", "game": "game-" + "a" * 16, "current": "b" * 64}
    retire = {**rollback, "action": "studio_retire"}
    stop = {"action": "studio_stop"}
    status = {"action": "studio_status"}
    api.client.control.reset_mock()

    async def control(command):
        return await api.post("control", instance=instance, command=command)

    for command in (start, rollback, retire, stop, status):
        assert (await api.post("setup", review_id=str(uuid4()), command=command)).status_code == 422
        for field in command:
            assert (await control({k: v for k, v in command.items() if k != field})).status_code == 422
        for field in ("binding", "expires_unix", "review_id", "confirm", "url", "restore"):
            assert (await control({**command, field: "extra"})).status_code == 422
    for field, minimum, maximum in (("days", 1, 31), ("max_releases", 1, 64), ("sample_per_arm", 5, 10_000),
                                    ("min_lift_bps", 1, 10_000)):
        for bad in (minimum - 1, maximum + 1, True, 5.5, "6", None):
            assert (await control({**start, field: bad})).status_code == 422
    for bad in ("0.0.0.0:0", "8.8.8.8:4000", "localhost:0", "127.0.0.1:80", "127.0.0.1:65536",
                "100.64.0.1:0", "192.168.1.256:4000", "172.32.0.1:2000", "10.0.0.1:0\n", None):
        assert (await control({**start, "listen": bad})).status_code == 422
    for bad in ({"game": "../game"}, {"current": "f" * 63}, {"current": "A" * 64}):
        for command in (rollback, retire):
            assert (await control({**command, **bad})).status_code == 422
    api.client.control.assert_not_called()
    api.client.control.return_value = host
    assert (await api.post("control", instance=str(uuid4()), command=start)).status_code == 409
    api.client.control.assert_awaited_once_with(api.selection["sha256"], {"action": "status"})

    for command in (start, {**start, "listen": "192.168.1.2:1024", "days": 31, "max_releases": 64,
                            "sample_per_arm": 10_000, "min_lift_bps": 10_000}, rollback, retire, stop, status):
        reply = {"active": False} if command == status else {"review_id": str(uuid4())}
        api.client.control.side_effect = [host, reply]
        assert (await control(command)).json() == reply
        api.client.control.assert_awaited_with(api.selection["sha256"], command, instance)
    assert api.store.get(api.state["id"]) == api.state


async def test_studio_usage_read_only_selects_the_host_report(api):
    review = (await api.post("plan")).json()
    command = {"action": "prepare", "bindings": [{"kind": "studio"}]}
    for field in ("path", "member", "max_age_seconds", "grant"):
        bad = {**command, "bindings": [{"kind": "studio", field: "override"}]}
        assert (await api.post("setup", review_id=review["review_id"], command=bad)).status_code == 422
    api.plan.setup.assert_not_called()
    api.plan.setup.return_value = {"result": {}}
    assert (await api.post("setup", review_id=review["review_id"], command=command)).status_code == 200
    api.plan.setup.assert_awaited_once_with(command)
    api.plan.deploy.assert_not_called()
