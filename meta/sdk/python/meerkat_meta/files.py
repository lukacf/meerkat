"""Authenticated, version-pinned transfers on the launch mob's HTTP gateway.

The caller persists an operation ID before starting an upload. Repeat the
same intent to recover its upload ID, then inspect status. An incomplete
transfer needs an explicit restart or cancellation. A lost reply, including
cancellation of a Python await, does not establish what the server did.

To stream an authorized revision into a local tool, stage a private copy
until the download verifies. Reuse the persisted UUID for any replay of
the same output registration::

    client = runtime.files(bearer_token=token)
    with tempfile.TemporaryFile() as staged:
        await client.download_to(revision, staged)
        staged.seek(0)
        output_path = await run_tool(staged)
    output = await client.upload(
        output_path, media_type=output_type, operation_id=registration_id,
        sources=[revision],
    )

Each reference pins one immutable revision. The service rechecks access at
each range, on finalization and at send. Revocation cannot recall a copy
already delivered. The host controls the lifetime of local copies.
"""

from __future__ import annotations

import asyncio
import hashlib
import http.client
import json
import os
import re
from collections.abc import AsyncIterable, AsyncIterator, Callable, Sequence
from dataclasses import dataclass
from pathlib import Path
from typing import Any, BinaryIO, Literal, NewType, cast
from urllib.parse import urlsplit

from ._file_contract import (
    FILE_ERROR_CODES,
    FILE_RIGHTS,
    FILE_STATUSES,
    MAX_CHUNK_BYTES,
    FileErrorCode,
    FileOperation,
    FileRight,
    FileStatus,
)
from .errors import ContractMismatchError, MetaError, TransportError
from .tool_requester import ToolCallRequester

# Protocol framing bounds. The service advertises its actual transfer limits.
_ChunkRoute = NewType("_ChunkRoute", str)
_MAX_CONTROL = 64 * 1024
_MAX_REPLY = 4 * 1024 * 1024
_MAX_INTEGER = (1 << 53) - 1


class FileServiceError(MetaError):
    """A typed refusal from the file gateway."""

    def __init__(self, status: int, code: str, message: str) -> None:
        super().__init__(message)
        self.status = status
        self.code = code

    @property
    def service_code(self) -> FileErrorCode | None:
        """The typed owner refusal, if known. HTTP-specific codes remain in code."""
        return cast(FileErrorCode, self.code) if self.code in FILE_ERROR_CODES else None


class FileIntegrityError(MetaError):
    """The source or received bytes did not match the declared file."""


def _require(condition: bool) -> None:
    if not condition:
        raise ContractMismatchError("invalid file gateway response")


def _object(value: Any) -> dict[str, Any]:
    if not isinstance(value, dict):
        raise ContractMismatchError("expected a file object")
    return value


def _text(value: Any) -> str:
    if not isinstance(value, str) or not value:
        raise ContractMismatchError("expected a file string")
    return value


def _number(value: Any, minimum: int = 0) -> int:
    if type(value) is not int or not minimum <= value <= _MAX_INTEGER:
        raise ContractMismatchError("invalid file integer")
    return value


def _nullable_number(obj: dict[str, Any], key: str) -> int | None:
    _require(key in obj)
    return None if obj[key] is None else _number(obj[key])


def _array(value: Any) -> list[Any]:
    if not isinstance(value, list):
        raise ContractMismatchError("expected a file array")
    return value


def _rights(value: Any) -> tuple[FileRight, ...]:
    values = _array(value)
    _require(all(right in FILE_RIGHTS for right in values))
    return tuple(values)


def _flag(value: Any) -> bool:
    if type(value) is not bool:
        raise ContractMismatchError("invalid file capability")
    return value


def _optional_text(value: Any) -> str | None:
    return None if value is None else _text(value)


def _digest(value: Any) -> str:
    _require(re.fullmatch("[0-9a-f]{64}", _text(value)) is not None)
    return value


