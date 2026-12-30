"""Exercise the import boundary in a clean interpreter and real lock lifetimes."""
import errno
import os
from pathlib import Path
import subprocess
import sys
from types import SimpleNamespace

import pytest

from launchkit.templates import storage_setup


def test_imports_without_posix_modules():
    script = """
import sys
for name in ('fcntl', 'pwd', 'grp', 'resource', 'termios'):
    sys.modules[name] = None
from launchkit import source_colony, local_team, colony_browser_session
from launchkit import implementation, implementation_selection, acceptance
sys.argv = ['meta-forge', '--help']
source_colony.main()
"""
    result = subprocess.run([sys.executable, "-B", "-c", script],
                            cwd=Path(__file__).resolve().parents[1], capture_output=True, text=True)
    assert result.returncode == 0, result.stderr
    assert "--prepare-only" in result.stdout


def test_lock_contends_then_releases_without_changing_file(tmp_path):
    path = tmp_path / "receipt.lock"
    with path.open("w+b") as first, path.open("r+b") as second:
        storage_setup.lock_file(first.fileno())
        with pytest.raises(BlockingIOError):
            storage_setup.lock_file(second.fileno(), wait=False)
        first.close()
        storage_setup.lock_file(second.fileno(), wait=False)
    assert path.read_bytes() == b""


@pytest.mark.parametrize("wait", [True, False])
def test_windows_acquisition_uses_same_byte_and_propagates_errors(tmp_path, monkeypatch, wait):
    calls = []

    def acquire(fd, mode, count):
        calls.append((mode, count, os.lseek(fd, 0, os.SEEK_CUR)))
        raise OSError(errno.EACCES, "Unavailable")

    monkeypatch.setitem(sys.modules, "msvcrt", SimpleNamespace(locking=acquire, LK_LOCK=1, LK_NBLCK=2))
    with (tmp_path / "lock").open("w+b") as stream:
        stream.seek(8)
        with pytest.raises(OSError) as error:
            storage_setup._windows_lock(stream.fileno(), wait=wait)
        assert error.value.errno == (errno.EACCES if wait else errno.EAGAIN)
        assert calls == [(1 if wait else 2, 1, 0)]


async def test_unsupported_browser_stops_before_loading_server(tmp_path, monkeypatch):
    from launchkit import colony_browser_session as browser, local_team
    monkeypatch.setattr(browser, "os", SimpleNamespace(name="nt"))
    monkeypatch.setitem(sys.modules, "launchkit.server", None)
    with pytest.raises(ValueError, match="supported Linux or macOS"):
        browser.reopen_colony_browser(tmp_path)
    with pytest.raises(ValueError, match="supported Linux or macOS"):
        await local_team.serve(tmp_path, None, None, browser_mode=True)
    assert not list(tmp_path.iterdir())


def test_recovery_refuses_without_directory_ownership_checks(tmp_path, monkeypatch):
    from launchkit import implementation_selection as selection
    from launchkit.projects import DraftConflict
    monkeypatch.setattr(selection, "os", SimpleNamespace(name="nt"))
    guide = "cef7c507-4ba5-41b8-b173-97a72138952c"
    with pytest.raises(DraftConflict, match="ownership"):
        selection.candidates(tmp_path, guide)
    with pytest.raises(DraftConflict, match="ownership"):
        selection.publish(tmp_path, guide, guide, "token", lambda: pytest.fail("unexpected publish"))
    assert not list(tmp_path.iterdir())


def test_windows_lock_dispatch_and_non_contention_errors(tmp_path, monkeypatch):
    calls = []

    def acquire(fd, mode, count):
        calls.append((mode, count))
        if len(calls) > 1:
            raise OSError(errno.EBADF, "Bad descriptor")

    monkeypatch.setitem(sys.modules, "msvcrt", SimpleNamespace(locking=acquire, LK_LOCK=1, LK_NBLCK=2))
    with (tmp_path / "lock").open("w+b") as stream:
        monkeypatch.setattr(storage_setup, "os", SimpleNamespace(
            name="nt", fstat=os.fstat, lseek=os.lseek, SEEK_SET=os.SEEK_SET))
        storage_setup.lock_file(stream.fileno())
        with pytest.raises(OSError) as error:
            storage_setup.lock_file(stream.fileno(), wait=False)
        assert error.value.errno == errno.EBADF
    assert calls == [(1, 1), (2, 1)]
