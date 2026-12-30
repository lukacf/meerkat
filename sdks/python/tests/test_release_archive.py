"""The auto-download reads one archive shape, in pieces, on a host that can run it.

``sdks/test-fixtures/release-archives`` holds small archives and a manifest
that states, for each, whether an installer takes it. The TypeScript SDK's
suite and the release digest stamp's test run over the same files, so the
three readers are held to one verdict per archive. Nothing here touches the
network.
"""

from __future__ import annotations

import errno
import hashlib
import importlib.util
import io
import json
import logging
import os
import sys
import tarfile
import tracemalloc
from pathlib import Path
from unittest.mock import patch

import pytest

import meerkat.client as client_module
from meerkat import _release_archive, _rkat_rpc_digests
from meerkat._release_archive import ReleaseArchiveError, extract_release_binary
from meerkat.client import MeerkatClient
from meerkat.errors import BinaryIntegrityError, MeerkatError
from meerkat.generated.types import CONTRACT_VERSION

from .test_binary_integrity import RELEASE_URL, _CannedHttps

FIXTURES = Path(__file__).resolve().parents[2] / "test-fixtures" / "release-archives"
MANIFEST = json.loads((FIXTURES / "manifest.json").read_text(encoding="utf-8"))
ARCHIVES = MANIFEST["archives"]
TARGETS = {"tar.gz": "x86_64-unknown-linux-gnu", "zip": "x86_64-pc-windows-msvc"}
MIB = 1024 * 1024


def sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def row_id(row: dict) -> str:
    return row["file"]


def test_the_manifest_lists_both_verdicts_for_both_kinds():
    assert MANIFEST["schema"] == 1
    seen = {(row["kind"], row["verdict"]) for row in ARCHIVES}
    assert seen == {
        ("tar.gz", "accepted"),
        ("tar.gz", "refused"),
        ("zip", "accepted"),
        ("zip", "refused"),
    }
    assert len({row["file"] for row in ARCHIVES}) == len(ARCHIVES)


@pytest.mark.parametrize("row", ARCHIVES, ids=row_id)
def test_every_fixture_is_the_file_the_manifest_names(row):
    assert sha256((FIXTURES / row["file"]).read_bytes()) == row["sha256"]


@pytest.mark.parametrize("row", ARCHIVES, ids=row_id)
def test_the_reader_reaches_the_verdict_the_manifest_states(row, tmp_path):
    destination = tmp_path / row["binary_name"]

    if row["verdict"] == "accepted":
        digest = extract_release_binary(
            FIXTURES / row["file"], row["kind"], row["binary_name"], destination, row["member_cap"]
        )
        assert digest == row["binary_sha256"]
        assert sha256(destination.read_bytes()) == row["binary_sha256"]
        return

    with pytest.raises(ReleaseArchiveError):
        extract_release_binary(
            FIXTURES / row["file"], row["kind"], row["binary_name"], destination, row["member_cap"]
        )


