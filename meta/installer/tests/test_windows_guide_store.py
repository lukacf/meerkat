"""Real SQLite transactions under simulated Windows leases, plus native ACL coverage."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
import os
import sqlite3
import threading
from uuid import uuid4

import pytest

from launchkit import guide_store, windows_private_storage
from launchkit.guide_store import GuideStore
from launchkit.projects import DraftConflict


_DB = "guided-setups.sqlite3"


@pytest.fixture
def windows(monkeypatch):
    active = threading.local()
    refused = set()

    def validate(path):
        if path in refused:
            raise ValueError("unsafe Windows entry")

    @contextmanager
    def hold_directory(path, *, create):
        validate(path)
        if create:
            path.mkdir(exist_ok=True)
        path.stat()
        previous = getattr(active, "root", None)
        active.root = path
        try:
            yield path
        finally:
            active.root = previous

    @contextmanager
    def hold_database(path, *, create):
        assert path.parent == active.root and path.name == _DB
        validate(path)
        if create:
            path.touch(exist_ok=True)
        path.stat()
        previous = getattr(active, "database", None)
        active.database = path
        try:
            yield path
        finally:
            active.database = previous

    def sidecar(path):
        assert path.parent == active.root
        validate(path)
        path.stat()

    class CheckedConnection(sqlite3.Connection):
        def close(self):
            assert active.root and active.database
            super().close()

    original = sqlite3.connect

    def connect(database, **kwargs):
        assert database in (active.database.as_uri() + "?mode=rw", active.database.as_uri() + "?mode=ro")
        assert kwargs["uri"] and active.root
        return original(database, factory=CheckedConnection, **kwargs)

    monkeypatch.setattr(guide_store, "_windows", windows_private_storage)
    monkeypatch.setattr(windows_private_storage, "hold_private_directory", hold_directory)
    monkeypatch.setattr(windows_private_storage, "hold_private_database", hold_database)
    monkeypatch.setattr(windows_private_storage, "validate_sqlite_sidecar", sidecar)
    monkeypatch.setattr(sqlite3, "connect", connect)
    return refused


def _exercise_concurrent_store(root, journal):
    request = str(uuid4())
    store = GuideStore(root)

    def create(_):
        return GuideStore(root).create({"summary": "original"}, request_id=request)

    with ThreadPoolExecutor(max_workers=2) as pool:
        first, second = pool.map(create, range(2))
    assert first == second == store.created_request(request)
    with store._database() as writer:
        assert writer.execute(f"PRAGMA journal_mode={journal}").fetchone()[0] == journal
        writer.execute("BEGIN IMMEDIATE")
        writer.execute("UPDATE guided_setups SET body='uncommitted'")
        assert store.created_request(request) == first
        with pytest.raises(DraftConflict), store.build_admission(first["id"]):
            pytest.fail("busy writer admitted")
        writer.rollback()
    changed = store.save({**first, "summary": "updated"}, 1)
    with GuideStore(root).build_admission(first["id"]) as current:
        assert current == changed


@pytest.mark.parametrize("journal", ["delete", "wal"])
def test_private_concurrent_create_readback_and_admission(tmp_path, windows, journal):
    _exercise_concurrent_store(tmp_path / "profile", journal)


def test_missing_store_not_created_by_readback_or_build(tmp_path, windows):
    store = GuideStore(tmp_path / "absent")
    request = str(uuid4())
    assert store.created_request(request) is None
    with pytest.raises(DraftConflict), store.build_admission(request):
        pytest.fail("missing store admitted")
    assert not store.root.exists()


@pytest.mark.parametrize("entry", [".", _DB, _DB + "-journal", _DB + "-wal", _DB + "-shm"])
def test_unsafe_reopen_rejected_before_sqlite_or_changes(tmp_path, windows, monkeypatch, entry):
    store = GuideStore(tmp_path)
    request = str(uuid4())
    original = store.create({}, request_id=request)
    before = (tmp_path / _DB).read_bytes()
    windows.add(tmp_path / entry)
    monkeypatch.setattr(sqlite3, "connect", lambda *a, **kw: pytest.fail("unsafe SQLite open"))
    with pytest.raises(ValueError, match="unsafe"):
        store.save(original, 1)
    with pytest.raises(ValueError, match="unsafe"):
        store.created_request(request)
    with pytest.raises(DraftConflict), store.build_admission(original["id"]):
        pytest.fail("unsafe store admitted")
    assert (tmp_path / _DB).read_bytes() == before


def test_orphan_journal_cannot_justify_a_new_database(tmp_path, windows):
    journal = tmp_path / (_DB + "-journal")
    journal.write_bytes(b"surviving journal")
    with pytest.raises(ValueError, match="missing"):
        GuideStore(tmp_path).create({})
    assert not (tmp_path / _DB).exists()
    assert journal.read_bytes() == b"surviving journal"


@pytest.mark.skipif(os.name != "nt", reason="requires Windows ACLs")
@pytest.mark.parametrize("journal", ["delete", "wal"])
def test_native_private_database_and_inherited_file_refusal(tmp_path, journal):
    _exercise_concurrent_store(tmp_path / "profile", journal)
    with windows_private_storage.hold_private_directory(tmp_path / "other", create=True) as root:
        inherited = root / _DB
        inherited.write_bytes(b"preserve existing file")
        with pytest.raises(ValueError):
            GuideStore(root).create({})
        assert inherited.read_bytes() == b"preserve existing file"


def test_listing_unused_home_does_not_create_storage(tmp_path, windows):
    home = tmp_path / "new"
    assert GuideStore(home).list() == []
    assert not home.exists()
    home.mkdir()
    assert GuideStore(home).list() == []
    assert not list(home.iterdir())
