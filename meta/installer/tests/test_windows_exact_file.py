"""Windows byte pins at the Win32 API boundary, without executing any candidate."""
import hashlib
from pathlib import Path, PureWindowsPath
import struct
import sys
from types import SimpleNamespace
from unittest.mock import call

import pytest

from launchkit import meta_host_startup as startup, windows_private_storage as storage
from test_windows_private_storage import api as win_api

PROGRAM = PureWindowsPath(r"C:\home\gateway.EXE")
INPUT = PROGRAM.with_name("settings.json")


def pin(path, content):
    return startup.ExactFile(path, hashlib.sha256(content).hexdigest())


def image(*, offset=128, flags=0x22, magic=0x20B, sections=1, machine=0x8664):
    # Inert DOS, PE, COFF and optional header fields. No executable instructions.
    data = bytearray(offset + 24 + 240 + 40)
    data[:2] = b"MZ"
    struct.pack_into("<I", data, 60, offset)
    struct.pack_into("<4sHH12xHHH", data, offset, b"PE\0\0", machine, sections, 240, flags, magic)
    return bytes(data)


@pytest.fixture
def windows(monkeypatch, win_api):
    monkeypatch.setattr(startup, "sys", SimpleNamespace(platform="win32"))
    monkeypatch.setattr(startup, "Path", PureWindowsPath)

    def canonical(path):
        assert win_api.CreateFileW.call_args.args[0] == str(path)
        assert win_api.CloseHandle.call_count + len(path.parents) == win_api.CreateFileW.call_count
        return path

    monkeypatch.setattr(startup, "_path", canonical)
    monkeypatch.setattr(startup, "_read", lambda *a, **kw: pytest.fail("POSIX read"))
    monkeypatch.setattr(startup, "_verify", lambda *a, **kw: pytest.fail("POSIX verify"))
    return win_api


@pytest.mark.parametrize("method", ["read", "verify"])
@pytest.mark.parametrize("chunk,offset", [(7, 64), (64, 127), (65536, 65534)])
def test_exact_executable_handles_split_headers(windows, monkeypatch, method, chunk, offset):
    monkeypatch.setattr(storage, "_CHUNK", chunk)
    windows.data = image(offset=offset)
    result = getattr(pin(PROGRAM, windows.data), method)(executable=True)
    assert result == (windows.data if method == "read" else None)
    assert windows.CreateFileW.call_args_list == [
        call(str(PROGRAM.parent), 0x20081, 3, None, 3, 0x02200000, None),
        call(str(PROGRAM), 0x80000000, 1, None, 3, 0x00200000, None),
    ]
    assert windows.GetSecurityInfo.call_count == 2
    assert windows.CloseHandle.call_args_list == [call(20), call(10)]
    windows.SetSecurityInfo.assert_not_called()


def test_verify_streams_above_read_limit_but_retains_all_bounds(windows, monkeypatch):
    windows.data = image() + b"X" * (storage._CHUNK * 2)
    program = pin(PROGRAM, windows.data)
    monkeypatch.setattr(startup, "MAX_INPUT_BYTES", 8)
    monkeypatch.setattr(startup, "MAX_BINARY_BYTES", len(windows.data) - 1)
    monkeypatch.setattr(startup, "MAX_EXECUTABLE_BYTES", len(windows.data))
    with pytest.raises(startup.CustodyError):
        program.read(executable=True)
    with pytest.raises(startup.CustodyError):
        program.verify()
    with pytest.raises(startup.CustodyError):
        program.read()
    windows.ReadFile.assert_not_called()
    monkeypatch.setattr(storage, "read_private", lambda *a, **kw: pytest.fail("materialized read"))
    assert program.verify(executable=True) is None
    assert windows.ReadFile.call_count == 4
    monkeypatch.setattr(startup, "MAX_EXECUTABLE_BYTES", len(windows.data) - 1)
    with pytest.raises(startup.CustodyError):
        program.verify(executable=True)
    assert windows.ReadFile.call_count == 4


@pytest.mark.parametrize("method", ["read", "verify"])
@pytest.mark.parametrize("content", [
    b"", b"MZ", b"script", image()[0:85], image()[:-1], image(flags=0x2002), image(flags=0),
    image(magic=0), image(machine=0), image(sections=0), image(sections=97),
    image().replace(b"PE\0\0", b"bad!"), image()[:60] + b"\xff" * 4 + image()[64:],
])
def test_exact_executable_needs_a_pe_image_even_when_bytes_match(windows, method, content):
    windows.data = content
    with pytest.raises(startup.CustodyError):
        getattr(pin(PROGRAM, content), method)(executable=True)


@pytest.mark.parametrize("path", [
    INPUT, PROGRAM.with_suffix(".cmd"), PROGRAM.with_name("test:alternate.exe"),
    PureWindowsPath("relative.exe"), PureWindowsPath(r"\\server\share\program.exe"),
])
def test_reject_program_aliases_before_open(windows, path):
    with pytest.raises(startup.CustodyError):
        pin(path, image()).verify(executable=True)
    windows.CreateFileW.assert_not_called()


@pytest.mark.parametrize("method", ["read", "verify"])
def test_non_executable_requires_nonempty_exact_bytes_and_valid_pin(windows, method):
    with pytest.raises(startup.CustodyError, match="SHA-256"):
        getattr(startup.ExactFile(INPUT, "A" * 64), method)()
    windows.CreateFileW.assert_not_called()
    windows.data = b""
    with pytest.raises(startup.CustodyError):
        getattr(pin(INPUT, b""), method)()
    windows.data = b"data"
    with pytest.raises(startup.CustodyError, match="selected bytes"):
        getattr(pin(INPUT, b"edit"), method)()
    windows.offset = 0
    result = getattr(pin(INPUT, windows.data), method)()
    assert result == (windows.data if method == "read" else None)