class Served:
    """One fixture served as this SDK version's release archive, and pinned."""

    def __init__(self, monkeypatch, tmp_path: Path, row: dict):
        self.row = row
        self.archive = (FIXTURES / row["file"]).read_bytes()
        self.target = TARGETS[row["kind"]]
        self.asset = f"rkat-rpc-{CONTRACT_VERSION}-{self.target}.{row['kind']}"
        self.requests = 0
        self.cache_root = tmp_path / "cache"
        self._monkeypatch = monkeypatch
        monkeypatch.delenv("MEERKAT_BIN_PATH", raising=False)
        monkeypatch.setattr(client_module, "_MEERKAT_BINARY_CACHE_ROOT", self.cache_root)
        monkeypatch.setattr(client_module, "_RKAT_RPC_BINARY_MAX_BYTES", row["member_cap"])
        monkeypatch.setattr(
            MeerkatClient,
            "_platform_target",
            staticmethod(lambda system=None, machine=None: (self.target, row["kind"], row["binary_name"])),
        )
        monkeypatch.setattr(MeerkatClient, "_host_libc", staticmethod(lambda: ("glibc", (2, 39))))
        monkeypatch.setattr(MeerkatClient, "_fetch_rkat_rpc_archive", staticmethod(self._fetch))
        self.pin(self.archive)

    def pin(self, archive: bytes) -> None:
        """Pin ``archive`` as the release archive, with the binary its row holds."""
        table = {
            "version": CONTRACT_VERSION,
            "archives": {
                self.target: {
                    "asset": self.asset,
                    "archive_sha256": sha256(archive),
                    # A refused row holds no binary to pin; any digest serves.
                    "binary_sha256": self.row.get(
                        "binary_sha256",
                        next(r["binary_sha256"] for r in ARCHIVES if r["verdict"] == "accepted"),
                    ),
                }
            },
        }
        self._monkeypatch.setattr(_rkat_rpc_digests, "RKAT_RPC_DIGESTS", table)

    def _fetch(self, url: str, destination: Path) -> str:
        self.requests += 1
        destination.write_bytes(self.archive)
        return sha256(self.archive)

    @property
    def cache_dir(self) -> Path:
        return self.cache_root / f"v{CONTRACT_VERSION}" / self.target

    def cache_entries(self) -> list[str]:
        return sorted(p.name for p in self.cache_dir.iterdir()) if self.cache_dir.exists() else []


@pytest.mark.asyncio
@pytest.mark.parametrize("row", ARCHIVES, ids=row_id)
async def test_the_installer_reaches_the_verdict_the_manifest_states(row, monkeypatch, tmp_path):
    served = Served(monkeypatch, tmp_path, row)

    if row["verdict"] == "accepted":
        path = await MeerkatClient._download_rkat_rpc_binary()
        assert Path(path).name == row["binary_name"]
        assert sha256(Path(path).read_bytes()) == row["binary_sha256"]
        assert served.cache_entries() == [row["binary_name"]], "no staging leftovers"
        return

    with pytest.raises(MeerkatError) as excinfo:
        await MeerkatClient._download_rkat_rpc_binary()

    error = excinfo.value
    assert not isinstance(error, BinaryIntegrityError), "its digest matched; its shape is refused"
    assert error.code == "BINARY_DOWNLOAD_FAILED"
    assert served.asset in error.message
    assert "Nothing was installed" in error.message
    assert served.cache_entries() == [], "nothing is installed and nothing is left behind"


@pytest.mark.asyncio
@pytest.mark.parametrize(
    "row",
    [r for r in ARCHIVES if r["file"] in ("tar-two-members.tar.gz", "zip-two-members.zip")],
    ids=row_id,
)
async def test_a_wrong_digest_is_refused_before_the_archive_is_opened(row, monkeypatch, tmp_path):
    served = Served(monkeypatch, tmp_path, row)
    served.pin(b"the archive this package was built for")

    def opened(*_args, **_kwargs):
        raise AssertionError("an archive whose digest is wrong must not be opened")

    with patch.object(_release_archive, "extract_release_binary", opened):
        with pytest.raises(BinaryIntegrityError) as excinfo:
            await MeerkatClient._download_rkat_rpc_binary()

    assert excinfo.value.actual_sha256 == sha256(served.archive)
    assert served.cache_entries() == []


# -- Neither the download nor the binary is held whole -------------------------


def _size_through_a_handle(path: Path) -> int:
    """What a writer has put into ``path`` so far, as a handle of its own
    sees it; a size read by name is not asked to keep up with an open writer
    on every file system."""
    with path.open("rb") as probe:
        return probe.seek(0, os.SEEK_END)


class _GeneratedBody(io.RawIOBase):
    """A body of ``total`` bytes that exists only one read at a time."""

    def __init__(self, total: int, watched: Path):
        self.remaining = total
        self.watched = watched
        self.sizes: list[int] = []
        self.on_disk_at_last_read = 0

    def read(self, size=-1):
        self.sizes.append(size)
        if self.watched.exists():
            self.on_disk_at_last_read = _size_through_a_handle(self.watched)
        count = min(size, self.remaining)
        self.remaining -= count
        return b"\x5a" * count


