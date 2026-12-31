"""Cooperative stop for one Windows Task Scheduler worker. No process signals."""
from __future__ import annotations

from contextlib import contextmanager
import ctypes as c
from ctypes.wintypes import BOOL, DWORD, HANDLE, LPCWSTR, LPVOID
from functools import cache
import hashlib
import sys
from uuid import UUID

from . import windows_launcher_storage as storage


@cache
def _kernel():
    if sys.platform != "win32":
        raise OSError("Windows service stop events require Windows.")
    kernel = c.WinDLL("kernel32", use_last_error=True, winmode=0x800)

    def bind(name, result, *args):
        function = getattr(kernel, name)
        function.argtypes = args
        function.restype = result

    bind("CreateEventW", HANDLE, c.POINTER(storage.SECURITY_ATTRIBUTES), BOOL, BOOL, LPCWSTR)
    bind("OpenEventW", HANDLE, DWORD, BOOL, LPCWSTR)
    bind("WaitForSingleObject", DWORD, HANDLE, DWORD)
    bind("SetEvent", BOOL, HANDLE)
    bind("CloseHandle", BOOL, HANDLE)
    return kernel


def _name(label: str, instance: str, pid: int) -> str:
    prefix = "ai.mobkit.launch."
    if (type(label) is not str or not label.startswith(prefix)
            or str(UUID(label[len(prefix):])) != label[len(prefix):]
            or type(instance) is not str or str(UUID(instance)) != instance
            or type(pid) is not int or not 0 < pid <= 0xFFFFFFFF):
        raise ValueError("Expected an exact deployment label, scheduler instance and process ID.")
    # A scheduler worker can run in another logon session of the same user.
    identity = f"{storage.user_sid()}\0{label}\0{instance}\0{pid}"
    return "Global\\Meerkat-Forge-Stop-" + hashlib.sha256(identity.encode("ascii")).hexdigest()


def _verify_owner(handle: int):
    # Named events are SE_KERNEL_OBJECT, unlike launcher pipes (SE_FILE_OBJECT).
    api = storage._api()
    owner, descriptor = LPVOID(), LPVOID()
    status = api.GetSecurityInfo(handle, 6, 1, c.byref(owner), None, None, None, c.byref(descriptor))
    if status:
        raise storage._error(status)
    try:
        if not descriptor or not owner or storage._sid_text(owner) != storage.user_sid():
            raise ValueError("The Windows service stop event has an unexpected owner.")
    finally:
        api.LocalFree(descriptor)


@contextmanager
def create_stop_event(label: str, instance: str, pid: int):
    """Register a fresh manual-reset event and yield a nonblocking stop check."""
    name = _name(label, instance, pid)
    kernel = _kernel()
    with storage.private_attributes(directory=False) as attributes:
        c.set_last_error(0)
        handle = kernel.CreateEventW(attributes, True, False, name)
        error = c.get_last_error()
        if not handle:
            raise storage._error(error)
    try:
        if error == 183:  # ERROR_ALREADY_EXISTS. Never adopt or reset another event.
            raise FileExistsError("The Windows service stop event already exists.")
        if error:
            raise storage._error(error)

        def poll() -> bool:
            if handle is None:
                raise ValueError("The Windows service stop event is closed.")
            status = kernel.WaitForSingleObject(handle, 0)
            if status == 0:  # WAIT_OBJECT_0
                return True
            if status == 258:  # WAIT_TIMEOUT
                return False
            if status == 0xFFFFFFFF:  # WAIT_FAILED
                raise storage._error(c.get_last_error())
            raise OSError("Unexpected Windows service stop event status.")

        yield poll
    finally:
        closing, handle = handle, None
        storage._check(kernel.CloseHandle(closing))


def signal_stop(label: str, instance: str, pid: int) -> None:
    """Request graceful shutdown. Only an absent registration is retryable."""
    try:
        name = _name(label, instance, pid)
        kernel = _kernel()
        handle = kernel.OpenEventW(0x20002, False, name)  # READ_CONTROL | EVENT_MODIFY_STATE
    except FileNotFoundError as error:
        raise OSError("Could not initialize the Windows stop request.") from error
    if not handle:
        error = c.get_last_error()
        if error == 2:  # ERROR_FILE_NOT_FOUND
            raise FileNotFoundError("The Windows service stop event is absent.")
        raise storage._error(error)
    try:
        _verify_owner(handle)
        storage._check(kernel.SetEvent(handle))
    finally:
        storage._check(kernel.CloseHandle(handle))
