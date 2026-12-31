"""Windows launch.lock interop and currentness, exercised without a native worker."""
from contextlib import nullcontext
import ctypes as c
from pathlib import PureWindowsPath
import sys
from types import SimpleNamespace
from unittest.mock import Mock

import pytest

from launchkit import windows_private_storage as storage

win = storage.win
ROOT = PureWindowsPath(r"C:\project")
STATE = ROOT / ".mobkit"
LOCK = STATE / "launch.lock"


@pytest.fixture
def api(monkeypatch):
    api = Mock()
    api.error = 32
    api.handles = {str(ROOT): 1, str(STATE): 2, str(LOCK): 3}
    api.flags = {1: 0x10, 2: 0x10, 3: 0}
    api.identities = {1: 41, 2: 42, 3: 43}
    api.links = 1
    api.insecure = None
    api.busy = False
    api.GetDriveTypeW.return_value = 3
    api.GetFileType.return_value = 1
    attributes = object()
    api.attributes = attributes
    monkeypatch.setattr(storage, "Path", lambda root: SimpleNamespace(absolute=lambda: root))
    monkeypatch.setattr(win, "_api", lambda: api)
    monkeypatch.setattr(c, "get_last_error", lambda: api.error, raising=False)
    monkeypatch.setattr(c, "WinError", lambda code: OSError(str(code)), raising=False)
    monkeypatch.setattr(win, "private_attributes", lambda **kwargs: nullcontext(attributes))

    def security(handle, *, directory, sqlite_sidecar=False):
        assert directory == (handle in (1, 2)) and not sqlite_sidecar
        if handle == api.insecure:
            raise ValueError

    def create(path, access, share, policy, disposition, flags, template):
        if path == str(LOCK) and disposition == 4:
            if api.busy:
                return win.HANDLE(-1).value
            api.busy = True
            return 3
        if path == str(LOCK):
            # Metadata queries must not request a second reader or writer.
            assert (access, share, disposition, policy) == (0x20080, 3, 3, None)
            return 4
        return api.handles[path]

    def info(handle, data):
        item = data._obj
        item.attributes = api.flags.get(handle, 0)
        item.links = api.links
        item.volume = 7
        item.index_low = api.identities.get(handle, 43)
        return True

    def tag(handle, kind, output, size):
        output._obj.FileAttributes = api.flags[handle]
        return True

    def close(handle):
        if handle == 3:
            api.busy = False
        return True

    monkeypatch.setattr(win, "_verify_security", security)
    api.CreateFileW.side_effect = create
    api.GetFileInformationByHandle.side_effect = info
    api.GetFileInformationByHandleEx.side_effect = tag
    api.CloseHandle.side_effect = close
    return api


def test_directory_check_never_creates_state(api):
    storage.require_project_directory(ROOT)
    api.CreateDirectoryW.assert_not_called()
    api.CreateFileW.assert_called_once_with(str(ROOT), 0x20081, 3, None, 3, 0x02200000, None)
    api.insecure = 1
    with pytest.raises(RuntimeError, match="Unsafe project lock"):
        storage.require_project_directory(ROOT)


def test_exclusive_nontruncating_handle_lives_until_context_exit(api):
    with storage.project_lock(ROOT) as lease:
        assert type(lease) is storage.ProjectLockLease and lease.root == ROOT
        lease.require_current()
        api.CreateDirectoryW.assert_called_once_with(str(STATE), api.attributes)
        writes = [entry.args for entry in api.CreateFileW.call_args_list if entry.args[4] == 4]
        assert writes == [(str(LOCK), 0xC0000000, 0, api.attributes, 4, 0x00200000, None)]
        with pytest.raises(RuntimeError, match="already running"):
            with storage.project_lock(ROOT):
                pytest.fail("second lock acquired")
        lease.require_current()
        assert api.busy
    assert not api.busy
    with pytest.raises(RuntimeError, match="no longer current"):
        lease.require_current()
    with storage.project_lock(ROOT) as replacement:
        replacement.require_current()


@pytest.mark.parametrize("insecure", [1, 2, 3])
def test_ownership_or_acl_changes_permanently_invalidate_lease(api, insecure):
    with storage.project_lock(ROOT) as lease:
        api.insecure = insecure
        with pytest.raises(RuntimeError, match="no longer current"):
            lease.require_current()
        api.insecure = None
        with pytest.raises(RuntimeError, match="no longer current"):
            lease.require_current()
        assert api.busy
    assert not api.busy
    api.SetSecurityInfo.assert_not_called()


@pytest.mark.parametrize("changed", [1, 2, 3, 4])
def test_held_or_named_identity_change_invalidates_lease(api, changed):
    with storage.project_lock(ROOT) as lease:
        api.identities[changed] = 100
        with pytest.raises(RuntimeError, match="no longer current"):
            lease.require_current()


@pytest.mark.parametrize("unsafe", [1, 2, 3])
def test_reparse_points_refused_at_each_boundary(api, unsafe):
    api.flags[unsafe] |= 0x400
    with pytest.raises(RuntimeError, match="Unsafe project lock"):
        with storage.project_lock(ROOT):
            pytest.fail("redirection accepted")
    if unsafe == 1:
        api.CreateDirectoryW.assert_not_called()
    assert not api.busy


def test_multiple_links_and_unexpected_open_errors_fail_closed(api):
    api.links = 2
    with pytest.raises(RuntimeError, match="Unsafe project lock"):
        with storage.project_lock(ROOT):
            pytest.fail("hard link accepted")
    assert not api.busy
    api.busy = True
    api.error = 5
    with pytest.raises(RuntimeError, match="Unsafe project lock"):
        with storage.project_lock(ROOT):
            pytest.fail("denied access accepted")


def test_caller_failure_leaves_lease_closed_and_propagates(api):
    with pytest.raises(ValueError, match="caller"):
        with storage.project_lock(ROOT) as lease:
            raise ValueError("caller")
    assert not api.busy
    with pytest.raises(RuntimeError, match="no longer current"):
        lease.require_current()


@pytest.mark.skipif(sys.platform != "win32", reason="Native Windows CRT locking")
def test_windows_project_lock_excludes_crt_and_is_excluded_by_it(tmp_path):
    import msvcrt

    with storage.hold_private_directory(tmp_path / "project", create=True) as root:
        path = root / ".mobkit" / "launch.lock"
        with storage.project_lock(root) as lease:
            lease.require_current()
            with pytest.raises(OSError):
                path.open("r+b").close()
        with path.open("r+b") as stream:
            msvcrt.locking(stream.fileno(), msvcrt.LK_NBLCK, 1)
            try:
                with pytest.raises(RuntimeError, match="already running"):
                    with storage.project_lock(root):
                        pytest.fail("concurrent lease acquired")
            finally:
                msvcrt.locking(stream.fileno(), msvcrt.LK_UNLCK, 1)
