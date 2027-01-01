"""Shared Meta startup for selected applications.

This module depends only on the standard library. The installation owner
selects the source and file pins, and retains them through SDK shutdown.
Host-specific roster support and cleanup stay with the selected adapter.
"""
from __future__ import annotations

import asyncio
from contextlib import contextmanager, ExitStack
from dataclasses import dataclass
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import sys


MAX_INPUT_BYTES = 16 * 1024 * 1024
MAX_BINARY_BYTES = 512 * 1024 * 1024
MAX_EXECUTABLE_BYTES = 1024 * 1024 * 1024
VERIFY_CHUNK_BYTES = 1024 * 1024


class CustodyError(ValueError):
    """An exact owned file or attempt no longer matches the trusted caller."""


def _object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise CustodyError("A retained JSON object contains duplicate fields.")
        result[key] = value
    return result


def _json(content):
    try:
        return json.loads(content, object_pairs_hook=_object,
                          parse_constant=lambda _: _invalid_constant())
    except (UnicodeError, json.JSONDecodeError) as error:
        raise CustodyError("Retained JSON bytes are invalid.") from error


def _invalid_constant():
    raise CustodyError("Retained JSON contains a non-JSON constant.")


def _same_json_value(left, right):
    # JSON value custody must not coerce a Boolean into a number. Native
    # serialization may reorder objects or change whitespace, not value types.
    if type(left) is not type(right):
        return False
    if isinstance(left, dict):
        return left.keys() == right.keys() and all(
            _same_json_value(value, right[key]) for key, value in left.items())
    if isinstance(left, list):
        return len(left) == len(right) and all(
            _same_json_value(a, b) for a, b in zip(left, right))
    return left == right


async def _joined_filesystem(function, *args, **kwargs):
    """Join this exact worker before releasing its caller's custody."""
    task = asyncio.create_task(asyncio.to_thread(function, *args, **kwargs))
    cancelled = False
    while True:
        try:
            return await asyncio.shield(task), cancelled
        except asyncio.CancelledError:
            if task.cancelled():
                raise
            cancelled = True
        except BaseException:
            if cancelled:
                raise asyncio.CancelledError
            raise


def _path(path: Path, *, fresh=False):
    path = Path(path)
    if not path.is_absolute() or path.name in {"", ".", ".."}:
        raise CustodyError("A caller path must be absolute.")
    if any(parent.is_symlink() for parent in (path, *path.parents)):
        raise CustodyError("A caller path contains a symlink.")
    if path.parent.resolve(strict=True) / path.name != path:
        raise CustodyError("A caller path must use its canonical parent.")
    if fresh and os.path.lexists(path):
        raise CustodyError("A caller output or attempt must be fresh.")
    return path


def _private_parent(path):
    info = path.parent.stat()
    if not stat.S_ISDIR(info.st_mode) or info.st_uid != os.getuid() or info.st_mode & 0o077:
        raise CustodyError("The caller's existing parent directory is not private and owned.")


def _read(path, limit, *, executable=False):
    path = _path(path)
    # Refuse a FIFO at fstat without waiting for a writer at open. A path can
    # also change to a FIFO after canonical-path validation.
    descriptor = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(descriptor, "rb") as stream:
        before = os.fstat(stream.fileno())
        if (not stat.S_ISREG(before.st_mode) or before.st_uid != os.getuid()
                or before.st_nlink != 1 or before.st_mode & 0o077
                or not 0 < before.st_size <= limit
                or executable and not before.st_mode & stat.S_IXUSR):
            raise CustodyError("The retained caller file is not private, owned and bounded.")
        content = stream.read(limit + 1)
        after = os.fstat(stream.fileno())
        current = path.lstat()
        if (len(content) > limit or (before.st_dev, before.st_ino, before.st_size, before.st_mtime_ns, before.st_ctime_ns)
                != (after.st_dev, after.st_ino, after.st_size, after.st_mtime_ns, after.st_ctime_ns)
                or (current.st_dev, current.st_ino) != (after.st_dev, after.st_ino)):
            raise CustodyError("The retained caller file changed during observation.")
        return content


