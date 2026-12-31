"""Portable Win32 boundary controls and native checks for the Windows launcher."""
import ctypes as c
from pathlib import PureWindowsPath
import re
import sys
from unittest.mock import Mock

import pytest

from launchkit import windows_launcher_storage as storage


SID = "S-1-5-21-101-102-103-1001"


@pytest.mark.skipif(sys.platform == "win32", reason="POSIX import boundary")
def test_no_platform_fallback(tmp_path):
    for operation in (storage.user_sid, lambda: storage.private_directory(tmp_path, create=True)):
        with pytest.raises(OSError, match="requires Windows"):
            operation()
    assert not list(tmp_path.iterdir())


def test_home_key_binds_user_and_resolved_home(tmp_path, monkeypatch):
    monkeypatch.setattr(storage, "user_sid", lambda: SID)
    key = storage.home_key(tmp_path)
    assert re.fullmatch(r"[0-9a-f]{64}", key)
    assert storage.home_key(tmp_path / "child" / "..") == key
    assert storage.home_key(tmp_path / "child") != key
    monkeypatch.setattr(storage, "user_sid", lambda: SID + "0")
    assert storage.home_key(tmp_path) != key


def test_process_token_sid_uses_the_measured_buffer_and_releases_both_handles(monkeypatch):
    win = Mock()
    monkeypatch.setattr(storage, "_api", lambda: win)
    monkeypatch.setattr(c, "get_last_error", lambda: 122, raising=False)

    def token(handle, rights, output):
        assert rights == 8
        output._obj.value = 456
        return True

    def info(handle, kind, buffer, length, needed):
        assert handle.value == 456 and kind == 1
        needed._obj.value = 64
        if not length:
            assert buffer is None
            return False
        assert len(buffer) == length == 64
        storage._TokenUser.from_buffer(buffer).Sid = 789
        return True

    def convert(sid, text):
        assert sid == 789
        text._obj.value = SID
        return True

    win.OpenProcessToken.side_effect = token
    win.GetTokenInformation.side_effect = info
    win.ConvertSidToStringSidW.side_effect = convert
    assert storage.user_sid() == SID
    win.LocalFree.assert_called_once()
    win.CloseHandle.assert_called_once()


@pytest.fixture
def api(monkeypatch):
    win = Mock()
    monkeypatch.setattr(storage, "_api", lambda: win)
    monkeypatch.setattr(storage, "user_sid", lambda: SID)
    monkeypatch.setattr(c, "get_last_error", lambda: win.error, raising=False)
    monkeypatch.setattr(c, "WinError", lambda code: OSError(f"Windows error {code}"), raising=False)
    return win


@pytest.mark.parametrize("directory,permissions", [(True, "OICI;FA"), (False, ";GA")])
def test_creation_sets_the_owner_and_protected_user_only_acl(api, directory, permissions):
    def convert(sddl, revision, descriptor, size):
        assert sddl == f"O:{SID}D:P(A;{permissions};;;{SID})"
        assert revision == 1 and size is None
        descriptor._obj.value = 123
        return True

    api.ConvertStringSecurityDescriptorToSecurityDescriptorW.side_effect = convert
    with pytest.raises(RuntimeError):
        with storage.private_attributes(directory=directory) as attributes:
            assert attributes.contents.nLength == c.sizeof(storage.SECURITY_ATTRIBUTES)
            assert attributes.contents.lpSecurityDescriptor == 123
            assert not attributes.contents.bInheritHandle
            api.LocalFree.assert_not_called()
            raise RuntimeError
    api.LocalFree.assert_called_once()


def test_local_app_data_must_be_on_a_local_drive(api):
    for path in ("relative", r"X:relative", r"\\server\share\home", r"\\?\C:\home"):
        with pytest.raises(ValueError):
            storage._require_local_drive(PureWindowsPath(path))
    api.GetDriveTypeW.assert_not_called()
    for kind in (0, 1, 4, 5):
        api.GetDriveTypeW.return_value = kind
        with pytest.raises(ValueError):
            storage._require_local_drive(PureWindowsPath(r"X:\home"))
    api.GetDriveTypeW.return_value = 3
    storage._require_local_drive(PureWindowsPath(r"C:\home"))
    api.GetDriveTypeW.assert_called_with("C:\\")


@pytest.fixture
def directory(api, monkeypatch, tmp_path):
    monkeypatch.setattr(storage, "_local_app_data", lambda: tmp_path)
    monkeypatch.setattr(storage, "_sid_text", lambda owner: api.owner)
    api.owner = SID
    api.control = 0x1004
    api.acl = storage._Acl(AceCount=1)
    api.ace = storage._AllowedAce(AceType=0, AceFlags=3, Mask=0x1F01FF)
    api.flags = 0x10
    api.CreateFileW.return_value = 1234
    api.EqualSid.return_value = True
    api.CreateDirectoryW.return_value = False
    api.error = 183

    def convert(sddl, revision, descriptor, size):
        descriptor._obj.value = 124
        return True

    api.ConvertStringSecurityDescriptorToSecurityDescriptorW.side_effect = convert

    def info(handle, kind, output, size):
        assert handle == 1234 and kind == 9 and size == c.sizeof(storage._FileAttributeTagInfo)
        output._obj.FileAttributes = api.flags
        return True

    def security(handle, kind, requested, owner, group, dacl, sacl, descriptor):
        assert handle == 1234 and kind == 1
        assert requested == (5 if dacl is not None else 1)
        owner._obj.value = 222
        descriptor._obj.value = 333
        if dacl is not None:
            dacl._obj.value = c.addressof(api.acl) if api.acl else None
        return 0

    def control(descriptor, flags, revision):
        flags._obj.value = api.control
        return True

    def get_ace(acl, index, address):
        assert index == 0
        address._obj.value = c.addressof(api.ace)
        return True

    api.GetFileInformationByHandleEx.side_effect = info
    api.GetSecurityInfo.side_effect = security
    api.GetSecurityDescriptorControl.side_effect = control
    api.GetAce.side_effect = get_ace
    return tmp_path / "Forge home"