def _traced_download(monkeypatch, destination: Path, total: int):
    """Download a generated body of ``total`` bytes to ``destination``:
    its digest, the peak of traced memory during the call, and the body."""
    body = _GeneratedBody(total, destination)
    _CannedHttps(monkeypatch, {RELEASE_URL: (200, None, body, {"Content-Length": str(total)})})
    tracemalloc.start()
    try:
        digest = MeerkatClient._fetch_rkat_rpc_archive(RELEASE_URL, destination)
        _current, peak = tracemalloc.get_traced_memory()
    finally:
        tracemalloc.stop()
    return digest, peak, body


def test_the_download_goes_to_disk_in_pieces_and_is_never_held_whole(monkeypatch, tmp_path):
    piece = client_module._RKAT_RPC_DOWNLOAD_PIECE_BYTES
    # What a download whose body is one piece costs. The request and the copy
    # of a piece cost what the platform makes them cost (the whole call peaks
    # at 0.33 MiB on Linux and passed 1.1 MiB on Windows); the row is about
    # what 127 further pieces add to it.
    _digest, one_piece, _body = _traced_download(monkeypatch, tmp_path / "one-piece", piece)

    total = 8 * MIB
    destination = tmp_path / "download"
    digest, peak, body = _traced_download(monkeypatch, destination, total)

    assert destination.stat().st_size == total
    expected = hashlib.sha256()
    for _ in range(total // MIB):
        expected.update(b"\x5a" * MIB)
    assert digest == expected.hexdigest()
    assert max(body.sizes) <= piece, "no read asks for more than one piece"
    assert len(body.sizes) > total // piece, "the body is read piece by piece"
    assert body.on_disk_at_last_read >= total - 2 * piece, "earlier pieces are on disk already"
    assert peak < one_piece + 4 * piece, (
        f"the 8 MiB body peaked at {peak} bytes of memory, a body of one piece at {one_piece}"
    )


def _tar_gz_of_zeros(path: Path, name: str, size: int) -> None:
    with tarfile.open(path, "w:gz", format=tarfile.USTAR_FORMAT) as archive:
        member = tarfile.TarInfo(name)
        member.size = size
        member.mode = 0o755
        archive.addfile(member, _Zeros(size))


class _Zeros(io.RawIOBase):
    def __init__(self, total: int):
        self.remaining = total

    def read(self, size=-1):
        count = self.remaining if size is None or size < 0 else min(size, self.remaining)
        self.remaining -= count
        return b"\x00" * count


def test_the_binary_is_copied_in_pieces_and_is_never_held_whole(tmp_path):
    total = 8 * MIB
    archive = tmp_path / "rkat-rpc.tar.gz"
    _tar_gz_of_zeros(archive, "rkat-rpc", total)
    destination = tmp_path / "rkat-rpc"

    tracemalloc.start()
    try:
        digest = extract_release_binary(archive, "tar.gz", "rkat-rpc", destination, 16 * MIB)
        _current, peak = tracemalloc.get_traced_memory()
    finally:
        tracemalloc.stop()

    assert destination.stat().st_size == total
    assert digest == sha256(b"\x00" * total)
    assert peak < MIB, f"the 8 MiB binary peaked at {peak} bytes of memory"


def _fixture_generator():
    """The module that writes the shared fixtures. Its builders make the
    archives that are too large to commit."""
    spec = importlib.util.spec_from_file_location(
        "release_archive_fixtures", FIXTURES / "generate.py"
    )
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def test_a_tail_after_the_deflate_stream_is_refused_without_being_collected(tmp_path):
    # The entry's packed size covers its deflate stream and 8 MiB after it. A
    # reader that keeps feeding the inflater once the stream has ended
    # collects that tail in memory before it refuses.
    generator = _fixture_generator()
    tail = 8 * MIB
    archive = tmp_path / "rkat-rpc.zip"
    archive.write_bytes(
        generator.zip_archive(
            [generator.zip_entry(b"rkat-rpc.exe", generator.BINARY, slack=b"\x00" * tail)]
        )
    )

    tracemalloc.start()
    try:
        with pytest.raises(
            ReleaseArchiveError, match="followed by data the archive does not declare"
        ):
            extract_release_binary(archive, "zip", "rkat-rpc.exe", tmp_path / "out", MIB)
        _current, peak = tracemalloc.get_traced_memory()
    finally:
        tracemalloc.stop()

    assert peak < MIB, f"the {tail}-byte tail peaked at {peak} bytes of memory"


# -- What cannot be written is the destination's fault, not the archive's -------


class _RefusesWrites(io.RawIOBase):
    def writable(self) -> bool:
        return True

    def write(self, _data) -> int:
        raise OSError(errno.ENOSPC, "No space left on device")


class _FullDisk:
    """A destination that opens and then takes no byte, as on a full disk."""

    def __init__(self, path: Path):
        self._path = path

    def __str__(self) -> str:
        return str(self._path)

    def open(self, mode: str):
        assert mode == "wb"
        return _RefusesWrites()


@pytest.mark.parametrize(
    "row",
    [r for r in ARCHIVES if r["file"] in ("tar-root-member.tar.gz", "zip-root-member.zip")],
    ids=row_id,
)
@pytest.mark.parametrize("fault", ["cannot be opened", "takes no byte"])
def test_a_destination_that_cannot_be_written_is_not_reported_as_the_archive(
    row, fault, tmp_path
):
    destination = (
        tmp_path / "no-such-directory" / row["binary_name"]
        if fault == "cannot be opened"
        else _FullDisk(tmp_path / row["binary_name"])
    )

    with pytest.raises(_release_archive.ReleaseBinaryWriteError) as excinfo:
        extract_release_binary(
            FIXTURES / row["file"], row["kind"], row["binary_name"], destination, row["member_cap"]
        )

    error = excinfo.value
    assert not isinstance(error, ReleaseArchiveError), "the archive is not at fault"
    assert str(error.destination) == str(destination)
    assert isinstance(error.error, OSError)


@pytest.mark.skipif(not os.path.exists("/dev/full"), reason="needs /dev/full")
@pytest.mark.parametrize(
    "file",
    [
        # A short binary stays in the writer's buffer and fails when the file
        # is closed; a long one fails at a write.
        "tar-root-member.tar.gz",
        "zip-root-member.zip",
        "tar-long-member.tar.gz",
        "zip-long-member.zip",
    ],
)
def test_a_full_disk_is_not_reported_as_the_archive(file):
    row = next(r for r in ARCHIVES if r["file"] == file)
    destination = Path("/dev/full")

    with pytest.raises(_release_archive.ReleaseBinaryWriteError) as excinfo:
        extract_release_binary(
            FIXTURES / file, row["kind"], row["binary_name"], destination, row["member_cap"]
        )

    assert excinfo.value.destination == destination
    assert excinfo.value.error.errno == errno.ENOSPC


def _full_disk(_archive, _archive_ext, _binary_name, destination, _max_bytes):
    raise _release_archive.ReleaseBinaryWriteError(
        destination, OSError(errno.ENOSPC, "No space left on device")
    )


@pytest.mark.asyncio
async def test_a_binary_that_cannot_be_staged_says_what_could_not_be_written_and_where(
    monkeypatch, tmp_path
):
    row = next(r for r in ARCHIVES if r["file"] == "tar-root-member.tar.gz")
    served = Served(monkeypatch, tmp_path, row)
    monkeypatch.setattr(_release_archive, "extract_release_binary", _full_disk)

    with pytest.raises(MeerkatError) as excinfo:
        await MeerkatClient._download_rkat_rpc_binary()

    error = excinfo.value
    assert not isinstance(error, BinaryIntegrityError)
    assert error.code == "BINARY_DOWNLOAD_FAILED"
    assert "could not be written" in error.message
    assert "No space left on device" in error.message
    assert str(served.cache_dir) in error.message, "it says where"
    assert "is not an archive this SDK installs" not in error.message
    assert "Nothing was installed" in error.message
    assert served.cache_entries() == []


# -- A staging directory that cannot be removed fails nothing -------------------


def _held(path, *_args, **_kwargs):
    raise PermissionError(errno.EACCES, "a file in it is still held", str(path))


@pytest.mark.asyncio
async def test_a_finished_install_is_kept_when_its_staging_directory_cannot_be_removed(
    monkeypatch, tmp_path, caplog
):
    row = next(r for r in ARCHIVES if r["file"] == "tar-root-member.tar.gz")
    served = Served(monkeypatch, tmp_path, row)
    monkeypatch.setattr(client_module.shutil, "rmtree", _held)

    with caplog.at_level(logging.WARNING, logger="meerkat.client"):
        path = await MeerkatClient._download_rkat_rpc_binary()

    assert sha256(Path(path).read_bytes()) == row["binary_sha256"]
    left = [name for name in served.cache_entries() if name != row["binary_name"]]
    assert len(left) == 1 and left[0].startswith(".download-"), left
    assert any(left[0] in record.getMessage() for record in caplog.records), (
        "the warning names the directory that was left"
    )


@pytest.mark.asyncio
async def test_a_refusal_is_not_replaced_by_a_staging_directory_that_cannot_be_removed(
    monkeypatch, tmp_path
):
    row = next(r for r in ARCHIVES if r["file"] == "tar-two-members.tar.gz")
    served = Served(monkeypatch, tmp_path, row)
    monkeypatch.setattr(client_module.shutil, "rmtree", _held)

    with pytest.raises(MeerkatError) as excinfo:
        await MeerkatClient._download_rkat_rpc_binary()

    assert excinfo.value.code == "BINARY_DOWNLOAD_FAILED"
    assert served.asset in excinfo.value.message
    assert "Nothing was installed" in excinfo.value.message


@pytest.mark.asyncio
async def test_the_removal_of_the_staging_directory_is_tried_again(monkeypatch, tmp_path, caplog):
    # On Windows another program can hold a file that was just written for a
    # moment. A removal that fails twice and then succeeds leaves nothing
    # behind and warns of nothing.
    row = next(r for r in ARCHIVES if r["file"] == "tar-root-member.tar.gz")
    served = Served(monkeypatch, tmp_path, row)
    remove = client_module.shutil.rmtree
    tried: list[str] = []

    def held_twice(path, *args, **kwargs):
        tried.append(str(path))
        if len(tried) < 3:
            raise PermissionError(errno.EACCES, "a file in it is still held", str(path))
        return remove(path, *args, **kwargs)

    monkeypatch.setattr(client_module.shutil, "rmtree", held_twice)

    with caplog.at_level(logging.WARNING, logger="meerkat.client"):
        path = await MeerkatClient._download_rkat_rpc_binary()

    assert sha256(Path(path).read_bytes()) == row["binary_sha256"]
    assert len(tried) == 3 and len(set(tried)) == 1, tried
    assert served.cache_entries() == [row["binary_name"]], "no staging leftovers"
    assert [r for r in caplog.records if r.name == "meerkat.client"] == []


# -- A host that cannot run the release binary is told so, before any download --


LINUX = ("x86_64-unknown-linux-gnu", "tar.gz", "rkat-rpc")
MACOS = ("aarch64-apple-darwin", "tar.gz", "rkat-rpc")


def _no_download(*_args, **_kwargs):
    raise AssertionError("a host that cannot run the binary must not download it")


@pytest.fixture
def linux_host(monkeypatch, tmp_path):
    monkeypatch.delenv("MEERKAT_BIN_PATH", raising=False)
    monkeypatch.setattr(client_module, "_MEERKAT_BINARY_CACHE_ROOT", tmp_path / "cache")
    monkeypatch.setattr(
        MeerkatClient, "_platform_target", staticmethod(lambda system=None, machine=None: LINUX)
    )
    monkeypatch.setattr(MeerkatClient, "_fetch_rkat_rpc_archive", staticmethod(_no_download))


@pytest.mark.asyncio
@pytest.mark.parametrize(
    ("libc", "found"),
    [(("musl", None), "musl"), (("glibc", (2, 28)), "glibc 2.28"), (("glibc", (2, 30)), "glibc 2.30")],
    ids=["musl", "glibc-2.28", "glibc-2.30"],
)
async def test_a_linux_host_below_the_glibc_floor_is_refused_with_what_to_do(
    linux_host, monkeypatch, libc, found
):
    monkeypatch.setattr(MeerkatClient, "_host_libc", staticmethod(lambda: libc))

    with pytest.raises(MeerkatError) as excinfo:
        await MeerkatClient._download_rkat_rpc_binary()

    error = excinfo.value
    assert error.code == "UNSUPPORTED_PLATFORM"
    assert found in error.message
    assert "glibc 2.31 or newer" in error.message
    # What the developer can do about it. The SDK runs only a binary of its
    # own version, so the advice names that version.
    assert f"cargo install meerkat-rpc --version {CONTRACT_VERSION}" in error.message
    assert "debian:bookworm-slim" in error.message
    assert "PATH" in error.message and "MEERKAT_BIN_PATH" in error.message


@pytest.mark.asyncio
@pytest.mark.parametrize(
    "libc",
    [("glibc", (2, 31)), ("glibc", (2, 39)), ("glibc", (3, 0)), ("glibc", None), (None, None)],
    ids=["glibc-2.31", "glibc-2.39", "glibc-3.0", "glibc-unknown-version", "unknown"],
)
async def test_a_host_at_the_floor_or_one_that_cannot_be_told_is_not_refused(
    linux_host, monkeypatch, libc
):
    monkeypatch.setattr(MeerkatClient, "_host_libc", staticmethod(lambda: libc))

    # It gets as far as the pinned digests: a source tree pins none.
    with pytest.raises(MeerkatError) as excinfo:
        await MeerkatClient._download_rkat_rpc_binary()

    assert excinfo.value.code == "BINARY_DIGEST_UNAVAILABLE"


@pytest.mark.asyncio
async def test_a_host_that_is_not_linux_is_not_asked_for_its_libc(monkeypatch, tmp_path):
    def asked():
        raise AssertionError("only a Linux target has a glibc floor")

    monkeypatch.delenv("MEERKAT_BIN_PATH", raising=False)
    monkeypatch.setattr(client_module, "_MEERKAT_BINARY_CACHE_ROOT", tmp_path / "cache")
    monkeypatch.setattr(
        MeerkatClient, "_platform_target", staticmethod(lambda system=None, machine=None: MACOS)
    )
    monkeypatch.setattr(MeerkatClient, "_host_libc", staticmethod(asked))

    with pytest.raises(MeerkatError) as excinfo:
        await MeerkatClient._download_rkat_rpc_binary()

    assert excinfo.value.code == "BINARY_DIGEST_UNAVAILABLE"


@pytest.mark.asyncio
async def test_a_refused_host_preserves_platform_advice_with_only_rkat_on_path(
    linux_host, monkeypatch
):
    monkeypatch.setattr(MeerkatClient, "_host_libc", staticmethod(lambda: ("musl", None)))

    def which_only_legacy(command: str):
        return "/usr/local/bin/rkat" if command == "rkat" else None

    with patch("meerkat.client.shutil.which", side_effect=which_only_legacy):
        with pytest.raises(MeerkatError) as excinfo:
            await MeerkatClient()._resolve_rkat_binary("rkat-rpc")

    assert excinfo.value.code == "UNSUPPORTED_PLATFORM"
    assert "musl" in excinfo.value.message
    assert f"cargo install meerkat-rpc --version {CONTRACT_VERSION}" in excinfo.value.message


@pytest.mark.skipif(not sys.platform.startswith("linux"), reason="reads this Linux host")
def test_this_linux_host_reports_a_libc_the_check_can_judge():
    family, version = MeerkatClient._host_libc()

    assert family in ("glibc", "musl", None)
    if family == "glibc":
        assert version is not None and version >= (2, 17), version
        assert os.confstr("CS_GNU_LIBC_VERSION").startswith("glibc ")
