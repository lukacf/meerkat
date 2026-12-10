#!/usr/bin/env python3
"""Install the pinned runtime and native maintenance tools from verified releases."""
import gzip
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import signal
import stat
import tarfile
import tempfile
import time
import urllib.error
from urllib.parse import urlsplit
import urllib.request

try:
    # Every system this installer has a release for has it. Without it the
    # refusal of an unsupported system below is still what is said.
    import fcntl
except ImportError:
    fcntl = None

ROOT = Path(__file__).resolve().parent
VERSION = json.loads((ROOT / "deployment.json").read_text())["mobkitVersion"]


def release_line(version):
    """A runtime version's (major, minor, patch), compared as numbers."""
    found = re.fullmatch(r"([0-9]+)\.([0-9]+)\.([0-9]+)", version) if isinstance(version, str) else None
    if found is None:
        raise SystemExit("The package names an invalid runtime version.")
    return tuple(int(part) for part in found.groups())


# A package from 0.9 on installs the public Meta release; a 0.8 package keeps MobKit.
META = release_line(VERSION) >= (0, 9)
RUNTIME = "Meta" if META else "MobKit"
# Meta releases come from the monorepo under meta-v tags (its v tags are Core's).
RELEASE_URL = (f"https://github.com/lukacf/meerkat-mobkit/releases/download/v{VERSION}" if not META
    else f"https://github.com/lukacf/meerkat/releases/download/meta-v{VERSION}")
ARCHITECTURES = {"arm64": "aarch64", "aarch64": "aarch64", "x86_64": "x86_64", "AMD64": "x86_64"}
MAX_MANIFEST_BYTES = 1024 * 1024
MAX_ARCHIVE_BYTES = 256 * 1024 * 1024
MAX_BINARY_BYTES = (1024 if META else 512) * 1024 * 1024
MAX_TAR_OVERHEAD = 1024 * 1024
PROGRESS_SECONDS = 5
PROGRESS_BYTES = 8 * 1024 * 1024
HEX_DIGEST = re.compile(r"^[0-9a-f]{64}$")
BINARIES = ({"rpc_gateway": "meta-rpc-gateway", "meta_gateway": "meta-gateway"} if META
    else {"rpc_gateway": "mobkit-rpc-gateway", "mobkit_gateway": "mobkit-gateway"})
# The SHA-256 this package pins for each gateway archive it can install, as
# rows of the release's own checksum format. The release's checksum manifest
# comes from the same place as the archives, so a package that carries its
# own rows does not take the manifest's word alone. A package compiled before
# the pins, and a MobKit package, carries no such file.
PINS = "gateway-archives.sha256"
PINS_SOURCE = "This package's gateway pins"


def checksum_manifest(target):
    """Meta publishes macOS Intel in a later, add-only tier with its own manifest."""
    return "checksums-trailing.sha256" if META and target == "x86_64-apple-darwin" else "checksums.sha256"


def platform_target():
    architecture = ARCHITECTURES.get(platform.machine())
    system = platform.system()
    suffix = {"Darwin": "apple-darwin", "Linux": "unknown-linux-gnu"}.get(system)
    if not architecture or not suffix:
        raise SystemExit("The runtime and maintenance tools support macOS and glibc Linux on Intel or ARM64.")
    if system == "Linux":
        libc, version = platform.libc_ver()
        try:
            compatible = libc == "glibc" and tuple(int(part) for part in version.split(".")[:2]) >= (2, 31)
        except ValueError:
            compatible = False
        if not compatible:
            raise SystemExit("The Linux tools require glibc 2.31 or newer. Alpine/musl is not supported.")
    return f"{architecture}-{suffix}"


