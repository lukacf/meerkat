#!/usr/bin/env python3
"""Write the release-archive fixtures and their manifest.

The Python and TypeScript SDKs install `rkat-rpc` from a release archive, and
the release reads the same archives with the Python reader: each build job
right after it packs one, and the digest stamp before it pins one
(scripts/check-release-archive-shape). All of them must agree on which
archives they take. These fixtures are the shared evidence: each suite
reads `manifest.json`, feeds every archive to its own reader, and must reach
the verdict the manifest states.

The accepted shape is one binary and nothing else:

  tar.gz  one gzip member and nothing after it, holding one plain ustar
          header for a regular file named exactly as the binary (no
          directory, no prefix), its data, then only zero bytes.
  zip     one stored or deflated entry named exactly as the binary, starting
          at offset 0, followed by its central directory entry and an end
          record without a comment; its local header and its directory entry
          state the same name, sizes and checksum.

Every other archive here is refused: a nested or second member (the binary's
own name twice included), an absolute or parent name, an extension header
(pax, GNU long name), a link or a directory under the binary's name, a member
over the cap, a size that does not match the data, bytes the archive does not
account for, a damaged or truncated stream, a gzip header or trailer that
does not match its contents, a zip in the zip64 format.

Run `python3 generate.py` in this directory to rewrite the archives and the
manifest. The archives are committed; the suites check each one against the
sha256 the manifest records, so a fixture cannot change unnoticed.
"""
from __future__ import annotations

import gzip
import hashlib
import json
import struct
import zlib
from pathlib import Path

HERE = Path(__file__).resolve().parent
TAR_BINARY = "rkat-rpc"
ZIP_BINARY = "rkat-rpc.exe"
BINARY = b"#!/bin/sh\necho genuine rkat-rpc\n"
LARGE = bytes(range(256)) * 16  # 4096 bytes: over the small cap below
# A binary of three 64 KiB pieces that does not compress, so its archive is
# longer than two pieces as well: every other accepted archive here is read
# in one piece, and a released archive is about two thousand pieces long.
LONG = b"".join(hashlib.sha256(b"release-archive fixture %d" % index).digest() for index in range(4224))
ROOMY_CAP = 1024 * 1024
SMALL_CAP = 1024
POSIX_MAGIC = b"ustar\x0000"
GNU_MAGIC = b"ustar  \x00"


def sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


# -- tar ----------------------------------------------------------------------


def ustar_header(
    name: bytes,
    size: int,
    *,
    typeflag: bytes = b"0",
    prefix: bytes = b"",
    linkname: bytes = b"",
    magic: bytes = POSIX_MAGIC,
    checksum_off_by: int = 0,
) -> bytes:
    header = bytearray(512)
    header[0 : len(name)] = name
    header[100:108] = b"0000755\x00"
    header[108:116] = b"0000000\x00"
    header[116:124] = b"0000000\x00"
    header[124:136] = b"%011o\x00" % size
    header[136:148] = b"00000000000\x00"
    header[148:156] = b" " * 8
    header[156:157] = typeflag
    header[157 : 157 + len(linkname)] = linkname
    header[257:265] = magic
    header[345 : 345 + len(prefix)] = prefix
    header[148:156] = b"%06o\x00 " % (sum(header) + checksum_off_by)
    return bytes(header)


def member(name: bytes, data: bytes, **header_fields) -> bytes:
    return ustar_header(name, len(data), **header_fields) + data + b"\x00" * (-len(data) % 512)


def end_of_archive(length_so_far: int = 0, record: int = 0) -> bytes:
    blocks = b"\x00" * 1024
    if record:
        blocks += b"\x00" * (-(length_so_far + len(blocks)) % record)
    return blocks


def tar_gz(tar: bytes) -> bytes:
    return gzip.compress(tar, compresslevel=9, mtime=0)


