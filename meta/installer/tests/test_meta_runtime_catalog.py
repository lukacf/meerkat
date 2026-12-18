"""Exercise the source host's offline catalog reader with inert approved inputs."""
from dataclasses import replace

import pytest

from launchkit import application_host_launch, meta_runtime_selection as host
from launchkit.runtime_selection import candidate_selection, parse_candidate_selection
from test_application_host_launch import supplier
from test_meta_runtime_selection import meta_product
from test_meta_toolkit_runtime_selection import json_bytes, put
from test_sdk_wheel_integrity import digest


def _pin(root, file):
    return file.path.relative_to(root).as_posix(), file.sha256


@pytest.fixture
def approved(meta_product):
    root, target = meta_product.root, meta_product.target
    return dict(target=target.target, version=target.meta.version, gateway=_pin(root, target.gateway),
        model_catalog=_pin(root, target.model_catalog), meta_wheel=_pin(root, target.meta_wheel),
        dependency_requirements=_pin(root, target.dependency_requirements),
        dependency_wheels=[_pin(root, row) for row in target.dependency_wheels])


def test_approved_catalog_supplies_the_existing_factory(meta_product, approved, supplier):
    from launchkit import runtime_selection
    supplier.modules["launchkit.runtime_selection"] = runtime_selection
    supplier.modules["trusted_operator.selection"].make_host = lambda: host.select_meta_runtime(
        meta_product.root, **approved)
    selected = []
    supplier.modules["launchkit.server"].select_local_application_runtime = (
        lambda target, **options: selected.append(target))
    assert application_host_launch.create_app() is supplier.app
    target, = selected
    expected = meta_product.target.meta
    assert target == replace(meta_product.target, meta=replace(expected,
        source_payload=tuple(sorted(expected.source_payload)), metadata=tuple(sorted(expected.metadata))))
    assert parse_candidate_selection(candidate_selection(target)) == target
    assert not list(meta_product.root.rglob("*toolkit*"))


@pytest.mark.parametrize("name", ["model_catalog", "meta_wheel", "gateway",
    "dependency_requirements", "dependency_wheels"])
def test_each_artifact_needs_its_own_independent_pin(meta_product, approved, name):
    if name == "dependency_wheels":
        approved[name] = [(approved[name][0][0], "0" * 64)]
    else:
        approved[name] = (approved[name][0], "0" * 64)
    with pytest.raises(host.CandidateArtifactError):
        host.select_meta_runtime(meta_product.root, **approved)


def test_unapproved_wheel_is_never_opened_as_zip(meta_product, approved, monkeypatch):
    def refuse(*args, **kwargs):
        pytest.fail("An unverified wheel reached ZIP processing.")
    monkeypatch.setattr(host.zipfile, "ZipFile", refuse)
    meta_product.target.meta_wheel.path.write_bytes(b"changed")
    with pytest.raises(host.CandidateArtifactError):
        host.select_meta_runtime(meta_product.root, **approved)


@pytest.mark.parametrize("change", ["extra", "unsafe", "duplicate", "record", "bounded"])
def test_an_approved_digest_does_not_bypass_wheel_integrity(meta_product, approved, change, monkeypatch):
    wheel = meta_product.wheel
    if change == "extra":
        wheel.payload["meerkat_toolkit/__init__.py"] = b"unexpected"
    if change == "unsafe":
        wheel.payload["meerkat_meta/../other.py"] = b"unexpected"
    if change == "bounded":
        monkeypatch.setattr(host, "MAX_WHEEL_FILES", 1)
    options = {"record": b"bad"} if change == "record" else (
        {"duplicate": "meerkat_meta/runtime.py"} if change == "duplicate" else {})
    raw, _ = wheel.selected(**options)
    meta_product.target.meta_wheel.path.write_bytes(raw)
    approved["meta_wheel"] = (approved["meta_wheel"][0], digest(raw))
    with pytest.raises(host.CandidateArtifactError):
        host.select_meta_runtime(meta_product.root, **approved)


@pytest.mark.parametrize("name", ["../rpc_gateway", "/other", "./rpc_gateway", "link", "a//b"])
def test_catalog_cannot_redirect_approved_bytes(meta_product, approved, name):
    (meta_product.root / "link").symlink_to(meta_product.gateway.path)
    approved["gateway"] = (name, approved["gateway"][1])
    with pytest.raises(host.CandidateArtifactError):
        host.select_meta_runtime(meta_product.root, **approved)


def test_model_catalog_must_contain_real_model_profiles(meta_product, approved):
    catalog = put(meta_product.target.model_catalog.path,
        json_bytes({"models": [{"provider": "openai", "id": "fixture"}], "provider_defaults": []}))
    approved["model_catalog"] = _pin(meta_product.root, catalog)
    with pytest.raises(host.CandidateArtifactError):
        host.select_meta_runtime(meta_product.root, **approved)


def test_selected_version_is_independent_of_wheel_bytes(meta_product, approved):
    approved["version"] = "0.9.25"
    with pytest.raises(host.CandidateArtifactError, match="version"):
        host.select_meta_runtime(meta_product.root, **approved)