def receive(url, limit, missing=None):
    """Yield a release asset's bytes as they arrive, never more than `limit` in all.

    Nothing of the asset is kept here: what its caller does with each piece
    decides how much of it is ever in memory.
    """
    request = urllib.request.Request(url, headers={"User-Agent": "Meta-Forge/1", "Accept": "application/octet-stream"})
    # Display only the requested asset name, never URLs, redirects or auth data.
    asset = re.sub(r"[^A-Za-z0-9_.-]", "_", urlsplit(url).path.rsplit("/", 1)[-1])[:200] or "release asset"
    print(f"Requesting official release asset: {asset}", flush=True)
    try:
        with urllib.request.urlopen(request, timeout=30) as response:
            if not response.geturl().startswith("https://"):
                raise SystemExit("The release download redirected to an insecure URL.")
            try:
                total = int(getattr(response, "headers", {}).get("Content-Length", ""))
            except (TypeError, ValueError):
                total = None
            if total is not None and total <= 0:
                total = None
            size = 0
            reported_size, reported_at = 0, time.monotonic()
            expected = f"Content-Length: {total:,} bytes" if total is not None else "Content-Length not provided"
            print(f"Receiving {asset} ({expected}).", flush=True)
            while chunk := response.read(min(64 * 1024, limit + 1 - size)):
                size += len(chunk)
                if size > limit:
                    raise SystemExit("The release download exceeded its size limit.")
                yield chunk
                timestamp = time.monotonic()
                if timestamp - reported_at >= PROGRESS_SECONDS or size - reported_size >= PROGRESS_BYTES:
                    declared = f" / {total:,} declared bytes" if total is not None else " bytes"
                    print(f"{asset}: {size:,}{declared} received.", flush=True)
                    reported_size, reported_at = size, timestamp
            print(f"Received {asset}: {size:,} bytes.", flush=True)
            if total is not None and size != total:
                raise SystemExit("The release download was incomplete. Retry installation; no binary was installed.")
    except urllib.error.HTTPError as error:
        if missing and error.code == 404:
            raise SystemExit(missing) from error
        raise SystemExit("Could not download the official release. Check network access and try again.") from error
    except OSError as error:
        raise SystemExit("Could not download the official release. Check network access and try again.") from error


def download(url, limit=MAX_MANIFEST_BYTES, missing=None):
    """A small release asset, whole: the checksum manifest. Archives are staged, not held."""
    return b"".join(receive(url, limit, missing))


NOT_STORED = ("The release download could not be stored. Check free disk space and try again. "
              "No binary was installed.")
# What an install has received and not yet put in place lives in a folder of
# its own in the private .bin, named with this prefix. The install holds an
# exclusive lock on OWNER_LOCK in its folder for as long as it runs. Making a
# folder and removing folders happen under a short lock on .bin itself, so an
# install leaves nothing in .bin but what it installed.
STAGING_PREFIX = ".staging-"
OWNER_LOCK = ".lock"


def locked(path, *, wait, folder=False):
    """Take the exclusive lock of a lock file, or of a folder itself; None when it cannot be taken.

    A lock file is opened for writing and made if it is missing; a folder can
    only be opened for reading. A file system may grant an exclusive lock only
    on a descriptor that is open for writing (the Linux flock(2) page says so
    of NFS clients) and would then refuse a folder's lock. That is unverified:
    no such file system was tried. The descriptor is not inheritable (Python's
    default). A child that inherited it would hold the lock for as long as it
    lived, and keep a dead install's folder alive.
    """
    if fcntl is None:
        return None
    flags = os.O_RDONLY | os.O_DIRECTORY if folder else os.O_WRONLY | os.O_CREAT
    try:
        descriptor = os.open(path, flags | os.O_NOFOLLOW, 0o600)
    except OSError:
        return None
    try:
        fcntl.flock(descriptor, fcntl.LOCK_EX if wait else fcntl.LOCK_EX | fcntl.LOCK_NB)
    except OSError:
        os.close(descriptor)
        return None
    return descriptor


def remove_staging(folder):
    """Remove one staging folder and the files in it, as far as they can be removed."""
    try:
        for entry in folder.iterdir():
            entry.unlink(missing_ok=True)
        folder.rmdir()
    except OSError:
        pass