def tar_gz_member(
    tar: bytes,
    *,
    flags: int = 0,
    extra: bytes = b"",
    name: bytes = b"",
    comment: bytes = b"",
    header_crc_off_by: int = 0,
    crc_off_by: int = 0,
    length_off_by: int = 0,
) -> bytes:
    """One gzip member with a header and a trailer written field by field.

    `flags` is the header's FLG byte: 0x02 a header checksum, 0x04 an extra
    field, 0x08 the original file's name, 0x10 a comment.
    """
    packer = zlib.compressobj(9, zlib.DEFLATED, -15)
    body = packer.compress(tar) + packer.flush()
    header = b"\x1f\x8b\x08" + bytes([flags]) + b"\x00" * 4 + b"\x02\xff"
    if flags & 0x04:
        header += struct.pack("<H", len(extra)) + extra
    if flags & 0x08:
        header += name + b"\x00"
    if flags & 0x10:
        header += comment + b"\x00"
    if flags & 0x02:
        header += struct.pack("<H", (zlib.crc32(header) + header_crc_off_by) & 0xFFFF)
    trailer = struct.pack(
        "<II", (zlib.crc32(tar) + crc_off_by) & 0xFFFFFFFF, (len(tar) + length_off_by) & 0xFFFFFFFF
    )
    return header + body + trailer


