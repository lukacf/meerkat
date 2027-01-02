"""Standalone Meta product inputs. No paired wheel or Connect assembly is built."""
from dataclasses import replace
from types import SimpleNamespace

import pytest

from launchkit import guide_sdk
from launchkit import runtime_candidates as candidates
from launchkit import runtime_selection as selection
from launchkit import sdk_wheel_integrity as integrity
from launchkit.meta_host_startup import ExactFile
from test_meta_toolkit_runtime_selection import dependency_bytes, json_bytes, put
from test_sdk_wheel_integrity import InertWheel


def make_meta_product(tmp_path, *, target="linux-x86_64"):
    root = tmp_path.resolve() / "ordinary inputs"
    root.mkdir(mode=0o700, parents=True)
    wheel = InertWheel("meerkat-meta", version=guide_sdk.declared_core_version())
    content, meta = wheel.selected()
    meta_wheel = put(root / f"meerkat_meta-{wheel.version}-py3-none-any.whl", content)
    gateway = put(root / "rpc_gateway", b"inert Meta gateway, never executed\n")
    gateway.path.chmod(0o700)
    dependency = put(root / "fixture_dependency-1.0.0-py3-none-any.whl", dependency_bytes())
    requirements = put(root / "dependencies.hashes.txt",
        f"fixture-dependency==1.0.0 --hash=sha256:{dependency.sha256}\n".encode())
    catalog = {"models": [{"id": "gpt-6-astra", "provider": "openai", "display_name": "Inert model",
        "tier": "fixture", "vision": True, "image_tool_results": True,
        "profile": {"image_input": True, "image_tool_results": True}}], "provider_defaults": []}
    model_catalog = put(root / "model-catalog.json", json_bytes(catalog))
    product = candidates.MetaRuntimeTarget(root, target, meta_wheel, meta, requirements,
        (dependency,), model_catalog, gateway)
    return SimpleNamespace(target=product, root=root, gateway=ExactFile(gateway.path, gateway.sha256),
        catalog=catalog, wheel=wheel)


@pytest.fixture
def meta_product(tmp_path):
    return make_meta_product(tmp_path)


def test_ordinary_target_has_an_independent_protected_format(meta_product):
    target = meta_product.target
    artifacts = selection.selected_runtime_artifacts(target)
    assert artifacts.catalog == meta_product.catalog
    assert set(artifacts.evidence) == {target.meta_wheel, target.gateway, target.model_catalog,
        target.dependency_requirements, *target.dependency_wheels}
    value = selection.candidate_selection(target, deployment_target="linux", verified_artifacts=artifacts)
    assert value["format"] == "forge-meta-runtime-selection-v1"
    assert selection.parse_candidate_selection(value) == target
    assert target.sdk_wheels == (target.meta_wheel,)
    assert "toolkit" not in str(value) and "assembly" not in value
    for extra in ({"format": selection.PRODUCT_SELECTION_FORMAT}, {"source_manifest": value["gateway"]},
            {"toolkit_wheel": value["meta_wheel"]}, {"assembly": value["gateway"]},
            {"meta_wheel": value["gateway"]}, {"meta": {**value["meta"], "distribution": "meerkat-toolkit"}}):
        with pytest.raises(ValueError):
            selection.parse_candidate_selection({**value, **extra})
    with pytest.raises(ValueError):
        selection.candidate_selection(target, deployment_target="mac")
    with pytest.raises(ValueError):
        selection.implementation_candidate_selection(target, deployment_target="gcp")
    with pytest.raises(ValueError):
        candidates.read_meta_toolkit_artifacts(target)


@pytest.mark.parametrize("field", ["meta_wheel", "model_catalog", "gateway", "dependency_requirements",
    "dependency_wheels"])
def test_ordinary_inputs_remain_pinned_on_recheck_and_fresh_read(meta_product, field):
    target = meta_product.target
    checked = selection.selected_runtime_artifacts(target)
    item = getattr(target, field)
    if field == "dependency_wheels":
        item, = item
    item.path.write_bytes(b"changed")
    for previous in (checked, None):
        with pytest.raises(candidates.CandidateArtifactError):
            selection.candidate_selection(target, verified_artifacts=previous)