@dataclass(frozen=True)
class FileRevision:
    """A reference to one exact artifact version. Access is checked at use."""

    realm: str
    artifact_id: str
    revision: int

    def __post_init__(self) -> None:
        _text(self.realm)
        _text(self.artifact_id)
        _number(self.revision, 1)

    @classmethod
    def from_dict(cls, value: Any) -> FileRevision:
        obj = _object(value)
        return cls(
            _text(obj.get("realm")), _text(obj.get("artifact_id")), _number(obj.get("revision"), 1)
        )

    def to_dict(self) -> dict[str, Any]:
        return {"realm": self.realm, "artifact_id": self.artifact_id, "revision": self.revision}


@dataclass(frozen=True)
class FilePrincipal:
    """Qualified owner or grant recipient. The bearer identifies the caller."""

    kind: str
    id: str
    trust_domain_id: str

    @classmethod
    def from_dict(cls, value: Any) -> FilePrincipal:
        requester = ToolCallRequester.from_wire({"principal": value})
        if requester is None or requester.principal.trust_domain_id is None:
            raise ContractMismatchError("expected a qualified file principal")
        p = requester.principal
        return cls(p.kind, p.id, requester.principal.trust_domain_id)

    def to_dict(self) -> dict[str, Any]:
        return {
            "kind": self.kind,
            "id": self.id,
            "qualification": {
                "kind": "qualified",
                "trust_domain_id": self.trust_domain_id,
            },
        }


@dataclass(frozen=True)
class ConsoleInteractionAccepted:
    """A Console interaction receipt with the host's current dispatch status."""

    interaction_id: str
    identity: str
    input_frame_id: str
    cursor: str
    status: str
    conversation_id: str | None
    session_id: str | None


@dataclass(frozen=True)
class FileVersion:
    file: FileRevision
    filename: str
    media_type: str
    detected_media_type: str | None
    size_bytes: int
    sha256: str
    owner: FilePrincipal
    created_at_ms: int
    expires_at_ms: int | None
    sources: tuple[FileRevision, ...]
    origin: str
    rights: tuple[FileRight, ...]
    can_delete: bool
    can_manage_grants: bool
    can_create_version: bool
    derived: tuple[FileRevision, ...] | None
    access_expires_at_ms: int | None
    work_order_id: str | None

    @classmethod
    def from_dict(cls, value: Any) -> FileVersion:
        obj = _object(value)
        _require("detected_media_type" in obj)
        derived = obj.get("derived")
        return cls(
            file=FileRevision.from_dict(obj.get("file")),
            filename=_text(obj.get("filename")),
            media_type=_text(obj.get("media_type")),
            detected_media_type=_optional_text(obj["detected_media_type"]),
            size_bytes=_number(obj.get("size_bytes")),
            sha256=_digest(obj.get("sha256")),
            owner=FilePrincipal.from_dict(obj.get("owner")),
            created_at_ms=_number(obj.get("created_at_ms")),
            expires_at_ms=_nullable_number(obj, "expires_at_ms"),
            sources=tuple(FileRevision.from_dict(x) for x in _array(obj.get("sources"))),
            origin=_text(obj.get("origin")),
            rights=_rights(obj.get("rights")),
            can_delete=_flag(obj.get("can_delete")),
            can_manage_grants=_flag(obj.get("can_manage_grants")),
            can_create_version=_flag(obj.get("can_create_version")),
            derived=None
            if derived is None
            else tuple(FileRevision.from_dict(x) for x in _array(derived)),
            access_expires_at_ms=_nullable_number(obj, "access_expires_at_ms"),
            work_order_id=_optional_text(obj.get("work_order_id")),
        )


@dataclass(frozen=True)
class FileLimits:
    max_chunk_bytes: int
    max_file_bytes: int
    max_owner_bytes: int
    max_total_bytes: int


@dataclass(frozen=True)
class FileUsage:
    logical_bytes: int | None
    physical_bytes: int | None
    pending_bytes: int | None
    reclaimable_bytes: int | None


@dataclass(frozen=True)
class FileGrant:
    grant_id: str
    grantee: FilePrincipal
    rights: tuple[FileRight, ...]
    expires_at_ms: int
    scoped_order_id: str | None

    @classmethod
    def from_dict(cls, value: Any) -> FileGrant:
        obj = _object(value)
        return cls(
            _text(obj.get("grant_id")),
            FilePrincipal.from_dict(obj.get("grantee")),
            _rights(obj.get("rights")),
            _number(obj.get("expires_at_ms")),
            _optional_text(obj.get("scoped_order_id")),
        )


