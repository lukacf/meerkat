"""Offline Windows download checks. The fixture payloads are never run."""
from contextlib import contextmanager
import hashlib
from importlib import util
import io
import json
from pathlib import Path
import subprocess
import sys
import tarfile
from types import SimpleNamespace
import zipfile

import pytest


SCRIPT = Path(__file__).resolve().parents[2] / "scripts/unpack-forge-windows.py"
spec = util.spec_from_file_location("unpack_forge_windows", SCRIPT)
installer = util.module_from_spec(spec)
spec.loader.exec_module(installer)
ROOT = "meerkat-connect-forge-1.2.3-windows-x86_64"
FILES = {
    "launch.py": b"raise AssertionError",
    "launchkit/__init__.py": b"raise AssertionError",
    "launchkit/windows_private_storage.py": b"raise AssertionError",
    "bin/meerkat-connect.exe": b"connect",
    "bin/meerkat-colony.exe": b"colony",
    "bin/rpc_gateway.exe": b"gateway",
    "python/" + "a" * 80 + ".py": b"long name using PAX",
}


def download(tmp_path, *, extra=None, root=ROOT, change=None):
    archive = tmp_path / "download.tar.gz"
    files = FILES.copy()
    pins = {key: {"size": len(data), "sha256": hashlib.sha256(data).hexdigest()} for key, data in files.items()}
    manifest = dict(schema=1, version="1.2.3", target="windows-x86_64", commit="a" * 40, files=pins)
    if change:
        change(files, manifest)
    files["manifest.json"] = json.dumps(manifest).encode()
    with tarfile.open(archive, "w:gz") as packed:
        for name in (root, root + "/bin", root + "/launchkit", root + "/python"):
            directory = tarfile.TarInfo(name)
            directory.type = tarfile.DIRTYPE
            packed.addfile(directory)
        for name, data in files.items():
            member = tarfile.TarInfo(root + "/" + name)
            member.size = len(data)
            packed.addfile(member, io.BytesIO(data))
        if extra:
            packed.addfile(extra)
    return archive, tmp_path / "fresh private", hashlib.sha256(archive.read_bytes()).hexdigest()


@pytest.fixture
def portable(monkeypatch):
    """Track private handles while using ordinary files as inert stand-ins."""
    held = set()
    storage = SimpleNamespace(held=held, win=SimpleNamespace())

    @contextmanager
    def pin(path):
        assert path not in held
        held.add(path)
        try:
            yield path
        finally:
            held.remove(path)

    def owner(parent):
        assert parent in held and parent.is_dir()

    @contextmanager
    def directory(path, *, create, exclusive):
        assert create and exclusive and path.parent in held
        path.mkdir()
        with pin(path):
            yield path

    def write(path, data):
        assert path.parent in held
        if path.name == "launch.py":
            root = path.parent
            assert {root / name for name in FILES if name != "launch.py"} <= held
            assert root / "manifest.json" in held
        with path.open("xb") as output:
            output.write(data)

    @contextmanager
    def stream(path, *, limit, consume):
        assert path.parent in held
        with pin(path):
            data = path.read_bytes()
            assert len(data) == limit
            consume(data)
            yield

    storage._parents = lambda path: pin(path.parent)
    storage.win.verify_handle_owner = owner
    storage.hold_private_directory = directory
    storage.create_private = write
    storage.stream_private = stream
    monkeypatch.setattr(installer, "_check_host", lambda: None)
    monkeypatch.setattr(installer, "_storage", lambda: storage)
    return storage


def test_zipapp_loads_only_the_two_storage_helpers_in_isolated_python(tmp_path):
    app = tmp_path / "unpack-forge-windows.pyz"
    installer.standalone(app)
    with zipfile.ZipFile(app) as packed:
        assert set(packed.namelist()) == {"__main__.py", "launchkit/__init__.py",
            "launchkit/windows_launcher_storage.py", "launchkit/windows_private_storage.py"}
        assert packed.read("__main__.py") == SCRIPT.read_bytes()
    with pytest.raises(FileExistsError):
        installer.standalone(app)
    probe = """import runpy, sys
sys.path.insert(0, sys.argv[1])
namespace = runpy.run_path(sys.argv[1])
assert 'launchkit' not in sys.modules
assert namespace['_storage']().__file__.startswith(sys.argv[1])
"""
    subprocess.run([sys.executable, "-I", "-B", "-S", "-c", probe, app], cwd=tmp_path, check=True, timeout=10)
    result = subprocess.run([sys.executable, "-I", "-B", "-S", app, "download", "--destination", "new",
                             "--sha256", "a" * 64, "--sha256", "b" * 64],
                            cwd=tmp_path, capture_output=True, timeout=10)
    assert result.returncode == 2 and b"exactly one" in result.stderr


def test_uses_verified_snapshot_and_pins_private_tree_until_complete(tmp_path, portable, monkeypatch):
    archive, destination, digest = download(tmp_path)

    def after_digest():
        archive.write_bytes(b"replaced")
        return portable

    monkeypatch.setattr(installer, "_storage", after_digest)
    root = installer.unpack(archive, destination, digest.upper())
    assert root == destination / ROOT and root.is_absolute()
    assert not portable.held
    for name, data in FILES.items():
        assert (root / name).read_bytes() == data


@pytest.mark.parametrize("digest", [None, "", "0" * 64, "f" * 65, "g" * 64])
def test_no_import_or_archive_parsing_without_matching_pin(tmp_path, portable, monkeypatch, digest):
    archive, destination, _ = download(tmp_path)
    monkeypatch.setattr(installer, "_storage", lambda: pytest.fail("storage imported"))
    monkeypatch.setattr(tarfile, "open", lambda **kw: pytest.fail("tar opened"))
    with pytest.raises(ValueError, match="SHA-256"):
        installer.unpack(archive, destination, digest)
    assert not destination.exists()