def test_verified_directory_handle_lives_through_page_use(api, directory):
    with storage.hold_private_directory(directory, create=True) as path:
        assert path.parent == directory.parent
        assert path.name.endswith(storage.home_key(directory))
        api.CreateFileW.assert_called_once_with(str(path), 0x20081, 3, None, 3, 0x02200000, None)
        api.CloseHandle.assert_not_called()
    api.CloseHandle.assert_called_once_with(1234)
    assert storage.private_directory(directory, create=False) == path
    api.CreateDirectoryW.assert_called_once()


@pytest.mark.parametrize("field,value", [
    ("flags", 0), ("flags", 0x410), ("owner", "S-1-5-18"), ("control", 4), ("control", 0x1000),
    ("acl", None), ("acl.AceCount", 0), ("acl.AceCount", 2), ("ace.AceType", 1),
    ("ace.AceFlags", 1), ("ace.AceFlags", 3 | 0x10), ("ace.Mask", 0x10000), ("EqualSid.return_value", False),
])
def test_existing_insecure_directory_is_refused_without_repair(api, directory, field, value):
    owner, _, attr = field.rpartition(".")
    setattr(getattr(api, owner) if owner else api, attr, value)
    with pytest.raises(ValueError):
        storage.private_directory(directory, create=True)
    api.CloseHandle.assert_called_once_with(1234)
    api.SetSecurityInfo.assert_not_called()
    if field == "flags":
        api.GetSecurityInfo.assert_not_called()


def test_missing_directory_is_distinct_from_an_inspection_error(api, directory):
    api.CreateFileW.return_value = storage.HANDLE(-1).value
    api.error = 2
    with pytest.raises(FileNotFoundError):
        storage.private_directory(directory, create=False)
    api.CreateDirectoryW.assert_not_called()
    api.error = 5
    with pytest.raises(OSError, match="Windows error 5"):
        storage.private_directory(directory, create=False)
    api.CloseHandle.assert_not_called()


def test_pipe_owner_read_uses_caller_handle_without_closing_it(api, directory):
    storage.verify_handle_owner(1234)
    api.owner = "S-1-5-18"
    with pytest.raises(ValueError):
        storage.verify_handle_owner(1234)
    assert api.LocalFree.call_count == 2
    api.GetAce.assert_not_called()
    api.CloseHandle.assert_not_called()


@pytest.mark.skipif(sys.platform != "win32", reason="Requires native Windows file security")
def test_windows_local_directory_and_new_page_are_private(tmp_path):
    api = storage._api()
    with pytest.raises(FileNotFoundError):
        storage.private_directory(tmp_path, create=False)
    with storage.hold_private_directory(tmp_path, create=True) as folder:
        assert folder.parent == storage._local_app_data()
        assert storage.private_directory(tmp_path, create=False) == folder
        with pytest.raises(OSError):
            folder.rename(folder.with_suffix(".moved"))
        page = folder / "inert.html"
        page.write_bytes(b"inert")
        handle = api.CreateFileW(str(page), 0x20080, 3, None, 3, 0x00200000, None)
        assert handle != storage.HANDLE(-1).value
        try:
            acl, descriptor, address = c.c_void_p(), c.c_void_p(), c.c_void_p()
            assert api.GetSecurityInfo(handle, 1, 4, None, None, c.byref(acl), None, c.byref(descriptor)) == 0
            try:
                assert acl and storage._Acl.from_address(acl.value).AceCount == 1
                assert api.GetAce(acl, 0, c.byref(address))
                ace = storage._AllowedAce.from_address(address.value)
                assert ace.AceType == 0 and ace.Mask == 0x1F01FF and not ace.AceFlags & 8
                assert storage._sid_text(address.value + storage._AllowedAce.SidStart.offset) == storage.user_sid()
            finally:
                api.LocalFree(descriptor)
        finally:
            api.CloseHandle(handle)
            page.unlink()
    folder.rmdir()


@pytest.mark.skipif(sys.platform != "win32", reason="Requires native Windows file security")
def test_windows_refuses_existing_directory_without_child_inheritance(tmp_path, monkeypatch):
    monkeypatch.setattr(storage, "_local_app_data", lambda: tmp_path)
    folder = tmp_path / f"Meerkat-Forge-{storage.home_key(tmp_path)}"
    with storage.private_attributes(directory=False) as attributes:
        assert storage._api().CreateDirectoryW(str(folder), attributes)
    for create in (True, False):
        with pytest.raises(ValueError):
            storage.private_directory(tmp_path, create=create)
