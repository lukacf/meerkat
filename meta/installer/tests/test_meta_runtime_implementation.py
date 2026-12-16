"""Ordinary Meta source, retained framework and protected SDK reference checks."""
from dataclasses import replace
import hashlib
import importlib
import json
import subprocess
import sys
from types import SimpleNamespace
import tomllib

import pytest

from launchkit import compiler
from launchkit.blueprint import starter_blueprint
from launchkit.implementation_worker import BuildTools
from launchkit.implementation_workspace import ImplementationWorkspace
from launchkit.ordinary_meta_startup import OrdinaryMetaStartup
from launchkit.runtime_selection import candidate_selection
from launchkit.templates_v2.console_configuration import CONSOLE_FIELDS
from test_meta_only_install import ordinary_build
from test_meta_runtime_selection import meta_product
from test_meta_toolkit_initial_package import setup_spec
from test_selected_startup_host import generated_host


@pytest.fixture
def ordinary_spec():
    spec = starter_blueprint().model_dump(mode="json")
    spec.update(target="linux", model="gpt-6-astra")
    for row in spec["agent_classes"]:
        row["model"] = spec["model"]
        row["tools"]["memory"] = True
    return spec


def test_ordinary_package_only_needs_meta_and_base_console(ordinary_spec, meta_product, monkeypatch):
    target = meta_product.target
    monkeypatch.setattr(compiler, "connect_application_finalizer_export",
        lambda: pytest.fail("An ordinary team cannot require a Connect installer."))
    files = {item.path: item.content for item in compiler.generate_package(ordinary_spec, runtime_target=target)}
    assert files["requirements.txt"] == (f"meerkat-meta=={target.meta.version} --hash=sha256:{target.meta.sha256}\n"
        + target.dependency_requirements.path.read_text())
    assert json.loads(files["runtime-candidate.json"]) == candidate_selection(target)
    deployment = json.loads(files["deployment.json"])
    assert deployment["runtimeCandidate"]["gateway_sha256"] == target.gateway.sha256
    assert "applicationInventory" not in deployment
    assert "Toolkit" not in files["README.md"]
    assert "connect-setup" not in files["config/console.toml"]
    profiles = tomllib.loads(files["config/mob.toml"])["profiles"]
    assert all(row["tools"]["memory"] and "deny" not in row["tools"] for row in profiles.values())
    assert not any(name.startswith(("toolkit-ui/", "console_setup.", "controller_review.")) for name in files)
    assert not set(files) & {"native-inventory.example.json", "console_binding.py", "console_connect.py",
        "native_controller_review.py", "native_console_login.py"}
    assert {name for name in files if name.startswith("launchkit/")} == {
        "launchkit/__init__.py", "launchkit/connect_policy_input.py"}
    assert {"console_shell.mjs", "console_shell.css", "console_presentation.py"} <= files.keys()
    expected = "".join(f"{hashlib.sha256(files[name].encode()).hexdigest()}  {name}\n"
        for name in sorted(files) if name != "SHA256SUMS")
    assert files["SHA256SUMS"] == expected


async def test_ordinary_build_contract_describes_the_fixed_host(ordinary_build):
    directory = ordinary_build.implementation._directory(ordinary_build.guide_id, ordinary_build.build_id)
    page = await BuildTools(directory).reference({"name": "application"})
    assert page["reference_kind"] == "frozen_application_contract"
    assert "ordinary Meta SDK and gateway" in page["content"]
    assert "native-inventory.example.json" not in page["content"]


@pytest.mark.parametrize(("hooks", "reason"), [
    ("    def controller_review_factory(self, login): raise AssertionError\n", "controller_review_factory"),
    ("    def desired_roster(self): raise AssertionError\n"
     "    def desired_edges(self, identities): raise AssertionError\n", "fixed roster"),
])
def test_ordinary_application_check_rejects_unsupported_hooks_before_use(
        tmp_path, ordinary_spec, meta_product, hooks, reason):
    root = tmp_path / "package"
    for item in compiler.generate_package(ordinary_spec, runtime_target=meta_product.target):
        path = root / item.path
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(item.content)
    app = root / "application"
    app.mkdir()
    (app / "console.json").write_text('{"authentication":"local-password"}')
    (app / "configuration.json").write_text(json.dumps({"fields": list(CONSOLE_FIELDS)}))
    (app / "__init__.py").write_text("class Integration:\n" + hooks
        + "    def start(self): raise AssertionError\n"
          "def build(context): return Integration()\n")
    result = subprocess.run([sys.executable, "-S", "app.py", "--application-check"],
        cwd=root, text=True, capture_output=True, timeout=15)
    assert result.returncode == 1 and reason in result.stderr, result
    assert "Application contract loaded" not in result.stdout


