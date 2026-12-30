"""User-owned Windows launcher pages and IPC objects. Load Win32 only on use."""

from __future__ import annotations

from contextlib import contextmanager
import ctypes as c
from ctypes.wintypes import BOOL, DWORD, HANDLE, LPCWSTR, LPVOID, LPWSTR, WORD
from functools import cache
import hashlib
import os
from pathlib import Path
import re
import sys
from types import SimpleNamespace
from uuid import UUID


class SECURITY_ATTRIBUTES(c.Structure):
    _fields_ = [("nLength", DWORD), ("lpSecurityDescriptor", LPVOID), ("bInheritHandle", BOOL)]


class _TokenUser(c.Structure):
    _fields_ = [("Sid", LPVOID), ("Attributes", DWORD)]


class _Acl(c.Structure):
    _fields_ = [("AclRevision", c.c_ubyte), ("Sbz1", c.c_ubyte), ("AclSize", WORD),
                ("AceCount", WORD), ("Sbz2", WORD)]


class _AllowedAce(c.Structure):
    _fields_ = [("AceType", c.c_ubyte), ("AceFlags", c.c_ubyte), ("AceSize", WORD),
                ("Mask", DWORD), ("SidStart", DWORD)]


class _FileAttributeTagInfo(c.Structure):
    _fields_ = [("FileAttributes", DWORD), ("ReparseTag", DWORD)]


@cache
def _api():
    if sys.platform != "win32":
        raise OSError("Windows launcher storage requires Windows.")
    api = SimpleNamespace()

    def bind(dll, name, result, *arguments):
        function = getattr(dll, name)
        function.argtypes = arguments
        function.restype = result
        setattr(api, name, function)

    kernel, security, shell, ole = (c.WinDLL(lib, use_last_error=True, winmode=0x800)
                                    for lib in ("kernel32", "advapi32", "shell32", "ole32"))
    pointer = c.POINTER(LPVOID)
    attributes = c.POINTER(SECURITY_ATTRIBUTES)
    bind(shell, "SHGetKnownFolderPath", c.c_long, LPVOID, DWORD, HANDLE, c.POINTER(LPWSTR))
    bind(ole, "CoTaskMemFree", None, LPVOID)
    bind(kernel, "LocalFree", LPVOID, LPVOID)
    bind(kernel, "GetDriveTypeW", c.c_uint, LPCWSTR)
    bind(kernel, "GetCurrentProcess", HANDLE)
    bind(kernel, "CloseHandle", BOOL, HANDLE)
    bind(kernel, "CreateDirectoryW", BOOL, LPCWSTR, attributes)
    bind(kernel, "CreateFileW", HANDLE, LPCWSTR, DWORD, DWORD, attributes, DWORD, DWORD, HANDLE)
    bind(kernel, "GetFileType", DWORD, HANDLE)
    bind(kernel, "GetFileInformationByHandle", BOOL, HANDLE, LPVOID)
    bind(kernel, "SetFileInformationByHandle", BOOL, HANDLE, c.c_int, LPVOID, DWORD)
    bind(kernel, "ReadFile", BOOL, HANDLE, LPVOID, DWORD, c.POINTER(DWORD), LPVOID)
    bind(kernel, "WriteFile", BOOL, HANDLE, LPVOID, DWORD, c.POINTER(DWORD), LPVOID)
    bind(kernel, "FlushFileBuffers", BOOL, HANDLE)
    bind(kernel, "GetFileInformationByHandleEx", BOOL, HANDLE, c.c_int, LPVOID, DWORD)
    bind(security, "OpenProcessToken", BOOL, HANDLE, DWORD, c.POINTER(HANDLE))
    bind(security, "GetTokenInformation", BOOL, HANDLE, c.c_int, LPVOID, DWORD, c.POINTER(DWORD))
    bind(security, "ConvertSidToStringSidW", BOOL, LPVOID, c.POINTER(LPWSTR))
    bind(security, "ConvertStringSecurityDescriptorToSecurityDescriptorW", BOOL,
         LPCWSTR, DWORD, pointer, c.POINTER(DWORD))
    bind(security, "GetSecurityInfo", DWORD, HANDLE, c.c_int, DWORD, pointer, pointer, pointer, pointer, pointer)
    bind(security, "GetSecurityDescriptorControl", BOOL, LPVOID, c.POINTER(WORD), c.POINTER(DWORD))
    bind(security, "GetAce", BOOL, LPVOID, DWORD, pointer)
    bind(security, "EqualSid", BOOL, LPVOID, LPVOID)
    return api


