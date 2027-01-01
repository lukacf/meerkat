"""Private Windows files for local service controls and provider settings.

Use the same account and protected ACL policy as launcher pages. Keep every
directory handle open without delete sharing while using a child path.
"""
from __future__ import annotations

from collections.abc import Callable, Iterator
from contextlib import contextmanager, ExitStack, nullcontext
import ctypes as c
from ctypes.wintypes import DWORD, FILETIME, HANDLE
import ntpath
import os
from pathlib import Path

from . import windows_launcher_storage as win


class _FileInformation(c.Structure):
    # BY_HANDLE_FILE_INFORMATION
    _fields_ = [("attributes", DWORD), ("created", FILETIME), ("accessed", FILETIME),
                ("modified", FILETIME), ("volume", DWORD), ("size_high", DWORD),
                ("size_low", DWORD), ("links", DWORD), ("index_high", DWORD), ("index_low", DWORD)]


_Identity = tuple[int, int, int, int]
_CHUNK = 64 * 1024


@contextmanager
def _parents(path: Path, *, create=False):
    win._require_local_drive(path)
    # Refuse aliases, device names and alternate streams before any Win32 open.
    parents = path.parents[:-1]  # Exclude the drive root.
    for item in (path, *parents):
        reserved = ntpath.isreserved(item) if hasattr(ntpath, "isreserved") else item.is_reserved()
        if not item.name or reserved or item.name.endswith((" ", ".")) or ":" in item.name or "\x00" in item.name:
            raise ValueError("Expected an ordinary Windows path.")
    with ExitStack() as held:
        handle = None
        for item in reversed(parents):
            try:
                handle = held.enter_context(win._open_directory(item))
            except FileNotFoundError:
                if not create:
                    raise
                win._make_private_directory(item, exclusive=True)
                handle = held.enter_context(win._open_directory(item, created=True))
                win._verify_security(handle, directory=True)
        yield handle


@contextmanager
def hold_private_directory(path: Path, *, create=False, exclusive=False):
    """Yield a verified private local directory at the exact requested path."""
    if exclusive and not create:
        raise ValueError("Exclusive directory creation requires create=True.")
    with _parents(path, create=create):
        if create:
            win._make_private_directory(path, exclusive=exclusive)
        with win._open_directory(path, created=create) as handle:
            win._verify_security(handle, directory=True)
            yield path


def _identity(handle: int, *, directory: bool, private: bool, sqlite_sidecar=False) -> _Identity:
    api = win._api()
    if api.GetFileType(handle) != 1:  # FILE_TYPE_DISK
        raise ValueError("Expected a Windows disk object.")
    info = _FileInformation()
    win._check(api.GetFileInformationByHandle(handle, c.byref(info)))
    if (info.attributes & 0x400 or bool(info.attributes & 0x10) != directory
            or not directory and info.links != 1):
        raise ValueError("Expected an ordinary directory or single-link file without redirection.")
    win._verify_security(handle, directory=directory if private else None, sqlite_sidecar=sqlite_sidecar)
    return (info.volume, info.index_high << 32 | info.index_low, info.size_high << 32 | info.size_low,
            info.modified.dwHighDateTime << 32 | info.modified.dwLowDateTime)


@contextmanager
def _open_file(path: Path, *, read: bool):
    # Permit active SQLite writers on metadata checks only. Private reads
    # require GENERIC_READ and exclude writers and renames until close.
    api = win._api()
    handle = api.CreateFileW(str(path), 0x80000000 if read else 0x20080, 1 if read else 3,
                             None, 3, 0x00200000, None)  # OPEN_EXISTING, OPEN_REPARSE_POINT
    if handle == HANDLE(-1).value:
        error = c.get_last_error()
        if error in (2, 3):
            raise FileNotFoundError(str(path))
        raise win._error(error)
    try:
        yield handle
    finally:
        api.CloseHandle(handle)


def validate_owned(path: Path, *, directory: bool) -> _Identity:
    """Verify owned native state with its existing ACL. The first two fields identify the object."""
    with _parents(path):
        with (win._open_directory(path) if directory else _open_file(path, read=False)) as handle:
            return _identity(handle, directory=directory, private=False)