def tar_fixtures() -> list[dict]:
    name = TAR_BINARY.encode()
    one = member(name, BINARY)
    gnu = member(name, BINARY, magic=GNU_MAGIC)
    long_gnu = member(name, LONG, magic=GNU_MAGIC)
    pax_data = b"19 comment=fixture\n"
    long_name = b"nested/dir/rkat-rpc\x00"
    whole = one + end_of_archive()
    every_field = {"flags": 0x1E, "extra": b"Ap\x04\x00abcd", "name": b"rkat-rpc.tar", "comment": b"a comment"}
    cases = [
        ("tar-root-member.tar.gz", tar_gz(one + end_of_archive()), "accepted",
         "one plain ustar regular file at the root"),
        ("tar-root-member-gnu.tar.gz", tar_gz(gnu + end_of_archive(len(gnu), 10240)), "accepted",
         "the form the released archives have: GNU magic, zero padding to a 10240-byte record"),
        ("tar-gzip-named.tar.gz", tar_gz_member(whole, flags=0x08, name=b"rkat-rpc.tar"), "accepted",
         "the gzip header names the original file, as gzip run on a tar file writes it"),
        ("tar-gzip-header-fields.tar.gz", tar_gz_member(whole, **every_field), "accepted",
         "the gzip header carries an extra field, a name, a comment and a checksum that matches it"),
        ("tar-long-member.tar.gz", tar_gz(long_gnu + end_of_archive(len(long_gnu), 10240)), "accepted",
         "a binary of three 64 KiB pieces that does not compress, in the form the released archives have"),
        ("tar-nested-member.tar.gz", tar_gz(member(b"bin/" + name, BINARY) + end_of_archive()), "refused",
         "the binary sits in a directory"),
        ("tar-prefixed-member.tar.gz", tar_gz(member(name, BINARY, prefix=b"bin") + end_of_archive()), "refused",
         "the name field is the binary's, but the ustar prefix field puts it in a directory"),
        ("tar-absolute-name.tar.gz", tar_gz(member(b"/" + name, BINARY) + end_of_archive()), "refused",
         "the member's name is an absolute path"),
        ("tar-parent-name.tar.gz", tar_gz(member(b"../" + name, BINARY) + end_of_archive()), "refused",
         "the member's name climbs out of the directory it is unpacked in"),
        ("tar-two-members.tar.gz", tar_gz(one + member(b"README", b"extra\n") + end_of_archive()), "refused",
         "a second member follows the binary"),
        ("tar-same-name-twice.tar.gz", tar_gz(one + member(name, b"#!/bin/sh\necho another\n") + end_of_archive()),
         "refused", "a second member with the binary's own name follows the binary"),
        ("tar-apple-double.tar.gz", tar_gz(member(b"._" + name, b"\x00\x05\x16\x07") + one + end_of_archive()), "refused",
         "an AppleDouble member precedes the binary, as a macOS tar can write"),
        ("tar-member-over-cap.tar.gz", tar_gz(member(name, LARGE) + end_of_archive()), "refused",
         "the header declares a member larger than the cap"),
        ("tar-pax-header.tar.gz",
         tar_gz(member(b"./PaxHeaders/" + name, pax_data, typeflag=b"x") + one + end_of_archive()), "refused",
         "a pax extended header precedes the binary"),
        ("tar-gnu-long-name.tar.gz",
         tar_gz(member(b"././@LongLink", long_name, typeflag=b"L", magic=GNU_MAGIC)
                + member(name, BINARY, magic=GNU_MAGIC) + end_of_archive()), "refused",
         "a GNU long-name header renames the member that follows to a nested path"),
        ("tar-symlink-member.tar.gz",
         tar_gz(ustar_header(name, 0, typeflag=b"2", linkname=b"/bin/sh") + end_of_archive()), "refused",
         "the member is a symbolic link"),
        ("tar-hard-link-member.tar.gz",
         tar_gz(ustar_header(name, 0, typeflag=b"1", linkname=b"other") + end_of_archive()), "refused",
         "the member is a hard link"),
        ("tar-directory-member.tar.gz",
         tar_gz(ustar_header(name, 0, typeflag=b"5") + member(name + b"/" + name, BINARY) + end_of_archive()),
         "refused", "a directory carries the binary's name, and the binary sits inside it"),
        ("tar-empty-member.tar.gz", tar_gz(member(name, b"") + end_of_archive()), "refused",
         "the binary is empty"),
        ("tar-bad-checksum.tar.gz", tar_gz(member(name, BINARY, checksum_off_by=1) + end_of_archive()), "refused",
         "the header checksum does not match the header"),
        ("tar-short-member.tar.gz", tar_gz(ustar_header(name, len(LARGE)) + LARGE[:100]), "refused",
         "the stream ends before the declared size is read"),
        ("tar-no-end-blocks.tar.gz", tar_gz(ustar_header(name, len(BINARY)) + BINARY), "refused",
         "the stream ends right after the data, without the end-of-archive blocks"),
        ("tar-trailing-data.tar.gz", tar_gz(one + end_of_archive() + b"trailing bytes"), "refused",
         "bytes that are not zero follow the end of the archive"),
        ("tar-truncated.tar.gz", tar_gz(member(name, LARGE) + end_of_archive())[:60], "refused",
         "the gzip stream is cut off"),
        ("tar-gzip-two-members.tar.gz", tar_gz(one) + tar_gz(end_of_archive()), "refused",
         "the file is two gzip members that together read as the archive"),
        ("tar-gzip-trailing-zeros.tar.gz", tar_gz(one + end_of_archive()) + b"\x00" * 512, "refused",
         "zero bytes follow the gzip stream"),
        ("tar-gzip-trailing-data.tar.gz", tar_gz(one + end_of_archive()) + b"trailing bytes", "refused",
         "bytes follow the gzip stream"),
        ("tar-gzip-bad-header-crc.tar.gz", tar_gz_member(whole, header_crc_off_by=1, **every_field), "refused",
         "the gzip header's checksum does not match the header"),
        ("tar-gzip-reserved-flag.tar.gz", tar_gz_member(whole, flags=0x20), "refused",
         "the gzip header sets a flag the format reserves"),
        ("tar-gzip-bad-crc.tar.gz", tar_gz_member(whole, crc_off_by=1), "refused",
         "the gzip trailer's CRC-32 does not match the contents"),
        ("tar-gzip-bad-length.tar.gz", tar_gz_member(whole, length_off_by=1), "refused",
         "the gzip trailer's length does not match the contents"),
        ("tar-not-gzip.tar.gz", one + end_of_archive(), "refused",
         "the file is a tar without gzip compression"),
    ]
    small = {"tar-member-over-cap.tar.gz"}
    long = {"tar-long-member.tar.gz"}
    return [
        entry(file, data, "tar.gz", TAR_BINARY, SMALL_CAP if file in small else ROOMY_CAP, verdict, why,
              LONG if file in long else BINARY)
        for file, data, verdict, why in cases
    ]


# -- zip ----------------------------------------------------------------------