def claim_staging(directory):
    """This install's own staging folder in the private .bin, and the descriptor that holds its lock.

    The kernel drops an install's lock when its process ends, however it
    ends. So a folder whose lock can be taken belongs to an install that is
    gone, and it is removed here, before this install stages anything. A
    folder whose install still runs is never touched: two installs in one
    package each keep their own. Removing happens only under the short lock on
    .bin, which another install holds while it makes its folder and takes its
    lock: without it a folder just made and not yet locked would look like a
    dead one. Where that lock is refused, or the system has no advisory locks,
    nothing can be proven gone and nothing is removed.
    """
    gate = locked(directory, wait=True, folder=True)
    try:
        if gate is not None:
            for folder in sorted(directory.glob(STAGING_PREFIX + "*")):
                if folder.is_symlink() or not folder.is_dir():
                    continue
                owner = locked(folder / OWNER_LOCK, wait=False)
                if owner is not None:
                    try:
                        remove_staging(folder)
                    finally:
                        os.close(owner)
        try:
            folder = Path(tempfile.mkdtemp(prefix=STAGING_PREFIX, dir=directory))
        except OSError as error:
            raise SystemExit(NOT_STORED) from error
        return folder, locked(folder / OWNER_LOCK, wait=True)
    finally:
        if gate is not None:
            os.close(gate)


def release_staging(folder, held):
    """Remove this install's own staging folder, then let its lock go."""
    remove_staging(folder)
    if held is not None:
        os.close(held)


def staged(directory, name, mode):
    """A new private file in this install's staging folder, to be renamed into place once it is verified.

    It is unbuffered: every piece goes straight to the file, so a write that
    fails fails in store(), with its message, and closing the file afterwards
    has nothing left to write and cannot fail in its place.
    """
    handle = None
    try:
        handle = tempfile.NamedTemporaryFile(prefix=f".{name}-", dir=directory, delete=False, buffering=0)
        os.fchmod(handle.fileno(), mode)
        return handle
    except BaseException as error:
        if handle is not None:
            handle.close()
            Path(handle.name).unlink(missing_ok=True)
        if isinstance(error, OSError):
            raise SystemExit(NOT_STORED) from error
        raise


def store(handle, chunk):
    view = memoryview(chunk)
    try:
        # An unbuffered write may take only a part of what it is given.
        while view:
            view = view[handle.write(view):]
    except OSError as error:
        raise SystemExit(NOT_STORED) from error


def settle(handle):
    try:
        handle.flush()
        os.fsync(handle.fileno())
    except OSError as error:
        raise SystemExit(NOT_STORED) from error


class Bounded:
    """A decompressed stream read through a limit: more than `limit` bytes of it is refused."""

    def __init__(self, source, limit):
        self.source, self.limit, self.size = source, limit, 0

    def read(self, count):
        chunk = self.source.read(count)
        self.size += len(chunk)
        if self.size > self.limit:
            raise SystemExit("The release archive exceeded its decompressed size limit. No binary was installed.")
        return chunk


def checksum_rows(payload, refusal):
    """The rows of a checksum manifest's bytes; `refusal` is said of bytes that are no such text."""
    try:
        return [line.split() for line in payload.decode("ascii").splitlines()]
    except UnicodeDecodeError as error:
        raise SystemExit(refusal) from error


def manifest_entry(name, target, manifest, source="The release checksum manifest"):
    """The archive a binary comes from and the SHA-256 that `manifest`'s one row for it names."""
    archive_name = f"{BINARIES[name]}-{VERSION}-{target}.tar.gz"
    matching = [row[0] for row in manifest if len(row) == 2 and row[1].lstrip("*") == archive_name]
    if len(matching) != 1 or not HEX_DIGEST.fullmatch(matching[0]):
        raise SystemExit(f"{source} must name {archive_name} exactly once.")
    return archive_name, matching[0]


def pinned_digest(name, target):
    """The SHA-256 this package pins for a binary's archive; None when the package carries no pins.

    A package that carries pins and has no single row for the archive is
    refused: its pins are not taken for absent.
    """
    try:
        with (ROOT / PINS).open("rb") as handle:
            payload = handle.read(MAX_MANIFEST_BYTES + 1)
    except FileNotFoundError:
        return None
    except OSError as error:
        raise SystemExit(f"{PINS_SOURCE} could not be read.") from error
    if len(payload) > MAX_MANIFEST_BYTES:
        raise SystemExit(f"{PINS_SOURCE} exceeded their size limit.")
    return manifest_entry(name, target, checksum_rows(payload, f"{PINS_SOURCE} are invalid."), PINS_SOURCE)[1]