def test_ordinary_read_cannot_reuse_changed_inputs_or_prefix_custody(meta_product):
    target = meta_product.target
    checked = selection.selected_runtime_artifacts(target)
    with pytest.raises(ValueError):
        selection.selected_runtime_artifacts(target, source_custody=object())
    with pytest.raises(ValueError):
        selection.selected_runtime_artifacts(target, retained=object())
    with pytest.raises(ValueError):
        selection.selected_runtime_artifacts(replace(target, target="macos-arm64"), verified_artifacts=checked)
    checked.catalog["models"].clear()
    with pytest.raises(ValueError, match="catalog changed"):
        selection.selected_runtime_artifacts(target, verified_artifacts=checked)
    for path, mode in ((target.gateway.path, 0o600), (target.gateway.path, 0o755),
            (target.gateway.path.parent, 0o755)):
        original = selection.selected_runtime_artifacts(target)
        path.chmod(mode)
        for previous in (original, None):
            with pytest.raises(ValueError, match="executable"):
                selection.selected_runtime_artifacts(target, verified_artifacts=previous)
        path.chmod(0o700)


@pytest.mark.parametrize("name", ["meerkat_toolkit", "meerkat.mobkit", "Meerkat-Connect"])
def test_ordinary_sdk_cannot_require_another_runtime(name):
    wheel = InertWheel("meerkat-meta", version=guide_sdk.declared_core_version())
    wheel.metadata["METADATA"] = wheel.metadata["METADATA"].rstrip() + f"\nRequires-Dist: {name}\n\n".encode()
    content, expectation = wheel.selected()
    with pytest.raises(integrity.WheelIntegrityError, match="dependency"):
        integrity.check_meta_wheel(content, meta=expectation)


def test_ordinary_format_does_not_widen_paired_reader(meta_product):
    target = meta_product.target
    content = target.meta_wheel.path.read_bytes()
    assert integrity.check_meta_wheel(content, meta=target.meta).version == target.meta.version
    toolkit, expected = InertWheel("meerkat-toolkit", meta_version=target.meta.version).selected()
    with pytest.raises(integrity.WheelIntegrityError, match="not supported"):
        integrity.check_meta_toolkit_wheels(content, toolkit, meta=target.meta, toolkit=expected)
    bad_content, bad_expectation = meta_product.wheel.selected(record=b"")
    with pytest.raises(integrity.WheelIntegrityError, match="RECORD"):
        integrity.check_meta_wheel(bad_content, meta=bad_expectation)


def test_offline_meta_install_and_readback_without_toolkit_or_native_prefix(meta_product, tmp_path, monkeypatch):
    from functools import partial
    import subprocess
    import sys
    from launchkit import runtime_dependencies
    from launchkit.templates import install_candidate as adapter

    target = meta_product.target
    monkeypatch.setattr(runtime_dependencies, "platform_target", lambda: "x86_64-unknown-linux-gnu")
    root = tmp_path / "ordinary installation"
    root.mkdir(mode=0o700)
    put(root / "runtime-candidate.json", json_bytes(selection.candidate_selection(target)))
    put(root / "deployment.json", json_bytes({"mobkitVersion": target.meta.version,
        "runtimeCandidate": selection.selected_runtime_marker(target)}))
    # Keep venv and pip output private even on a developer host with a shared
    # group umask. Leave the pytest process's own umask unchanged.
    monkeypatch.setattr(subprocess, "run", partial(subprocess.run, umask=0o077))
    subprocess.run([sys.executable, "-I", "-m", "venv", str(root / ".venv")], check=True)
    python, site, _ = adapter._sdk_location(root)
    current = selection.selected_runtime_artifacts(target)
    adapter.verify_selected_application_dependencies(b"fixture-dependency==1.0.0\n", current)
    with pytest.raises(ValueError):
        adapter.verify_selected_application_dependencies(b"meerkat-toolkit==0.9.10\n", current)
    facts, = adapter.install_meta_wheel(target.meta_wheel.path, meta=target.meta,
        deployment_root=root, site_packages=site, sdk_python=python,
        require_current=lambda: selection.selected_runtime_artifacts(target, verified_artifacts=current),
        dependency_requirements=target.dependency_requirements, dependency_wheels=target.dependency_wheels)
    assert facts.sha256 == target.meta.sha256
    assert (site / "fixture_dependency/__init__.py").is_file()
    assert not list(site.glob("meerkat_toolkit*"))
    assert not (root / ".bin").exists()

    def verify():
        return runtime_dependencies.verify_runtime(root, target.meta.version, runtime_target=target,
            sdk_python=python, site_packages=site)

    proof = verify()
    assert proof["source"] == "meta-product" and set(proof["sdk"]) == {"meta"}
    assert proof["binaries"] == {"rpc_gateway": {"binary_sha256": target.gateway.sha256}}
    assert verify() == proof
    (site / "meerkat_meta/builder.py").write_bytes(b"modified")
    with pytest.raises(candidates.CandidateArtifactError, match="payload"):
        verify()