def deflate_raw(data: bytes) -> bytes:
    packer = zlib.compressobj(9, zlib.DEFLATED, -15)
    return packer.compress(data) + packer.flush()


def zip_entry(
    name: bytes,
    data: bytes,
    *,
    method: int = 8,
    flags: int = 0,
    declared_size: int | None = None,
    local_size: int | None = None,
    local_name: bytes | None = None,
    crc: int | None = None,
    slack: bytes = b"",
    zip64: bool = False,
) -> dict:
    body = (deflate_raw(data) if method == 8 else data) + slack
    size = len(data) if declared_size is None else declared_size
    return {
        "name": name,
        "local_name": name if local_name is None else local_name,
        "body": body,
        "method": method,
        "flags": flags,
        "size": size,
        "local_size": size if local_size is None else local_size,
        "crc": zlib.crc32(data) if crc is None else crc,
        "zip64": zip64,
    }


def zip_archive(
    entries: list[dict], *, comment: bytes = b"", leading: bytes = b"", zip64_end: bool = False
) -> bytes:
    out = bytearray(leading)
    central = bytearray()
    for item in entries:
        offset = len(out)
        packed = len(item["body"])
        # A zip64 entry states 0xFFFFFFFF for both sizes and carries the real
        # ones in an extra field (id 0x0001: the size, then the packed size).
        extra = struct.pack("<HHQQ", 0x0001, 16, item["size"], packed) if item["zip64"] else b""
        marked = 0xFFFFFFFF if item["zip64"] else None
        out += struct.pack(
            "<IHHHHHIIIHH", 0x04034B50, 20, item["flags"], item["method"], 0, 0x21,
            item["crc"], marked or packed, marked or item["local_size"], len(item["local_name"]), len(extra),
        )
        out += item["local_name"] + extra + item["body"]
        central += struct.pack(
            "<IHHHHHHIIIHHHHHII", 0x02014B50, (3 << 8) | 20, 20, item["flags"], item["method"], 0, 0x21,
            item["crc"], marked or packed, marked or item["size"], len(item["name"]), len(extra), 0, 0, 0,
            0o100755 << 16, offset,
        )
        central += item["name"] + extra
    directory_offset = len(out)
    out += central
    if zip64_end:
        # The zip64 end record and its locator, as a zip64 writer puts them
        # before the end record.
        zip64_offset = len(out)
        out += struct.pack(
            "<IQHHIIQQQQ", 0x06064B50, 44, (3 << 8) | 45, 45, 0, 0,
            len(entries), len(entries), len(central), directory_offset,
        )
        out += struct.pack("<IIQI", 0x07064B50, 0, zip64_offset, 1)
    out += struct.pack(
        "<IHHHHIIH", 0x06054B50, 0, 0, len(entries), len(entries), len(central), directory_offset, len(comment)
    )
    out += comment
    return bytes(out)


