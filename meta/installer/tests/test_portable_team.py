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


def briefing_plan():
    return json.loads((EXAMPLE.parent / "team-of-two/briefing.json").read_bytes())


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


@pytest.mark.parametrize("with_flow", [False, True])
def test_review_includes_portable_team_alongside_unchanged_zip(plan, with_flow):
    from fastapi.testclient import TestClient
    from launchkit.server import app

    plan.pop("requirements")
    plan["agent_classes"][0]["instructions"] = "Summarize the launch notes. 🚀"
    if with_flow:
        plan["flows"] = [{"id": "daily", "name": "Brief", "steps": [
            {"id": "summary", "agent": "researcher:main", "prompt": "Summarize the day."}]}]
    response = TestClient(app).post("/api/blueprint/validate", json=plan)
    assert response.status_code == 200, response.text
    reviewed = response.json()
    expected = export_team(plan)
    assert reviewed.pop("portable_team").encode("utf-8") == expected
    assert reviewed.pop("portable_team_sha256") == hashlib.sha256(expected).hexdigest()
    if with_flow:
        definition = tomllib.loads(json.loads(expected)["definition_toml"])
        assert definition["flows"]["daily"]["steps"]["summary"]["role"] == "researcher"
    assert reviewed["package_availability"]["available"] and reviewed["files"]
    assert reviewed == compiler.package_preview(plan)


def test_rust_consumer_uses_current_export(plan):
    if not CONNECT.is_dir():
        pytest.skip("The standalone Meta source does not ship Connect's Rust fixtures.")
    assert export_team(plan) == (CONNECT / "tests/fixtures/portable/team.json").read_bytes()
    paired = json.loads((EXAMPLE.parent / "team-of-two/blueprint.json").read_bytes())
    assert export_team(paired) == (CONNECT / "tests/fixtures/portable/paired.json").read_bytes()
    assert export_team(briefing_plan()) == (CONNECT / "tests/fixtures/portable/briefing.json").read_bytes()


@pytest.mark.parametrize("change", [
    {"prompt": "Also inspect {{ steps.other }}"},
    {"prompt": "Unfinished }}"},
    {"depends_on": ["research", "research"]},
])
def test_portable_handoffs_are_only_the_listed_dependencies(change):
    plan = briefing_plan()
    plan["flows"][0]["steps"][1].update(change)
    with pytest.raises(ValueError, match="plain prompts|invalid dependencies"):
        export_team(plan)


def test_portable_briefing_adds_native_flow_and_automatic_handoff(tmp_path):
    plan = briefing_plan()
    path = tmp_path / "briefing.json"
    path.write_text(json.dumps(plan))
    result = run_export(path)
    assert result.returncode == 0, result.stderr
    assert result.stdout == export_team(plan)
    team = json.loads(result.stdout)
    baseline = json.loads(export_team(json.loads((EXAMPLE.parent / "team-of-two/blueprint.json").read_bytes())))
    definition = tomllib.loads(team.pop("definition_toml"))
    flows = definition.pop("flows")
    for role in ("research_role", "editor_role"):
        content = definition["skills"][role]["content"]
        start, marker, end = content.partition(" During a workflow,")
        assert marker and "passes that reply to dependent steps automatically" in end
        assert "Do not send messages, wait for peers" in end
        _, marker, remainder = end.partition("outcome of later steps.")
        assert marker
        definition["skills"][role]["content"] = start + remainder
    assert definition == tomllib.loads(baseline.pop("definition_toml"))
    assert team == baseline
    assert not compiler.package_availability(plan)["available"]
    with pytest.raises(ValueError, match="capability requirements"):
        compiler.build_archive(plan)
    research, edit = plan["flows"][0]["steps"]
    assert flows == {"briefing": {
        "description": "Launch briefing: Check launch updates against the release calendar.",
        "steps": {
            "research": {"role": "research", "dispatch_mode": "one_to_one", "timeout_ms": 120000,
                         "depends_on": [], "message": research["prompt"] + "\n\nActivation parameters:\n{{ params }}"},
            "edit": {"role": "editor", "dispatch_mode": "one_to_one", "timeout_ms": 120000,
                     "depends_on": ["research"], "message": edit["prompt"] +
                         "\n\nActivation parameters:\n{{ params }}\n\nOutput from research:\n{{ steps.research }}"},
        },
    }}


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
    plan["flows"] = [{"id": "brief", "name": "Brief 🚀", "description": "Révision",
        "steps": [
            {"id": "read", "agent": "researcher:east", "prompt": "Read the notes 📚.\x7f"},
            {"id": "writeup", "agent": "editor:2", "depends_on": ["read"], "prompt": "Check dates.", "timeout_ms": 15000},
        ]}]
    team = json.loads(export_team(plan))
    assert team["entrypoint"] == "researcher:west"
    assert team["requirements"]["needs"][0]["member"] == "researcher:east"
    assert team["edges"] == [{"a": "researcher:east", "b": "researcher:west"},
        {"a": "researcher:west", "b": "editor:1"}, {"a": "editor:1", "b": "editor:2"}]
    definition = tomllib.loads(team["definition_toml"])
    assert set(definition["profiles"]) == {"researcher__east", "researcher__west", "editor__1", "editor__2"}
    assert "🚀" in definition["skills"]["researcher__east_member"]["content"]
    assert not definition["profiles"]["editor__1"]["tools"]["memory"]
    flow = definition["flows"]["brief"]
    assert flow["description"] == "Brief 🚀: Révision"
    assert flow["steps"]["read"]["role"] == "researcher__east"
    assert flow["steps"]["read"]["message"].startswith("Read the notes 📚.\x7f")
    assert flow["steps"]["writeup"]["role"] == "editor__2"
    assert flow["steps"]["writeup"]["timeout_ms"] == 15000
    without = {key: value for key, value in plan.items() if key != "requirements"}
    # Ordinary package TOML retains the historical ASCII-escaped byte representation.
    ordinary = compiler.mob_toml(without)
    assert f'description = {json.dumps(flow["description"])}' in ordinary
    assert f'message = {json.dumps(flow["steps"]["read"]["message"])}' in ordinary
    assert team["roster"] == json.loads(compiler.application_inventory_input(without, member_classes=[]))["roster"]
    assert json.loads(export_team(without))["requirements"] == {
        "schema_version": 1, "project": "launch-brief", "needs": [], "may_request": []}


