"""Durable setup interviews; native MobKit still owns agent execution state."""
from __future__ import annotations

from contextlib import closing, contextmanager, ExitStack
import json
import os
from pathlib import Path
import sqlite3
import stat
from threading import Lock
from uuid import UUID, uuid4

from .projects import DraftConflict

if os.name == "nt":
    from . import windows_private_storage as _windows
else:
    _windows = None

MAX_STATE_BYTES = 1_000_000
_DATABASE_INIT = Lock()


class GuideStore:
    def __init__(self, root: Path):
        self.root = Path(root)

    @staticmethod
    def identity(value: str):
        try:
            if not isinstance(value, str) or str(UUID(value)) != value:
                raise ValueError
        except (ValueError, AttributeError):
            raise ValueError("Invalid guided setup ID.") from None
        return value

    def _store_present(self):
        # Listing an unused home must not create a database. Distinguish a
        # missing file from a broken link or unreadable original.
        try:
            info = self.root.lstat()
            if not stat.S_ISDIR(info.st_mode) or getattr(info, "st_reparse_tag", 0):
                raise DraftConflict("Reopen the original Forge setup directory.")
            info = (self.root / "guided-setups.sqlite3").lstat()
        except FileNotFoundError:
            return False
        except OSError:
            raise DraftConflict("The original Forge setup directory is unavailable.") from None
        if not stat.S_ISREG(info.st_mode) or info.st_nlink != 1 or getattr(info, "st_reparse_tag", 0):
            raise DraftConflict("The original Forge setup database is unavailable.")
        return True

    @staticmethod
    def _require_private_storage():
        if not all(hasattr(os, name) for name in ("fchmod", "getuid", "O_NOFOLLOW")):
            raise DraftConflict("This host cannot verify private storage for saved setups. Reopen on the original host.")

    @contextmanager
    def _database_path(self, *, create):
        path = (self.root / "guided-setups.sqlite3").absolute()
        if _windows is None:
            # Closing an unrelated descriptor drops this process's POSIX
            # SQLite locks. Only open a brand new file and close it before
            # another thread can hand that file to SQLite.
            with _DATABASE_INIT:
                present = self._store_present()
                if not present and not create:
                    raise FileNotFoundError(path)
                self._require_private_storage()
                if create:
                    self.root.mkdir(mode=0o700, parents=True, exist_ok=True)
                    os.chmod(self.root, 0o700)
                    if not present:
                        try:
                            fd = os.open(path, os.O_RDWR | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
                        except FileExistsError:
                            pass  # An independent process created it. Validate below.
                        else:
                            try:
                                os.fchmod(fd, 0o600)
                            finally:
                                os.close(fd)
                info = path.lstat()
                if (not stat.S_ISREG(info.st_mode) or info.st_nlink != 1
                        or info.st_uid != os.getuid() or info.st_mode & 0o077):
                    raise DraftConflict("The original Forge setup database is unavailable.")
            yield path
            return

        with ExitStack() as held:
            held.enter_context(_windows.hold_private_directory(path.parent, create=create))
            # SQLite creates and removes journals under the private directory.
            # Validate survivors without keeping deletion-blocking handles.
            sidecar = False
            for suffix in ("-journal", "-wal", "-shm"):
                try:
                    _windows.validate_sqlite_sidecar(path.with_name(path.name + suffix))
                    sidecar = True
                except FileNotFoundError:
                    continue
            try:
                held.enter_context(_windows.hold_private_database(path, create=create and not sidecar))
            except FileNotFoundError:
                if sidecar:
                    raise ValueError("The original Guide database is missing beside its journal.") from None
                raise
            yield path

    @contextmanager
    def _existing_database(self):
        """Read an existing store without creating its directory, database or schema."""
        # SQLite may need to roll back an interrupted write before a read.
        # mode=rw permits recovery but cannot create a missing database.
        with self._database_path(create=False) as path, closing(
            sqlite3.connect(path.as_uri() + "?mode=rw", uri=True)
        ) as db:
            db.row_factory = sqlite3.Row
            yield db

    @contextmanager
    def _database(self):
        # Only the private opener above may create the file.
        with self._database_path(create=True) as path, closing(
            sqlite3.connect(path.as_uri() + "?mode=rw", uri=True, timeout=10)
        ) as db:
            db.row_factory = sqlite3.Row
            db.execute("CREATE TABLE IF NOT EXISTS guided_setups (id TEXT PRIMARY KEY, version INTEGER NOT NULL, body TEXT NOT NULL)")
            db.commit()
            with db:
                yield db

    @staticmethod
    def _encode(state: dict):
        encoded = json.dumps(state, ensure_ascii=False, sort_keys=True, separators=(",", ":"), allow_nan=False)
        if len(encoded.encode("utf-8")) > MAX_STATE_BYTES:
            raise ValueError("This setup conversation is too large to save. Start a new setup with a shorter summary.")
        return encoded

    def create(self, state: dict, *, request_id: str | None = None):
        if request_id is not None:
            try:
                self.identity(request_id)
            except ValueError:
                raise ValueError("Invalid setup creation request ID.") from None
        saved = {**state, "id": str(uuid4()), "version": 1}
        encoded = self._encode(saved)
        with self._database() as db:
            if request_id is not None:
                # Claim and create together. Concurrent retries must never leave
                # a second interview behind or reset an existing conversation.
                db.execute("BEGIN IMMEDIATE")
                db.execute("CREATE TABLE IF NOT EXISTS guide_creation_requests (request_id TEXT PRIMARY KEY, guide_id TEXT NOT NULL UNIQUE)")
                receipt = db.execute("SELECT guide_id FROM guide_creation_requests WHERE request_id=?", (request_id,)).fetchone()
                if receipt:
                    row = db.execute("SELECT body FROM guided_setups WHERE id=?", (receipt["guide_id"],)).fetchone()
                    if row is None:
                        raise ValueError("The saved setup creation could not be recovered. No new setup was created.")
                    return json.loads(row["body"])
            db.execute("INSERT INTO guided_setups (id,version,body) VALUES (?,?,?)", (saved["id"], 1, encoded))
            if request_id is not None:
                db.execute("INSERT INTO guide_creation_requests (request_id,guide_id) VALUES (?,?)", (request_id, saved["id"]))
        return json.loads(encoded)

    def created_request(self, request_id: str):
        try:
            request_id = self.identity(request_id)
        except ValueError:
            raise ValueError("Invalid setup creation request ID.") from None
        with ExitStack() as held:
            try:
                db = held.enter_context(self._existing_database())
            except FileNotFoundError:
                return None
            # A readback must not claim a request or create a correlation table
            # for an older store that has never received a correlated start.
            table = db.execute("SELECT name FROM sqlite_master WHERE type='table' AND name='guide_creation_requests'").fetchone()
            if table is None:
                return None
            receipt = db.execute("SELECT guide_id FROM guide_creation_requests WHERE request_id=?", (request_id,)).fetchone()
            if receipt is None:
                return None
            row = db.execute("SELECT body FROM guided_setups WHERE id=?", (receipt["guide_id"],)).fetchone()
            if row is None:
                raise ValueError("The saved setup creation could not be recovered. No new setup was created.")
        return json.loads(row["body"])

    def get(self, identity: str):
        identity = self.identity(identity)
        with self._database() as db:
            row = db.execute("SELECT body FROM guided_setups WHERE id=?", (identity,)).fetchone()
        return json.loads(row["body"]) if row else None

    @staticmethod
    def _admission_state(db, identity: str):
        """Read the saved Guide and latest operation under the caller's writer reservation."""
        row = db.execute("SELECT body FROM guided_setups WHERE id=?", (identity,)).fetchone()
        if row is None:
            raise DraftConflict("This setup changed. Reload before building the application.")
        state = json.loads(row[0])
        state.pop("operation", None)
        table = db.execute("SELECT 1 FROM sqlite_master WHERE type='table' AND name='guide_operations'").fetchone()
        if table is not None:
            operation = db.execute("SELECT body FROM guide_operations WHERE guide_id=?", (identity,)).fetchone()
            if operation is not None:
                state["operation"] = json.loads(operation[0])
        return state

    @contextmanager
    def build_admission(self, identity: str):
        """Hold the saved guide and operation unchanged through publication.

        This final synchronous read never creates or migrates a store. Take
        the writer reservation without waiting on the event loop, including
        in WAL mode where a read transaction would not exclude new commits.
        The caller must not await or start external work inside this context.
        """
        identity = self.identity(identity)
        with ExitStack() as held:
            try:
                path = held.enter_context(self._database_path(create=False))
                db = held.enter_context(closing(sqlite3.connect(
                    path.as_uri() + "?mode=rw", uri=True, timeout=0, isolation_level=None)))
                db.execute("BEGIN IMMEDIATE")
                state = self._admission_state(db, identity)
            except (OSError, sqlite3.Error, ValueError, TypeError, AttributeError):
                raise DraftConflict("The saved setup is unavailable or being updated. Reload before building the application.") from None
            try:
                yield state
            finally:
                db.rollback()

    def list(self, *, include_all=False):
        with ExitStack() as held:
            try:
                db = held.enter_context(self._existing_database())
            except FileNotFoundError:
                return []
            if db.execute("SELECT 1 FROM sqlite_master WHERE type='table' AND name='guided_setups'").fetchone() is None:
                return []
            rows = db.execute("SELECT body FROM guided_setups ORDER BY rowid DESC"
                              + ("" if include_all else " LIMIT 100")).fetchall()
        result = []
        for row in rows:
            state = json.loads(row["body"])
            plan = state.get("proposal") or state.get("blueprint") or {}
            messages = state.get("messages", [])
            result.append({"id": state["id"], "name": plan.get("project", {}).get("name") or "New agent system",
                           "stage": state["stage"], "status": state["status"],
                           "updated_at": messages[-1].get("created_at", "") if messages else ""})
        return sorted(result, key=lambda item: item["updated_at"], reverse=True)

    def operation(self, identity):
        identity = self.identity(identity)
        with self._database() as db:
            db.execute("CREATE TABLE IF NOT EXISTS guide_operations (guide_id TEXT PRIMARY KEY, body TEXT NOT NULL)")
            row = db.execute("SELECT body FROM guide_operations WHERE guide_id=?", (identity,)).fetchone()
        return json.loads(row["body"]) if row else None

    def save_operation(self, identity, operation):
        identity = self.identity(identity)
        with self._database() as db:
            db.execute("CREATE TABLE IF NOT EXISTS guide_operations (guide_id TEXT PRIMARY KEY, body TEXT NOT NULL)")
            db.execute("INSERT INTO guide_operations (guide_id,body) VALUES (?,?) ON CONFLICT(guide_id) DO UPDATE SET body=excluded.body",
                       (identity, self._encode(operation)))

    def save_interaction(self, identity, binding):
        """Index a native admission receipt without copying runtime events."""
        identity = self.identity(identity)
        with self._database() as db:
            db.execute("CREATE TABLE IF NOT EXISTS guide_interactions (guide_id TEXT NOT NULL, interaction_id TEXT PRIMARY KEY, body TEXT NOT NULL)")
            db.execute("INSERT INTO guide_interactions (guide_id,interaction_id,body) VALUES (?,?,?) "
                       "ON CONFLICT(interaction_id) DO NOTHING",
                       (identity, binding["interaction_id"], self._encode(binding)))

    def interactions(self, identity):
        identity = self.identity(identity)
        with self._database() as db:
            db.execute("CREATE TABLE IF NOT EXISTS guide_interactions (guide_id TEXT NOT NULL, interaction_id TEXT PRIMARY KEY, body TEXT NOT NULL)")
            rows = db.execute("SELECT body FROM guide_interactions WHERE guide_id=? ORDER BY rowid", (identity,)).fetchall()
        return [json.loads(row["body"]) for row in rows]

    def save(self, state: dict, expected_version: int, *, command=None):
        identity = self.identity(state.get("id"))
        if type(expected_version) is not int or expected_version < 1:
            raise ValueError("Use the current guided setup version when saving.")
        if state.get("version") != expected_version:
            raise DraftConflict("This setup changed. Reload before continuing.")
        saved = {**state, "version": expected_version + 1}
        encoded = self._encode(saved)
        with self._database() as db:
            db.execute("BEGIN IMMEDIATE")
            table = db.execute("SELECT 1 FROM sqlite_master WHERE type='table' AND name='guide_commands'").fetchone()
            if table:
                pending = db.execute("SELECT command_id FROM guide_commands WHERE guide_id=? AND closed=0", (identity,)).fetchone()
                if pending and (command is None or command.command_id != pending["command_id"]):
                    raise DraftConflict("Recover the previous guide command before changing this setup.")
            result = db.execute("UPDATE guided_setups SET version=?,body=? WHERE id=? AND version=?", (saved["version"], encoded, identity, expected_version))
            if result.rowcount != 1:
                raise DraftConflict("This setup changed in another tab. Reload before continuing.")
            if command is not None:
                if command.store is not self:
                    raise DraftConflict("The guide command belongs to another workspace.")
                command.apply_in(db, saved)
        return json.loads(encoded)