def _error(code: int) -> OSError:
    # Only an absent directory or pipe at open time may signal "not found".
    error = c.WinError(code)
    return OSError(str(error)) if isinstance(error, FileNotFoundError) else error


def _check(success):
    if not success:
        raise _error(c.get_last_error())


def _sid_text(sid) -> str:
    api = _api()
    text = LPWSTR()
    _check(api.ConvertSidToStringSidW(sid, c.byref(text)))
    try:
        if not text.value:
            raise OSError("The Windows user SID is missing.")
        return text.value
    finally:
        api.LocalFree(text)


def user_sid() -> str:
    """Canonical SID of the process token's user, independent of environment variables."""
    api = _api()
    token, size = HANDLE(), DWORD()
    _check(api.OpenProcessToken(api.GetCurrentProcess(), 0x0008, c.byref(token)))  # TOKEN_QUERY
    try:
        # TokenUser returns a SID_AND_ATTRIBUTES followed by the SID itself.
        if (api.GetTokenInformation(token, 1, None, 0, c.byref(size))
                or c.get_last_error() != 122 or size.value < c.sizeof(_TokenUser)):
            raise OSError("Could not determine the Windows token size.")
        buffer = c.create_string_buffer(size.value)
        _check(api.GetTokenInformation(token, 1, buffer, len(buffer), c.byref(size)))
        return _sid_text(_TokenUser.from_buffer(buffer).Sid)
    finally:
        api.CloseHandle(token)


@contextmanager
def private_attributes(*, directory: bool, file: bool = False):
    """Yield a non-inheritable handle policy. Only directory children inherit the user ACE."""
    api = _api()
    sid = user_sid()
    permissions = "OICI;FA" if directory else (";FA" if file else ";GA")
    sddl = f"O:{sid}D:P(A;{permissions};;;{sid})"
    descriptor = LPVOID()
    _check(api.ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl, 1, c.byref(descriptor), None))
    if not descriptor:
        raise OSError("Windows did not supply a private security descriptor.")
    try:
        yield c.pointer(SECURITY_ATTRIBUTES(c.sizeof(SECURITY_ATTRIBUTES), descriptor, False))
    finally:
        api.LocalFree(descriptor)


def _local_app_data() -> Path:
    api = _api()
    # FOLDERID_LocalAppData. The shell owns folder selection, including redirection.
    folder = c.create_string_buffer(UUID("F1B32785-6FBA-4FCF-9D55-7B8E7F157091").bytes_le, 16)
    text = LPWSTR()
    try:
        if api.SHGetKnownFolderPath(folder, 0, None, c.byref(text)) != 0 or not text.value:
            raise OSError("Could not locate the Windows local application data folder.")
        path = Path(text.value)
        _require_local_drive(path)
        resolved = path.resolve(strict=True)
        if resolved.anchor != path.anchor:
            _require_local_drive(resolved)
        return resolved
    finally:
        api.CoTaskMemFree(text)


def _require_local_drive(path: Path):
    # Local removable, fixed or RAM drives only. Refuse UNC, device and mapped network paths.
    if (not path.is_absolute() or not re.fullmatch(r"[A-Za-z]:", path.drive)
            or _api().GetDriveTypeW(path.anchor) not in (2, 3, 6)):
        raise ValueError("Forge launcher pages require local Windows storage.")


