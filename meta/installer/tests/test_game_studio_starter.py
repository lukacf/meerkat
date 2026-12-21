"""The local studio is an editable proposal until the operator accepts a revision."""

import hashlib
import json
import tomllib

import pytest
from pydantic import ValidationError

from launchkit.architect import ArchitectService
from launchkit.blueprint import Blueprint
from launchkit.browser_colony import _select
from launchkit.game_studio import studio_blueprint
from launchkit.guide import BROWSER_GUIDANCE, GuideService
from launchkit.guide_operations import GuideOperations
from launchkit.guide_store import GuideStore
from launchkit.implementation import ImplementationService
from launchkit.portable_team import export_team
from launchkit.projects import DraftConflict
from launchkit.server import GuideResponse


async def test_starter_to_browser_review_requires_acceptance(tmp_path):
    service = GuideService(GuideStore(tmp_path), ArchitectService(tmp_path), local_colony_browser=lambda: True)
    service.service_preparation_provider = ImplementationService(
        tmp_path, service, require_service_checks=True).service_preparation
    operations = GuideOperations(wait_seconds=10)
    opening = await service.create()
    identity = opening["id"]
    select = GuideResponse(action="game_studio", version=opening["version"])
    state, pending = await operations.submit(service, identity, select)
    assert not pending and state["status"] == "review" and state["blueprint"] is None
    assert state["readiness"]["confirmed_topics"] == ["outcome"]
    assert state["brief"]["facts"]["authority"]["status"] == "proposed"
    assert state["brief"]["facts"]["outcome"]["source_message_ids"] == [state["messages"][-2]["id"]]
    assert [row["capability"] for row in state["brief"]["service_requirements"]] == ["read", "write"]
    proposal = state["proposal"]
    content = export_team(proposal)
    digest = hashlib.sha256(content).hexdigest()
    with pytest.raises(DraftConflict):
        _select(service.store, identity, state["version"], digest)

    # Reopening and replaying a lost selection must leave the same proposal pending.
    saved = await operations.read(service, identity)
    assert saved["proposal"] == proposal
    assert saved["operation"]["status"] == "completed"
    retry, pending = await operations.submit(service, identity, select)
    assert not pending and retry["version"] == state["version"]
    with pytest.raises(DraftConflict):
        await service.respond(identity, GuideResponse(action="game_studio", version=state["version"]))

    accepted = await service.apply(identity, state["version"])
    assert accepted["status"] == "ready" and accepted["blueprint"] == proposal
    assert accepted["brief"]["facts"]["authority"]["status"] == "confirmed"
    team = _select(service.store, identity, accepted["version"], digest)
    assert team.content == content and team.daily is None
    with pytest.raises(DraftConflict):
        _select(service.store, identity, state["version"], digest)


@pytest.mark.parametrize("field", [
    {"text": "Use a different team"}, {"selected": ["one"]}, {"blueprint": {}},
    {"stage": "purpose"}, {"organization_fingerprint": "0" * 64}, {"combine_options": True},
])
def test_studio_selection_cannot_submit_other_choices(field):
    with pytest.raises(ValidationError):
        GuideResponse(action="game_studio", version=1, **field)


async def test_game_studio_reference_is_browser_specific_and_requires_separate_grounding(tmp_path):
    architect = ArchitectService(tmp_path)
    service = GuideService(GuideStore(tmp_path), architect, local_colony_available=lambda: True)
    opening = await service.create()
    with pytest.raises(ValueError, match="browser"):
        await service.respond(opening["id"], GuideResponse(action="game_studio", version=opening["version"]))
    assert (await service.get(opening["id"]))["version"] == opening["version"]

    with pytest.raises(ValueError, match="browser"):
        await architect.read_design_reference({"topic": "game_studio"})
    architect.guide_context = {"local_colony_browser": True}
    reference = await architect.read_design_reference({"topic": "game_studio"})
    assert not architect.reference_read
    assert Blueprint.model_validate(reference["example_blueprint"]) == studio_blueprint()
    assert "topic game_studio" in BROWSER_GUIDANCE and "Manual runs never do" in BROWSER_GUIDANCE
    proposal = reference["example_blueprint"]
    proposal["agent_classes"][0]["instructions"] += " Make every game playable with a single tap."
    check = await architect.validate({"blueprint": proposal})
    assert check["valid"]
    assert any(row["label"] == "Local colony export" and row["status"] == "available" for row in check["checks"])
    assert "single tap" not in studio_blueprint().agent_classes[0].instructions


def test_studio_export_matches_the_host_and_runner():
    team = json.loads(export_team(studio_blueprint()))
    assert team["entrypoint"] == "producer:main"
    read, = team["requirements"]["needs"]
    release, = team["requirements"]["may_request"]
    assert read == {"member": "producer:main", "role": "service_connector", "effect": "read",
                    "operation": "analytics.read", "resource": "arcade-usage", "purpose": "game-improvement"}
    assert release == {"member": "producer:main", "role": "service_connector", "effect": "write",
                       "operation": "build.publish", "resource": "studio-daily", "purpose": "game-release",
                       "review": "operator"}
    definition = tomllib.loads(team["definition_toml"])
    for profile in definition["profiles"].values():
        tools = profile["tools"]
        assert tools["read_only"] and not tools["schedule"] and not tools["shell"]
    assert set(definition["flows"]) == {"prototype", "improve"}
    for name, flow in definition["flows"].items():
        steps = flow["steps"]
        assert set(steps) == {"build", "review"}
        build, review = steps["build"], steps["review"]
        assert build["role"] == "producer" and review["role"] == "tester"
        assert review["depends_on"] == ["build"] and "{{ steps.build }}" in review["message"]
        assert "APPROVE\nPlaytest " in review["message"]
        assert "100 printable characters per string" in review["message"]
        assert "24 printable characters per button" in build["message"]
        assert "48 per complete feedback message" in build["message"]
        assert "Please review build.publish on studio-daily for game-release (producer:main)." in build["message"]
        assert "<title>" in build["message"] and "16 KiB" in build["message"]
        assert "private_revision.source_html" in build["message"]
        assert "private_revision.feedback" in build["message"]
        if name == "improve":
            assert "private_revision.feedback" in review["message"]
            assert "reject any studio-base comment" in review["message"]
            assert "studio.source_sha256" in build["message"] and "studio.source_sha256" in review["message"]
            assert "<!doctype html><!-- studio-base:HEX -->" in build["message"]
            assert "data.selected.source_html" in build["message"]
            assert "fresh analytics.read" in build["message"]
            assert "host checks the producer's analytics tool receipt" in review["message"]
            assert "Reject any missing or mismatched marker" in review["message"]
            assert "{{ params }}" in review["message"]