@dataclass(frozen=True)
class FileUpload:
    upload_id: str
    attempt: int
    offset: int

    def __post_init__(self) -> None:
        # This identifier also appears in a single URL path segment.
        _require(re.fullmatch("[A-Za-z0-9_-]+", _text(self.upload_id)) is not None)
        _number(self.attempt)
        _number(self.offset)

    @classmethod
    def from_dict(cls, value: Any) -> FileUpload:
        obj = _object(value)
        return cls(
            _text(obj.get("upload_id")), _number(obj.get("attempt")), _number(obj.get("offset"))
        )

    def _identity(self) -> dict[str, Any]:
        return {"upload_id": self.upload_id, "attempt": self.attempt}


@dataclass(frozen=True)
class FileUploadStatus:
    status: FileStatus
    upload: FileUpload | None
    version: FileVersion | None


class FileUploadInterrupted(MetaError):
    """Inspect status before an explicit restart, cancellation or later retry."""

    def __init__(self, upload: FileUpload, state: FileUploadStatus) -> None:
        super().__init__("file upload requires reconciliation")
        self.upload = upload
        self.state = state


class FileClient:
    """Async client for one authenticated Console caller on the launch mob.

    Each request is bounded and reauthorized. Credentials are never redirected.
    A snapshot returned by stat, grants or list cannot authorize any later
    use. Timeout is per HTTP request in seconds.
    """

    def __init__(self, base_url: str, *, bearer_token: str, timeout: float = 180.0) -> None:
        url = urlsplit(base_url)
        if (
            url.scheme not in ("http", "https")
            or not url.hostname
            or url.username is not None
            or url.query
            or url.fragment
        ):
            raise ValueError("expected an HTTP(S) gateway base URL")
        if not re.fullmatch("[!-~]+", bearer_token):
            raise ValueError("expected an explicit bearer token")
        self._url = url
        self._bearer = bearer_token
        self._timeout = timeout

    def _request(
        self,
        route: str,
        payload: dict[str, Any] | bytes,
        length: int | None = None,
    ) -> Any:
        # A single bounded request per connection. No proxy, redirect, retries
        # or error bodies included in exceptions raised by the transport.
        binary = isinstance(payload, bytes)
        body = (
            payload
            if isinstance(payload, bytes)
            else json.dumps(
                payload,
                ensure_ascii=False,
                separators=(",", ":"),
                allow_nan=False,
            ).encode("utf-8")
        )
        if len(body) > (MAX_CHUNK_BYTES if binary else _MAX_CONTROL):
            raise ValueError("file request exceeds protocol frame size")
        url = self._url
        connection_type = (
            http.client.HTTPSConnection if url.scheme == "https" else http.client.HTTPConnection
        )
        assert url.hostname is not None
        conn = connection_type(url.hostname, url.port, timeout=self._timeout)
        try:
            conn.request(
                "POST",
                url.path.rstrip("/") + "/console/files/v1/" + route,
                body,
                {
                    "Authorization": "Bearer " + self._bearer,
                    "Content-Type": "application/octet-stream" if binary else "application/json",
                },
            )
            with conn.getresponse() as response:
                status = response.status
                ok = 200 <= status < 300
                if ok and length is not None:
                    _require(response.headers.get_content_type() == "application/octet-stream")
                    _require(response.length is None or response.length == length)
                    data = response.read(length + 1)
                    _require(len(data) == length)
                    return data
                _require(response.headers.get_content_type() == "application/json")
                data = response.read(_MAX_REPLY + 1)
                _require(len(data) <= _MAX_REPLY)
        except (http.client.HTTPException, OSError):
            raise TransportError("file gateway request failed, outcome unknown") from None
        finally:
            conn.close()
        try:
            result = _object(json.loads(data))
        except (ValueError, RecursionError):
            raise ContractMismatchError("invalid file gateway JSON") from None
        if not ok:
            raise FileServiceError(status, _text(result.get("code")), _text(result.get("message")))
        return result

    async def _post(
        self,
        route: FileOperation | Literal["member", "send"] | _ChunkRoute,
        body: dict[str, Any] | bytes,
    ) -> dict[str, Any]:
        return await asyncio.to_thread(self._request, route, body)

    async def limits(self) -> FileLimits:
        obj = await self._post("limits", {})
        chunk = _number(obj.get("max_chunk_bytes"), 1)
        _require(chunk <= MAX_CHUNK_BYTES)
        return FileLimits(
            chunk,
            _number(obj.get("max_file_bytes")),
            _number(obj.get("max_owner_bytes")),
            _number(obj.get("max_total_bytes")),
        )

    async def begin(
        self,
        *,
        filename: str,
        media_type: str,
        size_bytes: int,
        operation_id: str,
        expected_head: FileRevision | None = None,
        sources: Sequence[FileRevision] | None = None,
        expires_at_ms: int | None = None,
    ) -> FileUpload:
        """Use the same operation and intent to recover the canonical upload.

        Supply sources to register output derived from existing revisions.
        This creates a separate artifact and carries the source restrictions.
        expected_head instead names the exact version to supersede.
        """
        body: dict[str, Any] = {
            "filename": filename,
            "media_type": media_type,
            "size_bytes": _number(size_bytes),
            "operation_id": operation_id,
        }
        if expected_head is not None:
            body["expected_head"] = expected_head.to_dict()
        if expires_at_ms is not None:
            body["expires_at_ms"] = _number(expires_at_ms)
        if sources is not None:
            if expected_head is not None or not sources:
                raise ValueError("derived files need at least one source and no expected_head")
            body["sources"] = [source.to_dict() for source in sources]
            reply = await self._post("begin_result", body)
        else:
            reply = await self._post("begin", body)
        result = FileUpload.from_dict(reply)
        _require(result.offset <= size_bytes)
        return result

    async def status(self, upload_id: str) -> FileUploadStatus:
        obj = await self._post("status", {"upload_id": upload_id})
        status = _text(obj.get("status"))
        _require(status in FILE_STATUSES)
        _require(("upload" in obj) == (status == "uploading"))
        _require(("version" in obj) == (status == "committed"))
        upload = FileUpload.from_dict(obj["upload"]) if "upload" in obj else None
        version = FileVersion.from_dict(obj["version"]) if "version" in obj else None
        _require(upload is None or upload.upload_id == upload_id)
        return FileUploadStatus(cast(FileStatus, status), upload, version)

    async def append(self, upload: FileUpload, chunk: bytes) -> FileUpload:
        if not isinstance(chunk, bytes) or not chunk:
            raise ValueError("expected a nonempty bytes chunk")
        route = _ChunkRoute(f"chunks/{upload.upload_id}/{upload.attempt}/{upload.offset}")
        updated = FileUpload.from_dict(await self._post(route, chunk))
        _require(updated._identity() == upload._identity())
        _require(updated.offset == upload.offset + len(chunk))
        return updated

    async def cancel(self, upload: FileUpload) -> None:
        result = await self._post("cancel", upload._identity())
        _require(result.get("cancelled") is True)

    async def restart(self, upload: FileUpload) -> FileUpload:
        current = FileUpload.from_dict(await self._post("restart", upload._identity()))
        _require(current.upload_id == upload.upload_id and current.attempt > upload.attempt)
        _require(current.offset == 0)
        return current

    async def finalize(self, upload: FileUpload, *, size_bytes: int, sha256: str) -> FileVersion:
        body = dict(upload._identity(), size_bytes=_number(size_bytes), sha256=_digest(sha256))
        version = FileVersion.from_dict(await self._post("finalize", body))
        _verify(version, size_bytes, sha256)
        return version

    async def upload_stream(
        self,
        chunks: AsyncIterable[bytes],
        *,
        filename: str,
        media_type: str,
        size_bytes: int,
        operation_id: str,
        expected_head: FileRevision | None = None,
        sources: Sequence[FileRevision] | None = None,
        expires_at_ms: int | None = None,
        on_begin: Callable[[FileUpload], None] | None = None,
    ) -> FileVersion:
        """Stream once under an explicit UUID v4 operation, or verify a replay.

        Space is bounded by a single input block and a protocol frame. Supply
        bounded blocks. The optional synchronous hook receives the durable
        upload handle before status lookup and before reading the stream.
        If interrupted, repeat begin with the same arguments,
        inspect status and restart explicitly before resending from byte zero.
        """
        pinned = None if sources is None else tuple(sources)
        limits = await self.limits()
        upload = await self.begin(
            filename=filename,
            media_type=media_type,
            size_bytes=size_bytes,
            operation_id=operation_id,
            expected_head=expected_head,
            sources=pinned,
            expires_at_ms=expires_at_ms,
        )
        if on_begin is not None:
            on_begin(upload)
        state = await self.status(upload.upload_id)
        writing = state.upload is not None
        if writing and (state.upload != upload or upload.offset != 0):
            raise FileUploadInterrupted(upload, state)
        if not writing and state.version is None and state.status != "verifying":
            raise FileUploadInterrupted(upload, state)
        digest = hashlib.sha256()
        count = 0
        async for block in chunks:
            if not isinstance(block, bytes):
                raise TypeError("expected a stream of bytes")
            count += len(block)
            if count > size_bytes:
                raise FileIntegrityError("source exceeds declared size")
            digest.update(block)
            if writing:
                for start in range(0, len(block), limits.max_chunk_bytes):
                    upload = await self.append(
                        upload, block[start : start + limits.max_chunk_bytes]
                    )
        if count != size_bytes:
            raise FileIntegrityError("source ended before declared size")
        version = state.version
        if version is not None:
            _verify(version, count, digest.hexdigest())
        else:
            version = await self.finalize(upload, size_bytes=count, sha256=digest.hexdigest())
        _require(pinned is None or version.sources == pinned)
        if expected_head is not None:
            _require(
                version.file.realm == expected_head.realm
                and version.file.artifact_id == expected_head.artifact_id
                and version.file.revision > expected_head.revision
            )
        return version

    async def upload_from(
        self,
        source: BinaryIO,
        *,
        filename: str,
        media_type: str,
        size_bytes: int,
        operation_id: str,
        expected_head: FileRevision | None = None,
        sources: Sequence[FileRevision] | None = None,
        expires_at_ms: int | None = None,
    ) -> FileVersion:
        """Read a blocking binary handle from its current position through EOF.

        Reads bounded blocks on a worker thread. The caller owns the handle
        and supplies the exact remaining size. No seek or close is required.
        """

        async def blocks() -> AsyncIterator[bytes]:
            while True:
                block = await asyncio.to_thread(source.read, MAX_CHUNK_BYTES)
                if block == b"":
                    return
                if block is None:
                    raise BlockingIOError("file input is not ready")
                yield block

        return await self.upload_stream(
            blocks(),
            filename=filename,
            media_type=media_type,
            operation_id=operation_id,
            size_bytes=size_bytes,
            expected_head=expected_head,
            sources=sources,
            expires_at_ms=expires_at_ms,
        )

    async def upload(
        self,
        path: str | os.PathLike[str],
        *,
        media_type: str,
        operation_id: str,
        filename: str | None = None,
        expected_head: FileRevision | None = None,
        sources: Sequence[FileRevision] | None = None,
        expires_at_ms: int | None = None,
    ) -> FileVersion:
        """Stream a local file. Only its display name goes to the host."""
        source = Path(path)
        with await asyncio.to_thread(source.open, "rb") as stream:
            return await self.upload_from(
                stream,
                filename=source.name if filename is None else filename,
                media_type=media_type,
                operation_id=operation_id,
                size_bytes=(await asyncio.to_thread(os.fstat, stream.fileno())).st_size,
                expected_head=expected_head,
                sources=sources,
                expires_at_ms=expires_at_ms,
            )

    async def stat(self, file: FileRevision) -> FileVersion:
        version = FileVersion.from_dict(await self._post("stat", {"file": file.to_dict()}))
        _require(file == version.file)
        return version

    async def read_range(self, file: FileRevision, offset: int, length: int) -> bytes:
        """Read exactly one bounded range without requesting any other bytes."""
        if (
            type(offset) is not int
            or type(length) is not int
            or not 0 <= offset <= _MAX_INTEGER
            or not 0 < length <= MAX_CHUNK_BYTES
        ):
            raise ValueError("expected a nonnegative offset and a positive bounded range length")
        return await asyncio.to_thread(
            self._request,
            "range",
            {
                "file": file.to_dict(),
                "offset": offset,
                "length": length,
            },
            length,
        )

    async def download(self, file: FileRevision) -> AsyncIterator[bytes]:
        """Verify the digest on exhaustion. Stage output until the loop succeeds."""
        async for block in self._download(await self.stat(file)):
            yield block

    async def download_to(self, file: FileRevision, destination: BinaryIO) -> FileVersion:
        """Write a verified transfer into a caller-owned blocking binary handle.

        Only use staged bytes after this method returns. On interruption or
        a digest mismatch discard any output. The caller flushes and closes
        the handle.
        """
        version = await self.stat(file)
        async for block in self._download(version):
            await asyncio.to_thread(_write_all, destination, block)
        return version

    async def _download(self, version: FileVersion) -> AsyncIterator[bytes]:
        chunk_size = (await self.limits()).max_chunk_bytes
        digest = hashlib.sha256()
        count = 0
        while count < version.size_bytes:
            chunk = await self.read_range(
                version.file, count, min(chunk_size, version.size_bytes - count)
            )
            count += len(chunk)
            digest.update(chunk)
            yield chunk
        _verify(version, count, digest.hexdigest())

    async def list(
        self,
        *,
        after: FileRevision | None = None,
        limit: int | None = None,
    ) -> FilePage:
        """One page of the caller's visible revisions."""
        return await self._page("list", {}, after, limit)

    async def versions(
        self,
        file: FileRevision,
        *,
        after: FileRevision | None = None,
        limit: int | None = None,
    ) -> FilePage:
        return await self._page("versions", {"file": file.to_dict()}, after, limit)

    async def _page(
        self,
        route: Literal["list", "versions"],
        body: dict[str, Any],
        after: FileRevision | None,
        limit: int | None,
    ) -> FilePage:
        if after is not None:
            body["after"] = after.to_dict()
        if limit is not None:
            body["limit"] = _number(limit, 1)
        result = await self._post(route, body)
        _require("next_cursor" in result)
        cursor = result["next_cursor"]
        return FilePage(
            tuple(FileVersion.from_dict(x) for x in _array(result.get("files"))),
            None if cursor is None else FileRevision.from_dict(cursor),
        )

    async def send(
        self,
        member: str,
        message: str,
        files: Sequence[FileRevision],
        operation_id: str,
        *,
        expected_member: FilePrincipal | None = None,
    ) -> ConsoleInteractionAccepted:
        """Send an authenticated Console message referencing existing revisions.

        Each party already needs read access. Reuse operation_id for the same
        message and revisions after an uncertain outcome. Pass the principal
        returned by member() to reject changes of seat between calls.
        """
        body: dict[str, Any] = {
            "member": member,
            "message": message,
            "files": [ref.to_dict() for ref in files],
            "operation_id": operation_id,
        }
        if expected_member is not None:
            body["expected_member"] = expected_member.to_dict()
        result = await self._post("send", body)
        return ConsoleInteractionAccepted(
            _text(result.get("interaction_id")),
            _text(result.get("identity")),
            _text(result.get("input_frame_id")),
            _text(result.get("cursor")),
            _text(result.get("status")),
            _optional_text(result.get("conversation_id")),
            _optional_text(result.get("session_id")),
        )

    async def member(self, identity: str) -> FilePrincipal:
        """Resolve a Console member identity using the authenticated host."""
        result = await self._post("member", {"member": identity})
        return FilePrincipal.from_dict(result.get("principal"))

    async def share(
        self,
        file: FileRevision,
        grantee: FilePrincipal,
        *,
        rights: Sequence[FileRight],
        expires_at_ms: int,
        operation_id: str,
    ) -> FileGrant:
        if isinstance(rights, str):
            raise TypeError("expected a sequence of file rights")
        requested = [_text(right) for right in rights]
        grant = FileGrant.from_dict(
            await self._post(
                "share",
                {
                    "file": file.to_dict(),
                    "grantee": grantee.to_dict(),
                    "rights": requested,
                    "expires_at_ms": _number(expires_at_ms),
                    "operation_id": operation_id,
                },
            )
        )
        _require(grant.grantee == grantee and set(grant.rights) <= set(requested))
        _require(grant.expires_at_ms <= expires_at_ms)
        return grant

    async def grants(self, file: FileRevision) -> tuple[FileGrant, ...]:
        result = await self._post("grants", {"file": file.to_dict()})
        return tuple(FileGrant.from_dict(x) for x in _array(result.get("grants")))

    async def revoke(self, file: FileRevision, grant_id: str) -> None:
        result = await self._post("revoke", {"file": file.to_dict(), "grant_id": grant_id})
        _require(result.get("revoked") is True)

    async def delete(self, file: FileRevision) -> None:
        result = await self._post("delete", {"file": file.to_dict()})
        _require(result.get("deleted") is True)

    async def usage(self) -> FileUsage:
        obj = await self._post("usage", {})
        return FileUsage(
            _nullable_number(obj, "logical_bytes"),
            _nullable_number(obj, "physical_bytes"),
            _nullable_number(obj, "pending_bytes"),
            _nullable_number(obj, "reclaimable_bytes"),
        )


