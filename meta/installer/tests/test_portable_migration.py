"""Offline planning never replaces the historical owner or imports the installed host."""
import hashlib
import json
import os
from pathlib import Path

import pytest

from launchkit import deployment, portable_migration as migration
from launchkit.portable_team import export_team
from test_deployment_native_team import PRIVATE, installed, service
from test_helperless_application_source import application_build, authored_inventory
from test_local_application_registry import new_guide
from test_ordinary_application_registry import (  # noqa: F401 (fixtures)
    ordinary_registry, registry, product, no_product_execution, no_processes,
    ordinary_guide, build, accept_source_fixture, install_fixture,
)

EXAMPLE = Path(__file__).resolve().parents[1] / "examples/capability-requirements/blueprint.json"


def snapshot(*roots):
    return {p: (p.read_bytes(), p.stat().st_mtime_ns, p.stat().st_mode)
        for root in roots for p in root.rglob("*") if p.is_file()}


@pytest.fixture
async def native(service, tmp_path):
    design = json.loads(EXAMPLE.read_bytes())
    del design["requirements"]
    design["target"] = service.guide.state["blueprint"]["target"]
    service.guide.state["blueprint"] = design
    destination = tmp_path / "team"
    directory, record = await installed(service, destination)
    return directory / "receipt.json", destination, record["package_sha256"]


def test_assess_and_export_are_separate_from_destination_approval(native, tmp_path, capsys, monkeypatch):
    receipt, destination, digest = native
    before = snapshot(tmp_path)
    args = ["--receipt", str(receipt), "--destination", str(destination)]
    expected = export_team(json.loads((destination / "blueprint.json").read_bytes()))
    output = tmp_path / "review.json"
    original = migration._read

    def source_only(path, *args, **kwargs):
        assert path.name != ".env" and "data" not in path.parts
        return original(path, *args, **kwargs)
    monkeypatch.setattr(migration, "_read", source_only)
    assert migration.main(args) == 0
    raw = capsys.readouterr().out
    assert PRIVATE not in raw and str(tmp_path) not in raw and "researcher" not in raw
    report = json.loads(raw)
    assert report["route"] == "native_team" and report["installed_source"] == "matched"
    assert report["package_pin"] == "absent" and not report["exported"]
    assert report["candidate_sha256"] == hashlib.sha256(expected).hexdigest()
    assert snapshot(tmp_path) == before
    assert migration.main([*args, "--package-sha256", digest, "--export", str(output)]) == 0
    result = json.loads(capsys.readouterr().out)
    assert result == {**report, "exported": True, "package_pin": "match"}
    assert result["owner"] == "unchanged" and result["destination_approval"] == "required"
    assert result["pending_effects"] == "unknown"
    assert output.read_bytes() == expected and output.stat().st_mode & 0o777 == 0o600
    assert PRIVATE.encode() not in expected
    assert snapshot(receipt.parents[2], destination) == before


@pytest.mark.parametrize("pin", [None, "0" * 64, "PRIVATE"])
def test_export_requires_independent_archive_pin(native, tmp_path, pin):
    receipt, destination, _ = native
    output = tmp_path / "review.json"
    report = migration.assess(receipt, destination, package_sha256=pin, export=output)
    assert report["blockers"] == ["package_pin_mismatch" if pin else "package_pin_required"]
    assert not output.exists() and "PRIVATE" not in json.dumps(report)