def verified_binary(name, archive_name, expected, directory):
    """Stage one verified binary in `directory`; return its staged path, its size and its receipt.

    The archive goes to a staged file as it is received, with its digest and
    its size kept as it goes, and the binary goes from that file to a second
    staged one the same way. Neither is ever in memory whole. The staged
    archive is removed here; the staged binary is the caller's to rename or
    remove.
    """
    archive_path = binary_path = None
    try:
        digest, size = hashlib.sha256(), 0
        with staged(directory, archive_name, 0o600) as handle:
            archive_path = Path(handle.name)
            for chunk in receive(f"{RELEASE_URL}/{archive_name}", MAX_ARCHIVE_BYTES):
                size += len(chunk)
                if size > MAX_ARCHIVE_BYTES:
                    raise SystemExit("The release archive exceeded its size limit. No binary was installed.")
                digest.update(chunk)
                store(handle, chunk)
            settle(handle)
        print(f"Verifying SHA-256 for {archive_name}...", flush=True)
        if digest.hexdigest() != expected:
            raise SystemExit(f"{name} download checksum mismatch. No binary was installed.")
        print(f"Verified SHA-256 for {archive_name}.", flush=True)
        binary_digest, binary_size = hashlib.sha256(), 0
        try:
            with archive_path.open("rb") as received, gzip.GzipFile(fileobj=received) as compressed:
                # Bound decompression as well as the HTTP response, including tar padding.
                bounded = Bounded(compressed, MAX_BINARY_BYTES + MAX_TAR_OVERHEAD)
                with tarfile.open(fileobj=bounded, mode="r|") as archive:
                    member = archive.next()
                    if (member is None or member.name != name or not member.isfile()
                            or member.sparse is not None or not 0 < member.size <= MAX_BINARY_BYTES):
                        raise SystemExit("Unexpected gateway archive structure or binary size. No binary was installed.")
                    source = archive.extractfile(member)
                    if source is None:
                        raise SystemExit("Gateway binary is missing from archive. No binary was installed.")
                    with staged(directory, name, 0o700) as handle:
                        binary_path = Path(handle.name)
                        while chunk := source.read(1024 * 1024):
                            binary_size += len(chunk)
                            binary_digest.update(chunk)
                            store(handle, chunk)
                        settle(handle)
                    if binary_size != member.size:
                        raise SystemExit("The release archive is incomplete. No binary was installed.")
                    if archive.next() is not None:
                        raise SystemExit("Unexpected gateway archive structure. No binary was installed.")
                # To the end of the compressed stream: what follows the binary
                # counts toward the same bound, and the stream's own length and
                # checksum are verified only at its end.
                while bounded.read(1024 * 1024):
                    pass
        except (tarfile.TarError, EOFError, OSError) as error:
            raise SystemExit("The release archive could not be read. No binary was installed.") from error
    except BaseException:
        if binary_path is not None:
            binary_path.unlink(missing_ok=True)
        raise
    finally:
        if archive_path is not None:
            archive_path.unlink(missing_ok=True)
    receipt = {
        "version": VERSION, "archive": archive_name, "release_url": RELEASE_URL,
        "archive_sha256": digest.hexdigest(), "binary_sha256": binary_digest.hexdigest(),
    }
    return binary_path, binary_size, receipt


def selected_binary(source, directory):
    """Stage a copy of the explicitly selected gateway; return its staged path, size and receipt."""
    binary_path = None
    try:
        digest, size = hashlib.sha256(), 0
        with source.open("rb") as selected, staged(directory, "rpc_gateway", 0o700) as handle:
            binary_path = Path(handle.name)
            while chunk := selected.read(min(1024 * 1024, MAX_BINARY_BYTES + 1 - size)):
                size += len(chunk)
                if size > MAX_BINARY_BYTES:
                    break
                digest.update(chunk)
                store(handle, chunk)
            settle(handle)
        if not 0 < size <= MAX_BINARY_BYTES:
            raise SystemExit("The explicitly selected gateway has an invalid size.")
    except BaseException:
        if binary_path is not None:
            binary_path.unlink(missing_ok=True)
        raise
    return binary_path, size, {"version": VERSION, "source": "explicit_override", "binary_sha256": digest.hexdigest()}