@dataclass(frozen=True)
class FilePage:
    files: tuple[FileVersion, ...]
    next_cursor: FileRevision | None


def _write_all(destination: BinaryIO, block: bytes) -> None:
    pending = memoryview(block)
    while pending:
        written = destination.write(pending)
        if written is None or written <= 0:
            raise BlockingIOError("file output is not ready")
        if written > len(pending):
            raise OSError("file output reported an invalid byte count")
        pending = pending[written:]


def _verify(version: FileVersion, size_bytes: int, sha256: str) -> None:
    if version.size_bytes != size_bytes or version.sha256 != sha256:
        raise FileIntegrityError("file bytes do not match the committed version")


@dataclass(frozen=True)
class WorkOrderFiles:
    """Requested access for a local assignment.

    Omit grant_temporary to use existing grants. Set it to True to request
    temporary access. The host verifies the return audience and the current
    lease before granting access to the holder.
    """

    inputs: tuple[FileRevision, ...]
    rights: tuple[FileRight, ...]
    expires_at_ms: int
    return_to: FilePrincipal
    purpose: str
    result_required: bool
    grant_temporary: bool | None = None

    def to_dict(self) -> dict[str, Any]:
        terms: dict[str, Any] = {
            "inputs": [ref.to_dict() for ref in self.inputs],
            "rights": list(self.rights),
            "expires_at_ms": self.expires_at_ms,
            "return_to": self.return_to.to_dict(),
            "purpose": self.purpose,
            "result_required": self.result_required,
        }
        if self.grant_temporary is not None:
            terms["grant_temporary"] = self.grant_temporary
        return terms

    @classmethod
    def from_dict(cls, value: Any) -> WorkOrderFiles:
        obj = _object(value)
        return cls(
            tuple(FileRevision.from_dict(ref) for ref in _array(obj.get("inputs"))),
            _rights(obj.get("rights")),
            _number(obj.get("expires_at_ms")),
            FilePrincipal.from_dict(obj.get("return_to")),
            _text(obj.get("purpose")),
            _flag(obj.get("result_required")),
            _flag(obj["grant_temporary"]) if "grant_temporary" in obj else None,
        )


@dataclass(frozen=True)
class WorkOrderFileResult:
    """The committed output revision, its evidence on the item and the
    operation that registered that output.
    """

    file: FileRevision
    evidence_id: str
    operation_id: str

    def to_dict(self) -> dict[str, Any]:
        return {
            "file": self.file.to_dict(),
            "evidence_id": self.evidence_id,
            "operation_id": self.operation_id,
        }

    @classmethod
    def from_dict(cls, value: Any) -> WorkOrderFileResult:
        obj = _object(value)
        return cls(
            FileRevision.from_dict(obj.get("file")),
            _text(obj.get("evidence_id")),
            _text(obj.get("operation_id")),
        )