@pytest.mark.parametrize("fault", ["archive", "source", "mode", "marker", "latest", "duplicate", "fifo", "link"])
def test_unverified_source_never_publishes(native, tmp_path, fault):
    receipt, destination, digest = native
    output = tmp_path / "review.json"
    archive = receipt.with_name("package.zip")
    app = destination / "app.py"
    if fault == "archive":
        archive.write_bytes(b"PRIVATE")
    elif fault == "source":
        app.write_bytes(b"PRIVATE")
    elif fault == "mode":
        app.chmod(0o600)
    elif fault == "marker":
        (destination / deployment.OWNER_FILE).write_bytes(b"{}")
    elif fault == "latest":
        (receipt.parent.parent / "latest.json").write_bytes(b'{"deployment_id":"stale"}')
    elif fault == "duplicate":
        receipt.write_bytes(b'{"target":"PRIVATE",' + receipt.read_bytes()[1:])
    elif fault == "fifo":
        archive.unlink()
        os.mkfifo(archive)
    else:
        archive.rename(tmp_path / "original")
        archive.symlink_to(tmp_path / "original")
    report = migration.assess(receipt, destination, package_sha256=digest, export=output)
    assert report["blockers"] == ["unverified_installation"]
    assert not output.exists() and "PRIVATE" not in json.dumps(report)


def test_output_never_clobbers_or_writes_inside_installation(native, tmp_path):
    receipt, destination, digest = native
    output = tmp_path / "earlier.json"
    output.write_bytes(b"reviewed")
    alias = tmp_path / "alias"
    alias.symlink_to(destination)
    for path in (output, destination / "new", receipt.with_name("new"), alias / "new"):
        result = migration.assess(receipt, destination, package_sha256=digest, export=path)
        assert result["blockers"] == ["publication_refused"]
    assert output.read_bytes() == b"reviewed"
    assert not list(tmp_path.rglob("new"))


def test_receipt_change_during_publication_never_exposes_candidate(native, tmp_path, monkeypatch):
    receipt, destination, digest = native
    output = tmp_path / "review.json"
    publish = deployment._publish_new_source

    def changed(*args, **kwargs):
        receipt.write_bytes(receipt.read_bytes() + b" ")
        publish(*args, **kwargs)

    monkeypatch.setattr(deployment, "_publish_new_source", changed)
    report = migration.assess(receipt, destination, package_sha256=digest, export=output)
    assert report["blockers"] and not output.exists() and not list(tmp_path.glob(".forge-source-*"))


async def test_ordinary_native_team_with_unsupported_tools_stays_with_current_owner(service, tmp_path):
    destination = tmp_path / "team"
    directory, record = await installed(service, destination)
    output = tmp_path / "review.json"
    result = migration.assess(directory / "receipt.json", destination,
        package_sha256=record["package_sha256"], export=output)
    assert result["installed_source"] == "matched" and result["portable_design"] == "unsupported"
    assert result["blockers"] == ["unsupported_portable_design"] and not output.exists()


@pytest.mark.parametrize("route", ["ordinary_application", "acquisition_application", "inventory_application"])
async def test_application_is_never_reduced_to_its_blueprint(ordinary_registry, monkeypatch, route):
    f = ordinary_registry
    if route == "ordinary_application":
        saved = ordinary_guide(f)
        design = json.loads(EXAMPLE.read_bytes())
        del design["requirements"]
        design["target"] = saved["proposal"]["target"]
        design["agent_classes"][0]["model"] = saved["proposal"]["agent_classes"][0]["model"]
        saved["proposal"] = design
        saved = f.store.save(saved, saved["version"])
        result = await build(f, saved)
    elif route == "inventory_application":
        saved, result = await application_build(f, empty_class=False)
        authored_inventory(f, result)
    else:
        saved = new_guide(f)
        result = await build(f, saved)
    await accept_source_fixture(f, result)
    directory, destination = await install_fixture(f, saved, result, monkeypatch)
    digest = deployment.read_receipt(directory)["package_sha256"]
    before = snapshot(directory, destination)
    output = f.root / "review.json"
    report = migration.assess(directory / "receipt.json", destination, package_sha256=digest, export=output)
    assert report["route"] == route and "application_requires_original_host" in report["blockers"]
    assert report["portable_design"] == ("supported" if route == "ordinary_application" else "unsupported")
    assert report["candidate_sha256"] is None and not output.exists()
    assert snapshot(directory, destination) == before