def atomic_write(destination, payload, mode, staging):
    """Write a small file in the staging folder and put it in place by one rename."""
    temporary = None
    try:
        with tempfile.NamedTemporaryFile(prefix=f".{destination.name}-", dir=staging, delete=False) as handle:
            temporary = Path(handle.name)
            os.fchmod(handle.fileno(), mode)
            handle.write(payload)
            handle.flush()
            os.fsync(handle.fileno())
        temporary.replace(destination)
    finally:
        if temporary is not None:
            temporary.unlink(missing_ok=True)


def verified_cache(directory, name, target):
    """Reuse only owned private bytes with an exact pinned official receipt."""
    destination, receipt = directory / name, directory / (name + ".receipt.json")
    try:
        directory_info = directory.stat()
        if (directory.is_symlink() or directory_info.st_uid != os.getuid()
                or directory_info.st_mode & 0o077):
            return False
        for path, limit in ((destination, MAX_BINARY_BYTES), (receipt, MAX_MANIFEST_BYTES)):
            info = path.lstat()
            if (not stat.S_ISREG(info.st_mode) or info.st_nlink != 1
                    or info.st_uid != os.getuid() or info.st_mode & 0o077
                    or not 0 < info.st_size <= limit):
                return False
        if not os.access(destination, os.X_OK):
            return False
        with receipt.open("rb") as handle:
            payload = handle.read(MAX_MANIFEST_BYTES + 1)
        if len(payload) > MAX_MANIFEST_BYTES:
            return False
        data = json.loads(payload)
        archive = f"{BINARIES[name]}-{VERSION}-{target}.tar.gz"
        if (not isinstance(data, dict) or data.get("source") is not None
                or data.get("version") != VERSION or data.get("archive") != archive
                or data.get("release_url") != RELEASE_URL
                or not HEX_DIGEST.fullmatch(str(data.get("archive_sha256", "")))
                or not HEX_DIGEST.fullmatch(str(data.get("binary_sha256", "")))):
            return False
        # A binary that came from another archive than the one this package
        # pins is not this package's, whatever its receipt says of itself.
        try:
            pinned = pinned_digest(name, target)
        except SystemExit:
            return False
        if pinned is not None and data["archive_sha256"] != pinned:
            return False
        digest, size = hashlib.sha256(), 0
        with destination.open("rb") as handle:
            while chunk := handle.read(min(1024 * 1024, MAX_BINARY_BYTES + 1 - size)):
                size += len(chunk)
                if size > MAX_BINARY_BYTES:
                    return False
                digest.update(chunk)
        return size > 0 and digest.hexdigest() == data["binary_sha256"]
    except (OSError, ValueError, TypeError):
        return False