@pytest.mark.parametrize("tools", [
    {"read_only": False}, {"builtins": True}, {"shell": True}, {"workspace": True}, {"notes": "read"},
    {"workgraph": True}, {"schedule": True}, {"rust_bundles": ["custom"]},
])
def test_rejects_unrepresentable_tool_policy(plan, tools):
    for value in (plan, briefing_plan()):
        value["agent_classes"][0]["tools"].update(tools)
        with pytest.raises(ValueError, match="read_only|service reads"):
            export_team(value)


@pytest.mark.parametrize(("change", "reason"), [
    ({"agent": "guest:main"}, "unknown identity"),
    ({"depends_on": ["missing"]}, "invalid dependencies"),
    ({"depends_on": ["edit"]}, "dependency cycle"),
    ({"dispatch_mode": "broadcast"}, "dispatch_mode"),
    ({"tools": {"schedule": True}}, "tools"),
])
def test_portable_flows_require_known_members_and_native_step_shape(change, reason):
    plan = briefing_plan()
    plan["flows"][0]["steps"][0].update(change)
    with pytest.raises(ValueError, match=reason):
        export_team(plan)


@pytest.mark.parametrize("changes", [
    {"target": "gcp"},
    {"connections": [{"id": "manual", "name": "Manual", "transport": "stdio", "command": "inert"}]},
    {"acquisition": {"helper_identity": "researcher:main", "helper_profile": "dedicated",
                     "helper_tools": "preparation"}},
    {"knowledge": {"mode": "local"}},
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


@pytest.fixture
def publication(plan):
    plan["agent_classes"][0]["tools"]["read_only"] = False
    plan["requirements"]["researcher:main"]["may_request"].append({
        "role": "service_connector", "operation": "build.publish", "effect": "write",
        "resource": "daily-page", "purpose": "release", "review": "operator"})
    return plan


def test_publication_changes_only_the_envelope_version_and_requests(publication):
    original = deepcopy(publication)
    spec = Blueprint.model_validate(publication)
    before = spec.model_dump()
    data = export_team(spec)
    assert data == export_team(publication)
    assert publication == original and spec.model_dump() == before
    expected = json.loads(export_team(json.loads(EXAMPLE.read_bytes())))
    expected["schema_version"] = 2
    expected["requirements"] = compile_requirements(spec).model_dump(mode="json")
    assert json.loads(data) == expected
    assert not compiler.package_availability(spec)["available"]
    with pytest.raises(ValueError, match="capability requirements"):
        compiler.application_inventory_input(spec, member_classes=[])
    with pytest.raises(ValueError, match="capability requirements"):
        compiler.generate_runtime_refresh(spec, [])


def test_publication_exception_is_per_identity_even_with_shared_class_tools(publication):
    publication["agent_classes"][0]["instances"] = 2
    publication["topology"]["entrypoint"] = "researcher:1"
    rows = publication["requirements"].pop("researcher:main")
    publication["requirements"] = {"researcher:1": rows, "researcher:2": {"needs": rows["needs"]}}
    with pytest.raises(ValueError, match="read_only"):
        export_team(publication)
    publication["requirements"]["researcher:2"]["may_request"] = [
        {**rows["may_request"][-1], "resource": "weekly-page"}]
    team = json.loads(export_team(publication))
    assert [(row["member"], row["resource"]) for row in team["requirements"]["may_request"]
            if row["effect"] == "write"] == [
        ("researcher:1", "daily-page"), ("researcher:2", "weekly-page")]
    profiles = tomllib.loads(team["definition_toml"])["profiles"]
    assert set(profiles) == {"researcher__1", "researcher__2"}
    assert all(profile["tools"]["read_only"] for profile in profiles.values())


@pytest.mark.parametrize(("change", "reason"), [
    ({"operation": "build.publish.other"}, "operator-reviewed"),
    ({"effect": "destructive"}, "operator-reviewed"),
    ({"effect": "device_actuation"}, "operator-reviewed"),
    ({"review": "automatic"}, "operator"),
])
def test_publication_rejects_other_effects_operations_and_review(publication, change, reason):
    publication["requirements"]["researcher:main"]["may_request"][-1].update(change)
    with pytest.raises(ValueError, match=reason):
        export_team(publication)


def test_publication_cannot_mask_a_service_write_without_a_workflow(publication):
    publication["requirements"]["researcher:main"]["may_request"][0].update(
        operation="documents.update", effect="write")
    with pytest.raises(ValueError, match="operator-reviewed"):
        export_team(publication)


@pytest.mark.parametrize("local_publication", [False, True])
def test_service_write_intent_stays_in_reviewed_declaration_only(publication, local_publication):
    requests = publication["requirements"]["researcher:main"]["may_request"]
    if not local_publication:
        requests.pop()
    requests.append({"role": "service_connector", "operation": "issues.create", "effect": "write",
                     "resource": "issue-tracker", "purpose": "record-bug", "review": "operator"})
    publication["flows"] = [{"id": "triage", "name": "Triage", "steps": [
        {"id": "report", "agent": "researcher:main", "prompt": "Propose a bug report for review."}]}]
    original = deepcopy(publication)
    data = export_team(publication)
    assert data == export_team(Blueprint.model_validate(publication))
    assert publication == original
    team = json.loads(data)
    assert team["schema_version"] == 3
    assert team["requirements"] == compile_requirements(publication).model_dump(mode="json")
    assert "issues.create" not in team["definition_toml"]
    definition = tomllib.loads(team["definition_toml"])
    assert definition["profiles"]["researcher"]["tools"]["read_only"] is True
    assert definition["flows"]["triage"]["steps"]["report"]["role"] == "researcher"
    assert not compiler.package_availability(Blueprint.model_validate(publication))["available"]


@pytest.mark.parametrize("bucket", ["needs", "may_request"])
def test_service_write_cannot_make_local_publication_a_read(publication, bucket):
    requirements = publication["requirements"]["researcher:main"]
    requirements["may_request"][-1]["operation"] = "issues.create"
    requirements[bucket][0]["operation"] = "build.publish"
    publication["flows"] = [{"id": "triage", "name": "Triage", "steps": [
        {"id": "report", "agent": "researcher:main", "prompt": "Propose a bug report for review."}]}]
    with pytest.raises(ValueError, match="Reserve build.publish"):
        export_team(publication)


def test_service_write_requires_the_declared_member_in_a_workflow():
    plan = briefing_plan()
    plan["agent_classes"][1]["tools"]["read_only"] = False
    plan["requirements"]["editor:main"]["may_request"] = [
        {"role": "service_connector", "operation": "issues.create", "resource": "issue-tracker",
         "purpose": "record-bug", "review": "operator", "effect": "write"}]
    plan["flows"][0]["steps"].pop()
    with pytest.raises(ValueError, match="workflow step"):
        export_team(plan)


@pytest.mark.parametrize("effect", ["read", "write"])
def test_publication_never_becomes_a_startup_requirement(publication, effect):
    publication["requirements"]["researcher:main"]["needs"][0].update(
        operation="build.publish", effect=effect)
    with pytest.raises(ValueError, match="consistent declared effect|startup requirements"):
        export_team(publication)


@pytest.mark.parametrize("tool", ["schedule", "shell", "workspace", "builtins", "workgraph"])
def test_publication_does_not_enable_other_tools(publication, tool):
    publication["agent_classes"][0]["tools"][tool] = True
    with pytest.raises(ValueError, match="service reads"):
        export_team(publication)


def test_unknown_application_hooks_are_refused(plan):
    with pytest.raises(ValueError, match="desired_roster"):
        export_team({**plan, "desired_roster": "callback"})