def test_interrupted_update_keeps_original_ownership(native, tmp_path):
    receipt, destination, digest = native
    deployment.update_receipt(receipt.parent, update={"status": "recovery-needed"})
    output = tmp_path / "team.json"
    before = snapshot(tmp_path)
    report = migration.assess(receipt, destination, package_sha256=digest, export=output)
    assert report["installed_source"] == "matched" and report["portable_design"] == "supported"
    assert report["blockers"] == ["review_installation_with_current_owner"]
    assert report["candidate_sha256"] is None and snapshot(tmp_path) == before


def test_racing_reviewer_wins_without_clobber(native, tmp_path, monkeypatch):
    receipt, destination, digest = native
    output = tmp_path / "review.json"
    rename = deployment._rename_new_source

    def reviewed(*args):
        output.write_bytes(b"earlier review")
        rename(*args)

    monkeypatch.setattr(deployment, "_rename_new_source", reviewed)
    report = migration.assess(receipt, destination, package_sha256=digest, export=output)
    assert report["blockers"] == ["publication_refused"]
    assert output.read_bytes() == b"earlier review"


@pytest.mark.parametrize("late_alias", [False, True])
@pytest.mark.parametrize("root", ["team", "deployments"])
def test_output_directory_alias_is_rejected_before_staging_and_rename(
        native, tmp_path, monkeypatch, root, late_alias):
    receipt, destination, digest = native
    protected = destination if root == "team" else receipt.parents[2]
    alias = tmp_path / "alias"
    output = alias / "nested" / "review.json"
    output.parent.mkdir(parents=True)
    # Simulate a case-insensitive ancestor lookup even on Linux.
    directory_id = migration._directory_id
    publish = deployment._publish_new_source
    staged = False

    def lookup(path):
        if path == alias and (staged or not late_alias):
            return directory_id(protected)
        return directory_id(path)

    def stage(*args, **kwargs):
        nonlocal staged
        staged = True
        publish(*args, **kwargs)

    monkeypatch.setattr(migration, "_directory_id", lookup)
    monkeypatch.setattr(deployment, "_publish_new_source", stage)
    report = migration.assess(receipt, destination, package_sha256=digest, export=output)
    assert staged == late_alias
    assert report["blockers"] == ["publication_refused"] and not list(output.parent.iterdir())


@pytest.mark.parametrize("version", [4.0, True])
def test_guide_version_requires_integer(native, tmp_path, version):
    receipt, destination, digest = native
    deployment.update_receipt(receipt.parent, guide_version=version)
    output = tmp_path / "review.json"
    result = migration.assess(receipt, destination, package_sha256=digest, export=output)
    assert result["blockers"] == ["unverified_installation"] and not output.exists()


@pytest.mark.parametrize("version", [2.0, True])
def test_deployment_schema_requires_integer(native, version):
    receipt, destination, _ = native
    files = deployment.package_files(receipt.with_name("package.zip").read_bytes())
    definition = json.loads(files["deployment.json"][0])
    definition["schemaVersion"] = version
    files["deployment.json"] = (json.dumps(definition).encode(), 0o644)
    spec = migration.Blueprint.model_validate_json((destination / "blueprint.json").read_bytes())
    with pytest.raises(ValueError):
        migration._route(deployment.read_receipt(receipt.parent), files, spec)


def test_running_receipt_allows_design_review_without_claiming_live_state(native, tmp_path):
    receipt, destination, digest = native
    deployment.update_receipt(receipt.parent, status="running", runtime_pid=987654)
    before = snapshot(tmp_path)
    report = migration.assess(receipt, destination, package_sha256=digest)
    assert report["candidate_sha256"] and report["blockers"] == []
    assert report["pending_effects"] == "unknown" and report["owner"] == "unchanged"
    assert snapshot(tmp_path) == before
