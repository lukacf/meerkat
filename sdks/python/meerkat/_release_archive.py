"""Read the one binary out of a release archive, and nothing else.

A release publishes each binary in an archive of its own: a ``tar.gz`` on
Linux and macOS, a ``zip`` on Windows. The SDK takes exactly one shape of each
and refuses every other, so that what it installs is the file the release
names and so that a reader never has to decide what an unusual archive means:

``tar.gz``
    One gzip member and nothing after it, holding one plain ustar header for
    a regular file named exactly as the binary (no directory, no ``prefix``
    field), its data, then only zero bytes. A pax or GNU long-name header, a
    link, a second member, a nested name, or data after the end of the
    archive is refused.

``zip``
    One stored or deflated entry named exactly as the binary, starting at
    offset 0 and followed directly by its central directory entry and an end
    record without a comment; the entry's local header and its directory
    entry state the same sizes and checksum. Encryption, data descriptors,
    zip64, any second entry and any byte the entry does not account for are
    refused.

The archive is read once, front to back, from a file on disk. The binary is
copied in pieces under a size cap while its sha256 is taken, so neither the
archive nor the binary is ever held whole in memory. The TypeScript SDK reads
the same way (``sdks/typescript/src/release-archive.ts``), the release's
digest stamp refuses what these readers refuse, and all three are run over the
same archives (``sdks/test-fixtures/release-archives``).

This module imports nothing but the standard library: the digest stamp
(``scripts/release-stamp-sdk-binary-digests``) loads it by path, where the SDK
package is not installed.
"""

from __future__ import annotations

import hashlib
import struct
import zlib
from pathlib import Path
from typing import IO

_BLOCK = 512
_PIECE = 1 << 16
# Zero bytes after the binary: its padding to a block, the two end-of-archive
# blocks and the padding of the last record (10240 bytes with GNU tar).
_TAR_TRAILER_MAX_BYTES = 1 << 20
_ZIP_END_RECORD = struct.Struct("<IHHHHIIH")
_ZIP_DIRECTORY_ENTRY = struct.Struct("<IHHHHHHIIIHHHHHII")
_ZIP_LOCAL_HEADER = struct.Struct("<IHHHHHIIIHH")
# One directory entry with the longest name, extra field and comment it can state.
_ZIP_DIRECTORY_MAX_BYTES = _ZIP_DIRECTORY_ENTRY.size + 3 * 0xFFFF
# Encrypted, data descriptor, patched data, strong encryption, masked headers.
_ZIP_REFUSED_FLAGS = 0x0001 | 0x0008 | 0x0020 | 0x0040 | 0x2000
_ZIP_STORED = 0
_ZIP_DEFLATED = 8


class ReleaseArchiveError(Exception):
    """The archive is not the one shape the SDK installs from."""


class ReleaseBinaryWriteError(Exception):
    """The binary could not be written to its destination.

    The archive is not at fault: the destination could not be opened, took
    no more bytes (a full disk) or could not be closed.
    """

    def __init__(self, destination: Path, error: OSError):
        super().__init__(f"{destination}: {error}")
        self.destination = destination
        self.error = error


class _Destination:
    """The file the binary is copied to; its errors are kept apart from the archive's."""

    def __init__(self, path: Path):
        self._path = path
        self._out: IO[bytes] | None = None

    def __enter__(self) -> _Destination:
        try:
            self._out = self._path.open("wb")
        except OSError as error:
            raise ReleaseBinaryWriteError(self._path, error) from error
        return self

    def write(self, piece: bytes) -> None:
        assert self._out is not None
        try:
            self._out.write(piece)
        except OSError as error:
            raise ReleaseBinaryWriteError(self._path, error) from error

    def __exit__(self, exc_type, exc, traceback) -> None:
        assert self._out is not None
        try:
            self._out.close()
        except OSError as error:
            # A refusal already on its way out says more than a failed close.
            if exc is None:
                raise ReleaseBinaryWriteError(self._path, error) from error