def _verify_security(handle: int, *, directory: bool | None, sqlite_sidecar=False):
    """Require a protected ACL except for SQLite-created children of a verified directory."""
    if sqlite_sidecar and directory is not False:
        raise ValueError("Only SQLite sidecar files can inherit their ACL.")
    private = directory is not None  # None requests owner verification only.
    api = _api()
    owner, acl, descriptor = LPVOID(), LPVOID(), LPVOID()
    # SE_FILE_OBJECT, OWNER_SECURITY_INFORMATION and optionally DACL_SECURITY_INFORMATION.
    status = api.GetSecurityInfo(handle, 1, 5 if private else 1, c.byref(owner), None,
                                 c.byref(acl) if private else None, None, c.byref(descriptor))
    if status:
        raise _error(status)
    try:
        if not descriptor or not owner or _sid_text(owner) != user_sid():
            raise ValueError("The Windows object must be owned by the current user.")
        if not private:
            return
        control, revision = WORD(), DWORD()
        _check(api.GetSecurityDescriptorControl(descriptor, c.byref(control), c.byref(revision)))
        # SE_DACL_PRESENT and normally SE_DACL_PROTECTED. SQLite creates
        # sidecars itself, so their sole user ACE may have INHERITED_ACE.
        required = 0x0004 if sqlite_sidecar else 0x1004
        if not acl or control.value & required != required or _Acl.from_address(acl.value).AceCount != 1:
            raise ValueError("Forge requires a protected user-only access list.")
        address = LPVOID()
        _check(api.GetAce(acl, 0, c.byref(address)))
        if not address:
            raise ValueError("Missing Windows access entry.")
        ace = _AllowedAce.from_address(address.value)
        flags = (0, 0x10) if sqlite_sidecar else ((3,) if directory else (0,))
        if (ace.AceType != 0 or ace.AceFlags not in flags or ace.Mask != 0x1F01FF
                or not api.EqualSid(owner, address.value + _AllowedAce.SidStart.offset)):
            raise ValueError("Forge requires a user-only access entry with the expected inheritance.")
    finally:
        api.LocalFree(descriptor)


def verify_handle_owner(handle: int) -> None:
    """Check the connected pipe or filesystem object itself. The caller owns the READ_CONTROL handle."""
    _verify_security(handle, directory=None)


def home_key(root: Path) -> str:
    """Bind both the launcher pipe and page directory to this user and resolved home."""
    home = os.path.normcase(str(root.resolve()))
    return hashlib.sha256((user_sid() + "\0" + home).encode("utf-16-le")).hexdigest()


def _make_private_directory(path: Path, *, exclusive=False):
    with private_attributes(directory=True) as attributes:
        if not _api().CreateDirectoryW(str(path), attributes):
            error = c.get_last_error()
            if error != 183:  # ERROR_ALREADY_EXISTS
                raise _error(error)
            if exclusive:
                raise FileExistsError(str(path))


@contextmanager
def _open_directory(path: Path, *, created=False):
    """Pin one ordinary directory. Callers check ownership and ACL at their boundary."""
    api = _api()
    # READ_CONTROL | FILE_READ_ATTRIBUTES | FILE_LIST_DIRECTORY. Include list
    # access because attribute-only requests are exempt from sharing checks.
    # Share read/write only. OPEN_EXISTING with BACKUP_SEMANTICS | OPEN_REPARSE_POINT.
    handle = api.CreateFileW(str(path), 0x20081, 3, None, 3, 0x02200000, None)
    if handle == HANDLE(-1).value:
        error = c.get_last_error()
        if not created and error in (2, 3):  # ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND
            raise FileNotFoundError(str(path))
        raise _error(error)
    try:
        info = _FileAttributeTagInfo()
        _check(api.GetFileInformationByHandleEx(handle, 9, c.byref(info), c.sizeof(info)))  # FileAttributeTagInfo
        if not info.FileAttributes & 0x10 or info.FileAttributes & 0x400:
            raise ValueError("The Windows folder must be a directory without redirection.")
        yield handle
    finally:
        api.CloseHandle(handle)


@contextmanager
def hold_private_directory(root: Path, *, create: bool):
    """Hold the verified directory against deletion or rename while pages are in use."""
    path = _local_app_data() / f"Meerkat-Forge-{home_key(root)}"
    if create:
        _make_private_directory(path)
    with _open_directory(path, created=create) as handle:
        _verify_security(handle, directory=True)
        yield path


def private_directory(root: Path, *, create: bool) -> Path:
    """Create privately in one operation or verify without repairing existing permissions."""
    with hold_private_directory(root, create=create) as path:
        return path
