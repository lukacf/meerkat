"""The auto-download reads one archive shape, in pieces, on a host that can run it.

``sdks/test-fixtures/release-archives`` holds small archives and a manifest
that states, for each, whether an installer takes it. The TypeScript SDK's
suite and the release digest stamp's test run over the same files, so the
three readers are held to one verdict per archive. Nothing here touches the
network.
"""

from __future__ import annotations

import hashlib
import io
import json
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
        """Pin ``archive`` as the release archive, with the fixtures' one binary."""
        table = {
            "version": CONTRACT_VERSION,
            "archives": {
                self.target: {
                    "asset": self.asset,
                    "archive_sha256": sha256(archive),
                    "binary_sha256": next(
                        r["binary_sha256"] for r in ARCHIVES if r["verdict"] == "accepted"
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


def test_the_download_goes_to_disk_in_pieces_and_is_never_held_whole(monkeypatch, tmp_path):
    total = 8 * MIB
    destination = tmp_path / "download"
    body = _GeneratedBody(total, destination)
    _CannedHttps(monkeypatch, {RELEASE_URL: (200, None, body, {"Content-Length": str(total)})})

    tracemalloc.start()
    try:
        digest = MeerkatClient._fetch_rkat_rpc_archive(RELEASE_URL, destination)
        _current, peak = tracemalloc.get_traced_memory()
    finally:
        tracemalloc.stop()

    assert destination.stat().st_size == total
    expected = hashlib.sha256()
    for _ in range(total // MIB):
        expected.update(b"\x5a" * MIB)
    assert digest == expected.hexdigest()
    piece = client_module._RKAT_RPC_DOWNLOAD_PIECE_BYTES
    assert max(body.sizes) <= piece, "no read asks for more than one piece"
    assert len(body.sizes) > total // piece, "the body is read piece by piece"
    assert body.on_disk_at_last_read >= total - 2 * piece, "earlier pieces are on disk already"
    assert peak < MIB, f"the 8 MiB body peaked at {peak} bytes of memory"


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
    # What the developer can do about it.
    assert "cargo install meerkat-rpc" in error.message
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
async def test_a_refused_host_still_runs_its_own_rkat(linux_host, monkeypatch):
    monkeypatch.setattr(MeerkatClient, "_host_libc", staticmethod(lambda: ("musl", None)))

    def which_only_legacy(command: str):
        return "/usr/local/bin/rkat" if command == "rkat" else None

    with patch("meerkat.client.shutil.which", side_effect=which_only_legacy):
        client = MeerkatClient()
        path, legacy = await client._resolve_rkat_binary("rkat-rpc")

    assert (path, legacy) == ("rkat", True)


@pytest.mark.skipif(not sys.platform.startswith("linux"), reason="reads this Linux host")
def test_this_linux_host_reports_a_libc_the_check_can_judge():
    family, version = MeerkatClient._host_libc()

    assert family in ("glibc", "musl", None)
    if family == "glibc":
        assert version is not None and version >= (2, 17), version
        assert os.confstr("CS_GNU_LIBC_VERSION").startswith("glibc ")
