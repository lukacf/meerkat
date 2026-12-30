"""Local launcher, artifact and source-update checks for a Meta-only target.

The SDK and RPC executable are inert fixtures. Install and the update workers
use their normal subprocess paths, with no runtime start or provider call.
"""
import asyncio
from dataclasses import replace
import json
import sys
from types import SimpleNamespace
from uuid import uuid4

import pytest

from launchkit import application_host_launch as launch, deployment, deployment_updates, server
from launchkit.guide import GuideService
from launchkit.guide_store import GuideStore
from launchkit.implementation import ImplementationService
from launchkit.local_application_registry import LocalApplicationRegistry
from launchkit.meta_host_startup import CustodyError
from launchkit.native_models import model_catalog_context
from launchkit.ordinary_application_source import RetainedOrdinaryApplication
from launchkit.runtime_candidates import CandidateArtifactError
from launchkit.runtime_selection import candidate_selection
from test_application_host_launch import configured_custody, model_owner
from test_meta_only_install import meta_product, ordinary_build, meta_installed
from test_meta_toolkit_initial_package import setup_spec
from test_ordinary_application_update import staged_continuation


@pytest.fixture
def services(tmp_path):
    store = GuideStore(tmp_path / "guide")
    guide = GuideService(store, architect=SimpleNamespace())
    implementation = ImplementationService(tmp_path / "forge", guide)
    service = deployment.DeploymentService(tmp_path / "forge", guide, implementation)
    return dict(guide_store=store, implementation=implementation, deployment=service)


def test_explicit_or_retained_gateway_must_match_the_sdk_selection(meta_product, services):
    target = meta_product.target
    alternate = replace(meta_product.gateway, path=meta_product.root / "other")
    alternate.path.write_bytes(meta_product.gateway.path.read_bytes())
    alternate.path.chmod(0o700)
    with pytest.raises(TypeError, match="gateway pinned"):
        launch.OrdinaryMetaApplicationSelection(target, alternate)
    with pytest.raises(CustodyError, match="gateway pinned"):
        LocalApplicationRegistry(**services, runtime_target=target, ordinary_meta_gateway=alternate)
    entry = RetainedOrdinaryApplication(str(uuid4()), str(uuid4()), str(uuid4()), "a" * 64, target, alternate)
    with pytest.raises(CustodyError, match="retained application"):
        LocalApplicationRegistry(**services, runtime_target=target, retained_ordinary_applications=(entry,))


@pytest.mark.parametrize("configured", [False, True])
def test_factory_preserves_the_gateway_and_configured_model_owner(
        meta_product, services, tmp_path, monkeypatch, configured):
    target = meta_product.target
    custody = configured_custody(monkeypatch, model_owner(tmp_path, monkeypatch)) if configured else None
    guide = services["implementation"].guide
    for name, value in dict(application_host=None, guide=guide, implementation=services["implementation"],
            deployment=services["deployment"]).items():
        monkeypatch.setattr(server, name, value)
    monkeypatch.setitem(sys.modules, "trusted_operator", SimpleNamespace(select=lambda: target))
    monkeypatch.setenv(launch.FACTORY_ENV, "trusted_operator:select")
    assert launch.create_app() is server.app
    owner = server.application_host
    assert launch.create_app() is server.app and server.application_host is owner
    assert owner.ordinary_meta_gateway == meta_product.gateway
    assert owner._selected_model_configuration() == (custody.selection() if configured else None)
    assert services["implementation"].prepare_workspace == owner.prepare_workspace
    assert services["deployment"].application_host_selection == owner.selected_host
    with pytest.raises(TypeError, match="exact Meta Toolkit"):
        launch.ToolkitApplicationSelection(target, custody)
    assert server.ordinary_runtime() == {"sdk": target.meta.distribution, "version": target.meta.version,
        "target": target.target, "gateway_sha256": meta_product.gateway.sha256}
    target.gateway.path.write_bytes(b"changed")
    with pytest.raises(CustodyError, match="ordinary Meta gateway"):
        owner._require_registry()


async def test_guide_and_catalog_identify_only_the_selected_meta_product(meta_product, services):
    target = meta_product.target
    guide = services["implementation"].guide
    guide.package_runtime_provider = lambda state: target
    proposal = setup_spec()
    proposal["target"] = "mac" if target.target == "macos-arm64" else "linux"
    state = {"proposal": proposal}
    assert (await guide.package_availability(state))["status"] == "pending-integration"
    proposal["acquisition"] = None
    proposal["agent_classes"][0]["tools"]["rust_bundles"] = []
    supported = await guide.package_availability(state)
    assert supported["available"] and "design_constraints" not in supported
    proposal["target"] = "gcp"
    assert (await guide.package_availability(state))["status"] == "runtime-target-mismatch"
    catalog = model_catalog_context(runtime_target=target)
    assert catalog["gateway_sha256"] == target.gateway.sha256
    assert catalog["catalog_sha256"] == target.model_catalog.sha256
    assert "resources_sha256" not in catalog and "source_manifest_sha256" not in catalog
    assert catalog["models"][0]["vision"] is True


def test_kept_reads_recheck_the_meta_gateway(meta_product):
    kept = deployment_updates.KeptRuntimeReads()
    verified = kept(meta_product.target)
    assert kept(meta_product.target) is verified
    meta_product.gateway.path.write_bytes(b"changed")
    with pytest.raises(CandidateArtifactError):
        kept(meta_product.target)


async def test_ordinary_archive_rejects_an_inventory_or_a_different_gateway(ordinary_build):
    f = ordinary_build
    payload, _ = await f.implementation.package(f.guide_id, f.build_id)
    files = deployment.package_files(payload)
    assert deployment_updates._candidate_source_selection(files) == candidate_selection(f.target)
    document = json.loads(files["deployment.json"][0])
    for changed in ({**document, "applicationInventory": {}},
            {**document, "runtimeCandidate": {**document["runtimeCandidate"], "gateway_sha256": "0" * 64}}):
        files["deployment.json"] = (json.dumps(changed).encode(), 0o644)
        with pytest.raises(ValueError, match="exact local candidate"):
            deployment_updates._candidate_source_selection(files)


async def test_meta_only_update_and_rollback_keep_the_exact_runtime(meta_installed):
    f = meta_installed
    original = deployment.read_receipt(f.directory)
    update = await staged_continuation(f)
    assert not update["runtime_dependency_update"]
    for action, expected_status, build_id in (
            ("apply-update", "completed", update["to_build_id"]),
            ("rollback", "rolled-back", original["build_id"])):
        await f.service.action(f.guide_id, f.directory.name, action, update["update_id"],
            action_request_id=str(uuid4()))
        task = f.service.tasks.get(f.directory.name)
        if task is not None:
            await asyncio.wait_for(task, 90)
        receipt = deployment.read_receipt(f.directory)
        assert receipt["update"]["status"] == expected_status, receipt["update"]["detail"]
        assert receipt["status"] == "stopped" and receipt["build_id"] == build_id
        assert receipt["runtime_candidate"] == original["runtime_candidate"]
        assert receipt["installed_candidate_runtime_proof"] == original["installed_candidate_runtime_proof"]
        assert f.registry._selected_startup(f.guide_id, f.directory.name) == f.original
