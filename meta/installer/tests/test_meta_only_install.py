"""Exercise ordinary Forge installation with real offline pip and no Toolkit.

The Build has a synthetic signed acceptance. Its application contract actually
runs in the installed venv. The SDK and native gateway are inert byte fixtures,
so the test stops at ordinary startup preparation, before a native connection.
"""
import asyncio
import json
from pathlib import Path
import subprocess
from types import SimpleNamespace
from uuid import uuid4

import pytest

from launchkit import deployment, deployment_application_bootstrap as bootstrap, deployment_worker
from launchkit.guide import GuideService
from launchkit.guide_store import GuideStore
from launchkit.implementation import ImplementationService
from launchkit.local_application_registry import LocalApplicationRegistry
from launchkit.meta_host_startup import CustodyError
from launchkit.projects import DraftConflict
from launchkit.runtime_candidates import PRODUCT_TARGETS
from launchkit.runtime_dependencies import platform_target
from launchkit.runtime_selection import candidate_selection
from test_local_application_registry import accept_source_fixture, bind_registry, build, new_guide, workspace
from test_meta_runtime_selection import make_meta_product
from test_ordinary_application_registry import reloaded_registry


@pytest.fixture
def meta_product(tmp_path):
    platform = platform_target()
    target = next((name for name, value in PRODUCT_TARGETS.items() if value == platform), None)
    if target is None:
        pytest.skip("The installer needs a local Meta product target.")
    return make_meta_product(tmp_path, target=target)


@pytest.fixture
async def ordinary_build(tmp_path, meta_product, monkeypatch, request):
    monkeypatch.setattr("launchkit.planner.planner_capability", lambda: {"available": True})
    monkeypatch.setattr("launchkit.guide.planner_capability", lambda: {"available": True})
    monkeypatch.setattr("launchkit.implementation_workspace._sandbox_executable", lambda: "/inert/sandbox")
    monkeypatch.setattr(deployment, "require_available_console_port", lambda *args, **kwargs: None)
    monkeypatch.setattr(deployment, "observe_local_console_port", lambda *args, **kwargs: None)
    store = GuideStore(tmp_path / "guide")
    interview = getattr(meta_product, "interview", None)
    guide = GuideService(store, architect=interview or SimpleNamespace())
    implementation = ImplementationService(tmp_path / "forge", guide, require_service_checks=interview is not None)
    if interview is not None:
        guide.service_preparation_provider = implementation.service_preparation
    service = deployment.DeploymentService(tmp_path / "forge", guide, implementation)
    owner = LocalApplicationRegistry(guide_store=store, implementation=implementation,
        deployment=service, runtime_target=meta_product.target,
        model_configuration=getattr(meta_product, "model_configuration", None))
    implementation.prepare_workspace = owner.prepare_workspace
    bind_registry(service, owner)

    async def inert_builder(directory):
        await asyncio.Event().wait()

    monkeypatch.setattr(implementation, "_run", inert_builder)
    f = SimpleNamespace(store=store, implementation=implementation, service=service,
        registry=owner, target=meta_product.target, gateway=meta_product.gateway,
        destination=tmp_path / "installed team")
    try:
        if interview is not None:
            saved = await interview.accept(guide)
        else:
            saved = new_guide(f, ordinary=True)
            saved["proposal"]["target"] = "mac" if f.target.target == "macos-arm64" else "linux"
            for row in saved["proposal"]["agent_classes"]:
                row.update(provider="openai", model="gpt-6-astra")
            saved = store.save(saved, saved["version"])
        f.guide_id, f.version = saved["id"], saved["version"]
        result = await build(f, saved)
        f.build_id = result["build_id"]
        f.saved, f.first = saved, result
        project = workspace(implementation, result)
        project.write_file("application/__init__.py", getattr(meta_product, "application_source",
            "def build(context):\n"
            "    from importlib.util import find_spec\n"
            "    assert find_spec('meerkat_toolkit') is None\n"
            "    assert find_spec('meerkat_meta') is not None\n"
            "    return object()\n"))
        await accept_source_fixture(f, result)
        if getattr(request, "param", None) == "refresh":
            refreshed = await implementation.submit(f.guide_id, f.version,
                expected_selected_build_id=f.build_id, refresh_framework=True,
                preserve_design=True, runtime_target=f.target)
            f.build_id = refreshed["build_id"]
            project = await accept_source_fixture(f, refreshed)
            assert project.framework_provenance()["basis"] == "runtime-refresh"
        yield f
    finally:
        await service.shutdown()
        await implementation.shutdown()


@pytest.fixture
async def meta_installed(ordinary_build):
    f = ordinary_build
    options = await f.service.options(f.guide_id, f.build_id)
    assert options["fresh_install"]["available"]
    submitted = await f.service.submit(f.guide_id, f.version, f.build_id, str(f.destination),
        settings={"OPENAI_API_KEY": "inert-provider-key", "CONSOLE_USER_ID": "forge-" + f.guide_id,
            "CONSOLE_LOGIN_PASSWORD": "inert-private-fixture-password"})
    directory = f.service._directory(f.guide_id, submitted["deployment_id"])
    task = f.service.tasks.get(directory.name)
    if task is not None:
        await asyncio.wait_for(task, 90)
    receipt = deployment.read_receipt(directory)
    assert receipt["status"] == "stopped" and receipt["phase"] == "configure", receipt["progress"]
    f.directory = directory
    f.original = f.registry._selected_startup(f.guide_id, directory.name)
    return f