def install():
    target = platform_target()
    directory = ROOT / ".bin"
    if directory.is_symlink() or directory.exists() and not directory.is_dir():
        raise SystemExit("The local .bin directory must be an ordinary directory, not a symbolic link.")
    override = os.environ.get("MOBKIT_RPC_GATEWAY_BIN")
    selected, reused = None, set()
    if override:
        selected = Path(override).expanduser().resolve(strict=True)
        if not selected.is_file() or not os.access(selected, os.X_OK):
            raise SystemExit("The explicitly selected gateway must be an executable file.")
        # Said before anything is requested; the copy below counts its bytes again.
        if not 0 < selected.stat().st_size <= MAX_BINARY_BYTES:
            raise SystemExit("The explicitly selected gateway has an invalid size.")
    # What this package pins for its archives is read before anything is
    # requested, also for a binary that is reused or explicitly selected.
    pinned = {name: pinned_digest(name, target) for name in BINARIES}
    for name in BINARIES:
        if not (selected is not None and name == "rpc_gateway") and verified_cache(directory, name, target):
            reused.add(name)
            print(f"Reusing verified official {RUNTIME} {VERSION} .bin/{name}; binary SHA-256 checked.", flush=True)
    required = [name for name in BINARIES
                if not (selected is not None and name == "rpc_gateway") and name not in reused]
    archives = {}
    if required:
        print(f"Downloading {RUNTIME} {VERSION} runtime and maintenance tools for {target}...", flush=True)
        manifest_name = checksum_manifest(target)
        if manifest_name == "checksums.sha256":
            checksum_bytes = download(f"{RELEASE_URL}/{manifest_name}", MAX_MANIFEST_BYTES)
        else:
            checksum_bytes = download(f"{RELEASE_URL}/{manifest_name}", MAX_MANIFEST_BYTES,
                missing=f"Meta {VERSION} has not published its macOS Intel tools yet. Install on an "
                    "Apple silicon Mac or Linux, or retry after they are published.")
        if len(checksum_bytes) > MAX_MANIFEST_BYTES:
            raise SystemExit("The release checksum manifest exceeded its size limit.")
        manifest = checksum_rows(checksum_bytes, "The release checksum manifest is invalid.")
        # Every archive's digest is settled before anything is received or written.
        for name in required:
            archive_name, listed = manifest_entry(name, target, manifest)
            # The package's row is the digest the archive must have: the
            # release's manifest has to name the same one, and a difference is
            # said here, before an archive is received.
            if pinned[name] is not None:
                if listed != pinned[name]:
                    raise SystemExit(f"The release lists another SHA-256 for {archive_name} than this package "
                                     "pins. No binary was installed.")
                print(f"The release lists the SHA-256 this package pins for {archive_name}.", flush=True)
            archives[name] = (archive_name, listed)
    # Staged files live in a folder of this install's own in the private .bin,
    # where nobody else can touch them: received, verified, and not yet in
    # place. Each is renamed into place below or removed with the folder.
    directory.mkdir(mode=0o700, exist_ok=True)
    os.chmod(directory, 0o700)
    staging, held = claim_staging(directory)
    pending = {}
    try:
        if selected is not None:
            pending["rpc_gateway"] = selected_binary(selected, staging)
        # Verify every required binary before replacing any installed executable.
        for name in required:
            pending[name] = verified_binary(name, *archives[name], staging)
        print("All required native binaries passed verification. Preparing local writes.", flush=True)
        for name in list(pending):
            binary, size, receipt = pending[name]
            print(f"Writing native executable .bin/{name} ({size:,} bytes)...", flush=True)
            binary.replace(directory / name)
            del pending[name]
            atomic_write(directory / (name + ".receipt.json"), (json.dumps(receipt, indent=2) + "\n").encode(), 0o600,
                         staging)
            print(f"Wrote .bin/{name} and its verification receipt.", flush=True)
            if receipt.get("source") == "explicit_override":
                print("Using explicitly selected local rpc_gateway. Verify its version matches requirements.txt.", flush=True)
            else:
                print(f"{name} installed. Archive SHA-256: {receipt['archive_sha256']}", flush=True)
    finally:
        release_staging(staging, held)


def ended(number, frame):
    """A request to end is an ordinary exit: what is staged is removed on the way out."""
    raise SystemExit(128 + number)


def main():
    previous = {}
    try:
        # A system without SIGHUP has no release either; install() says so.
        for number in (signal.SIGTERM, getattr(signal, "SIGHUP", None)):
            # A request the caller chose to ignore stays ignored, as under
            # nohup; so does a handler that was not set from Python, which
            # could not be put back.
            if number is None or signal.getsignal(number) in (signal.SIG_IGN, None):
                continue
            previous[number] = signal.signal(number, ended)
    except ValueError:
        # Not the main thread: its caller owns the process's signals.
        pass
    try:
        install()
    finally:
        for number, handler in previous.items():
            signal.signal(number, handler)


if __name__ == "__main__":
    main()
