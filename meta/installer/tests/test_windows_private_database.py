"""Windows SQLite database and sidecar permissions at the Win32 boundary."""
import ctypes as c
from pathlib import PureWindowsPath
import sqlite3
import sys
from unittest.mock import Mock, call

import pytest

from launchkit import windows_private_storage as storage

win = storage.win
DATABASE = PureWindowsPath(r"C:\home\guide.sqlite3")
SID = "S-1-5-21-101-102-103-1001"


@pytest.fixture
def api(monkeypatch):
    api = Mock()
    monkeypatch.setattr(win, "_api", lambda: api)
    monkeypatch.setattr(win, "user_sid", lambda: SID)
    monkeypatch.setattr(win, "_sid_text", lambda sid: api.owner if sid.value == 2 else SID)
    monkeypatch.setattr(c, "get_last_error", lambda: api.error, raising=False)
    monkeypatch.setattr(c, "WinError", lambda code: OSError(str(code)), raising=False)
    api.error = 2
    api.owner = SID
    api.parent_control = 0x1004
    api.control = 0x1004
    api.flags = 0
    api.links = 1
    api.index = 20
    api.parent_ace = win._AllowedAce(AceFlags=3, Mask=0x1F01FF)
    api.ace = win._AllowedAce(AceFlags=0, Mask=0x1F01FF)
    api.acl = win._Acl(AceCount=1)
    api.parent_acl = win._Acl(AceCount=1)
    api.GetDriveTypeW.return_value = 3
    api.GetFileType.return_value = 1
    api.CreateFileW.side_effect = [1, 2]

    def convert(sddl, revision, descriptor, size):
        assert sddl == f"O:{SID}D:P(A;;FA;;;{SID})"
        descriptor._obj.value = 100
        return True

    def tag(handle, kind, output, size):
        assert handle == 1
        output._obj.FileAttributes = 0x10
        return True

    def info(handle, output):
        assert handle == 2
        item = output._obj
        item.attributes = api.flags
        item.links = api.links
        item.index_low = api.index
        return True

    def security(handle, kind, requested, owner, group, acl, sacl, descriptor):
        assert requested == 5
        owner._obj.value = descriptor._obj.value = handle
        acl._obj.value = c.addressof(api.parent_acl if handle == 1 else api.acl)
        return 0

    def control(descriptor, flags, revision):
        flags._obj.value = api.parent_control if descriptor.value == 1 else api.control
        return True

    def ace(acl, index, address):
        address._obj.value = c.addressof(api.parent_ace if acl.value == c.addressof(api.parent_acl) else api.ace)
        return True

    api.ConvertStringSecurityDescriptorToSecurityDescriptorW.side_effect = convert
    api.GetFileInformationByHandleEx.side_effect = tag
    api.GetFileInformationByHandle.side_effect = info
    api.GetSecurityInfo.side_effect = security
    api.GetSecurityDescriptorControl.side_effect = control
    api.GetAce.side_effect = ace
    return api


@pytest.mark.parametrize("create", [False, True])
def test_sqlite_pin_allows_concurrent_reads_and_writes_but_no_delete(api, create):
    with storage.hold_private_database(DATABASE, create=create) as path:
        assert path == DATABASE
        filename, access, share, attributes, creation, flags, _ = api.CreateFileW.call_args.args
        assert (filename, access, share, creation, flags) == (
            str(path), 0x80000000, 3, 4 if create else 3, 0x00200000)
        assert bool(attributes) == create
        api.CloseHandle.assert_not_called()
        api.WriteFile.assert_not_called()
    assert api.CloseHandle.call_args_list == [call(2), call(1)]
    api.SetSecurityInfo.assert_not_called()


def test_missing_database_never_created_in_validation_mode(api):
    api.CreateFileW.side_effect = [1, win.HANDLE(-1).value]
    with pytest.raises(FileNotFoundError):
        with storage.hold_private_database(DATABASE):
            pytest.fail("missing database admitted")
    api.ConvertStringSecurityDescriptorToSecurityDescriptorW.assert_not_called()


@pytest.mark.parametrize("field,value", [
    ("control", 4), ("ace.AceFlags", 0x10), ("owner", "other"), ("flags", 0x400),
    ("links", 2), ("acl.AceCount", 2), ("parent_control", 4),
])
def test_existing_database_requires_explicit_protected_acl_and_private_root(api, field, value):
    parent, _, name = field.rpartition(".")
    setattr(getattr(api, parent) if parent else api, name, value)
    with pytest.raises(ValueError):
        with storage.hold_private_database(DATABASE, create=True):
            pytest.fail("unsafe database admitted")
    if field == "parent_control":
        api.CreateFileW.assert_called_once()
    api.SetSecurityInfo.assert_not_called()


def test_database_identity_is_rechecked_on_close(api):
    with pytest.raises(ValueError, match="changed identity"):
        with storage.hold_private_database(DATABASE):
            api.index += 1
    assert api.CloseHandle.call_args_list == [call(2), call(1)]


@pytest.mark.parametrize("suffix", ["-wal", "-shm", "-journal"])
@pytest.mark.parametrize("flags", [0, 0x10])
def test_user_only_sidecar_may_have_an_explicit_or_inherited_entry(api, suffix, flags):
    api.control = 4
    api.ace.AceFlags = flags
    sidecar = DATABASE.with_name(DATABASE.name + suffix)
    assert storage.validate_sqlite_sidecar(sidecar)[:2] == (0, 20)


@pytest.mark.parametrize("field,value", [
    ("ace.AceFlags", 0x18), ("ace.AceType", 1), ("ace.Mask", 0x10000),
    ("acl.AceCount", 2), ("control", 0), ("links", 2), ("flags", 0x400),
    ("owner", "other"), ("parent_control", 4), ("EqualSid.return_value", False),
])
def test_sidecar_must_be_owned_and_private_inside_a_protected_root(api, field, value):
    parent, _, name = field.rpartition(".")
    setattr(getattr(api, parent) if parent else api, name, value)
    with pytest.raises(ValueError):
        storage.validate_sqlite_sidecar(DATABASE.with_name(DATABASE.name + "-wal"))


def test_database_cannot_claim_the_sidecar_exception(api):
    with pytest.raises(ValueError):
        storage.validate_sqlite_sidecar(DATABASE)
    api.CreateFileW.assert_not_called()


@pytest.mark.skipif(sys.platform != "win32", reason="Native Windows SQLite storage")
def test_native_sqlite_can_write_and_create_a_private_journal_during_pin(tmp_path):
    with storage.hold_private_directory(tmp_path / "guide", create=True) as folder:
        with storage.hold_private_database(folder / "guide.sqlite3", create=True) as path:
            connection = sqlite3.connect(path)
            try:
                connection.execute("CREATE TABLE records (value TEXT)")
                connection.execute("INSERT INTO records VALUES ('test')")
                storage.validate_sqlite_sidecar(path.with_name(path.name + "-journal"))
                connection.commit()
            finally:
                connection.close()
