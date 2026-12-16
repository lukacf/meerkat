"""A portable team carries native intent and a service declaration together."""
from copy import deepcopy
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tomllib

import pytest

from launchkit import compiler
from launchkit.blueprint import Blueprint
from launchkit.capability_requirements import compile_requirements
from launchkit.portable_team import export_team

INSTALLER = Path(__file__).resolve().parents[1]
EXAMPLE = INSTALLER / "examples/capability-requirements/blueprint.json"
CONNECT = INSTALLER.parents[1] / "connect/crates/meerkat-connect"


@pytest.fixture
def plan():
    return json.loads(EXAMPLE.read_bytes())


def run_export(path):
    return subprocess.run([sys.executable, "-m", "launchkit.portable_team", path],
        cwd=INSTALLER, capture_output=True, timeout=20)


def test_export_example_offline(plan):
    result = run_export(EXAMPLE)
    assert result.returncode == 0, result.stderr
    assert result.stdout == export_team(Blueprint.model_validate(plan)) == export_team(plan)
    team = json.loads(result.stdout)
    assert set(team) == {"schema_version", "definition_toml", "roster", "edges", "entrypoint", "requirements"}
    assert team["schema_version"] == 1
    assert team["entrypoint"] == "researcher:main" and team["edges"] == []
    assert team["requirements"] == compile_requirements(plan).model_dump(mode="json")
    assert team["roster"] == [{
        "identity": "researcher:main", "profile": "researcher", "display_name": "Researcher",
        "runtime_mode_override": "turn_driven", "addressability": "addressable", "additional_instructions": [],
        "labels": {"class": "researcher", "console_group": "Researcher", "role": "Prepare the weekly launch brief."},
    }]
    definition = tomllib.loads(team["definition_toml"])
    assert definition["mob"]["id"] == team["requirements"]["project"] == "launch-brief"
    assert set(definition["profiles"]) == {"researcher"}
    profile = definition["profiles"]["researcher"]
    assert profile["tools"]["read_only"] and profile["tools"]["comms"]
    assert all(skill["source"] == "inline" for skill in definition["skills"].values())
    assert plan["agent_classes"][0]["instructions"] in definition["skills"]["researcher_role"]["content"]
    assert not compiler.package_availability(plan)["available"]
    with pytest.raises(ValueError, match="capability requirements"):
        compiler.mob_toml(plan)


def test_browser_preview_matches_cli_without_offering_installation(plan):
    from fastapi.testclient import TestClient
    from launchkit.server import app

    client = TestClient(app)
    def preview():
        response = client.post("/api/blueprint/validate", json=plan)
        assert response.status_code == 200, response.text
        return response.json()

    reviewed = preview()
    expected = run_export(EXAMPLE).stdout
    assert reviewed["portable_team"].encode() == expected
    assert reviewed["portable_team_sha256"] == hashlib.sha256(expected).hexdigest()
    assert reviewed["files"] == [] and not reviewed["package_availability"]["available"]
    assert "portable_team" not in compiler.package_preview(plan)
    plan["agent_classes"][0]["tools"]["read_only"] = False
    unsupported = preview()
    assert unsupported["valid"] and "portable_team" not in unsupported
    assert "portable_team_sha256" not in unsupported
    assert not unsupported["package_availability"]["available"]
    plan.pop("requirements")
    assert "portable_team" not in preview()


def test_review_includes_portable_team_alongside_unchanged_zip(plan):
    from fastapi.testclient import TestClient
    from launchkit.server import app

    plan.pop("requirements")
    plan["agent_classes"][0]["instructions"] = "Summarize the launch notes. 🚀"
    response = TestClient(app).post("/api/blueprint/validate", json=plan)
    assert response.status_code == 200, response.text
    reviewed = response.json()
    expected = export_team(plan)
    assert reviewed.pop("portable_team").encode("utf-8") == expected
    assert reviewed.pop("portable_team_sha256") == hashlib.sha256(expected).hexdigest()
    assert reviewed["package_availability"]["available"] and reviewed["files"]
    assert reviewed == compiler.package_preview(plan)


def test_rust_consumer_uses_current_export(plan):
    if not CONNECT.is_dir():
        pytest.skip("The standalone Meta source does not ship Connect's Rust fixtures.")
    assert export_team(plan) == (CONNECT / "tests/fixtures/portable/team.json").read_bytes()