@pytest.mark.parametrize("acquisition", [True, False])
def test_meta_target_refuses_setup_and_native_bundles(meta_product, acquisition):
    spec = setup_spec()
    spec["target"] = "linux"
    if not acquisition:
        spec["acquisition"] = None
    availability = compiler.package_availability(spec, runtime_target=meta_product.target)
    assert not availability["available"] and "source_authoring" not in availability
    for export in (compiler.generate_package, compiler.mob_toml):
        with pytest.raises(ValueError) as failure:
            export(spec, runtime_target=meta_product.target)
        assert str(failure.value) == availability["reason"]


def test_ordinary_refresh_cannot_rebind_the_gateway_or_drop_an_inventory(ordinary_spec, meta_product):
    target = meta_product.target
    files = compiler.generate_package(ordinary_spec, runtime_target=target)
    refreshed = compiler.generate_runtime_refresh(ordinary_spec, files, runtime_target=target,
        protected_application_paths=())
    assert {item.path: item for item in files} == {item.path: item for item in refreshed}
    other = replace(target, gateway=replace(target.gateway, sha256="0" * 64))
    with pytest.raises(ValueError, match="original fixed application"):
        compiler.generate_runtime_refresh(ordinary_spec, files, runtime_target=other, protected_application_paths=())
    modified = [replace(item, content=json.dumps({**json.loads(item.content),
        "applicationInventory": "application/native-inventory.json"})) if item.path == "deployment.json" else item
        for item in files]
    with pytest.raises(ValueError, match="original fixed application"):
        compiler.generate_runtime_refresh(ordinary_spec, modified, runtime_target=target, protected_application_paths=())


async def test_workspace_reopens_selected_meta_reference_without_importing_it(tmp_path, ordinary_spec, meta_product):
    target = meta_product.target
    workspace = ImplementationWorkspace(tmp_path / "workspace", ordinary_spec)
    workspace.seed(runtime_target=target)
    provenance = workspace.framework_provenance()
    assert provenance["runtime_candidate"] == candidate_selection(target)
    (tmp_path / "input.json").write_text(json.dumps({"blueprint": ordinary_spec,
        "runtime_candidate": provenance["runtime_candidate"], "framework": provenance}))
    tools = BuildTools(tmp_path)
    result = await tools.reference({"name": "runtime"})
    assert result["selected_sdk_versions"] == {"meerkat-meta": target.meta.version}
    assert [row["path"] for row in result["source_files"]] == ["meerkat_meta/runtime.py"]
    assert "must never import or execute" in result["content"]
    target.meta_wheel.path.write_bytes(b"changed after selection")
    assert (await tools.reference({"name": "runtime"}))["ok"] is False


def test_ordinary_host_doctor_needs_only_selected_meta_and_gateway(tmp_path, meta_product, monkeypatch, capsys):
    host, spec, _ = generated_host(tmp_path, monkeypatch)
    selected = SimpleNamespace(gateway=meta_product.gateway, lease=SimpleNamespace(require_current=lambda: None),
        requires_toolkit=OrdinaryMetaStartup.requires_toolkit)
    original_import = importlib.import_module
    def check_import(name, *args, **kwargs):
        if name.startswith("meerkat_toolkit"):
            pytest.fail("The ordinary host must not load the Toolkit SDK.")
        return original_import(name, *args, **kwargs)
    monkeypatch.setattr(importlib, "import_module", check_import)
    monkeypatch.setenv("OPENAI_API_KEY", "inert-provider-value")
    assert host.doctor(spec, application_startup=selected)
    assert "Toolkit" not in capsys.readouterr().out
    selected.gateway.path.write_bytes(b"changed")
    assert not host.doctor(spec, application_startup=selected)
