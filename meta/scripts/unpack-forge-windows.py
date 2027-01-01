"""Unpack an externally authenticated Windows x64 Forge download privately.

Verify the provenance of both this tool and the archive first. Supply the
archive's independently authenticated SHA-256. Matching a digest alone does
not establish the publisher. Use base x64 Windows CPython 3.12 -I -B -S.
Choose a fresh destination under an existing local folder you own. Discard
any incomplete destination after a failure.
"""
import argparse
from contextlib import ExitStack
import hashlib
import io
import json
from pathlib import Path, PureWindowsPath
import platform
import re
import stat
import sys
import sysconfig
import tarfile
import zipfile
import zipimport
import zlib


_TARGET = "windows-x86_64"
_TOOLS = {"bin/rpc_gateway.exe", "bin/meerkat-colony.exe", "bin/meerkat-connect.exe"}
_ARCHIVE_LIMIT = 2 << 30
_FILE_LIMIT = 512 << 20
_MANIFEST_LIMIT = 16 << 20
_MEMBER_LIMIT = 20_000


def standalone(output: Path) -> None:
    """Package this script and only its trusted storage helpers from the checkout."""
    script = Path(__file__)
    package = script.parents[1] / "installer/launchkit"
    with zipfile.ZipFile(output, "x") as app:
        app.writestr(zipfile.ZipInfo("__main__.py"), script.read_bytes())
        for name in ("__init__.py", "windows_launcher_storage.py", "windows_private_storage.py"):
            app.writestr(zipfile.ZipInfo("launchkit/" + name), (package / name).read_bytes())


def _storage():
    # -I includes the zipapp itself. Only a direct checkout invocation needs
    # the adjacent trusted source directory. Never import from the download.
    checkout = not isinstance(__loader__, zipimport.zipimporter)
    if checkout:
        sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "installer"))
    try:
        from launchkit import windows_private_storage
        return windows_private_storage
    finally:
        if checkout:
            sys.path.pop(0)


def _check_host():
    if (sys.platform != "win32" or sys.implementation.name != "cpython"
            or sys.version_info[:2] != (3, 12) or sysconfig.get_platform() != "win-amd64"
            or platform.machine().lower() not in {"amd64", "x86_64"} or sys.prefix != sys.base_prefix
            or not (sys.flags.isolated and sys.flags.no_site and sys.flags.dont_write_bytecode)):
        raise ValueError("Run with base Windows x64 CPython 3.12 -I -B -S.")


def _snapshot(archive, digest):
    if not isinstance(digest, str) or not re.fullmatch("[0-9a-fA-F]{64}", digest):
        raise ValueError("Supply one independently authenticated SHA-256 digest.")
    info = archive.lstat()
    if (not stat.S_ISREG(info.st_mode) or info.st_nlink != 1 or not 0 < info.st_size < _ARCHIVE_LIMIT
            or getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT):
        raise ValueError("Expected an ordinary, bounded Forge archive without links.")
    # Parse the same immutable bytes that were checked even if the original
    # file changes after the read. No archive members are consulted for pins.
    with archive.open("rb") as source:
        data = source.read(info.st_size + 1)
    if len(data) != info.st_size or hashlib.sha256(data).hexdigest() != digest.lower():
        raise ValueError("Forge archive differs from the supplied SHA-256.")
    return data


def _unique(pairs):
    fields = dict(pairs)
    if len(fields) != len(pairs):
        raise ValueError("Duplicate Forge manifest key.")
    return fields


def _check_manifest(data, version, files):
    manifest = json.loads(data.decode("utf-8"), object_pairs_hook=_unique)
    if (type(manifest) is not dict or manifest.keys() != {"schema", "version", "commit", "target", "files"}
            or type(manifest["schema"]) is not int or manifest["schema"] != 1
            or manifest["target"] != _TARGET or manifest["version"] != version
            or not isinstance(manifest["commit"], str) or not re.fullmatch("[0-9a-f]{40}", manifest["commit"])
            or manifest["files"] != files or any(type(pin["size"]) is not int for pin in manifest["files"].values())
            or "launch.py" not in files or {name for name in files if name.startswith("bin/")} != _TOOLS):
        raise ValueError("The Forge manifest, target or tool inventory differs from the archive.")


def _write(storage, held, path, data):
    storage.create_private(path, data)
    # Hold the verified file against writes and replacement through completion.
    observed = hashlib.sha256()
    held.enter_context(storage.stream_private(path, limit=len(data), consume=observed.update))
    if observed.digest() != hashlib.sha256(data).digest():
        raise ValueError("A private Forge file changed during unpacking.")