def _verify(path, digest, limit, *, executable=False):
    """Hash an owned executable without retaining its entire debug image."""
    path = _path(path)
    # The file-type check must run even if the selected path became a FIFO.
    descriptor = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(descriptor, "rb") as stream:
        before = os.fstat(stream.fileno())
        if (not stat.S_ISREG(before.st_mode) or before.st_uid != os.getuid()
                or before.st_nlink != 1 or before.st_mode & 0o077
                or not 0 < before.st_size <= limit
                or executable and not before.st_mode & stat.S_IXUSR):
            raise CustodyError("The retained caller file is not private, owned and bounded.")
        observed, size = hashlib.sha256(), 0
        while chunk := stream.read(min(VERIFY_CHUNK_BYTES, limit - size + 1)):
            size += len(chunk)
            if size > limit:
                raise CustodyError("The retained caller file exceeds its verification bound.")
            observed.update(chunk)
        after = os.fstat(stream.fileno())
        current = path.lstat()

        def identity(info):
            return (info.st_dev, info.st_ino, info.st_mode, info.st_uid,
                    info.st_nlink, info.st_size, info.st_mtime_ns, info.st_ctime_ns)

        if size != before.st_size or identity(before) != identity(after) or identity(current) != identity(after):
            raise CustodyError("The retained caller file changed during verification.")
        if observed.hexdigest() != digest:
            raise CustodyError("The retained caller file no longer matches its selected bytes.")


@dataclass(frozen=True)
class ExactFile:
    """Trusted existing-owner byte pin, never native semantic qualification."""

    path: Path
    sha256: str

    def _require_digest(self):
        if not re.fullmatch(r"[0-9a-f]{64}", self.sha256):
            raise CustodyError("An exact caller file needs its retained SHA-256.")

    def read(self, *, executable=False):
        self._require_digest()
        if sys.platform == "win32":
            with ExitStack() as held:
                return self._windows_bytes(held, executable=executable, materialize=True)
        content = _read(self.path, MAX_BINARY_BYTES if executable else MAX_INPUT_BYTES,
                        executable=executable)
        if hashlib.sha256(content).hexdigest() != self.sha256:
            raise CustodyError("The retained caller file no longer matches its selected bytes.")
        return content

    def verify(self, *, executable=False):
        """Check the selected bytes without loading a gateway image into memory.

        Debug product gateways can exceed the legacy materialized read limit.
        Streaming verification retains a finite 1 GiB executable ceiling; input
        artifacts keep their existing bound. This establishes byte custody only.
        """
        self._require_digest()
        if sys.platform == "win32":
            with ExitStack() as held:
                return self._windows_bytes(held, executable=executable, materialize=False)
        _verify(self.path, self.sha256,
                MAX_EXECUTABLE_BYTES if executable else MAX_INPUT_BYTES,
                executable=executable)

    @contextmanager
    def pinned_executable(self):
        """Verify the selected program before launch and pin its Windows path until exit."""
        if sys.platform != "win32":
            self.verify(executable=True)
            yield self.path
            return
        self._require_digest()
        with ExitStack() as held:
            self._windows_bytes(held, executable=True, materialize=False)
            yield self.path

    def _windows_bytes(self, held, *, executable, materialize):
        try:
            from .windows_private_storage import stream_private
        except ImportError as error:
            raise CustodyError("This package cannot verify private Windows files.") from error

        path = Path(self.path)
        if executable and path.suffix.lower() != ".exe":
            raise CustodyError("The retained Windows program needs an .exe path.")
        limit = MAX_INPUT_BYTES
        if executable:
            limit = MAX_BINARY_BYTES if materialize else MAX_EXECUTABLE_BYTES
        data = bytearray() if materialize else None
        observed = hashlib.sha256()
        dos, pe = bytearray(), bytearray()
        position = 0

        def consume(chunk):
            nonlocal position
            if not position:
                # The storage layer has already rejected remote and device
                # paths and pinned each component without delete sharing.
                _path(path)
            observed.update(chunk)
            if data is not None:
                data.extend(chunk)
            if executable and len(pe) < 26:
                # Only retain the DOS header, PE signature, COFF header and
                # optional-header magic. Never allocate based on e_lfanew.
                dos.extend(chunk[:64 - len(dos)])
                if len(dos) == 64:
                    start = int.from_bytes(dos[60:64], "little") + len(pe) - position
                    if 0 <= start < len(chunk):
                        pe.extend(chunk[start:start + 26 - len(pe)])
            position += len(chunk)

        try:
            held.enter_context(stream_private(path, limit=limit, consume=consume))
        except ValueError as error:
            raise CustodyError("The retained Windows file failed ownership, access, size or stability checks.") from error
        if not position:
            raise CustodyError("The retained caller file is empty.")
        if observed.hexdigest() != self.sha256:
            raise CustodyError("The retained caller file no longer matches its selected bytes.")
        if executable:
            # IMAGE_FILE_EXECUTABLE_IMAGE must be set, IMAGE_FILE_DLL clear.
            # Check the header and section-table bounds without running the image.
            offset = int.from_bytes(dos[60:64], "little")
            sections = int.from_bytes(pe[6:8], "little")
            optional = int.from_bytes(pe[20:22], "little")
            flags = int.from_bytes(pe[22:24], "little")
            magic = int.from_bytes(pe[24:26], "little")
            if (dos[:2] != b"MZ" or offset < 64 or len(pe) != 26 or pe[:4] != b"PE\0\0"
                    or pe[4:6] == b"\0\0" or not 1 <= sections <= 96 or flags & 0x2002 != 2
                    or magic not in (0x10B, 0x20B) or optional < (96 if magic == 0x10B else 112)
                    or offset + 24 + optional + 40 * sections > position):
                raise CustodyError("The retained Windows program needs an executable PE image.")
        return bytes(data) if data is not None else None

    def pin(self):
        return {"path": str(self.path), "sha256": self.sha256}


