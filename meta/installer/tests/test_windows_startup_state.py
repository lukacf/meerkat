"""Private Windows home creation before any Forge service can create its own files."""

from contextlib import contextmanager
import os
import sys

import pytest

from launchkit import startup_state, windows_private_storage


@pytest.fixture
def isolated(monkeypatch):
    monkeypatch.setattr(startup_state, "_selected", None)
    monkeypatch.delenv("META_FORGE_HOME", raising=False)
    monkeypatch.delenv("MOBKIT_LAUNCH_HOME", raising=False)


@pytest.fixture
def holds(isolated, monkeypatch):
    calls = []

    @contextmanager
    def hold(root, *, create):
        calls.append((root, create))
        if root.is_symlink() or (root / "unsafe").exists():
            raise ValueError("untrusted")
        if create:
            root.mkdir(parents=True, exist_ok=True)
        root.stat()
        yield root

    monkeypatch.setattr(windows_private_storage, "hold_private_directory", hold)
    monkeypatch.setattr(startup_state, "_windows", windows_private_storage)
    return calls


def test_only_ordinary_app_preparation_creates_private_home(holds, tmp_path, monkeypatch):
    default = tmp_path / ".studio"
    previous = tmp_path / "previous"
    current = tmp_path / "current"
    assert startup_state.saved_state_root(default) == default
    assert not default.exists() and not holds
    monkeypatch.setenv("MOBKIT_LAUNCH_HOME", str(previous))
    assert startup_state.saved_state_root(default, prepare=True) == previous
    monkeypatch.setenv("META_FORGE_HOME", str(current))
    assert startup_state.saved_state_root(default, prepare=True) == current
    assert holds == [(previous, True), (current, True)]
    assert not default.exists() and previous.is_dir() and current.is_dir()
    (current / "unsafe").touch()
    with pytest.raises(ValueError, match="untrusted"):
        startup_state.saved_state_root(default, prepare=True)
    assert (current / "unsafe").exists() and not default.exists()


def test_selected_root_is_checked_without_recreation_or_fallback(holds, tmp_path, monkeypatch):
    monkeypatch.delitem(sys.modules, "launchkit.server", raising=False)
    original = tmp_path / "original"
    original.mkdir()
    default = tmp_path / ".studio"
    startup_state.configure_saved_state_root(original)
    assert startup_state.saved_state_root(default, prepare=True) == original
    monkeypatch.setenv("META_FORGE_HOME", str(default))
    with pytest.raises(ValueError, match="environment"):
        startup_state.saved_state_root(default, prepare=True)
    monkeypatch.delenv("META_FORGE_HOME")
    original.rename(tmp_path / "retained")
    with pytest.raises(FileNotFoundError):
        startup_state.saved_state_root(default, prepare=True)
    assert not original.exists()
    original.mkdir()
    with pytest.raises(ValueError, match="changed"):
        startup_state.saved_state_root(default, prepare=True)
    assert not default.exists() and holds == [(original, False)] * 4


@pytest.mark.skipif(os.name == "nt", reason="simulates Windows at the Unix server boundary")
def test_server_requests_private_default_without_following_aliases(holds, tmp_path, monkeypatch):
    with monkeypatch.context() as importing:
        importing.setattr(startup_state, "_windows", None)
        from launchkit import server

    monkeypatch.setattr(server, "APP_ROOT", tmp_path)
    default = tmp_path / ".studio"
    assert server.setup_home() == default
    alias = tmp_path / "alias"
    alias.symlink_to(default, target_is_directory=True)
    monkeypatch.setenv("META_FORGE_HOME", str(alias))
    with pytest.raises(ValueError, match="untrusted"):
        server.setup_home()
    assert holds[-2:] == [(default, True), (alias, True)]


@pytest.mark.skipif(os.name != "nt", reason="requires Windows ACLs")
def test_native_new_studio_root_accepts_provider_settings(isolated, tmp_path):
    from launchkit.provider_settings import ProviderSettings

    root = startup_state.saved_state_root(tmp_path / ".studio", prepare=True)
    ProviderSettings(root, environ={}).save("openai", "fictional-provider")
    restored = ProviderSettings(root, environ={})
    assert restored.restore()["load_error"] is None
    assert restored.environ == {"OPENAI_API_KEY": "fictional-provider"}