@pytest.mark.parametrize("distribution", ["meerkat-connect", "Meerkat.Connect", "meerkat_connect"])
def test_connect_dependency_refused_before_ordinary_selection_or_install(meta_product, tmp_path, distribution):
    from launchkit.templates import install_candidate as adapter
    from test_selected_dependency_install import inert_wheel

    wheel = inert_wheel("meerkat-connect", "1.0.0")
    dependency = put(meta_product.root / wheel.filename, wheel.content)
    requirements = put(meta_product.root / "with-connect.txt",
        f"{distribution}==1.0.0 --hash=sha256:{dependency.sha256}\n".encode())
    target = replace(meta_product.target, dependency_requirements=requirements, dependency_wheels=(dependency,))
    # The exact same pin and wheel still pass an ordinary legacy batch check.
    assert adapter._read_selected_dependency_wheels(requirements, (dependency,))[0][0] == "meerkat-connect"
    with pytest.raises(candidates.CandidateArtifactError, match="cannot include meerkat-connect"):
        selection.selected_runtime_artifacts(target)

    root = tmp_path / "installation"
    site = root / ".venv/site-packages"
    for path in (root, root / ".venv", site):
        path.mkdir(mode=0o700)
    with pytest.raises(candidates.CandidateArtifactError, match="cannot include meerkat-connect"):
        adapter.install_meta_wheel(target.meta_wheel.path, meta=target.meta, deployment_root=root,
            site_packages=site, sdk_python=root / ".venv/bin/python", require_current=lambda: True,
            dependency_requirements=requirements, dependency_wheels=(dependency,),
            execute_command=lambda *args, **kwargs: pytest.fail("pip ran before dependency validation"))
    assert not list(site.iterdir())


def test_selected_guide_version_has_an_ordinary_wheel_reader():
    version = guide_sdk.declared_core_version()
    assert version in integrity.SUPPORTED_ORDINARY_META_VERSIONS, (
        f"Review the Meta {version} wheel format before updating the Forge Guide"
    )


@pytest.mark.parametrize("version", ["0.9.27", "0.9.28", "0.9.29", "0.9.30", "0.9.31", "0.9.32", "0.9.33", "0.9.34", "0.9.35", "0.9.36", "0.9.37", "0.9.38", "0.9.39", "0.9.40", "0.9.41", "0.9.42", "0.9.43", "0.9.44"])
def test_standalone_release_wheels_keep_the_paired_reader_separate(version):
    content, expected = InertWheel("meerkat-meta", version=version).selected()
    assert integrity.check_meta_wheel(content, meta=expected).version == version
    toolkit, paired = InertWheel("meerkat-toolkit", meta_version=version).selected()
    with pytest.raises(integrity.WheelIntegrityError, match="not supported"):
        integrity.check_meta_toolkit_wheels(content, toolkit, meta=expected, toolkit=paired)