def extract_release_binary(
    archive: Path,
    archive_ext: str,
    binary_name: str,
    destination: Path,
    max_bytes: int,
) -> str:
    """Copy the archive's one binary to ``destination``; return its sha256.

    Raises ``ReleaseArchiveError`` for an archive of any other shape, and for
    one that cannot be read; ``ReleaseBinaryWriteError`` when the archive is
    read and ``destination`` cannot be written. ``destination`` may then hold
    a partial file; the caller owns its directory and removes it.
    """
    try:
        if archive_ext == "tar.gz":
            return _extract_tar_gz(archive, binary_name, destination, max_bytes)
        if archive_ext == "zip":
            return _extract_zip(archive, binary_name, destination, max_bytes)
    except (OSError, EOFError, zlib.error, struct.error) as error:
        raise ReleaseArchiveError(f"it could not be read ({error})") from error
    raise ReleaseArchiveError(f"'{archive_ext}' is not an archive kind the SDK reads")


def _refuse(why: str) -> ReleaseArchiveError:
    return ReleaseArchiveError(why)


def _read_exactly(source: IO[bytes], length: int) -> bytes:
    pieces = []
    remaining = length
    while remaining:
        piece = source.read(remaining)
        if not piece:
            raise _refuse("it ends before its contents do")
        pieces.append(piece)
        remaining -= len(piece)
    return b"".join(pieces)


def _octal(field: bytes) -> int:
    text = field.rstrip(b" \x00")
    if not text or any(byte not in b"01234567" for byte in text):
        raise _refuse("its tar header holds a number that is not plain octal")
    return int(text, 8)


def _extract_tar_gz(archive: Path, binary_name: str, destination: Path, max_bytes: int) -> str:
    with archive.open("rb") as source:
        stream = _GzipMember(source)
        header = _read_exactly(stream, _BLOCK)
        stored = _octal(header[148:156])
        if stored != sum(header[:148]) + 8 * 0x20 + sum(header[156:]):
            raise _refuse("its first tar header does not match its checksum")
        if not header[257:262] == b"ustar":
            raise _refuse("its first tar header is not a ustar header")
        if header[156:157] not in (b"0", b"\x00"):
            raise _refuse(
                "its first member is not a plain regular file (an extension header, "
                "a link or a directory comes first)"
            )
        name = header[0:100].split(b"\x00", 1)[0]
        prefix = header[345:500].split(b"\x00", 1)[0]
        if prefix or name != binary_name.encode():
            raise _refuse(f"its first member is not '{binary_name}' at the root")
        size = _octal(header[124:136])
        if size == 0:
            raise _refuse(f"its '{binary_name}' is empty")
        if size > max_bytes:
            raise _refuse(f"its '{binary_name}' is larger than {max_bytes} bytes")
        digest = hashlib.sha256()
        with _Destination(destination) as out:
            remaining = size
            while remaining:
                piece = stream.read(min(_PIECE, remaining))
                if not piece:
                    raise _refuse("it ends before its contents do")
                digest.update(piece)
                out.write(piece)
                remaining -= len(piece)
        trailer = 0
        while True:
            piece = stream.read(_PIECE)
            if not piece:
                break
            trailer += len(piece)
            if piece.count(0) != len(piece):
                raise _refuse(f"it holds more than the one '{binary_name}'")
            if trailer > _TAR_TRAILER_MAX_BYTES:
                raise _refuse("it carries more padding than a tar archive has")
        if trailer < (-size % _BLOCK) + 2 * _BLOCK or (size + trailer) % _BLOCK:
            raise _refuse("it ends before its end-of-archive blocks")
    return digest.hexdigest()


class _GzipMember:
    """The contents of a file that is exactly one gzip member, read in pieces.

    The gzip module also accepts a second member and zero padding after the
    first; a release archive has neither, and this reader refuses both.
    """

    def __init__(self, source: IO[bytes]):
        self._source = source
        self._inflater = zlib.decompressobj(31)
        self._packed = b""
        self._ended = False

    def read(self, length: int) -> bytes:
        while not self._ended:
            if not self._packed:
                self._packed = self._source.read(_PIECE)
                if not self._packed:
                    raise _refuse("it ends before its contents do")
            plain = self._inflater.decompress(self._packed, length)
            self._packed = self._inflater.unconsumed_tail
            if self._inflater.eof:
                self._ended = True
                if self._inflater.unused_data or self._source.read(1):
                    raise _refuse("it holds data after its gzip stream")
            if plain:
                return plain
        return b""


