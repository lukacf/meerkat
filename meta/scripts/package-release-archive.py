#!/usr/bin/env python3
"""Pack one release binary into its archive, the same bytes every time.

    package-release-archive.py --source FILE --member NAME --output ARCHIVE

The archive depends on the binary's bytes, the member's name and the release
commit's time, and on nothing else of the build: not on the file's own time,
permissions or owner, not on the clock, not on the account or the directory
that packs it. Two builds that produce the same binary then produce the same
archive. `tar -czf` and `7z a` did not: both write the file's modification
time, which is the build's clock, bsdtar also writes the packing time into
the gzip header and the packing account into the member, and 7z writes an
access and a creation time as well.

One thing of the packing host does reach the archive: the deflate library of
the interpreter that runs this. The same library at the same level writes the
same bytes; another one (zlib-ng in place of zlib, say) may compress the same
binary to other bytes, with the same member inside. Two attempts of one
candidate run on one runner image and share the library.

The kind of archive is the output's ending, .tar.gz or .zip. The one time in
it is SOURCE_DATE_EPOCH, in seconds since 1970: the release commit's
committer time, which meta-release.yml's resolver reads from the commit. The
member is a regular file of mode 0755 with owner and group 0 and no names.

Nothing that is there is replaced or removed. The packer writes
ARCHIVE.partial, which it creates itself and refuses to take over from anyone,
reads it back, and gives it the archive's name with a hard link, which fails
when the name is taken. It removes ARCHIVE.partial only when it created it.

Standard library only, for Python 3.9 and later: the Linux release legs run
it inside their build container.
"""

import argparse
import gzip
import hashlib
import os
import shutil
import sys
import tarfile
import time
import zipfile

CHUNK = 1024 * 1024
# gzip's own default level, which `tar -czf` used; a zip entry is deflated at
# zlib's default, the same level.
GZIP_LEVEL = 6
# A zip entry holds no time before 1980, and a value past 2100 is no commit's.
EARLIEST = 315532800
LATEST = 4102444800


class Refused(Exception):
    """What cannot be packed, or cannot be packed the same way twice."""


def commit_time():
    text = os.environ.get("SOURCE_DATE_EPOCH", "")
    if not (text.isascii() and text.isdigit()):
        raise Refused(f"SOURCE_DATE_EPOCH must be the release commit's time in seconds since 1970, not {text!r}")
    when = int(text)
    if not EARLIEST <= when < LATEST:
        raise Refused(f"SOURCE_DATE_EPOCH {when} is no release commit's time: it must lie between 1980, the first "
                      "year a zip entry can hold, and 2100")
    return when


def digest(stream):
    hasher = hashlib.sha256()
    for block in iter(lambda: stream.read(CHUNK), b""):
        hasher.update(block)
    return hasher.hexdigest()


def pack_tar(source, member, raw, when, size):
    info = tarfile.TarInfo(member)
    info.type = tarfile.REGTYPE
    info.size = size
    info.mtime = when
    info.mode = 0o755
    info.uid = info.gid = 0
    info.uname = info.gname = ""
    # No file name and no time in the gzip header.
    with gzip.GzipFile(filename="", mode="wb", compresslevel=GZIP_LEVEL, fileobj=raw, mtime=0) as packed:
        with tarfile.open(fileobj=packed, mode="w", format=tarfile.GNU_FORMAT) as archive:
            with open(source, "rb") as binary:
                archive.addfile(info, binary)


def read_tar(partial, member):
    with tarfile.open(partial, "r:gz") as archive:
        members = archive.getmembers()
        if len(members) != 1 or members[0].name != member or not members[0].isfile():
            raise Refused(f"{partial} does not hold exactly the member {member}")
        return digest(archive.extractfile(members[0]))


def pack_zip(source, member, raw, when, size):
    # The time as UTC, no extra field, no attribute of the packing host.
    info = zipfile.ZipInfo(member, date_time=time.gmtime(when)[:6])
    info.compress_type = zipfile.ZIP_DEFLATED
    info.create_system = 0
    info.external_attr = 0x20
    info.file_size = size
    with zipfile.ZipFile(raw, "w") as archive:
        with open(source, "rb") as binary, archive.open(info, "w") as packed:
            shutil.copyfileobj(binary, packed, CHUNK)


def read_zip(partial, member):
    with zipfile.ZipFile(partial) as archive:
        if archive.namelist() != [member]:
            raise Refused(f"{partial} does not hold exactly the member {member}")
        with archive.open(member) as packed:
            return digest(packed)


KINDS = ((".tar.gz", pack_tar, read_tar), (".zip", pack_zip, read_zip))


def pack(source, member, output):
    when = commit_time()
    parts = member.split("/")
    if not member.isascii() or "\\" in member or any(part in ("", ".", "..") for part in parts):
        raise Refused(f"member {member!r} must be a relative path of plain names inside the archive")
    kinds = [(write, read) for ending, write, read in KINDS if output.endswith(ending)]
    if not kinds:
        raise Refused(f"output {output} must end in .tar.gz or .zip")
    write, read = kinds[0]
    if os.path.islink(source) or not os.path.isfile(source):
        raise Refused(f"source {source} is not a regular file")
    size = os.path.getsize(source)
    if size == 0:
        raise Refused(f"source {source} is empty")
    if os.path.lexists(output):
        raise Refused(f"output {output} exists, and an archive is never replaced")
    partial = output + ".partial"
    # The partial file is this call's own only when this call created it: a
    # file that is there already is refused and left as it is.
    created = False
    try:
        try:
            raw = open(partial, "x+b")
        except FileExistsError as error:
            raise Refused(f"{partial} exists: it is not this packing's file, so it is neither written nor "
                          "removed") from error
        created = True
        with raw:
            write(source, member, raw, when, size)
        with open(source, "rb") as binary:
            expected = digest(binary)
        if read(partial, member) != expected:
            raise Refused(f"{partial} does not hold the bytes of {source}")
        # A hard link is made only when the name is free. A rename would
        # replace an archive that was given the name since the look above.
        try:
            os.link(partial, output)
        except FileExistsError as error:
            raise Refused(f"output {output} exists, and an archive is never replaced") from error
    except OSError as error:
        raise Refused(f"cannot pack {output}: {error}") from error
    finally:
        if created:
            os.remove(partial)
    print(f"packed {output}: member {member}, {size} bytes, sha256 {expected}, time {when}")


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--source", required=True, help="the binary to pack")
    parser.add_argument("--member", required=True, help="its name inside the archive")
    parser.add_argument("--output", required=True, help="the archive to write, .tar.gz or .zip")
    args = parser.parse_args(argv)
    try:
        pack(args.source, args.member, args.output)
    except Refused as error:
        print(f"package-release-archive: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
