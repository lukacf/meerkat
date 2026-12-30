"""Portable Win32 API boundary tests and local Windows filesystem checks."""
import ctypes as c
import os
from pathlib import PureWindowsPath
import sys
from unittest.mock import Mock, call

import pytest

from launchkit import windows_private_storage as storage

win = storage.win
FILE = PureWindowsPath(r"C:\home\settings")
SID = "S-1-5-21-101-102-103-1001"


@pytest.fixture
def api(monkeypatch):
    api = Mock()
    monkeypatch.setattr(win, "_api", lambda: api)
    monkeypatch.setattr(win, "user_sid", lambda: SID)
    monkeypatch.setattr(win, "_sid_text", lambda pointer: api.owner)
    monkeypatch.setattr(c, "get_last_error", lambda: api.error, raising=False)
    monkeypatch.setattr(c, "WinError", lambda code: OSError(f"Windows error {code}"), raising=False)
    api.GetDriveTypeW.return_value = 3
    api.GetFileType.return_value = 1
    api.error = 5
    api.owner = SID
    api.acl = win._Acl(AceCount=1)
    api.ace = win._AllowedAce(AceFlags=0, Mask=0x1F01FF)
    api.control = 0x1004
    api.data = b"data"
    api.offset = 0
    api.links = 1
    api.flags = 0
    api.parent_flags = 0x10
    api.file_handle = 20
    api.permissions = []

    def convert(sddl, revision, descriptor, size):
        api.permissions.append(sddl)
        descriptor._obj.value = 77
        return True

    def open_file(path, access, share, attributes, disposition, flags, template):
        if flags == 0x02200000:
            return 10
        return api.file_handle

    def directory_info(handle, kind, output, size):
        output._obj.FileAttributes = api.parent_flags
        return True

    def info(handle, output):
        item = output._obj
        item.attributes = api.parent_flags if handle == 10 else api.flags
        item.volume, item.index_high, item.index_low = 4, 1, 6
        item.modified.dwLowDateTime = 7
        item.links = api.links
        item.size_low = len(api.data)
        return True

    def security(handle, kind, requested, owner, group, acl, sacl, descriptor):
        owner._obj.value = 321
        descriptor._obj.value = 123
        if acl is not None:
            acl._obj.value = c.addressof(api.acl)
        return 0

    def control(descriptor, flags, revision):
        flags._obj.value = api.control
        return True

    def ace(acl, index, address):
        address._obj.value = c.addressof(api.ace)
        return True

    def read(handle, buffer, request, count, overlapped):
        assert handle == 20 and 0 < request <= storage._CHUNK
        data = api.data[api.offset:api.offset + request]
        buffer.raw = data
        count._obj.value = len(data)
        api.offset += len(data)
        return True

    def write(handle, data, size, count, overlapped):
        assert handle == 20 and 0 < size <= storage._CHUNK
        count._obj.value = min(2, size)
        api.data += data[:count._obj.value]
        return True

    api.CreateFileW.side_effect = open_file
    api.GetFileInformationByHandleEx.side_effect = directory_info
    api.GetFileInformationByHandle.side_effect = info
    api.ConvertStringSecurityDescriptorToSecurityDescriptorW.side_effect = convert
    api.GetSecurityInfo.side_effect = security
    api.GetSecurityDescriptorControl.side_effect = control
    api.GetAce.side_effect = ace
    api.ReadFile.side_effect = read
    api.WriteFile.side_effect = write
    return api


def test_private_read_pins_parents_and_bounds_each_request(api):
    api.data = b"x" * storage._CHUNK + b"\x00y"
    payload, identity = storage.read_private(FILE, limit=len(api.data))
    assert payload == api.data
    assert identity == (4, (1 << 32) + 6, len(api.data), 7)
    assert api.CreateFileW.call_args_list == [
        call(str(FILE.parent), 0x20081, 3, None, 3, 0x02200000, None),
        call(str(FILE), 0x80000000, 1, None, 3, 0x00200000, None),
    ]
    assert [args.args[2] for args in api.ReadFile.call_args_list] == [storage._CHUNK, 3, 1]
    assert api.CloseHandle.call_args_list == [call(20), call(10)]


@pytest.mark.parametrize("field,value", [
    ("flags", 0x400), ("flags", 0x10), ("links", 2), ("links", 0), ("owner", "S-1-5-18"),
    ("control", 4), ("acl.AceCount", 2), ("ace.AceFlags", 3), ("ace.AceFlags", 16),
    ("ace.Mask", 1), ("ace.AceType", 1), ("EqualSid.return_value", False), ("GetFileType.return_value", 3),
])
def test_unsafe_private_file_refused_before_read(api, field, value):
    parent, _, name = field.rpartition(".")
    setattr(getattr(api, parent) if parent else api, name, value)
    with pytest.raises(ValueError):
        storage.read_private(FILE, limit=4)
    api.ReadFile.assert_not_called()
    api.SetSecurityInfo.assert_not_called()
    assert api.CloseHandle.call_args_list == [call(20), call(10)]


def test_changed_or_oversized_file_refused(api):
    with pytest.raises(ValueError):
        storage.read_private(FILE, limit=3)
    api.ReadFile.assert_not_called()
    read = api.ReadFile.side_effect

    def change(*args):
        api.data += b"x"
        return read(*args)

    api.ReadFile.side_effect = change
    with pytest.raises(ValueError, match="grew"):
        storage.read_private(FILE, limit=4)