def _extract_zip(archive: Path, binary_name: str, destination: Path, max_bytes: int) -> str:
    refusal = _refuse(f"it is not a zip archive of the one '{binary_name}'")
    with archive.open("rb") as source:
        length = source.seek(0, 2)
        if length < _ZIP_END_RECORD.size:
            raise refusal
        source.seek(length - _ZIP_END_RECORD.size)
        (
            signature, disk, directory_disk, entries_here, entries, directory_size,
            directory_offset, comment_size,
        ) = _ZIP_END_RECORD.unpack(_read_exactly(source, _ZIP_END_RECORD.size))
        if (
            signature != 0x06054B50
            or comment_size
            or disk
            or directory_disk
            or entries_here != 1
            or entries != 1
            or directory_size < _ZIP_DIRECTORY_ENTRY.size
            or directory_size > _ZIP_DIRECTORY_MAX_BYTES
            or directory_offset + directory_size != length - _ZIP_END_RECORD.size
        ):
            raise refusal
        source.seek(directory_offset)
        directory = _read_exactly(source, directory_size)
        (
            signature, _made_by, _needed, flags, method, _time, _date, crc, packed, size,
            name_size, extra_size, entry_comment_size, entry_disk, _internal, _external,
            local_offset,
        ) = _ZIP_DIRECTORY_ENTRY.unpack_from(directory)
        name = directory[_ZIP_DIRECTORY_ENTRY.size : _ZIP_DIRECTORY_ENTRY.size + name_size]
        if (
            signature != 0x02014B50
            or _ZIP_DIRECTORY_ENTRY.size + name_size + extra_size + entry_comment_size != directory_size
            or name != binary_name.encode()
            or flags & _ZIP_REFUSED_FLAGS
            or method not in (_ZIP_STORED, _ZIP_DEFLATED)
            or entry_disk
            or local_offset
            or 0xFFFFFFFF in (packed, size)
        ):
            raise refusal
        if size == 0:
            raise _refuse(f"its '{binary_name}' is empty")
        if size > max_bytes:
            raise _refuse(f"its '{binary_name}' is larger than {max_bytes} bytes")
        source.seek(0)
        (
            signature, _needed, local_flags, local_method, _time, _date, local_crc, local_packed,
            local_size, local_name_size, local_extra_size,
        ) = _ZIP_LOCAL_HEADER.unpack(_read_exactly(source, _ZIP_LOCAL_HEADER.size))
        if (
            signature != 0x04034B50
            or local_flags != flags
            or local_method != method
            or (local_crc, local_packed, local_size) != (crc, packed, size)
            or _read_exactly(source, local_name_size) != name
            or _ZIP_LOCAL_HEADER.size + local_name_size + local_extra_size + packed != directory_offset
        ):
            raise refusal
        source.seek(local_extra_size, 1)
        if method == _ZIP_STORED and packed != size:
            raise refusal
        digest = hashlib.sha256()
        checksum = 0
        written = 0
        with _Destination(destination) as out:
            for plain in _zip_entry_pieces(source, packed, method):
                written += len(plain)
                if written > size:
                    raise _refuse(f"its '{binary_name}' is larger than the archive declares")
                checksum = zlib.crc32(plain, checksum)
                digest.update(plain)
                out.write(plain)
        if written != size or checksum != crc:
            raise _refuse(f"its '{binary_name}' does not match the size and checksum the archive declares")
    return digest.hexdigest()


def _zip_entry_pieces(source: IO[bytes], packed: int, method: int):
    """The entry's data in pieces of at most ``_PIECE`` bytes, inflated if deflated."""
    inflater = zlib.decompressobj(-15) if method == _ZIP_DEFLATED else None
    remaining = packed
    while remaining:
        piece = _read_exactly(source, min(_PIECE, remaining))
        remaining -= len(piece)
        if inflater is None:
            yield piece
            continue
        while piece:
            plain = inflater.decompress(piece, _PIECE)
            piece = inflater.unconsumed_tail
            if plain:
                yield plain
            # The stream ended with packed bytes left over: refuse now, so the
            # rest of the entry is never collected in memory.
            if inflater.eof and (inflater.unused_data or remaining):
                raise _refuse("its entry is followed by data the archive does not declare")
    if inflater is None:
        return
    while not inflater.eof:
        plain = inflater.decompress(b"", _PIECE)
        if not plain:
            raise _refuse("it ends before its contents do")
        yield plain
    if inflater.unused_data:
        raise _refuse("its entry is followed by data the archive does not declare")