def _extract(packed, destination, storage, held):
    first = packed.next()
    match = first and re.fullmatch(r"meerkat-connect-forge-([0-9]+\.[0-9]+\.[0-9]+)-windows-x86_64", first.name)
    if not match or not first.isdir() or first.size or first.linkname or first.sparse is not None:
        raise ValueError("Expected the Windows x64 Forge version directory first.")
    root = destination / first.name
    held.enter_context(storage.hold_private_directory(root, create=True, exclusive=True))
    directories = {first.name: set()}
    seen = set()
    files = {}
    manifest = launch = b""
    # The producer emits each directory before its children. Resolve only a
    # single plain leaf under an exact previously created directory.
    while (member := packed.next()) is not None:
        parent, _, leaf = member.name.rpartition("/")
        if (parent not in directories or not re.fullmatch(r"[A-Za-z0-9_@.+-]+", leaf)
                or leaf.endswith(".") or PureWindowsPath(leaf).is_reserved()
                or member.name.lower() in seen or member.linkname or member.sparse is not None
                or member.type not in (tarfile.REGTYPE, tarfile.DIRTYPE)
                or not 0 <= member.size <= _FILE_LIMIT or member.isdir() and member.size
                or len(seen) >= _MEMBER_LIMIT or packed.offset > 4 << 30):
            raise ValueError(f"Unexpected Windows Forge archive member: {member.name!r}")
        seen.add(member.name.lower())
        directories[parent].add(leaf)
        path = destination / parent / leaf
        if member.isdir():
            held.enter_context(storage.hold_private_directory(path, create=True, exclusive=True))
            directories[member.name] = set()
            continue
        name = member.name[len(first.name) + 1:]
        if ((name.lower() in {"launch.py", "manifest.json"} and name != name.lower())
                or name.lower() in {"standalone-manifest.json", "meta-forge"}
                or name.lower().endswith((".exe", ".pyc", ".pth")) and name not in _TOOLS):
            raise ValueError(f"Unexpected Windows Forge archive member: {member.name!r}")
        if name == "manifest.json" and member.size > _MANIFEST_LIMIT:
            raise ValueError("Oversized Forge manifest.")
        with packed.extractfile(member) as content:
            data = content.read()
        if len(data) != member.size:
            raise ValueError("Incomplete Forge archive member.")
        if name == "manifest.json":
            manifest = data
        else:
            files[name] = {"size": len(data), "sha256": hashlib.sha256(data).hexdigest()}
        if name == "launch.py":
            # Leave a failed or interrupted installation without its entry point.
            launch = data
        else:
            _write(storage, held, path, data)
        del data
    # Finish the gzip stream to check its CRC and the producer's zero padding.
    padding = packed.fileobj.read(tarfile.RECORDSIZE + 1)
    if not tarfile.BLOCKSIZE <= len(padding) <= tarfile.RECORDSIZE or any(padding):
        raise ValueError("Unexpected Forge archive trailer.")
    _check_manifest(manifest, match[1], files)
    directories[first.name].remove("launch.py")
    for folder, expected in directories.items():
        if not expected or {entry.name for entry in (destination / folder).iterdir()} != expected:
            raise ValueError("Unexpected private Forge directory inventory.")
    _write(storage, held, root / "launch.py", launch)
    return root


def unpack(archive: Path, destination: Path, digest: str) -> Path:
    """Return a new private bundle root. The caller authenticates the digest."""
    _check_host()
    if not archive.is_absolute() or not destination.is_absolute():
        raise ValueError("Supply absolute archive and destination paths.")
    data = _snapshot(archive, digest)
    storage = _storage()
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as packed, ExitStack() as held:
        parent = held.enter_context(storage._parents(destination))
        if parent is None:
            raise ValueError("Choose an existing parent folder you own.")
        storage.win.verify_handle_owner(parent)
        held.enter_context(storage.hold_private_directory(destination, create=True, exclusive=True))
        return _extract(packed, destination, storage, held)


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("archive", type=Path)
    parser.add_argument("--destination", type=Path, required=True)
    parser.add_argument("--sha256", required=True, action="append")
    args = parser.parse_args()
    if len(args.sha256) != 1:
        parser.error("Supply exactly one independently authenticated SHA-256.")
    try:
        print(unpack(args.archive, args.destination, args.sha256[0]))
    except (OSError, ValueError, EOFError, tarfile.TarError, zlib.error) as error:
        parser.exit(1, f"Unpack refused: {error}\n")


if __name__ == "__main__":
    main()
