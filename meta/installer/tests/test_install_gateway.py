"""Generated installer recovery preserves pinned release verification."""
import hashlib
import importlib.util
import io
import json
from pathlib import Path
import tarfile

import pytest


def installer(tmp_path, monkeypatch, target="aarch64-apple-darwin"):
    source = Path(__file__).resolve().parents[1] / "launchkit/templates/install_gateway.py"
    (tmp_path / "install_gateway.py").write_text(source.read_text())
    (tmp_path / "deployment.json").write_text(json.dumps({"mobkitVersion": "0.8.42"}))
    spec = importlib.util.spec_from_file_location("isolated_gateway_installer", tmp_path / "install_gateway.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    monkeypatch.delenv("MOBKIT_RPC_GATEWAY_BIN", raising=False)
    if target is not None:
        monkeypatch.setattr(module, "platform_target", lambda: target)
    return module


def official_assets(module, monkeypatch):
    assets = {}
    for name, prefix in module.BINARIES.items():
        stream = io.BytesIO()
        with tarfile.open(fileobj=stream, mode="w:gz") as archive:
            binary = b"verified official fixture " + name.encode()
            member = tarfile.TarInfo(name)
            member.size = len(binary)
            archive.addfile(member, io.BytesIO(binary))
        assets[f"{prefix}-{module.VERSION}-aarch64-apple-darwin.tar.gz"] = stream.getvalue()
    assets["checksums.sha256"] = "".join(
        hashlib.sha256(payload).hexdigest() + "  " + name + "\n"
        for name, payload in assets.items()).encode()
    calls = []
    def receive(url, limit, missing=None):
        name = url.rsplit("/", 1)[-1]
        calls.append(name)
        assert url.startswith(module.RELEASE_URL + "/")
        assert len(assets[name]) <= limit
        yield assets[name]
    monkeypatch.setattr(module, "receive", receive)
    return assets, calls


def no_network(message):
    def receive(*args, **kwargs):
        pytest.fail(message)
    return receive


def left_in_bin(tmp_path):
    """The names in .bin. An install leaves nothing there but what it installed: no file to lock on either."""
    return sorted(path.name for path in (tmp_path / ".bin").iterdir())


def test_reinstallation_rehashes_owned_official_cache_without_network_or_rewrites(tmp_path, monkeypatch):
    module = installer(tmp_path, monkeypatch)
    _, calls = official_assets(module, monkeypatch)
    module.main()
    assert len(calls) == 3
    paths = list((tmp_path / ".bin").iterdir())
    saved = {path.name: (path.read_bytes(), path.stat().st_mtime_ns) for path in paths}
    monkeypatch.setattr(module, "receive", no_network("A complete verified cache must not download again"))
    module.main()
    assert saved == {path.name: (path.read_bytes(), path.stat().st_mtime_ns) for path in paths}


@pytest.mark.parametrize("invalid", [
    "modified-binary", "modified-receipt", "missing-receipt", "bad-json", "wrong-version",
    "wrong-target", "wrong-release", "invalid-archive-hash", "explicit-override",
    "public-binary", "public-receipt", "not-executable", "binary-link", "receipt-link",
    "binary-hardlink", "receipt-hardlink", "oversized-binary", "oversized-receipt",
])
def test_invalid_cache_redownloads_only_the_affected_official_binary(tmp_path, monkeypatch, invalid):
    module = installer(tmp_path, monkeypatch)
    assets, calls = official_assets(module, monkeypatch)
    module.main()
    calls.clear()
    binary, receipt = tmp_path / ".bin/rpc_gateway", tmp_path / ".bin/rpc_gateway.receipt.json"
    unchanged = tmp_path / ".bin/mobkit_gateway"
    previous = (unchanged.read_bytes(), unchanged.stat().st_mtime_ns)
    if invalid == "modified-binary":
        binary.write_bytes(b"not the verified bytes")
    elif invalid == "missing-receipt":
        receipt.unlink()
    elif invalid == "bad-json":
        receipt.write_text("[]")
    elif invalid in {"public-binary", "public-receipt", "not-executable"}:
        (receipt if invalid == "public-receipt" else binary).chmod(0o644 if invalid != "not-executable" else 0o600)
    elif invalid.endswith("-link") or invalid.endswith("-hardlink"):
        target = receipt if invalid.startswith("receipt") else binary
        outside = tmp_path / ("outside-" + target.name)
        target.replace(outside)
        if invalid.endswith("-hardlink"):
            target.hardlink_to(outside)
        else:
            target.symlink_to(outside)
    elif invalid == "oversized-binary":
        monkeypatch.setattr(module, "MAX_BINARY_BYTES", len(binary.read_bytes()) - 1)
    elif invalid == "oversized-receipt":
        # The manifest itself remains under this limit, but the padded cached
        # receipt cannot be loaded as an unbounded trusted cache record.
        receipt.write_text(receipt.read_text() + " " * 2000)
        monkeypatch.setattr(module, "MAX_MANIFEST_BYTES", 1000)
    else:
        data = json.loads(receipt.read_text())
        field, value = {
            "modified-receipt": ("binary_sha256", "0" * 64),
            "wrong-version": ("version", "0.0.0"),
            "wrong-target": ("archive", "mobkit-rpc-gateway-0.8.42-x86_64-apple-darwin.tar.gz"),
            "wrong-release": ("release_url", "https://untrusted.example/release"),
            "invalid-archive-hash": ("archive_sha256", "z" * 64),
            "explicit-override": ("source", "explicit_override"),
        }[invalid]
        data[field] = value
        receipt.write_text(json.dumps(data))
    if invalid == "oversized-binary":
        # Restore the ordinary bound only after proving this cache is rejected;
        # the actual newly downloaded fixture must still pass bounded extraction.
        assert not module.verified_cache(tmp_path / ".bin", "rpc_gateway", module.platform_target())
        monkeypatch.setattr(module, "MAX_BINARY_BYTES", 512 * 1024 * 1024)
        binary.write_bytes(b"changed")
    module.main()
    assert calls == ["checksums.sha256", "mobkit-rpc-gateway-0.8.42-aarch64-apple-darwin.tar.gz"]
    assert (unchanged.read_bytes(), unchanged.stat().st_mtime_ns) == previous
    assert module.verified_cache(tmp_path / ".bin", "rpc_gateway", module.platform_target())


def test_failed_replacement_preserves_cached_peer_and_previous_invalid_binary(tmp_path, monkeypatch):
    module = installer(tmp_path, monkeypatch)
    assets, calls = official_assets(module, monkeypatch)
    module.main()
    binary = tmp_path / ".bin/mobkit_gateway"
    binary.write_bytes(b"previous bytes needing repair")
    saved = {path.name: path.read_bytes() for path in (tmp_path / ".bin").iterdir()}
    name = "mobkit-gateway-0.8.42-aarch64-apple-darwin.tar.gz"
    assets[name] = b"corrupted download"
    with pytest.raises(SystemExit, match="checksum mismatch"):
        module.main()
    assert saved == {path.name: path.read_bytes() for path in (tmp_path / ".bin").iterdir()}


def test_cache_does_not_follow_a_symbolic_binary_directory(tmp_path, monkeypatch):
    module = installer(tmp_path, monkeypatch)
    outside = tmp_path / "outside"
    outside.mkdir()
    (tmp_path / ".bin").symlink_to(outside, target_is_directory=True)
    monkeypatch.setattr(module, "receive", no_network("Reject the unsafe destination before any download"))
    with pytest.raises(SystemExit, match="ordinary directory"):
        module.main()
    assert not list(outside.iterdir())


def test_content_length_truncation_never_returns_incomplete_archive_bytes(tmp_path, monkeypatch):
    module = installer(tmp_path, monkeypatch)
    class Response(io.BytesIO):
        headers = {"Content-Length": "10"}
        def geturl(self):
            return "https://release.example/archive"
    monkeypatch.setattr(module.urllib.request, "urlopen", lambda *args, **kwargs: Response(b"truncated"))
    with pytest.raises(SystemExit, match="incomplete"):
        module.download("https://release.example/archive", 20)


def test_explicit_override_never_becomes_an_official_cached_gateway(tmp_path, monkeypatch):
    module = installer(tmp_path, monkeypatch)
    _, calls = official_assets(module, monkeypatch)
    module.main()
    selected = tmp_path / "explicit-selected-rpc"
    selected.write_bytes(b"explicitly selected executable")
    selected.chmod(0o700)
    monkeypatch.setenv("MOBKIT_RPC_GATEWAY_BIN", str(selected))
    calls.clear()
    module.main()
    assert not calls
    assert not module.verified_cache(tmp_path / ".bin", "rpc_gateway", module.platform_target())
    assert (tmp_path / ".bin/rpc_gateway").read_bytes() == selected.read_bytes()


def file_sha256(path):
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        while chunk := handle.read(1024 * 1024):
            digest.update(chunk)
    return digest.hexdigest()


def test_an_install_never_holds_an_archive_or_a_binary_whole(tmp_path, monkeypatch):
    import os
    import tracemalloc
    module = installer(tmp_path, monkeypatch)
    size = 24 * 1024 * 1024
    # One random megabyte, repeated: gzip finds nothing to compress in it, so
    # each archive is about as large as its binary.
    block = os.urandom(1024 * 1024)

    class Repeated(io.RawIOBase):
        def __init__(self):
            self.left = size
        def readable(self):
            return True
        def readinto(self, buffer):
            count = min(len(buffer), self.left, len(block) - (size - self.left) % len(block))
            start = (size - self.left) % len(block)
            buffer[:count] = block[start:start + count]
            self.left -= count
            return count

    release = tmp_path / "release"
    release.mkdir()
    binary_digest = hashlib.sha256()
    for _ in range(size // len(block)):
        binary_digest.update(block)
    rows = []
    for name, prefix in module.BINARIES.items():
        archive_name = f"{prefix}-{module.VERSION}-aarch64-apple-darwin.tar.gz"
        with tarfile.open(release / archive_name, "w:gz", compresslevel=1) as archive:
            member = tarfile.TarInfo(name)
            member.size = size
            archive.addfile(member, Repeated())
        assert (release / archive_name).stat().st_size > size * 0.9
        rows.append(file_sha256(release / archive_name) + "  " + archive_name + "\n")
    (release / "checksums.sha256").write_text("".join(rows))

    class Response:
        def __init__(self, path):
            self.file, self.headers = path.open("rb"), {"Content-Length": str(path.stat().st_size)}
        def geturl(self):
            return "https://release.example/asset"
        def read(self, count):
            return self.file.read(count)
        def __enter__(self):
            return self
        def __exit__(self, *error):
            self.file.close()

    monkeypatch.setattr(module.urllib.request, "urlopen",
        lambda request, timeout: Response(release / request.full_url.rsplit("/", 1)[-1]))
    tracemalloc.start()
    try:
        module.main()
        peak = tracemalloc.get_traced_memory()[1]
    finally:
        tracemalloc.stop()
    # Two archives and two binaries of 24 MiB each went through; a quarter of
    # one is the most the install may have held at any moment.
    assert peak < size // 4, f"the install held {peak:,} bytes at its peak"
    assert left_in_bin(tmp_path) == sorted(
        entry for name in module.BINARIES for entry in (name, name + ".receipt.json"))
    for name, prefix in module.BINARIES.items():
        installed = tmp_path / ".bin" / name
        assert installed.stat().st_size == size and installed.stat().st_mode & 0o777 == 0o700
        assert file_sha256(installed) == binary_digest.hexdigest()
        receipt = json.loads((tmp_path / ".bin" / (name + ".receipt.json")).read_text())
        archive_name = f"{prefix}-{module.VERSION}-aarch64-apple-darwin.tar.gz"
        assert receipt["archive_sha256"] == file_sha256(release / archive_name)
        assert receipt["binary_sha256"] == binary_digest.hexdigest()
        assert module.verified_cache(tmp_path / ".bin", name, module.platform_target())


def test_a_failed_first_install_leaves_no_staged_file(tmp_path, monkeypatch):
    module = installer(tmp_path, monkeypatch)
    assets, calls = official_assets(module, monkeypatch)
    # The first archive is received, verified and staged; the second is not the one the manifest names.
    assets["mobkit-gateway-0.8.42-aarch64-apple-darwin.tar.gz"] = b"corrupted download"
    with pytest.raises(SystemExit, match="checksum mismatch"):
        module.main()
    assert len(calls) == 3
    assert left_in_bin(tmp_path) == []


def test_an_archive_past_its_limit_is_refused_while_it_is_received(tmp_path, monkeypatch):
    module = installer(tmp_path, monkeypatch)
    assets, _ = official_assets(module, monkeypatch)
    name = "mobkit-rpc-gateway-0.8.42-aarch64-apple-darwin.tar.gz"
    delivered = []
    def receive(url, limit, missing=None):
        if not url.endswith(name):
            yield assets[url.rsplit("/", 1)[-1]]
            return
        # A source that ignores the limit it was given: one piece inside it, then more.
        for piece in (b"x" * limit, b"x", b"never asked for"):
            delivered.append(len(piece))
            yield piece
    monkeypatch.setattr(module, "receive", receive)
    monkeypatch.setattr(module, "MAX_ARCHIVE_BYTES", 4096)
    with pytest.raises(SystemExit, match="archive exceeded its size limit"):
        module.main()
    # Refused at the first byte past the limit, with nothing left behind.
    assert delivered == [4096, 1]
    assert left_in_bin(tmp_path) == []


def test_an_archive_whose_compressed_stream_is_cut_short_installs_nothing(tmp_path, monkeypatch):
    module = installer(tmp_path, monkeypatch)
    assets, _ = official_assets(module, monkeypatch)
    name = "mobkit-rpc-gateway-0.8.42-aarch64-apple-darwin.tar.gz"
    # The binary and the end of the tar are all there; only the gzip trailer is
    # cut. The manifest names these very bytes, so the checksum passes.
    assets[name] = assets[name][:-4]
    assets["checksums.sha256"] = "".join(
        hashlib.sha256(payload).hexdigest() + "  " + asset + "\n"
        for asset, payload in assets.items() if asset != "checksums.sha256").encode()
    with pytest.raises(SystemExit, match="could not be read"):
        module.main()
    assert left_in_bin(tmp_path) == []


def test_what_follows_the_binary_in_an_archive_counts_toward_its_decompressed_limit(tmp_path, monkeypatch):
    import gzip
    module = installer(tmp_path, monkeypatch)
    assets, _ = official_assets(module, monkeypatch)
    name = "mobkit-rpc-gateway-0.8.42-aarch64-apple-darwin.tar.gz"
    stream = io.BytesIO()
    with tarfile.open(fileobj=stream, mode="w") as archive:
        binary = b"verified official fixture rpc_gateway"
        member = tarfile.TarInfo("rpc_gateway")
        member.size = len(binary)
        archive.addfile(member, io.BytesIO(binary))
    # A whole, well-formed archive of one binary, and 15,000 more bytes after its end.
    assert len(stream.getvalue()) == 10240
    assets[name] = gzip.compress(stream.getvalue() + bytes(15000))
    assets["checksums.sha256"] = "".join(
        hashlib.sha256(payload).hexdigest() + "  " + asset + "\n"
        for asset, payload in assets.items() if asset != "checksums.sha256").encode()
    monkeypatch.setattr(module, "MAX_BINARY_BYTES", 100)
    monkeypatch.setattr(module, "MAX_TAR_OVERHEAD", 20000)
    with pytest.raises(SystemExit, match="decompressed size limit"):
        module.main()
    assert left_in_bin(tmp_path) == []


@pytest.mark.parametrize("overhead,fits", [(10140, True), (10139, False)], ids=["at-the-limit", "one-byte-past-the-limit"])
def test_the_decompressed_limit_is_exact(tmp_path, monkeypatch, overhead, fits):
    module = installer(tmp_path, monkeypatch)
    official_assets(module, monkeypatch)
    # Each fixture archive decompresses to exactly 10,240 bytes: a binary of
    # at most 100 bytes and what tar puts around it.
    monkeypatch.setattr(module, "MAX_BINARY_BYTES", 100)
    monkeypatch.setattr(module, "MAX_TAR_OVERHEAD", overhead)
    if fits:
        module.main()
        assert left_in_bin(tmp_path) == sorted(
            entry for name in module.BINARIES for entry in (name, name + ".receipt.json"))
    else:
        with pytest.raises(SystemExit, match="decompressed size limit"):
            module.main()
        assert left_in_bin(tmp_path) == []


def test_an_archive_that_holds_a_second_member_installs_nothing(tmp_path, monkeypatch):
    module = installer(tmp_path, monkeypatch)
    assets, _ = official_assets(module, monkeypatch)
    name = "mobkit-rpc-gateway-0.8.42-aarch64-apple-darwin.tar.gz"
    stream = io.BytesIO()
    with tarfile.open(fileobj=stream, mode="w:gz") as archive:
        # The binary, whole and first, and one more file after it.
        for member_name, content in (("rpc_gateway", b"verified official fixture rpc_gateway"),
                                     ("rpc_gateway.second", b"a second member")):
            member = tarfile.TarInfo(member_name)
            member.size = len(content)
            archive.addfile(member, io.BytesIO(content))
    assets[name] = stream.getvalue()
    assets["checksums.sha256"] = "".join(
        hashlib.sha256(payload).hexdigest() + "  " + asset + "\n"
        for asset, payload in assets.items() if asset != "checksums.sha256").encode()
    with pytest.raises(SystemExit) as refused:
        module.main()
    assert str(refused.value) == "Unexpected gateway archive structure. No binary was installed."
    assert left_in_bin(tmp_path) == []


@pytest.mark.parametrize("size,fits", [(0, False), (100, True), (101, False)],
                         ids=["empty", "at-the-limit", "one-byte-past-the-limit"])
def test_an_explicitly_selected_gateway_is_judged_by_its_size_before_anything_is_requested(
        tmp_path, monkeypatch, size, fits):
    module = installer(tmp_path, monkeypatch)
    _, calls = official_assets(module, monkeypatch)
    monkeypatch.setattr(module, "MAX_BINARY_BYTES", 100)
    selected = tmp_path / "explicit-selected-rpc"
    selected.write_bytes(b"x" * size)
    selected.chmod(0o700)
    monkeypatch.setenv("MOBKIT_RPC_GATEWAY_BIN", str(selected))
    if fits:
        module.main()
        assert (tmp_path / ".bin/rpc_gateway").read_bytes() == selected.read_bytes()
    else:
        with pytest.raises(SystemExit) as refused:
            module.main()
        assert str(refused.value) == "The explicitly selected gateway has an invalid size."
        # Refused before the release was asked for anything and before .bin was made.
        assert calls == [] and not (tmp_path / ".bin").exists()


def test_the_copy_of_an_explicitly_selected_gateway_counts_its_bytes_again(tmp_path, monkeypatch):
    module = installer(tmp_path, monkeypatch)
    monkeypatch.setattr(module, "MAX_BINARY_BYTES", 100)
    directory = tmp_path / ".bin"
    directory.mkdir(mode=0o700)
    # A file that is not what its size said a moment ago: the copy judges what it read.
    for size in (0, 101):
        selected = tmp_path / "explicit-selected-rpc"
        selected.write_bytes(b"x" * size)
        with pytest.raises(SystemExit) as refused:
            module.selected_binary(selected, directory)
        assert str(refused.value) == "The explicitly selected gateway has an invalid size."
        assert list(directory.iterdir()) == []


# One install in a process of its own, against a release kept in a folder.
# With "hold" it stops once, makes the file "reached" and waits until the file
# "hold" exists: in the middle of its first archive, or with "hold_at":
# "folder" between making its staging folder and taking that folder's lock.
# With "file_size_limit" its process may write no file larger than that. With
# "ignored" the named signal is ignored before the install begins, as under
# nohup. The file "started" is made just before the install begins.
DRIVEN_INSTALL = '''\
import importlib.util, json, os, pathlib, resource, signal, sys, time
root, options = pathlib.Path(sys.argv[1]), json.loads(sys.argv[2])
spec = importlib.util.spec_from_file_location("driven_gateway_installer", root / "install_gateway.py")
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)
module.platform_target = lambda: "aarch64-apple-darwin"
release = pathlib.Path(options["release"])
held_at = options.get("hold_at", "archive") if options.get("hold") else None
def wait_here():
    pathlib.Path(options["reached"]).touch()
    while not os.path.exists(options["hold"]):
        time.sleep(.02)
def receive(url, limit, missing=None):
    name = url.rsplit("/", 1)[-1]
    with (release / name).open("rb") as asset:
        pieces = 0
        while chunk := asset.read(64 * 1024):
            yield chunk
            pieces += 1
            if pieces == 1 and name.endswith(".tar.gz") and held_at == "archive":
                wait_here()
module.receive = receive
if held_at == "folder":
    take_lock = module.locked
    def locked(path, **how):
        # The one lock an install waits for on a file: its own folder's.
        if how.get("wait") and not how.get("folder"):
            wait_here()
        return take_lock(path, **how)
    module.locked = locked
if options.get("file_size_limit"):
    resource.setrlimit(resource.RLIMIT_FSIZE,
                       (options["file_size_limit"], resource.getrlimit(resource.RLIMIT_FSIZE)[1]))
if options.get("ignored"):
    signal.signal(getattr(signal, options["ignored"]), signal.SIG_IGN)
if options.get("started"):
    pathlib.Path(options["started"]).touch()
module.main()
'''


def release_folder(tmp_path, module, size):
    """A release in a folder: per binary one archive of `size` bytes that do not compress, and the manifest."""
    import os
    release = tmp_path / "release"
    release.mkdir()
    rows = []
    for name, prefix in module.BINARIES.items():
        archive_name = f"{prefix}-{module.VERSION}-aarch64-apple-darwin.tar.gz"
        with tarfile.open(release / archive_name, "w:gz", compresslevel=1) as archive:
            member = tarfile.TarInfo(name)
            member.size = size
            archive.addfile(member, io.BytesIO(os.urandom(size)))
        rows.append(file_sha256(release / archive_name) + "  " + archive_name + "\n")
    (release / "checksums.sha256").write_text("".join(rows))
    return release


def driven_install(tmp_path, release, **options):
    import subprocess
    import sys
    driver = tmp_path / "driven_install.py"
    driver.write_text(DRIVEN_INSTALL)
    return subprocess.Popen(
        [sys.executable, "-I", "-B", str(driver), str(tmp_path), json.dumps({"release": str(release), **options})],
        stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)


def test_a_write_that_fails_while_an_archive_is_received_says_so_and_leaves_nothing(tmp_path, monkeypatch):
    module = installer(tmp_path, monkeypatch)
    release = release_folder(tmp_path, module, 512 * 1024)
    # The file system takes 100,000 bytes of the first staged archive and no more.
    process = driven_install(tmp_path, release, file_size_limit=100_000)
    _, errors = process.communicate(timeout=60)
    # The message and nothing else: no error of the file's own in its place.
    assert errors.strip() == module.NOT_STORED
    assert process.returncode == 1
    assert left_in_bin(tmp_path) == []


def staging_folders(tmp_path):
    return sorted((tmp_path / ".bin").glob(".staging-*"))


def reached(process, marker, what):
    """Wait until an install in a process of its own has made the file `marker`."""
    import time
    deadline = time.monotonic() + 30
    while not marker.exists():
        assert process.poll() is None, process.communicate()
        assert time.monotonic() < deadline, f"the install did not reach {what}"
        time.sleep(.02)


def held_install(tmp_path, release, tag, **options):
    """An install in a process of its own, returned once it stands where it is held.

    That is the middle of its first archive, or with hold_at="folder" the
    moment between making its staging folder and taking that folder's lock.
    The file returned with it lets it go on once it exists.
    """
    marker, hold = tmp_path / f"reached-{tag}", tmp_path / f"hold-{tag}"
    process = driven_install(tmp_path, release, reached=str(marker), hold=str(hold), **options)
    reached(process, marker, "the place where it is held")
    return process, hold


def installed(module):
    return sorted(entry for name in module.BINARIES for entry in (name, name + ".receipt.json"))


@pytest.mark.parametrize("request_to_end", ["SIGTERM", "SIGHUP"])
def test_an_install_that_is_asked_to_end_removes_what_it_staged(tmp_path, monkeypatch, request_to_end):
    import signal
    module = installer(tmp_path, monkeypatch)
    release = release_folder(tmp_path, module, 512 * 1024)
    process, _ = held_install(tmp_path, release, "asked")
    [folder] = staging_folders(tmp_path)
    # In the middle of its first archive: a part of it is staged in the install's own folder.
    assert sum(path.stat().st_size for path in folder.iterdir()) > 0
    number = getattr(signal, request_to_end)
    process.send_signal(number)
    process.communicate(timeout=30)
    # An ordinary exit, with the number a shell gives such an end, and nothing left.
    assert process.returncode == 128 + number
    assert left_in_bin(tmp_path) == []


def test_the_next_install_removes_what_a_killed_install_left_before_it_stages_anything(tmp_path, monkeypatch):
    import signal
    module = installer(tmp_path, monkeypatch)
    release = release_folder(tmp_path, module, 512 * 1024)
    killed, _ = held_install(tmp_path, release, "killed")
    [left] = staging_folders(tmp_path)
    killed.kill()
    killed.communicate(timeout=30)
    assert killed.returncode == -signal.SIGKILL
    # Nothing of the install ran after the kill: its folder is there, with a part of an archive in it.
    assert left.is_dir() and sum(path.stat().st_size for path in left.iterdir()) > 0
    # The next install, stopped in the middle of its own first archive. The
    # dead install's folder is gone by then: it went before anything was
    # staged, so its size is counted against nothing from here on.
    following, hold = held_install(tmp_path, release, "following")
    [own] = staging_folders(tmp_path)
    assert own != left and not left.exists()
    hold.touch()
    _, errors = following.communicate(timeout=60)
    assert following.returncode == 0, errors
    assert left_in_bin(tmp_path) == installed(module)
    for name in module.BINARIES:
        assert module.verified_cache(tmp_path / ".bin", name, module.platform_target())


def test_two_installs_at_once_each_keep_their_own_staging_and_both_succeed(tmp_path, monkeypatch):
    module = installer(tmp_path, monkeypatch)
    release = release_folder(tmp_path, module, 512 * 1024)
    first, first_hold = held_install(tmp_path, release, "first")
    [first_folder] = staging_folders(tmp_path)
    staged_by_first = {path.name: path.stat().st_size for path in first_folder.iterdir()}
    # The second starts while the first runs: its start removes nothing of the first's.
    second, second_hold = held_install(tmp_path, release, "second")
    folders = staging_folders(tmp_path)
    assert len(folders) == 2 and first_folder in folders
    assert {path.name: path.stat().st_size for path in first_folder.iterdir()} == staged_by_first
    first_hold.touch()
    _, errors = first.communicate(timeout=60)
    assert first.returncode == 0, errors
    # The first is done and its folder is gone; the second still has its own.
    assert staging_folders(tmp_path) == [folder for folder in folders if folder != first_folder]
    second_hold.touch()
    _, errors = second.communicate(timeout=60)
    assert second.returncode == 0, errors
    assert left_in_bin(tmp_path) == installed(module)
    for name in module.BINARIES:
        assert module.verified_cache(tmp_path / ".bin", name, module.platform_target())


def left_by_a_dead_install(directory):
    """What an install that is gone left in .bin: its folder, its lock file, a part of an archive."""
    left = directory / ".staging-left"
    left.mkdir(mode=0o700)
    (left / ".lock").touch()
    (left / ".archive-part").write_bytes(b"x" * 4096)
    return left


@pytest.mark.parametrize("locks", ["advisory-locks", "the-lock-on-bin-is-refused", "no-advisory-locks"])
def test_a_staging_folder_is_removed_only_when_its_install_is_proven_gone(tmp_path, monkeypatch, locks):
    module = installer(tmp_path, monkeypatch)
    official_assets(module, monkeypatch)
    directory = tmp_path / ".bin"
    directory.mkdir(mode=0o700)
    left = left_by_a_dead_install(directory)
    if locks == "no-advisory-locks":
        # A system without advisory locks: nothing can be proven gone.
        monkeypatch.setattr(module, "fcntl", None)
    elif locks == "the-lock-on-bin-is-refused":
        import errno
        import fcntl
        import os
        import stat

        class RefusesFolders:
            """A file system that locks files and refuses the lock of a folder."""
            LOCK_EX, LOCK_NB = fcntl.LOCK_EX, fcntl.LOCK_NB

            @staticmethod
            def flock(descriptor, operation):
                if stat.S_ISDIR(os.fstat(descriptor).st_mode):
                    raise OSError(errno.EBADF, "Bad file descriptor")
                return fcntl.flock(descriptor, operation)

        monkeypatch.setattr(module, "fcntl", RefusesFolders)
    module.main()
    if locks == "advisory-locks":
        assert left_in_bin(tmp_path) == installed(module)
    else:
        # The folder stays as it was, though its own lock could be taken where
        # files are locked: without the short lock on .bin nothing is removed.
        # The install's own folder is gone all the same.
        assert left_in_bin(tmp_path) == sorted([".staging-left", *installed(module)])
        assert sorted(path.name for path in left.iterdir()) == [".archive-part", ".lock"]
        assert (left / ".archive-part").read_bytes() == b"x" * 4096
    for name in module.BINARIES:
        assert module.verified_cache(directory, name, module.platform_target())


def test_a_folder_just_made_and_not_yet_locked_is_not_taken_for_a_dead_installs(tmp_path, monkeypatch):
    import time
    module = installer(tmp_path, monkeypatch)
    release = release_folder(tmp_path, module, 512 * 1024)
    # The first install has made its folder and has not yet taken its lock.
    first, first_hold = held_install(tmp_path, release, "first", hold_at="folder")
    [first_folder] = staging_folders(tmp_path)
    assert list(first_folder.iterdir()) == []
    # A second install begins in that moment. For as long as it is watched it
    # neither removes that folder nor makes its own: it waits for the lock on
    # .bin, which the first holds until its own folder is locked.
    started = tmp_path / "started-second"
    second = driven_install(tmp_path, release, started=str(started))
    reached(second, started, "its beginning")
    watched_until = time.monotonic() + 1.5
    while time.monotonic() < watched_until:
        assert second.poll() is None, second.communicate()
        assert staging_folders(tmp_path) == [first_folder]
        time.sleep(.05)
    first_hold.touch()
    _, errors = first.communicate(timeout=60)
    assert first.returncode == 0, errors
    _, errors = second.communicate(timeout=60)
    assert second.returncode == 0, errors
    assert left_in_bin(tmp_path) == installed(module)
    for name in module.BINARIES:
        assert module.verified_cache(tmp_path / ".bin", name, module.platform_target())


def test_an_install_with_nothing_to_download_still_removes_what_a_dead_install_left(tmp_path, monkeypatch):
    module = installer(tmp_path, monkeypatch)
    official_assets(module, monkeypatch)
    module.main()
    left_by_a_dead_install(tmp_path / ".bin")
    monkeypatch.setattr(module, "receive", no_network("A complete verified cache must not download again"))
    module.main()
    assert left_in_bin(tmp_path) == installed(module)


def test_after_a_failed_first_install_the_hosts_cache_is_still_copied_in(tmp_path, monkeypatch):
    from launchkit import bootstrap
    from launchkit.deployment_cache import seed_release_cache
    from test_deployment_cache import release_cache
    module = installer(tmp_path, monkeypatch)
    assets, _ = official_assets(module, monkeypatch)
    # Past its manifest: the first archive is staged, the second is not the one the manifest names.
    assets["mobkit-gateway-0.8.42-aarch64-apple-darwin.tar.gz"] = b"corrupted download"
    with pytest.raises(SystemExit, match="checksum mismatch"):
        module.main()
    # The retry's seeding leaves alone a .bin that holds anything. The failed
    # install left nothing in it, so the host's verified cache is copied in.
    assert left_in_bin(tmp_path) == []
    seeded = seed_release_cache(tmp_path, {"mobkitVersion": bootstrap.VERSION}, source_directory=release_cache(tmp_path))
    assert seeded == ["rpc_gateway", "mobkit_gateway"]


def test_a_symbolic_link_named_like_a_staging_folder_is_passed_by(tmp_path, monkeypatch):
    module = installer(tmp_path, monkeypatch)
    official_assets(module, monkeypatch)
    directory = tmp_path / ".bin"
    directory.mkdir(mode=0o700)
    outside = tmp_path / "outside"
    outside.mkdir()
    (outside / "kept").write_bytes(b"no install's file")
    (directory / ".staging-link").symlink_to(outside, target_is_directory=True)
    module.main()
    # Neither removed nor followed: the folder it points at keeps its file and gains no lock file.
    assert left_in_bin(tmp_path) == sorted([".staging-link", *installed(module)])
    assert (directory / ".staging-link").is_symlink()
    assert sorted(path.name for path in outside.iterdir()) == ["kept"]
    assert (outside / "kept").read_bytes() == b"no install's file"


def test_a_lock_file_that_is_a_symbolic_link_is_not_followed(tmp_path, monkeypatch):
    module = installer(tmp_path, monkeypatch)
    official_assets(module, monkeypatch)
    directory = tmp_path / ".bin"
    directory.mkdir(mode=0o700)
    left = directory / ".staging-left"
    left.mkdir(mode=0o700)
    target = tmp_path / "outside-lock"
    (left / ".lock").symlink_to(target)
    module.main()
    # The file the link names is neither made nor locked, and a folder whose lock cannot be taken stays.
    assert not target.exists()
    assert left_in_bin(tmp_path) == sorted([".staging-left", *installed(module)])
    assert (left / ".lock").is_symlink()


def test_a_write_that_takes_only_a_part_of_a_piece_is_completed(tmp_path, monkeypatch):
    module = installer(tmp_path, monkeypatch)
    official_assets(module, monkeypatch)
    staged = module.staged

    class TakesHalf:
        """A staged file whose every write takes half of what it is given, as a write may."""

        def __init__(self, handle):
            self.handle, self.name = handle, handle.name

        def write(self, view):
            return self.handle.write(view[:max(1, len(view) // 2)])

        def __getattr__(self, name):
            return getattr(self.handle, name)

        def __enter__(self):
            self.handle.__enter__()
            return self

        def __exit__(self, *error):
            return self.handle.__exit__(*error)

    monkeypatch.setattr(module, "staged", lambda *arguments: TakesHalf(staged(*arguments)))
    module.main()
    assert left_in_bin(tmp_path) == installed(module)
    for name in module.BINARIES:
        assert (tmp_path / ".bin" / name).read_bytes() == b"verified official fixture " + name.encode()
        assert module.verified_cache(tmp_path / ".bin", name, module.platform_target())


def test_a_staged_archive_is_gone_before_the_next_one_is_received(tmp_path, monkeypatch):
    module = installer(tmp_path, monkeypatch)
    assets, _ = official_assets(module, monkeypatch)
    staged_when = {}

    def receive(url, limit, missing=None):
        name = url.rsplit("/", 1)[-1]
        if name.endswith(".tar.gz"):
            [folder] = staging_folders(tmp_path)
            staged_when[name] = sorted(path.name for path in folder.iterdir())
        yield assets[name]

    monkeypatch.setattr(module, "receive", receive)
    module.main()
    first, second = (f"{prefix}-{module.VERSION}-aarch64-apple-darwin.tar.gz" for prefix in module.BINARIES.values())
    assert list(staged_when) == [first, second]
    # When the second archive begins to arrive, the first one's staged file is
    # gone and its binary is staged: one archive at once, beside the binaries.
    at_the_second = staged_when[second]
    assert not [name for name in at_the_second if name.startswith(f".{first}-")]
    assert len([name for name in at_the_second if name.startswith(".rpc_gateway-")]) == 1
    assert len([name for name in at_the_second if name.startswith(f".{second}-")]) == 1
    assert len(at_the_second) == 3 and ".lock" in at_the_second


def test_a_bin_that_others_could_enter_is_made_private(tmp_path, monkeypatch):
    module = installer(tmp_path, monkeypatch)
    official_assets(module, monkeypatch)
    directory = tmp_path / ".bin"
    directory.mkdir()
    directory.chmod(0o755)
    module.main()
    assert directory.stat().st_mode & 0o777 == 0o700
    for name in module.BINARIES:
        assert module.verified_cache(directory, name, module.platform_target())


@pytest.mark.parametrize("ends", ["installed", "refused"])
def test_an_install_takes_requests_to_end_while_it_runs_and_puts_the_callers_handlers_back(
        tmp_path, monkeypatch, ends):
    import signal
    module = installer(tmp_path, monkeypatch)
    assets, _ = official_assets(module, monkeypatch)
    if ends == "refused":
        assets["mobkit-gateway-0.8.42-aarch64-apple-darwin.tar.gz"] = b"corrupted download"
    receive, during = module.receive, []

    def observed(url, limit, missing=None):
        during.append([signal.getsignal(number) for number in (signal.SIGTERM, signal.SIGHUP)])
        yield from receive(url, limit, missing)

    monkeypatch.setattr(module, "receive", observed)

    def callers(number, frame):
        pytest.fail("no signal is sent in this row")

    before = {number: signal.signal(number, callers) for number in (signal.SIGTERM, signal.SIGHUP)}
    try:
        if ends == "installed":
            module.main()
        else:
            with pytest.raises(SystemExit, match="checksum mismatch"):
                module.main()
        after = [signal.getsignal(number) for number in before]
    finally:
        for number, handler in before.items():
            signal.signal(number, handler)
    assert during and all(handlers == [module.ended, module.ended] for handlers in during)
    assert after == [callers, callers]


def test_a_request_to_end_that_the_caller_ignored_stays_ignored(tmp_path, monkeypatch):
    import signal
    module = installer(tmp_path, monkeypatch)
    release = release_folder(tmp_path, module, 512 * 1024)
    # As under nohup: SIGHUP was ignored before the install began.
    process, hold = held_install(tmp_path, release, "ignored", ignored="SIGHUP")
    process.send_signal(signal.SIGHUP)
    hold.touch()
    _, errors = process.communicate(timeout=60)
    assert process.returncode == 0, errors
    assert left_in_bin(tmp_path) == installed(module)
    for name in module.BINARIES:
        assert module.verified_cache(tmp_path / ".bin", name, module.platform_target())


def test_a_system_without_a_release_is_told_so_also_where_it_has_no_sighup(tmp_path, monkeypatch):
    import signal
    from types import SimpleNamespace
    module = installer(tmp_path, monkeypatch, target=None)
    # A stand-in for such a system: no SIGHUP, no advisory locks, another name.
    monkeypatch.setattr(module, "signal", SimpleNamespace(SIGTERM=signal.SIGTERM, SIG_IGN=signal.SIG_IGN,
        signal=signal.signal, getsignal=signal.getsignal))
    monkeypatch.setattr(module, "fcntl", None)
    monkeypatch.setattr(module.platform, "system", lambda: "Windows")
    monkeypatch.setattr(module.platform, "machine", lambda: "AMD64")
    monkeypatch.setattr(module, "receive", no_network("An unsupported system is refused before any download"))
    with pytest.raises(SystemExit) as refused:
        module.main()
    assert str(refused.value) == "The runtime and maintenance tools support macOS and glibc Linux on Intel or ARM64."
    assert not (tmp_path / ".bin").exists()