def test_native_state_uses_owner_without_requiring_private_acl(api):
    api.control = 4
    assert storage.validate_owned(FILE, directory=False)[:2] == (4, 2**32 + 6)
    storage.validate_owned(FILE.parent, directory=True)
    api.GetAce.assert_not_called()
    api.owner = "S-1-5-18"
    with pytest.raises(ValueError):
        storage.validate_owned(FILE, directory=False)
    api.owner = SID
    api.links = 2
    with pytest.raises(ValueError):
        storage.validate_owned(FILE, directory=False)


def test_missing_and_access_errors_are_distinct(api):
    api.file_handle = win.HANDLE(-1).value
    api.error = 2
    with pytest.raises(FileNotFoundError):
        storage.read_private(FILE, limit=4)
    api.error = 5
    with pytest.raises(OSError, match="Windows error 5"):
        storage.validate_owned(FILE, directory=False)
    api.CloseHandle.assert_called_with(10)


def test_new_file_uses_exclusive_creation_and_flushes_short_writes(api):
    api.data = b""
    storage.create_private(FILE, b"new\x00!")
    assert api.data == b"new\x00!"
    assert api.permissions == [f"O:{SID}D:P(A;;FA;;;{SID})"]
    path, access, sharing, attributes, disposition, flags, _ = api.CreateFileW.call_args.args
    assert (path, access, sharing, disposition, flags) == (str(FILE), 0x40030080, 0, 1, 0x00200000)
    assert attributes.contents.lpSecurityDescriptor == 77
    api.FlushFileBuffers.assert_called_once_with(20)
    api.SetFileInformationByHandle.assert_not_called()


@pytest.mark.parametrize("failure", ["WriteFile", "FlushFileBuffers"])
def test_failed_creation_cleans_up_by_handle(api, failure):
    api.data = b""
    getattr(api, failure).side_effect = OSError("failed")
    with pytest.raises(OSError, match="failed"):
        storage.create_private(FILE, b"data")
    handle, kind, delete, size = api.SetFileInformationByHandle.call_args.args
    assert (handle, kind, delete._obj.value, size) == (20, 4, 1, 1)
    assert api.CloseHandle.call_args_list == [call(20), call(10)]


def test_existing_file_and_directory_collisions_are_untouched(api):
    api.file_handle = win.HANDLE(-1).value
    api.error = 80
    with pytest.raises(FileExistsError):
        storage.create_private(FILE, b"new")
    api.SetFileInformationByHandle.assert_not_called()
    api.WriteFile.assert_not_called()
    api.CreateDirectoryW.return_value = False
    api.error = 183
    with pytest.raises(FileExistsError):
        with storage.hold_private_directory(FILE, create=True, exclusive=True):
            pytest.fail("existing directory admitted")


def test_private_directory_creation_verifies_every_new_component(api):
    api.ace.AceFlags = 3
    api.error = 3
    api.CreateFileW.side_effect = [win.HANDLE(-1).value, 10, 10]
    with storage.hold_private_directory(FILE, create=True) as directory:
        assert directory == FILE
        assert api.permissions == [f"O:{SID}D:P(A;OICI;FA;;;{SID})"] * 2
        assert api.GetAce.call_count == 2
        api.CloseHandle.assert_not_called()
    assert api.CloseHandle.call_count == 2


@pytest.mark.parametrize("name", ["..", "CON", "nul.txt", "settings:stream", "alias.", "alias "])
def test_special_paths_never_opened(api, name):
    with pytest.raises(ValueError):
        storage.create_private(FILE.parent / name, b"data")
    api.CreateFileW.assert_not_called()


def test_parent_reparse_point_stops_all_access(api):
    api.parent_flags |= 0x400
    with pytest.raises(ValueError):
        storage.create_private(FILE, b"new")
    api.CreateFileW.assert_called_once()
    api.WriteFile.assert_not_called()


@pytest.mark.skipif(sys.platform != "win32", reason="Native Windows filesystem")
def test_windows_private_storage_round_trip_and_link_refusal(tmp_path):
    root = tmp_path / "new" / "private"
    with storage.hold_private_directory(root, create=True, exclusive=True) as directory:
        path = directory / "settings.json"
        storage.create_private(path, b"abc")
        assert storage.read_private(path, limit=3)[0] == b"abc"
        with pytest.raises(FileExistsError):
            storage.create_private(path, b"changed")
        temporary = directory / "pending"
        storage.create_private(temporary, b"next")
        os.replace(temporary, path)
        assert storage.read_private(path, limit=4)[0] == b"next"
        (directory / "other").hardlink_to(path)
        with pytest.raises(ValueError):
            storage.read_private(path, limit=4)
    with storage.hold_private_directory(root):
        assert storage.validate_owned(root, directory=True)


@pytest.mark.skipif(sys.platform != "win32", reason="Native Windows filesystem")
def test_windows_inherited_child_acl_is_valid_only_for_owned_state(tmp_path):
    with storage.hold_private_directory(tmp_path / "private", create=True) as directory:
        path = directory / "inherited"
        path.write_bytes(b"x")
        storage.validate_owned(path, directory=False)
        with pytest.raises(ValueError):
            storage.read_private(path, limit=1)