# Use only the trusted bootstrap source and installed environment. No Guide
# dependencies or Forge site-packages should be required in this interpreter.
_PREPARE = """
import asyncio, json, sys
from pathlib import Path
from types import SimpleNamespace

sys.path.insert(0, sys.argv[1])
from launchkit.deployment_application_bootstrap import BootstrapFactory
from launchkit.ordinary_meta_startup import OrdinaryMetaStartup
from launchkit.templates.storage_setup import project_lock

async def check():
    factory = BootstrapFactory(Path(sys.argv[2]), json.loads(sys.argv[3]))
    with project_lock(Path.cwd()) as lease:
        async with factory(lease) as startup:
            assert type(startup) is OrdinaryMetaStartup
            assert startup.gateway.pin() == json.loads(sys.argv[4])
            await startup.prepare(SimpleNamespace(context=SimpleNamespace(root=Path.cwd(), runtime=None),
                dynamic=False, _application_callbacks=None))

asyncio.run(check())
"""


@pytest.mark.parametrize("ordinary_build", ["initial", "refresh"], indirect=True)
async def test_install_and_recover_meta_without_toolkit(meta_installed, monkeypatch):
    f = meta_installed
    directory = f.directory
    receipt = deployment.read_receipt(directory)
    assert receipt["runtime_candidate"] == candidate_selection(f.target)
    assert deployment.interactive_cleanup_matches(receipt)
    files = deployment.package_files((directory / "package.zip").read_bytes())
    wheels = {name for name in files if name.endswith(".whl")}
    assert wheels == {"application/vendor/" + pin.path.name
        for pin in (f.target.meta_wheel, *f.target.dependency_wheels)}
    assert not any("toolkit" in name or "meerkat-connect" in name for name in files)
    assert "application/tool-policy.json" not in files
    assert "application/native-inventory.json" not in files
    assert not (f.destination / ".bin").exists()
    proof = receipt["installed_candidate_runtime_proof"]
    assert proof["source"] == "meta-product"
    assert proof["binaries"]["rpc_gateway"]["binary_sha256"] == f.gateway.sha256
    assert deployment_worker.Supervisor(directory)._verify_candidate_runtime(files) == proof
    original = f.original
    assert original["kind"] == "ordinary" and original["gateway"] == f.gateway.pin()
    assert original["compiled_policies"] == []
    for kind, fields in (("fresh", bootstrap.FRESH_KEYS), ("restore", bootstrap.RESTORE_KEYS)):
        paired = {key: f.gateway.pin() for key in fields}
        paired["kind"] = kind
        with pytest.raises(CustodyError, match="requires ordinary application startup"):
            bootstrap.retain_bootstrap_admission(directory, receipt, paired)
    with pytest.raises(DraftConflict, match="Configure"):
        await deployment_worker.run(directory, "start")
    _, implementation, service, owner = reloaded_registry(f)
    launched = []
    monkeypatch.setattr(service, "_launch", lambda *args, **kwargs: launched.append((args, kwargs)))
    try:
        await service.action(f.guide_id, directory.name, "restart", action_request_id=str(uuid4()))
        assert owner._selected_startup(f.guide_id, directory.name) == original
        assert (owner.selected_host(f.guide_id, directory.name)._protected
                == f.registry.host_for_build(f.guide_id, f.build_id)._protected)
        assert len(launched) == 1 and launched[0][0] == (directory, "start")
        child = subprocess.run([f.destination / ".venv/bin/python", "-I", "-B", "-c", _PREPARE,
            Path(bootstrap.__file__).resolve().parents[1], directory,
            json.dumps(launched[0][1]["bootstrap_selection"]), json.dumps(f.gateway.pin())],
            cwd=f.destination, capture_output=True, timeout=30, text=True)
        assert child.returncode == 0, child.stdout + child.stderr
        assert not (directory / bootstrap.FRESH_ENTRY_NAME).exists()
        assert not (f.destination / "shared").exists()
        assert not (f.destination / "current").exists()
    finally:
        await service.shutdown()
        await implementation.shutdown()


async def test_meta_only_source_refuses_different_ordinary_gateway(ordinary_build):
    f = ordinary_build
    payload, _ = await f.implementation.package(f.guide_id, f.build_id)
    files = deployment.package_files(payload)
    marker = "application/runtime-selection.json"
    selection = json.loads(files[marker][0])
    selection["gateway"]["path"] += "-copy"
    files[marker] = ((json.dumps(selection, sort_keys=True, separators=(",", ":")) + "\n").encode(), 0o644)
    with pytest.raises(DraftConflict, match="ordinary application and gateway"):
        deployment.product_runtime_source(files, candidate_selection(f.target))


@pytest.mark.parametrize("ordinary_build", ["refresh"], indirect=True)
async def test_meta_refresh_recovery_verifies_original_source(ordinary_build):
    f = ordinary_build
    original = f.registry.host_for_build(f.guide_id, f.first["build_id"])
    pin = dict(original._protected)["application/runtime-selection.json"]
    pin.path.write_bytes(b"changed original gateway selection")
    _, implementation, service, owner = reloaded_registry(f)
    try:
        with pytest.raises(CustodyError, match="protected ordinary Console source"):
            owner.validate_settings(f.guide_id, {"CONSOLE_USER_ID": "forge-" + f.guide_id},
                build_id=f.build_id)
        assert not owner._builds
    finally:
        await service.shutdown()
        await implementation.shutdown()
