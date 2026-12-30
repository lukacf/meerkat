"""Windows branches with real temporary files and an injected file policy."""
from contextlib import contextmanager
from types import SimpleNamespace
import json

import pytest

from launchkit import deployment as deploy
from launchkit import deployment_worker as worker
from launchkit import windows_private_storage as storage
from launchkit import windows_user_service as services
from launchkit.projects import DraftConflict
from launchkit.templates import storage_setup as setup


@pytest.fixture
def windows(monkeypatch):
    @contextmanager
    def hold(directory, *, create=False, exclusive=False):
        if create:
            directory.mkdir(parents=True, exist_ok=not exclusive)
        assert directory.is_dir()
        yield directory

    def read(path, *, limit):
        data = path.read_bytes()
        if len(data) > limit:
            raise ValueError
        return data, path.stat().st_ino

    def create(path, data):
        with path.open("xb") as opened:
            opened.write(data)

    monkeypatch.setattr(storage, "read_private", read)
    monkeypatch.setattr(storage, "hold_private_directory", hold)
    monkeypatch.setattr(storage, "create_private", create)
    monkeypatch.setattr(setup, "_windows", storage)
    monkeypatch.setattr(deploy, "sys", SimpleNamespace(platform="win32"))
    monkeypatch.setattr(worker, "_WINDOWS", True)
    return storage


def test_read_and_publish_receipt_preserves_foreign_pending(tmp_path, windows):
    path = tmp_path / "receipt.json"
    path.with_suffix(".pending").write_text("previous")
    setup.write_private(path, {"revision": 1})
    assert deploy.read_receipt(tmp_path) == {"revision": 1}
    setup.write_private(path, {"revision": 2})
    assert json.loads(path.read_bytes()) == {"revision": 2}
    assert path.with_suffix(".pending").read_text() == "previous"


def test_replacement_retains_newer_settings(tmp_path, windows, monkeypatch):
    assert deploy.private_configuration_snapshot(tmp_path) == ({}, None)
    deploy.write_private_settings(tmp_path, {"TEAM": "first"})
    assert worker.read_settings(tmp_path) == {"TEAM": "first"}
    expected = deploy.private_configuration_snapshot(tmp_path)[1]
    original = windows.create_private

    def race(path, data):
        original(path, data)
        (tmp_path / ".env").write_text('TEAM="other"\n')
    monkeypatch.setattr(windows, "create_private", race)
    with pytest.raises(DraftConflict):
        deploy.replace_private_configuration(tmp_path, {"TEAM": "second"}, expected)
    assert worker.read_settings(tmp_path) == {"TEAM": "other"}
    assert not list(tmp_path.glob("*.pending"))


def test_refuse_unsafe_prior_record(tmp_path, windows, monkeypatch):
    def unsafe(*args, **kwargs):
        raise ValueError("not private")
    monkeypatch.setattr(windows, "read_private", unsafe)
    with pytest.raises(DraftConflict):
        deploy.write_private_settings(tmp_path, {"TEAM": "first"})
    with pytest.raises(ValueError):
        setup.write_private(tmp_path / "receipt.json", {})
    assert not list(tmp_path.iterdir())


def test_snapshot_does_not_adopt_partial_installation(tmp_path, windows):
    files = {"launchkit/test.py": b"pass\n"}
    unit = tmp_path / "service-task.json"
    services.write_snapshot(tmp_path, files, unit, b"first")
    assert (tmp_path / "service-host/launchkit/test.py").read_bytes() == files["launchkit/test.py"]
    with pytest.raises(FileExistsError):
        services.write_snapshot(tmp_path, files, unit, b"second")
    assert unit.read_bytes() == b"first"


def test_destination_uses_native_ownership_for_existing_parent(tmp_path, windows, monkeypatch):
    checked = []
    monkeypatch.setattr(windows, "validate_owned", lambda path, *, directory: checked.append((path, directory)))
    destination = tmp_path / "team" / "new"
    assert deploy.owned_destination(str(destination)) == destination
    assert checked == [(tmp_path, True)]

    def refuse(*args, **kwargs):
        raise ValueError("Not owned")

    monkeypatch.setattr(windows, "validate_owned", refuse)
    with pytest.raises(ValueError, match="Not owned"):
        deploy.owned_destination(str(destination))
