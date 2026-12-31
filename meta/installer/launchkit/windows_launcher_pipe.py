"""Private, nonblocking Windows message pipe for the Forge reopen handshake."""

from __future__ import annotations

import ctypes
from ctypes.wintypes import BOOL, DWORD, HANDLE, LPCWSTR, LPDWORD, LPVOID
from functools import cache
import sys

from . import windows_launcher_storage as storage


_INVALID_HANDLE = HANDLE(-1).value
_LIMIT = 32
_PIPE_ACCESS_DUPLEX = 3
_FILE_FLAG_FIRST_PIPE_INSTANCE = 0x80000
_PIPE_REJECT_REMOTE_CLIENTS = 8
_PIPE_TYPE_MESSAGE = 4
_PIPE_READMODE_MESSAGE = 2
_PIPE_NOWAIT = 1
_MODE = _PIPE_READMODE_MESSAGE | _PIPE_NOWAIT
_GENERIC_READ_WRITE = 0xC0000000  # Includes READ_CONTROL for the owner check.
_OPEN_EXISTING = 3
_SECURITY_SQOS_PRESENT = 0x100000
_SECURITY_ANONYMOUS = 0

_FILE_NOT_FOUND = 2
_BROKEN_PIPE = 109
_NO_DATA = 232
_PIPE_NOT_CONNECTED = 233
_MORE_DATA = 234
_PIPE_CONNECTED = 535
_PIPE_LISTENING = 536


@cache
def _kernel():
    if sys.platform != "win32":
        raise OSError("Launcher pipes require Windows.")
    kernel = ctypes.WinDLL("kernel32", use_last_error=True, winmode=0x800)

    def bind(name, result, *args):
        function = getattr(kernel, name)
        function.restype = result
        function.argtypes = args

    attributes = ctypes.POINTER(storage.SECURITY_ATTRIBUTES)
    bind("CreateNamedPipeW", HANDLE, LPCWSTR, DWORD, DWORD, DWORD, DWORD, DWORD, DWORD, attributes)
    bind("CreateFileW", HANDLE, LPCWSTR, DWORD, DWORD, attributes, DWORD, DWORD, HANDLE)
    bind("SetNamedPipeHandleState", BOOL, HANDLE, LPDWORD, LPDWORD, LPDWORD)
    bind("ConnectNamedPipe", BOOL, HANDLE, LPVOID)
    bind("DisconnectNamedPipe", BOOL, HANDLE)
    bind("ReadFile", BOOL, HANDLE, LPVOID, DWORD, LPDWORD, LPVOID)
    bind("WriteFile", BOOL, HANDLE, LPVOID, DWORD, LPDWORD, LPVOID)
    bind("CloseHandle", BOOL, HANDLE)
    return kernel


def _local(name: str) -> None:
    prefix = "\\\\.\\pipe\\"
    leaf = name.removeprefix(prefix)
    if (leaf == name or not leaf or len(name) > 256
            or any(char in leaf for char in "\\/\0")):
        raise ValueError("expected a local launcher pipe name")


def _error(code: int) -> OSError:
    if code in (_BROKEN_PIPE, _PIPE_NOT_CONNECTED, _NO_DATA):
        return BrokenPipeError("launcher pipe disconnected")
    error = ctypes.WinError(code)
    # Only CreateFileW reporting ERROR_FILE_NOT_FOUND means no existing owner.
    if isinstance(error, FileNotFoundError):
        return OSError(str(error))
    return error


class Pipe:
    def __init__(self, handle: int):
        self._handle: int | None = handle

    def read(self) -> bytes | None:
        data = ctypes.create_string_buffer(_LIMIT)
        count = DWORD()
        if _kernel().ReadFile(self._handle, data, _LIMIT, ctypes.byref(count), None):
            return data.raw[:count.value]
        code = ctypes.get_last_error()
        if code == _NO_DATA:  # In NOWAIT mode an empty queue is not EOF.
            return None
        if code == _MORE_DATA:
            raise ValueError("oversize launcher pipe message")
        raise _error(code)

    def write(self, data: bytes) -> None:
        if len(data) > _LIMIT:
            raise ValueError("oversize launcher pipe message")
        count = DWORD()
        if not _kernel().WriteFile(self._handle, data, len(data), ctypes.byref(count), None):
            raise _error(ctypes.get_last_error())
        # A NOWAIT message pipe can succeed with zero bytes when full.
        if count.value != len(data):
            raise OSError("short launcher pipe write")

    def close(self) -> None:
        if self._handle is not None:
            handle, self._handle = self._handle, None
            if not _kernel().CloseHandle(handle):
                raise _error(ctypes.get_last_error())


class Server(Pipe):
    def connected(self) -> bool:
        # A successful NOWAIT call after disconnect just starts listening.
        if _kernel().ConnectNamedPipe(self._handle, None):
            return False
        code = ctypes.get_last_error()
        if code == _PIPE_CONNECTED:
            return True
        if code == _PIPE_LISTENING:
            return False
        if code in (_NO_DATA, _BROKEN_PIPE, _PIPE_NOT_CONNECTED):
            self.reset()
            return False
        raise _error(code)

    def reset(self) -> None:
        if not _kernel().DisconnectNamedPipe(self._handle):
            code = ctypes.get_last_error()
            if code != _PIPE_NOT_CONNECTED:
                raise _error(code)


def listen(name: str) -> Server:
    _local(name)
    with storage.private_attributes(directory=False) as attributes:
        handle = _kernel().CreateNamedPipeW(
            name, _PIPE_ACCESS_DUPLEX | _FILE_FLAG_FIRST_PIPE_INSTANCE,
            _MODE | _PIPE_TYPE_MESSAGE | _PIPE_REJECT_REMOTE_CLIENTS,
            1, _LIMIT, _LIMIT, 0, attributes,
        )
        if handle == _INVALID_HANDLE:
            raise _error(ctypes.get_last_error())
    return Server(handle)


def connect(name: str) -> Pipe:
    _local(name)
    handle = _kernel().CreateFileW(
        name, _GENERIC_READ_WRITE, 0, None, _OPEN_EXISTING,
        _SECURITY_SQOS_PRESENT | _SECURITY_ANONYMOUS, None,
    )
    if handle == _INVALID_HANDLE:
        code = ctypes.get_last_error()
        if code == _FILE_NOT_FOUND:
            raise FileNotFoundError("no launcher pipe")
        raise _error(code)
    client = Pipe(handle)
    try:
        storage.verify_handle_owner(handle)
        mode = DWORD(_MODE)
        if not _kernel().SetNamedPipeHandleState(handle, ctypes.byref(mode), None, None):
            raise _error(ctypes.get_last_error())
        return client
    except BaseException as error:
        client.close()
        if isinstance(error, FileNotFoundError):
            raise OSError("could not verify launcher pipe owner") from error
        raise
