"""Offline producer checks with inert headers. No tool is executed."""
from contextlib import contextmanager
import hashlib
from importlib import util
import os
from pathlib import Path
import struct

import pytest


SCRIPT = Path(__file__).resolve().parents[2] / "scripts/colony_windows_tools.py"
spec = util.spec_from_file_location("colony_windows_tools", SCRIPT)
tools = util.module_from_spec(spec)
spec.loader.exec_module(tools)


def image(label, *, machine=0x8664, flags=0x22, magic=0x20B):
    header = bytearray(128 + 24 + 240 + 40)
    header[:2] = b"MZ"
    struct.pack_into("<I", header, 60, 128)
    struct.pack_into("<4sHH12xHHH", header, 128, b"PE\0\0", machine, 1, 240, flags, magic)
    return bytes(header) + label.encode()


@pytest.fixture
def inputs(tmp_path):
    source = tmp_path / "Cargo outputs"
    source.mkdir()
    pins = {}
    for name in ("rpc_gateway", "meerkat-colony", "meerkat-connect"):
        data = image(name)
        (source / f"{name}.exe").write_bytes(data)
        pins[name] = hashlib.sha256(data).hexdigest()
    return source, pins


def test_cargo_links_are_input_only(inputs, tmp_path):
    source, pins = inputs
    (source / "cached").hardlink_to(source / "rpc_gateway.exe")
    (source / "unrelated.pdb").write_bytes(b"ignored")
    tools.prepare(source, pins)
    assert list(tmp_path.iterdir()) == [source]


def test_checked_tool_obeys_the_materialized_file_bound(inputs, monkeypatch):
    monkeypatch.setattr(tools.startup, "MAX_BINARY_BYTES", 64)
    with pytest.raises(ValueError, match="bounded"):
        tools.prepare(*inputs)


@pytest.mark.parametrize("change", ["missing", "extra", "uppercase", "duplicate", "swapped", "changed", "absent"])
def test_tool_set_and_exact_pins(inputs, change):
    source, pins = inputs
    path = source / "meerkat-colony.exe"
    if change == "missing":
        del pins["rpc_gateway"]
    elif change == "extra":
        pins["unexpected"] = "a" * 64
    elif change == "uppercase":
        pins["rpc_gateway"] = pins["rpc_gateway"].upper()
    elif change == "duplicate":
        pins["meerkat-colony"] = pins["meerkat-connect"]
        path.write_bytes(image("meerkat-connect"))
    elif change == "swapped":
        pins["meerkat-colony"], pins["meerkat-connect"] = pins["meerkat-connect"], pins["meerkat-colony"]
    elif change == "changed":
        path.write_bytes(image("meerkat-colonX"))
    else:
        path.unlink()
    with pytest.raises((OSError, ValueError)):
        tools.prepare(source, pins)


@pytest.mark.parametrize("data", [
    b"not PE", image("", machine=0xAA64), image("", machine=0x14C), image("", flags=0x2002),
    image("", flags=0), image("", magic=0x10B), image("")[:-1], image("")[:60] + b"\xff" * 4,
])
def test_wrong_target_or_truncated_image_even_with_correct_pin(inputs, data):
    source, pins = inputs
    (source / "rpc_gateway.exe").write_bytes(data)
    pins["rpc_gateway"] = hashlib.sha256(data).hexdigest()
    with pytest.raises(ValueError, match="PE header|AMD64"):
        tools.prepare(source, pins)


@pytest.mark.skipif(os.name == "nt", reason="Windows uses native private storage below")
def test_portable_check_cannot_claim_windows_staging(inputs, tmp_path):
    destination = tmp_path / "bin"
    with pytest.raises(ValueError, match="requires Windows"):
        tools.prepare(*inputs, stage_bin=destination)
    assert not destination.exists()


@pytest.mark.skipif(os.name == "nt", reason="Windows uses native private storage below")
@pytest.mark.parametrize("change", ["copy", "extra", "changed", "unreadable", "replaced", "probe-error"])
def test_staging_orchestration_with_storage_double(inputs, tmp_path, monkeypatch, change):
    destination = tmp_path / "bin"
    expected = {destination / f"{name}.exe" for name in inputs[1]}
    held = set()

    @contextmanager
    def directory(path):
        path.mkdir()
        yield path

    @contextmanager
    def hold(path, *, read):
        assert read
        held.add(path)
        try:
            yield path
        finally:
            held.remove(path)

    def create(path, data):
        with path.open("xb") as out:
            out.write(data)
        if change == "extra":
            (path.parent / "unexpected.dll").touch()

    def read(path, *, limit):
        assert held == expected and limit == tools.startup.MAX_BINARY_BYTES
        if change == "unreadable":
            raise PermissionError
        return (b"changed" if change == "changed" else path.read_bytes()), path.stat().st_size

    def identity(handle, *, directory, private):
        assert not directory and private and handle in held
        return handle.stat().st_size

    monkeypatch.setattr(tools, "_new_bin", directory)
    monkeypatch.setattr(tools.storage, "create_private", create)
    monkeypatch.setattr(tools.storage, "_open_file", hold)
    monkeypatch.setattr(tools.storage, "read_private", read)
    monkeypatch.setattr(tools.storage, "_identity", identity)

    def probe():
        with tools.staged(*inputs, stage_bin=destination):
            assert change in {"copy", "replaced", "probe-error"} and held == expected
            assert {p.name: p.read_bytes() for p in destination.iterdir()} == {
                f"{name}.exe": image(name) for name in inputs[1]}
            if change == "replaced":
                (destination / "meerkat-colony.exe").write_bytes(b"replaced")
            if change == "probe-error":
                raise RuntimeError("probe failed")

    if change == "copy":
        probe()
    else:
        with pytest.raises({"unreadable": PermissionError, "probe-error": RuntimeError}.get(change, ValueError)):
            probe()
    assert not held


@pytest.mark.skipif(os.name != "nt", reason="Requires native Windows storage and ACLs")
def test_private_windows_copies_are_independent_and_never_overwritten(inputs, tmp_path):
    source, pins = inputs
    destination = tmp_path / "bin"
    with tools.staged(source, pins, stage_bin=destination):
        for name in pins:
            with pytest.raises(OSError):
                (destination / f"{name}.exe").write_bytes(b"changed")
        with pytest.raises(OSError):
            destination.rename(tmp_path / "moved")
    with pytest.raises(FileExistsError):
        tools.prepare(source, pins, stage_bin=destination)
    with tools.storage.hold_private_directory(destination):
        for name in pins:
            (source / f"{name}.exe").write_bytes(b"changed")
            data, _ = tools.storage.read_private(destination / f"{name}.exe", limit=1024)
            assert data == image(name)
