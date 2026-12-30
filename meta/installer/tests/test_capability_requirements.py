"""Portable declarations stay reviewable without minting a grant or a package."""
from copy import deepcopy
import json
from pathlib import Path

import httpx
import pytest
from pydantic import ValidationError

from cli_support import Recording, cli
from test_meta_runtime_selection import meta_product
from test_meta_toolkit_runtime_selection import product
from launchkit import compiler
from launchkit.blueprint import Blueprint, starter_blueprint
from launchkit.capability_requirements import CompiledRequirements, compile_requirements
from launchkit.cli.render import plan_lines
from launchkit.cli.review import plan_document
from launchkit.projects import ProjectStore, fingerprint

EXAMPLE = Path(__file__).parents[1] / "examples/capability-requirements/blueprint.json"
MEMBER = "researcher:main"


@pytest.fixture
def plan():
    return json.loads(EXAMPLE.read_text())


def test_example_preserves_intent_and_excludes_authority(plan):
    member = plan["requirements"][MEMBER]
    spec = Blueprint.model_validate(plan)
    expected = {
        "schema_version": 1,
        "project": "launch-brief",
        "needs": [{"member": MEMBER, **member["needs"][0]}],
        "may_request": [{"member": MEMBER, **member["may_request"][0]}],
    }
    declaration = compile_requirements(spec)
    assert declaration.model_dump(mode="json") == expected
    assert CompiledRequirements.model_validate_json(declaration.model_dump_json()) == declaration
    assert spec.agent_classes[0].tools.mcp == []
    assert spec.agent_classes[0].tools.rust_bundles == []
    assert spec.acquisition is None
    # The service requirements are independent of deployment and model selection.
    plan.update(target="linux", provider="anthropic")
    assert compile_requirements(plan) == declaration


def test_unchanged_blueprints_retain_historical_serialization_and_preview():
    ordinary = starter_blueprint().model_dump(mode="json")
    assert "requirements" not in ordinary
    spec = Blueprint.model_validate({**ordinary, "requirements": {}})
    assert spec.model_dump(mode="json") == ordinary
    assert "requirements" not in compiler.resolved_blueprint(spec)
    assert "requirements" not in plan_document({"proposal": ordinary})
    assert not compile_requirements(spec).needs
    assert not compile_requirements(spec).may_request


def test_sorted_per_member_without_cross_product_or_inheritance(plan):
    data = starter_blueprint().model_dump()
    member = plan["requirements"][MEMBER]
    first = member["needs"][0]
    second = {**first, "resource": "another-channel"}
    data["requirements"] = {"research:2": {"may_request": member["may_request"]},
                            "research:1": {"needs": [first, second]}}
    result = compile_requirements(data)
    assert [(row.member, row.resource) for row in result.needs] == [
        ("research:1", "another-channel"), ("research:1", "launch-channel")]
    assert [(row.member, row.resource) for row in result.may_request] == [("research:2", "project-documents")]
    data["requirements"]["research:1"]["needs"].reverse()
    data["requirements"] = dict(reversed(data["requirements"].items()))
    assert compile_requirements(data).model_dump_json() == result.model_dump_json()


@pytest.mark.parametrize("patch", [
    {"role": "agent_frontend"}, {"role": "service"}, {"role": "service_connector "},
    {"effect": "unknown"}, {"effect": "send"}, {"effect": True},
    {"resource": "*"}, {"resource": ""}, {"resource": ["launch-channel"]},
    {"resource": "../local"}, {"resource": "https://example.test"}, {"resource": "${TOKEN}"},
    {"operation": "*"}, {"operation": "messages.*"}, {"operation": "messages..history"},
    {"purpose": "Bearer token"}, {"account": "work"}, {"grants": []}, {"credentials": {}},
    {"review": "approved"}, {"participants": ["everyone"]}, {"availability": "optional"},
])
def test_reject_unsupported_scope_and_authority_fields(plan, patch):
    plan["requirements"][MEMBER]["needs"][0].update(patch)
    with pytest.raises(ValidationError):
        compile_requirements(plan)


@pytest.mark.parametrize("name", ["researcher", "researcher:main ", "researcher:missing", "other:main", "*"])
def test_reject_unknown_or_inexact_identity(plan, name):
    plan["requirements"][name] = deepcopy(plan["requirements"][MEMBER])
    with pytest.raises(ValidationError):
        Blueprint.model_validate(plan)