def _sync_directory(path):
    descriptor = os.open(path, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        os.fsync(descriptor)
    finally:
        os.close(descriptor)


def _write_bytes(path, content):
    """Stage original bytes with the existing caller's exclusive file rules."""
    path = _path(path, fresh=True)
    _private_parent(path)
    descriptor = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
    with os.fdopen(descriptor, "wb") as stream:
        os.fchmod(stream.fileno(), 0o600)
        stream.write(content)
        stream.flush()
        os.fsync(stream.fileno())
    _sync_directory(path.parent)
    result = ExactFile(path, hashlib.sha256(content).hexdigest())
    result.read()
    return result


def _private_directory(path):
    path = _path(Path(path))
    info = path.stat()
    if not stat.S_ISDIR(info.st_mode) or info.st_uid != os.getuid() or info.st_mode & 0o077:
        raise CustodyError("A preparation directory must be private and owned.")
    return path, (info.st_dev, info.st_ino)


def _artifact_pin(value):
    if (not isinstance(value, dict) or set(value) != {"path", "sha256"}
            or not isinstance(value["path"], str) or not isinstance(value["sha256"], str)):
        raise CustodyError("The setup receipt lacks an exact artifact pin.")
    return ExactFile(Path(value["path"]), value["sha256"])


DYNAMIC_ROSTER_UNSUPPORTED = ("This application has a dynamic agent roster (desired_roster and desired_edges). "
    "The selected Meta application host needs a fixed roster, so it cannot start this "
    "application. Rebuild it with a fixed roster.")


def _require_fixed_roster(owner, application, *, composes_dynamic=None):
    """Refuse a dynamic roster by name, before a startup owner's other application checks.

    Every selected startup owner calls this first; it is the only place that
    decides whether a dynamic application may start under that owner.
    """
    if application.dynamic and (composes_dynamic is None or not composes_dynamic(owner)):
        raise CustodyError(DYNAMIC_ROSTER_UNSUPPORTED)


def _model_configuration_shape(value):
    """Closed owner-selected carrier, without interpreting native auth tables."""
    if (type(value) is not dict or set(value) != {"host_config", "credential_config_root"}
            or type(value["host_config"]) is not dict
            or type(value["credential_config_root"]) is not str
            or not value["credential_config_root"]
            or len(value["credential_config_root"].encode()) > 4096
            or "\0" in value["credential_config_root"]):
        raise CustodyError("Model configuration requires its exact selected config and credential root.")
    pin = _artifact_pin(value["host_config"])
    if (type(value["host_config"]["path"]) is not str
            or type(value["host_config"]["sha256"]) is not str
            or not value["host_config"]["path"]
            or len(value["host_config"]["path"].encode()) > 4096
            or "\0" in value["host_config"]["path"]
            or re.fullmatch(r"[0-9a-f]{64}", pin.sha256) is None
            or not pin.path.is_absolute()
            or not Path(value["credential_config_root"]).is_absolute()):
        raise CustodyError("Model configuration needs an absolute original config pin and credential root.")
    return pin, Path(value["credential_config_root"])


def _file_identity(path):
    info = _path(path).lstat()
    return (info.st_dev, info.st_ino, info.st_size, info.st_mtime_ns,
        info.st_ctime_ns, info.st_mode, info.st_uid, info.st_nlink)


def _model_directory_identity(path):
    _private_directory(path)
    info = path.stat()
    # Native credential persistence can add children. Its selected directory
    # identity and custody remain fixed; its contents are never inspected here.
    return (info.st_dev, info.st_ino, info.st_mode, info.st_uid)


@dataclass(frozen=True)
class _ModelConfiguration:
    """Original file/root custody only, not credential or provider readiness."""

    host_config: ExactFile
    credential_config_root: Path
    file_identity: tuple
    parent_identity: tuple
    root_identity: tuple

    @classmethod
    def capture(cls, value):
        pin, root = _model_configuration_shape(value)
        path, root = _path(pin.path), _path(root)
        identity = _file_identity(path)
        if (not stat.S_ISREG(identity[5]) or identity[6] != os.getuid()
                or identity[7] != 1 or identity[5] & 0o077
                or not 0 < identity[2] <= 256 * 1024):
            raise CustodyError("The selected model config must be private, owned and bounded.")
        result = cls(pin, root, identity, _model_directory_identity(path.parent),
            _model_directory_identity(root))
        result.require_current()
        return result

    @classmethod
    def observe(cls, value):
        result = cls.capture(value)
        result.require_filesystem_current()
        return result

    def selection(self):
        return {"host_config": self.host_config.pin(),
            "credential_config_root": str(self.credential_config_root)}

    def require_current(self):
        if (_file_identity(self.host_config.path) != self.file_identity
                or _model_directory_identity(self.host_config.path.parent) != self.parent_identity
                or _model_directory_identity(self.credential_config_root) != self.root_identity):
            raise CustodyError("The original model config or credential-root custody changed.")

    def require_filesystem_current(self):
        self.require_current()
        content = _read(self.host_config.path, 256 * 1024)
        if hashlib.sha256(content).hexdigest() != self.host_config.sha256:
            raise CustodyError("The original model config no longer matches its selected bytes.")
        self.require_current()

    def require_environment(self):
        if (sys.platform != "linux"
                or os.environ.get("XDG_CONFIG_HOME") != str(self.credential_config_root)):
            raise CustodyError("The selected model configuration requires its original Linux credential environment.")
        self.require_current()


def _managed_model_classes(spec):
    if (type(spec) is not dict or type(spec.get("classes")) is not list
            or any(type(row) is not dict or type(row.get("model_auth", "api_key")) is not str
                or row.get("model_auth", "api_key") not in {"api_key", "managed_host"}
                for row in spec["classes"])):
        raise CustodyError("The installed model-auth intent requires its original application classes.")
    return any(row.get("model_auth", "api_key") == "managed_host" for row in spec["classes"])


def _require_model_owner(owner):
    selected = owner._model_configuration
    if selected is not owner._original_model_configuration:
        raise CustodyError("The startup changed its original selected model configuration.")
    if selected is not None:
        selected.require_environment()


def _require_model_spec(owner, spec):
    required = _managed_model_classes(spec)
    owner._require_current()
    if required and owner._model_configuration is None:
        raise CustodyError("Managed-host models require the original trusted startup model configuration.")


def _model_builder_options(owner, options):
    selected = owner._model_configuration
    if selected is not None:
        expected = str(selected.host_config.path)
        value = options.get("meerkat_config_path")
        if value is not None and (type(value) is not str or value != expected):
            raise CustodyError("The builder cannot replace its original selected model config.")
        options["meerkat_config_path"] = expected


def _require_model_builder(owner, config):
    selected = owner._model_configuration
    if selected is not None:
        value = getattr(config, "meerkat_config_path", None)
        if type(value) is not str or value != str(selected.host_config.path):
            raise CustodyError("The runtime changed its original selected model config.")


async def _joined(function, *args, **kwargs):
    result, cancelled = await _joined_filesystem(function, *args, **kwargs)
    if cancelled:
        raise asyncio.CancelledError
    return result


async def _join(task):
    """Keep the original SDK call or callback alive through repeated cancellation."""
    while True:
        try:
            return await asyncio.shield(task)
        except asyncio.CancelledError:
            if task.cancelled():
                raise


async def _continue_owned_shutdown(owner, runtime, before_shutdown):
    """Join the SDK's retained transport, preserving the first stop failure.

    Meta's GatewayCleanup contract permits a subsequent bounded shutdown of
    the same retained transport after a failed stop. A normal return is the
    lifetime join. A termination record alone cannot release the project lease.
    """
    if before_shutdown is not None:
        await before_shutdown(owner)
    while True:
        owner._shutdown_attempt = asyncio.create_task(runtime.shutdown())
        try:
            await _join(owner._shutdown_attempt)
        except BaseException as error:
            if owner._shutdown_error is None:
                owner._shutdown_error = error
            owner._shutdown_latest_error = error
            # Only the selected SDK's public retained-cleanup contract permits
            # continuation. Legacy/test-only owners without it keep their exact
            # failed task rather than treating a second no-op as settlement.
            if not isinstance(getattr(type(runtime), "last_gateway_termination", None), property):
                raise
            # Each call is bounded by the original SDK. Keep the original app
            # lease while it remains uncertain, without spinning on failures or
            # calling connect, constructing a transport or repeating Fresh.
            await _join(asyncio.create_task(asyncio.sleep(0.25)))
            continue
        if owner._shutdown_error is not None:
            raise owner._shutdown_error from None
        return


def shutdown_joined(owner):
    """Read the actual latest SDK join, independently of its retained error.

    This permits releasing lifetime custody, not accepting a failed native
    operation. The original shutdown error and SDK termination record remain.
    """
    task = getattr(owner, "_shutdown_attempt", None)
    return (owner.runtime is getattr(owner, "_shutdown_runtime", None)
        and owner.runtime is not None and isinstance(task, asyncio.Task)
        and task.done() and not task.cancelled() and task.exception() is None)


async def _owned_shutdown(owner, runtime, *, before_shutdown=None):
    """Connect failure and later cleanup retain one composed runtime owner."""
    if runtime is not owner.runtime or runtime is None:
        raise CustodyError("Selected startup can only close its own retained runtime.")
    if owner._shutdown_task is None:
        owner._shutdown_runtime = runtime
        owner._shutdown_attempt = None
        owner._shutdown_error = owner._shutdown_latest_error = None
        owner._shutdown_task = asyncio.create_task(_continue_owned_shutdown(owner, runtime, before_shutdown))
    elif runtime is not owner._shutdown_runtime:
        raise CustodyError("Selected startup cannot replace its original cleanup owner.")
    return await _join(owner._shutdown_task)


def _source_checks(source, project_lease):
    """Retain the trusted owner's full source fences, without loading a selector.

    The frozen installer owns this carrier through runtime shutdown. Generated
    hosts receive its checks through Python, never through environment or public
    blueprint fields. The owner check stays on the event loop. Full source
    validation is joined off-loop, with the original synchronous source fence
    retained at the final publication boundary.
    """
    names = ("require_owner_current", "require_current_async", "require_filesystem_current", "require_current")
    checks = tuple(getattr(source, name, None) for name in names)
    receipt = getattr(source, "receipt", None)
    if (any(not callable(check) for check in checks)
            or not isinstance(receipt, dict)
            or receipt.get("destination") != str(project_lease.root)):
        raise CustodyError("Selected startup requires its original accepted application source owner.")
    return checks
