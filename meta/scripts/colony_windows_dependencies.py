"""Stage the Windows libraries used by MCP and Forge in an isolated Python tree."""

import base64
import csv
import hashlib
import io
from pathlib import Path
import zipfile


# https://pypi.org/pypi/pywin32/312/json (CPython 3.12, Windows x86-64)
PYWIN32_VERSION = "312"
_DIST = f"pywin32-{PYWIN32_VERSION}"
_INFO = f"{_DIST}.dist-info"
_WHEEL = f"{_DIST}-cp312-cp312-win_amd64.whl"
_SIZE = 6_914_841
_SHA256 = "b457f6d628a47e8a7346ce22acb7e1a46a4a78b52e1d17e1af56871bd19a93bc"

# The wheel normally adds win32 and win32/lib via pywin32.pth. Under -I -S
# place just these imports and both dependent DLLs beside the stock loaders.
_FLAT = (
    "win32/_win32sysloader.pyd", "win32/win32api.pyd", "win32/win32event.pyd",
    "win32/win32job.pyd", "win32/lib/pywintypes.py", "win32/lib/win32con.py",
    "win32/lib/win32timezone.py", "win32/lib/winerror.py",
    "pywin32_system32/pywintypes312.dll", "pywin32_system32/pythoncom312.dll",
)
_KEEP = {
    "pythoncom.py", "win32com/__init__.py", "win32com/License.txt",
    "win32com/client/__init__.py", "win32com/client/CLSIDToClass.py",
    "win32com/client/build.py", "win32com/client/dynamic.py",
    "win32com/client/gencache.py", "win32com/client/util.py",
    f"{_INFO}/METADATA", f"{_INFO}/WHEEL",
}


def _directory(path: Path) -> None:
    if path.is_symlink() or path.is_junction() or not path.is_dir():
        raise ValueError("Expected a plain directory for pywin32 staging.")


def _verified_wheel(wheelhouse: Path) -> tuple[Path, bytes]:
    _directory(wheelhouse)
    path = wheelhouse / _WHEEL
    candidates = [p.name for p in wheelhouse.iterdir()
                  if p.name.lower().startswith("pywin32-") and p.suffix.lower() == ".whl"]
    if candidates != [_WHEEL] or path.is_symlink() or not path.is_file():
        raise ValueError(f"Expected exactly one pywin32 wheel, {_WHEEL}.")
    with path.open("rb") as source:
        data = source.read(_SIZE + 1)
    if len(data) != _SIZE or hashlib.sha256(data).hexdigest() != _SHA256:
        raise ValueError(f"Unexpected PyPI wheel digest for {_WHEEL}.")
    return path, data


def check_windows_wheel(wheelhouse: Path) -> Path:
    """Verify pip's only pywin32 candidate before installation."""
    return _verified_wheel(wheelhouse)[0]


def stage_windows_runtime(libs: Path, wheelhouse: Path) -> None:
    """Reduce pip's --no-compile target to the job-object and dynamic COM imports."""
    _directory(libs)
    _, data = _verified_wheel(wheelhouse)
    record = f"{_INFO}/RECORD"
    top_level = f"{_INFO}/top_level.txt"
    # Build the ownership list from the pinned wheel. pip rewrites RECORD
    # and relocates .data/scripts into the caller's shared scripts directory.
    with zipfile.ZipFile(io.BytesIO(data)) as wheel:
        names = {n for n in wheel.namelist() if not n.startswith(f"{_DIST}.data/")}
        dirs = {p for n in names for p in Path(n).parents if p != Path(".")}
        allowed = names | {p.as_posix() for p in dirs}
        added = set()
        for directory in sorted(dirs, key=lambda p: len(p.parts)):
            _directory(libs / directory)
            for path in (libs / directory).iterdir():
                name = path.relative_to(libs).as_posix()
                if name in allowed:
                    continue
                if (name not in {f"{_INFO}/INSTALLER", f"{_INFO}/REQUESTED"}
                        or path.is_symlink() or not path.is_file()):
                    raise ValueError(f"Unexpected file in pywin32 package: {name}")
                added.add(name)
        for name in names:
            path = libs / name
            if path.is_symlink() or not path.is_file():
                raise ValueError(f"Missing installed pywin32 file: {name}")
            if name != record:
                with path.open("rb") as installed:
                    size = wheel.getinfo(name).file_size
                    with wheel.open(name) as original:
                        matches = installed.read(size + 1) == original.read(size + 1)
                    if not matches:
                        raise ValueError(f"Installed pywin32 differs from wheel: {name}")

    # Keep the wheel's complete license tree, including the notices that
    # were also duplicated in the optional programs and extensions.
    keep = _KEEP | {n for n in names if n.startswith(f"{_INFO}/licenses/")}
    if not keep.union(_FLAT) <= names:
        raise ValueError("Missing pywin32 runtime files in wheel.")
    existing = {p.name.casefold() for p in libs.iterdir()}
    for name in _FLAT:
        if Path(name).name.casefold() in existing:
            raise ValueError(f"Duplicate pywin32 module: {name}")
    for name in _FLAT:
        target = Path(name).name
        (libs / name).rename(libs / target)
        keep.add(target)
    for name in names.difference(keep, _FLAT):
        (libs / name).unlink()
    for directory in sorted(dirs, key=lambda p: len(p.parts), reverse=True):
        path = libs / directory
        if not any(path.iterdir()):
            path.rmdir()

    # Leave an accurate distribution inventory without stale entry points
    # or paths back to the build interpreter.
    imports = {Path(n).stem for n in keep if "/" not in n and n.endswith((".pyd", ".py"))}
    (libs / top_level).write_bytes("".join(f"{n}\n" for n in sorted(imports | {"win32com"})).encode())
    keep.add(top_level)
    keep.update(added)
    with (libs / record).open("x", encoding="utf-8", newline="") as stream:
        rows = csv.writer(stream)
        for name in sorted(keep):
            path = libs / name
            with path.open("rb") as source:
                digest = hashlib.file_digest(source, "sha256").digest()
            token = base64.urlsafe_b64encode(digest).rstrip(b"=").decode("ascii")
            rows.writerow((name, f"sha256={token}", path.stat().st_size))
        rows.writerow((record, "", ""))
