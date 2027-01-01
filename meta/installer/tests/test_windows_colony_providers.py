"""Windows destination settings with fictional keys and isolated environments."""
from contextlib import contextmanager
import hashlib
import json
import os

import pytest

from launchkit import provider_settings
from launchkit.colony_providers import ColonyProviders, list_saved, remove_saved
from launchkit.local_team import SelectedTeam


def team(version=1):
    definition = f'[profiles.writer]\nprovider = "openai"\n# revision {version}\n'
    content = json.dumps({"definition_toml": definition}).encode()
    return SelectedTeam("guide", version, "briefing", hashlib.sha256(content).hexdigest(), content)


class PortableStorage:
    """Exercise the same caller on non-Windows hosts, including nested directory holds."""

    def __init__(self):
        self.held = []
        self.locks = set()

    @contextmanager
    def hold_private_directory(self, path, *, create=False):
        if create:
            path.mkdir(parents=True, exist_ok=True)
        path.stat()
        self.held.append(path)
        try:
            yield path
        finally:
            assert self.held.pop() == path

    @contextmanager
    def _pinned_file(self, path, *, create, exclusive):
        assert exclusive and path.parent in self.held
        if path in self.locks:
            raise BlockingIOError
        if create:
            path.touch(exist_ok=True)
        else:
            path.stat()
        self.locks.add(path)
        try:
            yield path
        finally:
            self.locks.remove(path)

    def _identity(self, handle, *, directory, private):
        assert handle in self.locks and not directory and private
        if handle.stat().st_nlink != 1:
            raise ValueError

    def read_private(self, path, *, limit):
        assert path.parent in self.held
        info = path.stat()
        assert info.st_size <= limit
        return path.read_bytes(), (info.st_dev, info.st_ino, info.st_size, info.st_mtime_ns)

    def create_private(self, path, content):
        assert path.parent in self.held and path.suffix == ".pending"
        assert path.parent / "provider.lock" in self.locks
        with path.open("xb") as stream:
            stream.write(content)


@pytest.fixture
def windows(monkeypatch):
    # Run every case against actual exclusive handles and protected ACLs on Windows.
    if os.name != "nt":
        monkeypatch.setattr(provider_settings, "_windows", PortableStorage())
    return provider_settings._windows


def test_windows_save_restart_and_reviewed_removal(tmp_path, windows):
    root = tmp_path / "private"
    owner = ColonyProviders(root, team(), {})
    assert list_saved(root) == [] and not root.exists()
    status = owner.change("openai", api_key="fictional-first")
    stale, = list_saved(root)
    assert "fictional" not in json.dumps([status, stale])
    owner.change("openai", api_key="fictional-next")
    with pytest.raises(ValueError):
        remove_saved(root, **stale)
    restarted = ColonyProviders(root, team(), {})
    assert restarted.selection()[1] == {"OPENAI_API_KEY": "fictional-next"}
    current, = list_saved(root)
    assert current["revision"] != stale["revision"]
    remove_saved(root, **current)
    assert restarted.selection()[1] == {} and list_saved(root) == []


def test_windows_one_lock_for_save_and_both_removals(tmp_path, windows):
    root = tmp_path / "private"
    owner = ColonyProviders(root, team(), {})
    owner.change("openai", api_key="fictional-first")
    row, = list_saved(root)
    directory, = root.glob("colony-*-openai")
    lock = directory / "provider.lock"
    with windows.hold_private_directory(directory), windows._pinned_file(lock, create=False, exclusive=True):
        with pytest.raises(BlockingIOError):
            owner.change("openai", api_key="fictional-next")
        with pytest.raises(BlockingIOError):
            owner.change("openai", remove=True)
        with pytest.raises(BlockingIOError):
            remove_saved(root, **row)
        assert list_saved(root) == [row]
        ColonyProviders(root, team(2), {}).change("openai", api_key="fictional-other")
    owner.change("openai", remove=True)
    assert lock.exists() and owner.selection()[1] == {}
    assert ColonyProviders(root, team(2), {}).selection()[1] == {"OPENAI_API_KEY": "fictional-other"}


def test_windows_rejects_linked_lock_and_unverified_listing_root(tmp_path, windows, monkeypatch):
    root = tmp_path / "private"
    owner = ColonyProviders(root, team(), {})
    owner.change("openai", api_key="fictional-first")
    row, = list_saved(root)
    directory, = root.glob("colony-*-openai")
    os.link(directory / "provider.lock", root / "other-lock")
    with pytest.raises(ValueError):
        owner.change("openai", api_key="fictional-next")
    with pytest.raises(ValueError):
        remove_saved(root, **row)
    assert owner.selection()[1] == {"OPENAI_API_KEY": "fictional-first"}
    hold = windows.hold_private_directory

    def deny_root(path, **kwargs):
        if path == root:
            raise PermissionError
        return hold(path, **kwargs)

    monkeypatch.setattr(windows, "hold_private_directory", deny_root)
    with pytest.raises(PermissionError):
        list_saved(root)


def test_windows_cannot_change_inherited_or_unrequested_provider(tmp_path, windows):
    root = tmp_path / "private"
    owner = ColonyProviders(root, team(), {"RKAT_OPENAI_API_KEY": "fictional-external"})
    with pytest.raises(ValueError):
        owner.change("openai", api_key="fictional-next")
    with pytest.raises(ValueError):
        owner.change("openai", remove=True)
    with pytest.raises(ValueError):
        owner.change("anthropic", api_key="fictional-unrequested")
    assert not root.exists()


def test_windows_publication_failure_preserves_review_and_releases_lock(tmp_path, windows, monkeypatch):
    root = tmp_path / "private"
    owner = ColonyProviders(root, team(), {})
    owner.change("openai", api_key="fictional-first")
    row, = list_saved(root)
    directory, = root.glob("colony-*-openai")

    def fail_replace(pending, target):
        assert pending.parent == directory and pending.exists()
        assert target == directory / "provider-settings.json"
        with pytest.raises(BlockingIOError):
            remove_saved(root, **row)
        raise OSError("publication failed")

    with monkeypatch.context() as patch:
        patch.setattr(os, "replace", fail_replace)
        with pytest.raises(provider_settings.ProviderSettingsUnavailable):
            owner.change("openai", api_key="fictional-next")
    assert list_saved(root) == [row] and not list(directory.glob("*.pending"))
    assert owner.selection()[1] == {"OPENAI_API_KEY": "fictional-first"}
    owner.change("openai", api_key="fictional-next")
    assert owner.selection()[1] == {"OPENAI_API_KEY": "fictional-next"}