@pytest.mark.parametrize("bucket", ["needs", "may_request"])
def test_effect_consistency_applies_to_both_categories_and_all_members(plan, bucket):
    item = plan["requirements"][MEMBER][bucket][0]
    item["effect"] = "write"
    with pytest.raises(ValidationError, match="read-only"):
        Blueprint.model_validate(plan)
    plan["agent_classes"][0]["tools"]["read_only"] = False
    assert getattr(compile_requirements(plan), bucket)[0].effect == "write"
    plan["agent_classes"].append({**plan["agent_classes"][0], "id": "reviewer"})
    plan["requirements"]["reviewer:main"] = {bucket: [{**item, "effect": "read"}]}
    with pytest.raises(ValidationError, match="consistent declared effect"):
        Blueprint.model_validate(plan)


def test_duplicate_scope_cannot_hide_a_request_or_waive_review(plan):
    member = plan["requirements"][MEMBER]
    request = member["may_request"][0]
    request["review"] = "automatic"
    with pytest.raises(ValidationError):
        Blueprint.model_validate(plan)
    request.update(member["needs"][0], review="operator")
    with pytest.raises(ValidationError, match="once per member"):
        Blueprint.model_validate(plan)
    member.clear()
    with pytest.raises(ValidationError, match="at least one"):
        Blueprint.model_validate(plan)


def test_recheck_after_an_in_memory_edit(plan):
    spec = Blueprint.model_validate(plan)
    spec.agent_classes[0].id = "replacement"
    spec.topology.entrypoint = "replacement:main"
    with pytest.raises(ValidationError, match="existing member"):
        compile_requirements(spec)


@pytest.mark.parametrize("selection", ["both", "needs", "may_request"])
def test_current_hosts_never_silently_drop_requirements(plan, selection):
    if selection != "both":
        plan["requirements"][MEMBER] = {selection: plan["requirements"][MEMBER][selection]}
    preview = compiler.package_preview(plan)
    assert preview["valid"] and not preview["files"]
    assert preview["resolved"]["requirements"] == compile_requirements(plan).model_dump(mode="json")
    assert preview["checks"][0]["label"] == "Capability requirements"
    assert not preview["package_availability"]["available"]
    assert not compiler.package_availability(plan)["available"]
    for generate in (compiler.generate_package, compiler.mob_toml, compiler.build_archive,
                     lambda value: compiler.application_inventory_input(value, member_classes=[]),
                     lambda value: compiler.generate_runtime_refresh(value, [])):
        with pytest.raises(ValueError, match="capability requirements"):
            generate(plan)


def test_preview_does_not_consult_model_catalog(plan, monkeypatch):
    from launchkit import public_meta_runtime

    monkeypatch.setattr(public_meta_runtime, "model_catalog", lambda: pytest.fail("Read the model catalog"))
    assert compiler.package_preview(plan)["resolved"]["requirements"] == compile_requirements(plan).model_dump(mode="json")


def test_neither_selected_meta_nor_paired_runtime_implies_a_resolver(plan, meta_product, product):
    for runtime, target in ((meta_product.target, "linux"), (product.target, "mac")):
        plan["target"] = target
        assert not compiler.package_availability(plan, runtime_target=runtime)["available"]
        with pytest.raises(ValueError, match="capability requirements"):
            compiler.generate_package(plan, runtime_target=runtime)


async def test_import_project_revisions_and_review_round_trip(plan, tmp_path, monkeypatch):
    from launchkit import server

    monkeypatch.setattr(server, "projects", ProjectStore(tmp_path))
    async with httpx.AsyncClient(transport=Recording(server.app), base_url="http://localhost") as client:
        imported = (await client.post("/api/blueprint/import", json=plan)).json()["blueprint"]
        assert imported["requirements"] == plan["requirements"]
        url = "/api/projects/launch-brief"
        first = await client.put(url, json={"blueprint": imported, "expected_revision": 0})
        assert first.json()["hash"] == fingerprint(imported)
        plan["requirements"][MEMBER]["may_request"][0]["resource"] = "other-documents"
        second = await client.put(url, json={"blueprint": plan, "expected_revision": 1})
        assert second.json()["hash"] != first.json()["hash"]
        assert (await client.get(url + "?revision=1")).json()["blueprint"] == imported
        plan["requirements"][MEMBER]["may_request"][0]["account"] = "invalid"
        assert (await client.put(url, json={"blueprint": plan, "expected_revision": 2})).status_code == 422
        assert (await client.get(url)).json()["revision"] == 2
    assert plan_document({"proposal": imported})["requirements"] == imported["requirements"]
    assert "launch-channel" in "\n".join(plan_lines(imported, label="proposed"))
    result = await cli(["plan", "validate", str(EXAMPLE)], transport=Recording(server.app))
    assert result.code == 0
    assert "launch-channel" in result.stdout and "project-documents" in result.stdout
    assert "Package: unavailable" in result.stdout
    result = await cli(["plan", "validate", str(EXAMPLE), "--json"], transport=Recording(server.app))
    assert result.document["result"]["resolved"]["requirements"] == compile_requirements(imported).model_dump(mode="json")