def read_private(path: Path, *, limit: int) -> tuple[bytes, _Identity]:
    """Check owner and protected ACL on the same handle as the bounded read."""
    data = bytearray()
    with stream_private(path, limit=limit, consume=data.extend) as identity:
        return bytes(data), identity


@contextmanager
def stream_private(path: Path, *, limit: int, consume: Callable[[bytes], None]) -> Iterator[_Identity]:
    """Consume the file on entry, then hold its verified handle and ancestors.

    The observer must not publish results until the final handle check succeeds.
    The caller may use the verified name until context exit.
    """
    if type(limit) is not int or limit < 0:
        raise ValueError("A nonnegative file size limit is required.")
    with _parents(path), _open_file(path, read=True) as handle:
        identity = _identity(handle, directory=False, private=True)
        size = identity[2]
        if size > limit:
            raise ValueError("Private file exceeds the size limit.")
        total = 0
        buffer = c.create_string_buffer(min(_CHUNK, size + 1))
        count = DWORD()
        while True:
            request = min(len(buffer), size + 1 - total)
            win._check(win._api().ReadFile(handle, buffer, request, c.byref(count), None))
            if not count.value:
                break
            if count.value > request or total + count.value > size:
                raise ValueError("Private file grew during read.")
            consume(buffer.raw[:count.value])
            total += count.value
        if total != size or _identity(handle, directory=False, private=True) != identity:
            raise ValueError("Private file changed during read.")
        yield identity


def create_private(path: Path, content: bytes) -> None:
    """Exclusively create and flush a user-only file. The caller owns any subsequent rename."""
    if not isinstance(content, bytes):
        raise TypeError("Private file content must be bytes.")
    with _parents(path), win.private_attributes(directory=False, file=True) as attributes:
        api = win._api()
        # GENERIC_WRITE | DELETE | READ_CONTROL | FILE_READ_ATTRIBUTES,
        # no sharing, CREATE_NEW, FILE_FLAG_OPEN_REPARSE_POINT.
        handle = api.CreateFileW(str(path), 0x40030080, 0, attributes, 1, 0x00200000, None)
        if handle == HANDLE(-1).value:
            error = c.get_last_error()
            if error in (80, 183):
                raise FileExistsError(str(path))
            raise win._error(error)
        try:
            identity = _identity(handle, directory=False, private=True)
            offset, count = 0, DWORD()
            while offset < len(content):
                chunk = content[offset:offset + _CHUNK]
                win._check(api.WriteFile(handle, chunk, len(chunk), c.byref(count), None))
                if not 0 < count.value <= len(chunk):
                    raise OSError("Incomplete private file write.")
                offset += count.value
            win._check(api.FlushFileBuffers(handle))
            after = _identity(handle, directory=False, private=True)
            if after[:2] != identity[:2] or after[2] != len(content):
                raise OSError("Private file changed during creation.")
        except BaseException:
            # FileDispositionInfo marks only this newly created handle for
            # deletion. Never unlink a path that could now name another file.
            delete = c.c_ubyte(1)
            win._check(api.SetFileInformationByHandle(handle, 4, c.byref(delete), c.sizeof(delete)))
            raise
        finally:
            api.CloseHandle(handle)


@contextmanager
def _pinned_file(path: Path, *, create: bool, exclusive: bool):
    """Open without truncating. The caller pins and verifies the enclosing directory."""
    api = win._api()
    policy = win.private_attributes(directory=False, file=True) if create else nullcontext()
    with policy as attributes:
        # OPEN_ALWAYS or OPEN_EXISTING. A database permits SQLite's own reads
        # and writes. A launch.lock denies all concurrent data opens, including
        # those required to take a CRT byte-range lock. Neither shares delete.
        handle = api.CreateFileW(str(path), 0xC0000000 if exclusive else 0x80000000,
                                 0 if exclusive else 3, attributes, 4 if create else 3,
                                 0x00200000, None)
        if handle == HANDLE(-1).value:
            error = c.get_last_error()
            if not create and error in (2, 3):
                raise FileNotFoundError(str(path))
            if exclusive and error in (32, 33):  # Sharing or lock violation
                raise BlockingIOError("Project lock in use.")
            raise win._error(error)
    try:
        yield handle
    finally:
        win._check(api.CloseHandle(handle))