def zip_fixtures() -> list[dict]:
    name = ZIP_BINARY.encode()
    one = zip_entry(name, BINARY)
    whole = zip_archive([one])
    cases = [
        ("zip-root-member.zip", whole, "accepted", "one deflated entry at the root"),
        ("zip-root-member-stored.zip", zip_archive([zip_entry(name, BINARY, method=0)]), "accepted",
         "one stored entry at the root"),
        ("zip-long-member.zip", zip_archive([zip_entry(name, LONG)]), "accepted",
         "one deflated entry of three 64 KiB pieces that does not compress"),
        ("zip-long-member-stored.zip", zip_archive([zip_entry(name, LONG, method=0)]), "accepted",
         "one stored entry of three 64 KiB pieces"),
        ("zip-nested-member.zip", zip_archive([zip_entry(b"bin/" + name, BINARY)]), "refused",
         "the binary sits in a directory"),
        ("zip-two-members.zip", zip_archive([one, zip_entry(b"README", b"extra\n")]), "refused",
         "a second entry follows the binary"),
        ("zip-same-name-twice.zip", zip_archive([one, zip_entry(name, b"another binary\n")]), "refused",
         "a second entry with the binary's own name follows the binary"),
        ("zip-local-name-differs.zip", zip_archive([zip_entry(name, BINARY, local_name=b"rkat-rpC.exe")]), "refused",
         "the entry's local header names another file than its directory entry"),
        ("zip-zip64-sizes.zip", zip_archive([zip_entry(name, BINARY, zip64=True)]), "refused",
         "the entry states its sizes in a zip64 extra field"),
        ("zip-zip64-end-record.zip", zip_archive([one], zip64_end=True), "refused",
         "a zip64 end record and its locator stand before the end record"),
        ("zip-member-over-cap.zip", zip_archive([zip_entry(name, LARGE)]), "refused",
         "the directory declares an entry larger than the cap"),
        ("zip-understated-size.zip", zip_archive([zip_entry(name, LARGE, declared_size=16)]), "refused",
         "the data inflates to more than the size the directory declares"),
        ("zip-overstated-size.zip", zip_archive([zip_entry(name, BINARY, declared_size=len(BINARY) + 1)]), "refused",
         "the data inflates to less than the size the directory declares"),
        ("zip-bad-crc.zip", zip_archive([zip_entry(name, BINARY, crc=zlib.crc32(BINARY) ^ 1)]), "refused",
         "the data does not match its CRC-32"),
        ("zip-local-header-differs.zip", zip_archive([zip_entry(name, BINARY, local_size=len(BINARY) + 1)]), "refused",
         "the entry's local header states another size than its directory entry"),
        ("zip-slack-in-entry.zip", zip_archive([zip_entry(name, BINARY, slack=b"slack bytes")]), "refused",
         "bytes follow the deflate stream inside the entry's compressed size"),
        ("zip-encrypted-flag.zip", zip_archive([zip_entry(name, BINARY, flags=0x0001)]), "refused",
         "the entry is marked encrypted"),
        ("zip-data-descriptor-flag.zip", zip_archive([zip_entry(name, BINARY, flags=0x0008)]), "refused",
         "the entry is marked as followed by a data descriptor"),
        ("zip-unsupported-method.zip", zip_archive([zip_entry(name, BINARY, method=12)]), "refused",
         "the entry uses a compression method other than stored or deflate"),
        ("zip-archive-comment.zip", zip_archive([one], comment=b"a comment"), "refused",
         "the end record carries a comment"),
        ("zip-leading-data.zip", zip_archive([one], leading=b"MZ" + b"\x00" * 30), "refused",
         "the entry does not start at offset 0"),
        ("zip-empty-member.zip", zip_archive([zip_entry(name, b"", method=0)]), "refused",
         "the binary is empty"),
        ("zip-truncated.zip", whole[: len(whole) - 12], "refused",
         "the file is cut off inside its end record"),
        ("zip-not-a-zip.zip", b"this is not a zip archive\n", "refused",
         "the file is not a zip archive"),
    ]
    small = {"zip-member-over-cap.zip"}
    long = {"zip-long-member.zip", "zip-long-member-stored.zip"}
    return [
        entry(file, data, "zip", ZIP_BINARY, SMALL_CAP if file in small else ROOMY_CAP, verdict, why,
              LONG if file in long else BINARY)
        for file, data, verdict, why in cases
    ]


# -- manifest -----------------------------------------------------------------


def entry(
    file: str, data: bytes, kind: str, binary_name: str, cap: int, verdict: str, why: str, binary: bytes = BINARY
) -> dict:
    (HERE / file).write_bytes(data)
    row = {
        "file": file,
        "sha256": sha256(data),
        "kind": kind,
        "binary_name": binary_name,
        "member_cap": cap,
        "verdict": verdict,
        "why": why,
    }
    if verdict == "accepted":
        row["binary_sha256"] = sha256(binary)
    return row


def main() -> int:
    for stale in list(HERE.glob("*.tar.gz")) + list(HERE.glob("*.zip")):
        stale.unlink()
    manifest = {"schema": 1, "archives": tar_fixtures() + zip_fixtures()}
    (HERE / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    print(f"wrote {len(manifest['archives'])} archives and manifest.json to {HERE}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
