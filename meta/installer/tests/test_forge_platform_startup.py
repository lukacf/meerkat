"""Check Forge's installed import path independently of POSIX-only services."""
from pathlib import Path
import subprocess
import sys

import pytest


def test_server_and_packaged_workers_import_without_unix_modules(tmp_path):
    script = """
import os, sys
from pathlib import Path
os.environ['META_FORGE_HOME'] = sys.argv[1]
for name in ('fcntl', 'pwd', 'grp', 'resource', 'termios'):
    sys.modules[name] = None
for name in ('O_DIRECTORY', 'O_NOFOLLOW', 'O_NONBLOCK', 'getuid', 'geteuid', 'fchmod'):
    if hasattr(os, name):
        delattr(os, name)
from launchkit import local_team, source_colony, colony_browser_session, colony_providers
from launchkit import server
from launchkit import rehearsal_worker, implementation_worker, deployment_worker
assert server.STUDIO_ROOT == Path(sys.argv[1])
assert 'launchkit.remote_destination' not in sys.modules
import asyncio, httpx
async def exercise():
    async with server.app.router.lifespan_context(server.app):
        async with httpx.AsyncClient(transport=httpx.ASGITransport(app=server.app),
                                     base_url="http://127.0.0.1:8787") as client:
            guide = await client.get("/api/guide/new")
            assert guide.status_code == 200 and "input_surface" in guide.json()
            saved = await client.get("/api/guide/list")
            assert saved.status_code == 200 and saved.json() == {"setups": []}
            original = server.STUDIO_ROOT / "guided-setups.sqlite3"
            assert not original.exists()
            original.write_bytes(b"existing")
            unavailable = await client.get("/api/guide/list")
            assert unavailable.status_code == 409
            assert original.read_bytes() == b"existing"
asyncio.run(exercise())
"""
    result = subprocess.run([sys.executable, "-B", "-c", script, str(tmp_path)],
                            cwd=Path(__file__).resolve().parents[1], capture_output=True, text=True)
    assert result.returncode == 0 and "Traceback" not in result.stderr, result.stderr


def test_missing_directory_ownership_never_creates_or_replaces_state(tmp_path, monkeypatch):
    from launchkit import remote_deployment as remote, gcp_provisioning as cloud, installed_feedback
    from launchkit.provider_settings import ProviderSettings, ProviderSettingsUnavailable
    from launchkit.projects import DraftConflict
    from launchkit.ssh_transport import _default_known_hosts, SshTransportError
    import os

    monkeypatch.delattr(os, "getuid", raising=False)
    saved = tmp_path / "journal.lock"
    saved.write_bytes(b"original")
    with pytest.raises(DraftConflict), remote.receipt_lock(tmp_path):
        pytest.fail("Unexpected receipt admission")
    with pytest.raises(DraftConflict):
        remote._staging_lock(tmp_path / "stage")
    with pytest.raises(DraftConflict):
        cloud._folder(tmp_path / "cloud")
    with pytest.raises(DraftConflict), installed_feedback._success_lock(tmp_path / "feedback"):
        pytest.fail("Unexpected feedback admission")
    with pytest.raises(SshTransportError):
        _default_known_hosts()
    with pytest.raises(ProviderSettingsUnavailable), ProviderSettings(tmp_path / "provider",
            environ={})._directory(create=True):
        pytest.fail("Unexpected provider write")
    assert list(tmp_path.iterdir()) == [saved]
    assert saved.read_bytes() == b"original"


def test_reopen_saved_setup_after_temporarily_unavailable_host(tmp_path, monkeypatch):
    import os
    from launchkit.guide_store import GuideStore
    from launchkit.guide_models import starter_state
    from launchkit.projects import DraftConflict

    store = GuideStore(tmp_path)
    created = store.create(starter_state({}))
    path = tmp_path / "guided-setups.sqlite3"
    before = path.read_bytes()
    with monkeypatch.context() as patch:
        patch.delattr(os, "fchmod")
        with pytest.raises(DraftConflict):
            store.list()
        with pytest.raises(DraftConflict):
            store.create(starter_state({}))
        with pytest.raises(DraftConflict), store.build_admission(created["id"]):
            pytest.fail("Unexpected publication")
    assert path.read_bytes() == before
    assert GuideStore(tmp_path).get(created["id"]) == created


def test_broken_store_link_is_not_an_empty_home(tmp_path):
    from launchkit.guide_store import GuideStore
    from launchkit.projects import DraftConflict

    original = tmp_path / "missing"
    (tmp_path / "guided-setups.sqlite3").symlink_to(original)
    with pytest.raises(DraftConflict):
        GuideStore(tmp_path).list()
    assert not original.exists()