@pytest.mark.parametrize("defect", ["owner", "control", "links", "flags", "parent_flags", "changed"])
def test_unsafe_or_changed_handle_cannot_return_bytes(windows, defect):
    windows.data = image()
    if defect == "changed":
        read = windows.ReadFile.side_effect

        def change(*args):
            windows.control = 4
            return read(*args)

        windows.ReadFile.side_effect = change
    else:
        setattr(windows, defect, {"owner": "S-1-5-18", "control": 4, "links": 2,
                                  "flags": 0x400, "parent_flags": 0x410}[defect])
    with pytest.raises(startup.CustodyError):
        pin(PROGRAM, windows.data).read(executable=True)
    if defect != "changed":
        windows.ReadFile.assert_not_called()
    windows.SetSecurityInfo.assert_not_called()


@pytest.mark.skipif(sys.platform != "win32", reason="Native Windows filesystem")
def test_real_windows_program_bytes_in_private_file(tmp_path):
    with storage.hold_private_directory(tmp_path / "private", create=True) as root:
        path = root / "program.exe"
        content = Path(sys.executable).read_bytes()
        storage.create_private(path, content)
        selected = pin(path, content)
        assert selected.verify(executable=True) is None
        assert selected.read(executable=True) == content
        (root / "other.exe").hardlink_to(path)
        with pytest.raises(startup.CustodyError):
            selected.verify(executable=True)


def test_pinned_program_keeps_the_verified_file_and_all_directories_open(windows):
    path = PROGRAM.parent / "bin" / PROGRAM.name
    windows.data = image()
    windows.CreateFileW.side_effect = [10, 11, 20]
    with pin(path, windows.data).pinned_executable() as selected:
        assert selected == path
        assert windows.CreateFileW.call_args_list == [
            # FILE_LIST_DIRECTORY makes the no-delete share mask effective.
            call(str(path.parent.parent), 0x20081, 3, None, 3, 0x02200000, None),
            call(str(path.parent), 0x20081, 3, None, 3, 0x02200000, None),
            call(str(path), 0x80000000, 1, None, 3, 0x00200000, None),
        ]
        assert windows.offset == len(windows.data)
        assert [item.args[0] for item in windows.GetSecurityInfo.call_args_list] == [20, 20]
        windows.CloseHandle.assert_not_called()
    assert windows.CloseHandle.call_args_list == [call(20), call(11), call(10)]
    assert windows.CreateFileW.call_count == 3


@pytest.mark.parametrize("defect", ["digest", "not-pe", "size", "acl", "failed-launch"])
def test_pinned_program_releases_on_entry_and_launch_failures(windows, monkeypatch, defect):
    windows.data = b"script" if defect == "not-pe" else image()
    if defect == "size":
        monkeypatch.setattr(startup, "MAX_EXECUTABLE_BYTES", len(windows.data) - 1)
    if defect == "acl":
        windows.control = 4
    program = pin(PROGRAM, b"changed" if defect == "digest" else windows.data)
    launch_error = ValueError("caller failed")
    with pytest.raises(ValueError) as raised:
        with program.pinned_executable():
            assert defect == "failed-launch"
            windows.CloseHandle.assert_not_called()
            raise launch_error
    if defect == "failed-launch":
        assert raised.value is launch_error
    else:
        assert isinstance(raised.value, startup.CustodyError)
    assert windows.CloseHandle.call_args_list == [call(20), call(10)]


def test_pinned_program_rejects_bad_digest_before_open(windows):
    with pytest.raises(startup.CustodyError, match="SHA-256"):
        with startup.ExactFile(PROGRAM, "not a digest").pinned_executable():
            pytest.fail("invalid program reached caller")
    windows.CreateFileW.assert_not_called()


def test_unix_pin_uses_existing_executable_verification(monkeypatch):
    monkeypatch.setattr(startup, "sys", SimpleNamespace(platform="linux"))
    calls = []
    monkeypatch.setattr(startup.ExactFile, "verify", lambda self, **kw: calls.append((self, kw)))
    program = pin(Path("/gateway"), b"test")
    with program.pinned_executable() as selected:
        assert selected == program.path
        assert calls == [(program, {"executable": True})]


@pytest.mark.skipif(sys.platform != "win32", reason="Native Windows filesystem")
def test_native_windows_pin_blocks_writes_replacement_and_ancestor_renames(tmp_path):
    # Leave all creation contexts before checking what the program pin alone holds.
    root = tmp_path / "parent"
    folder = root / "bin"
    path = folder / "gateway.exe"
    replacement = folder / "next.exe"
    with storage.hold_private_directory(folder, create=True):
        storage.create_private(path, image())
        storage.create_private(replacement, image(offset=256))
    with pin(path, image()).pinned_executable() as selected:
        assert selected.read_bytes() == image()
        with pytest.raises(PermissionError):
            selected.write_bytes(b"changed")
        with pytest.raises(PermissionError):
            replacement.replace(path)
        with pytest.raises(PermissionError):
            folder.rename(root / "moved")
        with pytest.raises(PermissionError):
            root.rename(tmp_path / "moved")
    replacement.replace(path)
    path.write_bytes(b"changed")
    folder.rename(root / "moved")
    root.rename(tmp_path / "moved")