def test_named_and_numbered_members_keep_their_native_roles(plan):
    spec = plan["agent_classes"][0]
    spec.update(instances=2, members=[
        {"key": "east", "name": "Ada", "instructions": "Review the east team’s launch. 🚀"},
        {"key": "west", "name": "Mae", "instructions": "Review the west team's launch."}])
    plan["agent_classes"].append({"id": "editor", "name": "Editor", "instances": 2,
        "description": "Review the launch brief.", "instructions": "Summarize the approved brief.",
        "tools": {"read_only": True, "memory": False}})
    plan["topology"] = {"entrypoint": "researcher:west", "mode": "pipeline"}
    plan["requirements"] = {"researcher:east": plan["requirements"]["researcher:main"]}
    team = json.loads(export_team(plan))
    assert team["entrypoint"] == "researcher:west"
    assert team["requirements"]["needs"][0]["member"] == "researcher:east"
    assert team["edges"] == [{"a": "researcher:east", "b": "researcher:west"},
        {"a": "researcher:west", "b": "editor:1"}, {"a": "editor:1", "b": "editor:2"}]
    definition = tomllib.loads(team["definition_toml"])
    assert set(definition["profiles"]) == {"researcher__east", "researcher__west", "editor__1", "editor__2"}
    assert "🚀" in definition["skills"]["researcher__east_member"]["content"]
    assert not definition["profiles"]["editor__1"]["tools"]["memory"]
    without = {key: value for key, value in plan.items() if key != "requirements"}
    assert team["roster"] == json.loads(compiler.application_inventory_input(without, member_classes=[]))["roster"]
    assert json.loads(export_team(without))["requirements"] == {
        "schema_version": 1, "project": "launch-brief", "needs": [], "may_request": []}


@pytest.mark.parametrize("tools", [
    {"read_only": False}, {"builtins": True}, {"shell": True}, {"workspace": True}, {"notes": "read"},
    {"workgraph": True}, {"schedule": True}, {"rust_bundles": ["custom"]},
])
def test_rejects_unrepresentable_tool_policy(plan, tools):
    plan["agent_classes"][0]["tools"].update(tools)
    with pytest.raises(ValueError, match="read_only|service reads"):
        export_team(plan)


@pytest.mark.parametrize("changes", [
    {"target": "gcp"},
    {"connections": [{"id": "manual", "name": "Manual", "transport": "stdio", "command": "inert"}]},
    {"acquisition": {"helper_identity": "researcher:main", "helper_profile": "dedicated",
                     "helper_tools": "preparation"}},
    {"knowledge": {"mode": "local"}},
    {"flows": [{"id": "daily", "name": "Brief", "steps": [
        {"id": "summary", "agent": "researcher:main", "prompt": "Summarize the day."}]}]},
])
def test_rejects_other_host_features(plan, changes):
    with pytest.raises(ValueError, match="Portable teams|logical service reads"):
        export_team({**plan, **changes})


def test_rejects_profile_only_class_and_managed_binding(plan):
    template = deepcopy(plan["agent_classes"][0])
    plan["agent_classes"].append({**template, "id": "future", "instances": 0})
    with pytest.raises(ValueError, match="fixed members"):
        export_team(plan)
    plan["agent_classes"][1].update(instances=1, model_auth="managed_host")
    with pytest.raises(ValueError, match="managed model"):
        export_team(plan)


def test_revalidate_in_memory_edits(plan):
    spec = Blueprint.model_validate(plan)
    spec.requirements["stranger:main"] = spec.requirements.pop("researcher:main")
    with pytest.raises(ValueError, match="existing member"):
        export_team(spec)


@pytest.mark.parametrize("key", ["requirements", "needs", "resource"])
def test_browser_import_rejects_ambiguous_blueprint(key):
    from fastapi.testclient import TestClient
    from launchkit.server import app

    client = TestClient(app)
    raw = EXAMPLE.read_text().replace(f'"{key}":', f'"{key}": null, "{key}":', 1)
    response = client.post("/api/blueprint/import", content=raw, headers={"content-type": "application/json"})
    assert response.status_code == 422
    assert "unique fields" in response.json()["detail"]


def test_duplicate_fields_cannot_discard_requirements(tmp_path):
    path = tmp_path / "duplicate.json"
    path.write_text(EXAMPLE.read_text().replace('"requirements":', '"requirements": {}, "requirements":'))
    result = run_export(path)
    assert result.returncode and not result.stdout and b"Duplicate Blueprint fields" in result.stderr


@pytest.mark.parametrize("bucket", ["needs", "may_request"])
def test_service_writes_cannot_enter_the_read_only_export(plan, bucket):
    plan["requirements"]["researcher:main"][bucket][0]["effect"] = "write"
    with pytest.raises(ValueError, match="read operations"):
        export_team(plan)


def test_unknown_application_hooks_are_refused(plan):
    with pytest.raises(ValueError, match="desired_roster"):
        export_team({**plan, "desired_roster": "callback"})