@contextmanager
def _sqlite_parent(path: Path):
    with _parents(path) as parent:
        if parent is None:
            raise ValueError("SQLite storage requires a private directory.")
        win._verify_security(parent, directory=True)
        yield parent


@contextmanager
def hold_private_database(path: Path, *, create=False):
    """Hold a private main database against replacement until SQLite closes it."""
    with _sqlite_parent(path) as parent, _pinned_file(path, create=create, exclusive=False) as handle:
        original = _identity(handle, directory=False, private=True)[:2]
        yield path
        win._verify_security(parent, directory=True)
        if _identity(handle, directory=False, private=True)[:2] != original:
            raise ValueError("The private database changed identity.")


def validate_sqlite_sidecar(path: Path) -> _Identity:
    """SQLite creates its own sidecars using the verified parent's inheritable user ACE."""
    if not path.name.endswith(("-journal", "-wal", "-shm")):
        raise ValueError("Expected a SQLite sidecar.")
    with _sqlite_parent(path), _open_file(path, read=False) as handle:
        return _identity(handle, directory=False, private=True, sqlite_sidecar=True)


_UNSAFE_PROJECT = "Unsafe project lock location. Preserve existing state and private project permissions."


def require_project_directory(root: Path) -> None:
    """Verify the existing project without creating .mobkit or opening a lock."""
    try:
        with hold_private_directory(Path(root).absolute()):
            pass
    except (OSError, ValueError):
        raise RuntimeError(_UNSAFE_PROJECT) from None


def _project_identities(root: int, state: int, lock: int):
    return (_identity(root, directory=True, private=True)[:2],
            _identity(state, directory=True, private=True)[:2],
            _identity(lock, directory=False, private=True)[:2])


class ProjectLockLease:
    """The original exclusive launch.lock handle and its pinned parent directories."""

    def __init__(self, root: Path, project: int, state: int, lock: int):
        self._root = root
        self._handles = project, state, lock
        self._identities = _project_identities(*self._handles)
        self._pid = os.getpid()
        self._closed = False

    @property
    def root(self) -> Path:
        return self._root

    def require_current(self) -> None:
        """Latch any failure. Never reacquire the lock or follow redirected paths."""
        error = "The project lock is no longer current. Preserve existing state and restart the app."
        if self._closed or self._pid != os.getpid():
            raise RuntimeError(error)
        try:
            if _project_identities(*self._handles) != self._identities:
                raise ValueError
            # Metadata-only queries do not acquire data access or a second
            # lease. Recheck the names independently of the held handles.
            state = self.root / ".mobkit"
            with (_parents(self.root), win._open_directory(self.root) as project,
                  win._open_directory(state) as directory,
                  _open_file(state / "launch.lock", read=False) as lock):
                if _project_identities(project, directory, lock) != self._identities:
                    raise ValueError
        except (OSError, ValueError):
            self._closed = True
            raise RuntimeError(error) from None


@contextmanager
def project_lock(root: Path):
    """Exclude Windows readers and writers on the same file used by the native launcher."""
    root = Path(root).absolute()
    state = root / ".mobkit"
    with ExitStack() as held:
        try:
            held.enter_context(_parents(root))
            project = held.enter_context(win._open_directory(root))
            win._verify_security(project, directory=True)
            win._make_private_directory(state)
            directory = held.enter_context(win._open_directory(state, created=True))
            win._verify_security(directory, directory=True)
            lock = held.enter_context(_pinned_file(state / "launch.lock", create=True, exclusive=True))
            lease = ProjectLockLease(root, project, directory, lock)
        except BlockingIOError:
            raise RuntimeError("This project is already running. Stop its other process first.") from None
        except (OSError, ValueError):
            raise RuntimeError(_UNSAFE_PROJECT) from None
        try:
            lease.require_current()
            yield lease
        finally:
            lease._closed = True
