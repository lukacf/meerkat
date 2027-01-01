"""Check reviewed Windows x64 Forge tools offline. Only Windows can stage copies.

Supply the three independent SHA-256 pins from one reviewed build. This checks
bytes and image headers only. The caller owns provenance, the native command
checks and disposal of the scratch bundle on any failure.
"""
from contextlib import contextmanager, ExitStack
import ctypes
import hashlib
import os
from pathlib import Path
import re
import stat
import struct

from launchkit import meta_host_startup as startup, source_colony, windows_private_storage as storage


def _check_image(data: bytes, name: str) -> None:
    offset = int.from_bytes(data[60:64], "little")
    if data[:2] != b"MZ" or offset < 64 or offset + 26 > len(data):
        raise ValueError(f"Missing PE header for {name}.")
    signature, machine, sections, optional, flags, magic = struct.unpack_from("<4sHH12xHHH", data, offset)
    # AMD64, executable image, no DLL, PE32+ and a bounded section table.
    if (signature != b"PE\0\0" or machine != 0x8664 or flags & 0x2002 != 2
            or magic != 0x20B or optional < 112 or not 1 <= sections <= 96
            or offset + 24 + optional + 40 * sections > len(data)):
        raise ValueError(f"Expected a Windows AMD64 executable for {name}.")


def _input(path: Path, digest: str) -> bytes:
    # Cargo outputs can be hard-linked into its cache. Copy the verified
    # bytes, never the link or the build directory's access policy.
    with ExitStack() as held:
        if os.name == "nt":
            held.enter_context(storage._parents(path))
            handle = held.enter_context(storage._open_file(path, read=True))
            storage.win.verify_handle_owner(handle)
            win = storage.win
            info = win._FileAttributeTagInfo()
            win._check(win._api().GetFileInformationByHandleEx(handle, 9, ctypes.byref(info), ctypes.sizeof(info)))
            if win._api().GetFileType(handle) != 1 or info.FileAttributes & stat.FILE_ATTRIBUTE_REPARSE_POINT:
                raise ValueError("Expected a local disk file without redirection.")
            source = held.enter_context(path.open("rb"))
        else:
            startup._path(path)
            fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
            source = held.enter_context(os.fdopen(fd, "rb"))
        info = os.fstat(source.fileno())
        if (not stat.S_ISREG(info.st_mode) or not 0 < info.st_size <= startup.MAX_BINARY_BYTES
                or os.name != "nt" and info.st_uid != os.getuid()):
            raise ValueError(f"Expected a bounded, owned tool for {path.name}.")
        data = source.read(info.st_size + 1)
        if len(data) != info.st_size or hashlib.sha256(data).hexdigest() != digest:
            raise ValueError(f"Windows build input differs from its pin: {path.name}")
        _check_image(data, path.name)
        return data


def _new_bin(path: Path):
    if os.name != "nt":
        raise ValueError("Private Windows staging requires Windows.")
    return storage.hold_private_directory(path, create=True, exclusive=True)


def _pins(pins: dict[str, str]) -> dict[str, str]:
    pins = dict(pins)
    if (pins.keys() != source_colony.TARGETS.keys()
            or any(not isinstance(pin, str) or not re.fullmatch("[0-9a-f]{64}", pin) for pin in pins.values())
            or len(set(pins.values())) != len(pins)):
        raise ValueError("Supply a distinct SHA-256 for each of the three Windows tools.")
    return pins


@contextmanager
def staged(source: Path, pins: dict[str, str], *, stage_bin: Path):
    """Hold the bin directory, ancestors and verified files through the caller's probes."""
    pins = _pins(pins)
    with ExitStack() as held:
        held.enter_context(_new_bin(stage_bin))
        handles = {}
        for name in source_colony.TARGETS:
            path = stage_bin / f"{name}.exe"
            storage.create_private(path, _input(source / path.name, pins[name]))
            handles[path] = held.enter_context(storage._open_file(path, read=True))
        identities = {}
        for path in handles:
            data, identities[path] = storage.read_private(path, limit=startup.MAX_BINARY_BYTES)
            if hashlib.sha256(data).hexdigest() != pins[path.stem]:
                raise ValueError(f"Staged Windows tool differs from its pin: {path.name}")
            del data

        def check():
            if {p.name for p in stage_bin.iterdir()} != {p.name for p in handles}:
                raise ValueError("Unexpected private Windows tool inventory.")
            for path, handle in handles.items():
                if storage._identity(handle, directory=False, private=True) != identities[path]:
                    raise ValueError(f"Staged Windows tool changed: {path.name}")

        check()
        yield
        check()


def prepare(source: Path, pins: dict[str, str], *, stage_bin: Path | None = None) -> None:
    """Read only the named Cargo outputs. Optionally populate a fresh private bin directory."""
    if stage_bin is None:
        for name, digest in _pins(pins).items():
            _input(source / f"{name}.exe", digest)
    else:
        with staged(source, pins, stage_bin=stage_bin):
            pass