@pytest.mark.parametrize("issue", ["linked", "oversized", "relative", "existing", "owner", "changed", "unexpected"])
def test_unsafe_storage_is_refused(tmp_path, portable, monkeypatch, issue):
    archive, destination, digest = download(tmp_path)
    write = portable.create_private

    def change(path, data):
        write(path, data)
        if path.name == "rpc_gateway.exe":
            if issue == "changed":
                path.write_bytes(b"changed")
            else:
                (path.parent / "surprise.dll").touch()

    if issue == "linked":
        (tmp_path / "other").hardlink_to(archive)
    elif issue == "oversized":
        monkeypatch.setattr(installer, "_ARCHIVE_LIMIT", archive.stat().st_size)
    elif issue == "relative":
        destination = Path("relative")
    elif issue == "existing":
        destination.mkdir()
        (destination / "keep").write_bytes(b"keep")
    elif issue == "owner":
        def refuse(parent):
            raise PermissionError
        portable.win.verify_handle_owner = refuse
    else:
        portable.create_private = change
    with pytest.raises((ValueError, PermissionError, FileExistsError)):
        installer.unpack(archive, destination, digest)
    assert not portable.held
    assert not (destination / ROOT / "launch.py").exists()
    if issue == "existing":
        assert (destination / "keep").read_bytes() == b"keep"
    elif issue in ("linked", "oversized", "owner"):
        assert not destination.exists()


@pytest.mark.parametrize("name", [
    "../outside", "/absolute", "C:/absolute", "other/file", ROOT + "/./same", ROOT + "/../other",
    ROOT + "//other", ROOT + "/bin/CON.txt", ROOT + r"/bin/..\other", ROOT + "/bin/tool:stream",
    ROOT + "/bin/A.", ROOT + "/bin/A ", ROOT + "/bin/A~1", ROOT + "/bin/launch.py/",
    ROOT + "/Bin/other", ROOT + "/LAUNCH.py", ROOT + "/launch.py", ROOT + "/bin",
])
def test_only_unique_plain_names_in_the_declared_tree(tmp_path, portable, name):
    args = download(tmp_path, extra=tarfile.TarInfo(name))
    with pytest.raises(ValueError, match="member"):
        installer.unpack(*args)
    assert not (args[1] / ROOT / "launch.py").exists() and not portable.held


@pytest.mark.parametrize("kind", [tarfile.SYMTYPE, tarfile.LNKTYPE, tarfile.CHRTYPE, tarfile.FIFOTYPE,
                                 tarfile.CONTTYPE, tarfile.BLKTYPE])
def test_special_entries_refused(tmp_path, portable, kind):
    member = tarfile.TarInfo(ROOT + "/other")
    member.type = kind
    if kind in (tarfile.SYMTYPE, tarfile.LNKTYPE):
        member.linkname = ROOT + "/launch.py"
    with pytest.raises(ValueError, match="member"):
        installer.unpack(*download(tmp_path, extra=member))


@pytest.mark.parametrize("change", [
    lambda files, manifest: manifest.update(target="linux-x86_64"),
    lambda files, manifest: manifest.update(version="1.2.4"),
    lambda files, manifest: manifest.update(schema=True),
    lambda files, manifest: files.update({"launch.py": b"changed"}),
    lambda files, manifest: manifest["files"]["bin/rpc_gateway.exe"].update(size=7.0),
    lambda files, manifest: (files.pop("bin/rpc_gateway.exe"), manifest["files"].pop("bin/rpc_gateway.exe")),
])
def test_manifest_must_match_download(tmp_path, portable, change):
    args = download(tmp_path, change=change)
    with pytest.raises(ValueError, match="manifest"):
        installer.unpack(*args)
    assert not (args[1] / ROOT / "launch.py").exists() and not portable.held


def test_wrong_root_and_truncated_gzip_refused(tmp_path, portable):
    with pytest.raises(ValueError, match="version directory"):
        installer.unpack(*download(tmp_path, root="meerkat-connect-forge-1.2.3-linux-x86_64"))
    archive, destination, _ = download(tmp_path)
    data = archive.read_bytes()[:-4]
    archive.write_bytes(data)
    with pytest.raises(EOFError):
        installer.unpack(archive, destination.with_name("other"), hashlib.sha256(data).hexdigest())


def test_round_trip_through_the_companion_producer(tmp_path, portable, monkeypatch):
    monkeypatch.setattr(sys, "path", sys.path.copy())
    spec = util.spec_from_file_location("producer", SCRIPT.with_name("connect-forge-downloads.py"))
    producer = util.module_from_spec(spec)
    spec.loader.exec_module(producer)
    bundle = tmp_path / ROOT
    for name, data in FILES.items():
        path = bundle / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
    installer.standalone(bundle / "unpack-forge-windows.pyz")
    identity = dict(schema=1, version="1.2.3", target="windows-x86_64", commit="a" * 40)
    producer.write_manifest(bundle, identity, installer._TOOLS)
    archive = tmp_path / (ROOT + ".tar.gz")
    producer.pack(bundle, archive)
    root = installer.unpack(archive, tmp_path / "installed", producer.sha256(archive))
    for path in bundle.rglob("*"):
        if path.is_file():
            assert (root / path.relative_to(bundle)).read_bytes() == path.read_bytes()
    assert not portable.held
