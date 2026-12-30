"""Windows provider settings with fictional keys and isolated environment dictionaries."""

from contextlib import contextmanager
import json
import os

import pytest

from launchkit import provider_settings as settings
from launchkit import windows_private_storage
from launchkit.provider_settings import GuideProviderSettings, ProviderSettings, ProviderSettingsUnavailable
from test_provider_settings import native_spec


@pytest.fixture
def windows(monkeypatch):
    """Exercise the Windows branch while the storage module tests Win32 itself."""
    held = set()

    @contextmanager
    def hold(path, *, create):
        if create:
            path.mkdir(parents=True, exist_ok=True)
        path.stat()
        held.add(path)
        try:
            yield path
        finally:
            held.remove(path)

    def identity(path, *, directory):
        info = path.stat()
        assert path.is_dir() == directory
        return info.st_dev, info.st_ino, info.st_size, info.st_mtime_ns

    def read(path, *, limit):
        assert path.parent in held and path.name == settings._FILENAME
        assert limit == settings.MAX_SETTINGS_BYTES
        content = path.read_bytes()
        if len(content) > limit:
            raise ValueError
        return content, identity(path, directory=False)

    def create(path, content):
        assert path.parent in held and path.name.endswith(".pending")
        with path.open("xb") as stream:
            stream.write(content)

    monkeypatch.setattr(windows_private_storage, "hold_private_directory", hold)
    monkeypatch.setattr(windows_private_storage, "read_private", read)
    monkeypatch.setattr(windows_private_storage, "create_private", create)
    monkeypatch.setattr(windows_private_storage, "validate_owned", identity)
    monkeypatch.setattr(settings, "_windows", windows_private_storage)
    return windows_private_storage


def test_private_save_restart_and_guide_isolation(tmp_path, windows):
    root = tmp_path / "profile"
    saved = GuideProviderSettings(root, environ={})
    assert saved.restore()["load_error"] is None and not root.exists()
    saved.save("openai", "fictional-first")
    with saved._directory() as directory:
        keys, (content, revision) = ProviderSettings._read(directory)
        assert json.loads(content)["keys"] == keys == {"openai": "fictional-first"}
        assert revision == windows.validate_owned(root / settings._FILENAME, directory=False)
    saved.save("openai", "fictional-next", guide_model="gpt-private")
    restarted = GuideProviderSettings(root, environ={})
    public = restarted.restore()
    assert "fictional" not in json.dumps(public) and "gpt-private" not in json.dumps(public)
    assert restarted.environ == {"OPENAI_API_KEY": "fictional-next"}
    assert restarted.guide_model("openai") == "gpt-private"
    assert ProviderSettings(root, environ={}).restore()["load_error"]
    external = GuideProviderSettings(root, environ={"OPENAI_API_KEY": "fictional-external"})
    assert external.restore()["providers"][0]["source"] == "environment"
    assert external.guide_model("openai") is None


@pytest.mark.parametrize("failure", ["directory", "read", "changed", "replace"])
def test_storage_failure_does_not_apply_or_disclose_key(tmp_path, windows, monkeypatch, failure):
    owner = ProviderSettings(tmp_path, environ={})
    owner.save("openai", "fictional-old")
    path = tmp_path / settings._FILENAME
    before = path.read_bytes()

    def deny(*args, **kwargs):
        raise OSError("fictional-sensitive-error")

    if failure == "changed":
        original_read = windows.read_private

        def changed(path, *, limit):
            data, (volume, index, size, modified) = original_read(path, limit=limit)
            # Even the same bytes copied to a different file must stop replacement.
            if list(tmp_path.glob("*.pending")):
                index += 1
            return data, (volume, index, size, modified)

        windows.read_private = changed
    elif failure == "replace":
        monkeypatch.setattr(settings.os, "replace", deny)
    else:
        setattr(windows, "read_private" if failure == "read" else "hold_private_directory", deny)
        restored = ProviderSettings(tmp_path, environ={})
        public = restored.restore()
        assert public["load_error"] and not restored.environ and "fictional" not in json.dumps(public)
    with pytest.raises(ProviderSettingsUnavailable) as error:
        owner.save("openai", "fictional-next")
    assert "fictional" not in str(error.value)
    assert owner.environ == {"OPENAI_API_KEY": "fictional-old"}
    assert path.read_bytes() == before and not list(tmp_path.glob("*.pending"))


def test_native_setup_checks_ownership_sidecars_and_database_identity(tmp_path, windows):
    root = tmp_path / "runtime"
    assert settings.canonical_setup_settings(root) is None
    database = native_spec(root)
    validate = windows.validate_owned
    checked = []

    def check(path, *, directory):
        checked.append((path, directory))
        return validate(path, directory=directory)

    windows.validate_owned = check
    assert settings.canonical_setup_provider(root) == "anthropic"
    assert checked == [
        (root, True), (root / ".mobkit", True), (database.parent, True), (database, False),
        (database.with_name(database.name + "-wal"), False),
        (database.with_name(database.name + "-shm"), False), (database, False),
    ]
    reads = 0

    def replaced(path, *, directory):
        nonlocal reads
        identity = validate(path, directory=directory)
        if path == database:
            reads += 1
            if reads == 2:
                return (identity[0], identity[1] + 1, *identity[2:])
        return identity

    windows.validate_owned = replaced
    with pytest.raises(ProviderSettingsUnavailable):
        settings.canonical_setup_provider(root)


@pytest.mark.skipif(os.name != "nt", reason="requires Windows ACLs")
def test_native_private_replace_and_hardlink_refusal(tmp_path):
    owner = ProviderSettings(tmp_path / "profile", environ={})
    owner.save("openai", "fictional-first")
    owner.save("openai", "fictional-next")
    restored = ProviderSettings(owner.root, environ={})
    assert restored.restore()["load_error"] is None
    assert restored.environ == {"OPENAI_API_KEY": "fictional-next"}
    os.link(owner.root / settings._FILENAME, tmp_path / "other")
    assert restored.status()["load_error"]
    with pytest.raises(ProviderSettingsUnavailable):
        restored.save("openai", "fictional-replacement")
