"""Host composition for authenticated file ingress.

Create IngressTarget from trusted channel and account facts, never an upload
request body. Only the host can mint a URL. The opaque session ID locates a
pending intake and carries no authority. Authorize must check the authenticated
account, current channel route, audience and, for provider sources, current
source policy. Return the corresponding Files client or raise PermissionError.

An adapter supplies offer.url to PartPolicy (or to settle on a transport limit).
The authenticated upload handler calls upload with the same attested target.
Only Attachments publishes to the channel inbox. No call here starts a turn.
"""

from __future__ import annotations

import json
import sqlite3
import time
from collections.abc import AsyncIterable, AsyncIterator, Awaitable, Callable
from dataclasses import asdict, dataclass, field, replace
from enum import StrEnum
from typing import TYPE_CHECKING
from uuid import uuid4

from .attachments import (
    AttachmentIngress,
    AttachmentReceipt,
    AttachmentSource,
    Disposition,
    Observation,
    PartOutcome,
    PartPolicy,
    _identifier,
    _size,
)
from .inbox import InboxSourceProvenance, SQLiteChannelInbox

if TYPE_CHECKING:
    from meerkat_meta.files import FileClient, FileUpload, FileVersion


@dataclass(frozen=True)
class IngressTarget:
    key: str
    provenance: InboxSourceProvenance
    part_id: str
    agent_id: str
    account_id: str

    @classmethod
    def for_source(
        cls,
        source: AttachmentSource,
        provenance: InboxSourceProvenance,
        *,
        part_id: str,
        agent_id: str,
        account_id: str,
    ) -> IngressTarget:
        if not any(p.part_id == part_id for p in source.parts):
            raise ValueError("unknown source part")
        return cls(
            AttachmentIngress.key(source, provenance), provenance, part_id, agent_id, account_id
        )

    def __post_init__(self) -> None:
        for value in (self.key, self.part_id, self.agent_id, self.account_id):
            _identifier(value)

    @property
    def operation_id(self) -> str:
        return AttachmentIngress.operation_id(self.key, self.part_id)


@dataclass(frozen=True)
class UploadOffer:
    session_id: str = field(repr=False)
    url: str = field(repr=False)
    expires_at_ms: int


@dataclass(frozen=True)
class FileStream:
    """Supply bounded blocks. Only metadata and version receipts enter the inbox."""

    filename: str
    media_type: str
    size_bytes: int
    chunks: AsyncIterable[bytes] = field(repr=False)

    def __post_init__(self) -> None:
        _identifier(self.filename)
        _identifier(self.media_type)
        _size(self.size_bytes)


class ProviderMode(StrEnum):
    LIVE = "live"
    SNAPSHOT = "snapshot"


@dataclass(frozen=True)
class ProviderSource:
    """Opaque host identities only. Never pass a URL or access token.

    For a snapshot the host must explicitly authorize independent retention
    under restrictions_id. Sources needing continuing provider checks stay live
    unless the Files audience policy can enforce those restrictions itself.
    """

    provider: str
    object_id: str = field(repr=False)
    revision: str
    mode: ProviderMode
    restrictions_id: str

    def __post_init__(self) -> None:
        if type(self.mode) is not ProviderMode:
            raise ValueError("expected a provider mode")
        for value in (self.provider, self.object_id, self.revision, self.restrictions_id):
            _identifier(value)


@dataclass(frozen=True)
class ProviderRead:
    """Provider evidence from a currently authorized, revision-conditional read."""

    source: ProviderSource
    stream: FileStream


class SourceChanged(ValueError):
    """A provider could not attest the exact requested source revision."""


class UploadExpired(PermissionError):
    """The upload can no longer attach to this conversation."""


@dataclass(frozen=True)
class _Binding:
    upload_operation: str
    session_id: str | None
    expires_at_ms: int | None
    provider: ProviderSource | None
    upload_id: str | None
    part_attempt: int | None


def _now_ms() -> int:
    return time.time_ns() // 1_000_000


class FileIngress:
    """Connect intake bound to one inbox and the authenticated host.

    authorize is a synchronous current-use policy check. resolve must open an
    authorized provider stream pinned at the provider to the requested version.
    It may raise PermissionError or SourceChanged before yielding any bytes.
    """

    def __init__(
        self,
        inbox: SQLiteChannelInbox,
        *,
        authorize: Callable[[IngressTarget, ProviderSource | None], FileClient],
        resolve: Callable[[IngressTarget, ProviderSource], Awaitable[ProviderRead]] | None = None,
        clock_ms: Callable[[], int] = _now_ms,
    ) -> None:
        self._inbox = inbox
        self._authorize = authorize
        self._resolve = resolve
        self._clock = clock_ms
        # Immutable intent and Files correlation only. AttachmentIngress owns
        # the part's disposition. Files owns all staged and committed bytes.
        with inbox._connect() as db:
            db.execute("""
                CREATE TABLE IF NOT EXISTS channel_file_bindings (
                    operation_id TEXT PRIMARY KEY,
                    upload_operation TEXT UNIQUE NOT NULL,
                    target TEXT NOT NULL,
                    session_id TEXT UNIQUE,
                    expires_at_ms INTEGER,
                    provider TEXT,
                    upload_id TEXT,
                    part_attempt INTEGER,
                    CHECK ((session_id IS NULL) = (expires_at_ms IS NULL)),
                    CHECK (session_id IS NULL OR provider IS NULL)
                )
            """)

    @property
    def inbox(self) -> SQLiteChannelInbox:
        """The channel owner that also freezes the runtime dispatch input."""
        return self._inbox

    @property
    def attachments(self) -> AttachmentIngress:
        return self._inbox.attachments

    @staticmethod
    def _read(db: sqlite3.Connection, target: IngressTarget) -> _Binding:
        row = db.execute(
            "SELECT session_id,expires_at_ms,provider,upload_id,target,upload_operation,part_attempt "
            "FROM channel_file_bindings WHERE operation_id=?",
            (target.operation_id,),
        ).fetchone()
        if row is None or json.loads(row[4]) != asdict(target):
            raise PermissionError("file intake unavailable")
        provider = None
        if row[2] is not None:
            data = json.loads(row[2])
            data["mode"] = ProviderMode(data["mode"])
            provider = ProviderSource(**data)
        return _Binding(row[5], row[0], row[1], provider, row[3], row[6])

    def _bind(
        self,
        target: IngressTarget,
        *,
        expires_at_ms: int | None = None,
        provider: ProviderSource | None = None,
    ) -> _Binding:
        self._client(target, provider)
        with self._inbox._connect() as db:
            db.execute("BEGIN IMMEDIATE")
            db.execute(
                "INSERT INTO channel_file_bindings "
                "(operation_id,target,upload_operation,session_id,expires_at_ms,provider) VALUES (?,?,?,?,?,?) "
                "ON CONFLICT(operation_id) DO NOTHING",
                (
                    target.operation_id,
                    json.dumps(asdict(target)),
                    str(uuid4()),
                    str(uuid4()) if expires_at_ms is not None else None,
                    expires_at_ms,
                    json.dumps(asdict(provider)) if provider else None,
                ),
            )
            # A provider may report its limit only after a download starts.
            # Preserve the same owner operation and fence the older fetch.
            if expires_at_ms is not None:
                db.execute(
                    "UPDATE channel_file_bindings SET session_id=?,expires_at_ms=? "
                    "WHERE operation_id=? AND session_id IS NULL AND provider IS NULL",
                    (str(uuid4()), expires_at_ms, target.operation_id),
                )
            binding = self._read(db, target)
            if (binding.expires_at_ms is None) != (
                expires_at_ms is None
            ) or binding.provider != provider:
                raise ValueError("conflicting file source")
            return binding

    def _client(self, target: IngressTarget, provider: ProviderSource | None) -> FileClient:
        client = self._authorize(target, provider)
        if not client:
            raise PermissionError("file intake unavailable")
        return client

    def _active(self, binding: _Binding) -> None:
        if binding.expires_at_ms is not None and self._clock() >= binding.expires_at_ms:
            raise UploadExpired("upload session expired")

    def offer(
        self,
        target: IngressTarget,
        *,
        expires_at_ms: int,
        upload_url: Callable[[str], str],
    ) -> UploadOffer:
        """Before admission or on a download limit. Replay never extends the deadline."""
        _size(expires_at_ms)
        if expires_at_ms <= self._clock():
            raise UploadExpired("upload session expired")
        binding = self._bind(target, expires_at_ms=expires_at_ms)
        self._active(binding)
        assert binding.session_id is not None and binding.expires_at_ms is not None
        url = upload_url(binding.session_id)
        if not url:
            raise ValueError("no authorized upload URL")
        PartPolicy(upload_url=url)
        return UploadOffer(binding.session_id, url, binding.expires_at_ms)

    @staticmethod
    def _target(encoded: str) -> IngressTarget:
        fields = json.loads(encoded)
        fields["provenance"] = InboxSourceProvenance(**fields["provenance"])
        return IngressTarget(**fields)

    def target_for_session(
        self,
        session_id: str,
        *,
        account_id: str,
        sender_id: str,
    ) -> IngressTarget:
        """Recover the route after authentication, including after a host restart.

        The caller supplies its authenticated account and verified channel
        identity. The destination is never selected by the upload request.
        """
        with self._inbox._connect() as db:
            row = db.execute(
                "SELECT target FROM channel_file_bindings WHERE session_id=?", (session_id,)
            ).fetchone()
        if row is None:
            raise PermissionError("file intake unavailable")
        target = self._target(row[0])
        if target.account_id != account_id or target.provenance.sender_id != sender_id:
            raise PermissionError("file intake unavailable")
        self._active(self._session(target, session_id))
        if self._part(target).reason not in (Observation.UPLOAD, Observation.COMMITTED):
            raise PermissionError("file intake unavailable")
        return target

    def _session(self, target: IngressTarget, session_id: str) -> _Binding:
        self._client(target, None)
        with self._inbox._connect() as db:
            binding = self._read(db, target)
        if not session_id or binding.session_id != session_id:
            raise PermissionError("file intake unavailable")
        return binding

    def _part(self, target: IngressTarget) -> PartOutcome:
        receipt = self._inbox.attachments.get(target.key)
        part = next((p for p in receipt.parts if p.part_id == target.part_id), None)
        if (
            receipt.provenance != target.provenance
            or part is None
            or part.operation_id != target.operation_id
        ):
            raise PermissionError("file intake unavailable")
        return part

    async def _close(
        self,
        target: IngressTarget,
        binding: _Binding,
        reason: Observation,
    ) -> AttachmentReceipt:
        part = self._part(target)
        if part.reason == reason:
            receipt = self._inbox.attachments.get(target.key)
        elif part.reason == Observation.UPLOAD:
            receipt = self._inbox.attachments.settle(target.key, part, reason)
        else:
            raise ValueError("no pending upload")
        # Close dispatch first. A lost storage reply can then be recovered by
        # repeating cancellation, even after the original session expires.
        if binding.upload_id:
            client = self._client(target, None)
            status = await client.status(binding.upload_id)
            if status.status == "uploading":
                await client.cancel(status.upload)
        return receipt

    async def cancel(self, target: IngressTarget, session_id: str) -> AttachmentReceipt:
        binding = self._session(target, session_id)
        return await self._close(target, binding, Observation.CANCELLED)

    async def expire(self, target: IngressTarget) -> AttachmentReceipt:
        """Also usable from an inbox.outstanding() sweep without an upload attempt."""
        with self._inbox._connect() as db:
            binding = self._read(db, target)
        if binding.expires_at_ms is None or self._clock() < binding.expires_at_ms:
            raise ValueError("upload has not expired")
        return await self._close(target, binding, Observation.EXPIRED)

    async def expire_pending(self) -> tuple[AttachmentReceipt, ...]:
        """Resume the host deadline sweep after restart, even with no client online."""
        expired = []
        for receipt in self.attachments.outstanding():
            for part in receipt.parts:
                if part.reason != Observation.UPLOAD:
                    continue
                with self._inbox._connect() as db:
                    row = db.execute(
                        "SELECT target FROM channel_file_bindings "
                        "WHERE operation_id=? AND expires_at_ms<=?",
                        (part.operation_id, self._clock()),
                    ).fetchone()
                if row is not None:
                    expired.append(await self.expire(self._target(row[0])))
        return tuple(expired)

    async def upload(
        self,
        target: IngressTarget,
        session_id: str,
        stream: FileStream,
        *,
        restart: bool = False,
    ) -> AttachmentReceipt:
        binding = self._session(target, session_id)
        try:
            self._active(binding)
            receipt = self.attachments.get(target.key)
            expected = next(p for p in receipt.source.parts if p.part_id == target.part_id)
            if (expected.size_bytes is not None and expected.size_bytes != stream.size_bytes) or (
                expected.media_type is not None and expected.media_type != stream.media_type
            ):
                raise ValueError("upload differs from original attachment metadata")
            return await self._store(target, binding, stream, restart)
        except UploadExpired:
            if self._part(target).reason == Observation.UPLOAD:
                await self.expire(target)
            raise

    def bind_channel(self, target: IngressTarget) -> None:
        """Persist the host destination of a download before acknowledging intake."""
        self._bind(target)

    def target_for_part(self, part: PartOutcome) -> IngressTarget:
        """Recover the original host destination of a durable attachment operation."""
        with self._inbox._connect() as db:
            row = db.execute(
                "SELECT target FROM channel_file_bindings WHERE operation_id=?",
                (part.operation_id,),
            ).fetchone()
            if row is None:
                raise PermissionError("file intake unavailable")
            target = self._target(row[0])
            binding = self._read(db, target)
        self._client(target, binding.provider)
        if self._part(target) != part:
            raise ValueError("attachment attempt changed")
        return target

    def authorize_channel(self, target: IngressTarget) -> PartOutcome:
        """Recheck channel policy and attachment identity before provider I/O."""
        self._client(target, None)
        part = self._part(target)
        if part.reason in (Observation.FETCH, Observation.RETRY):
            with self._inbox._connect() as db:
                if db.execute(
                    "SELECT 1 FROM channel_file_bindings WHERE operation_id=?",
                    (target.operation_id,),
                ).fetchone():
                    binding = self._read(db, target)
                    if binding.provider is not None:
                        raise PermissionError("wrong file intake route")
        return part

    async def channel(
        self,
        target: IngressTarget,
        stream: FileStream,
        *,
        restart: bool = False,
    ) -> AttachmentReceipt:
        """Stream an admitted channel download, including opaque binary content."""
        return await self._store(target, self._bind(target), stream, restart)

    async def _provider_read(self, target: IngressTarget, source: ProviderSource) -> FileStream:
        if self._resolve is None:
            raise PermissionError("provider reading unavailable")
        self._client(target, source)
        read = await self._resolve(target, source)
        if read.source != source:
            raise SourceChanged("provider revision or source changed")
        self._client(target, source)

        async def authorized() -> AsyncIterator[bytes]:
            self._client(target, source)
            async for chunk in read.stream.chunks:
                self._client(target, source)
                yield chunk

        return replace(read.stream, chunks=authorized())

    async def open_live(self, target: IngressTarget, source: ProviderSource) -> FileStream:
        """Resolve on each use. No copy or independent Files grant is created."""
        if source.mode is not ProviderMode.LIVE:
            raise ValueError("live source required")
        self._bind(target, provider=source)
        return await self._provider_read(target, source)

    async def snapshot(
        self,
        target: IngressTarget,
        source: ProviderSource,
        *,
        restart: bool = False,
    ) -> AttachmentReceipt:
        """Import only an explicitly authorized immutable provider snapshot."""
        if source.mode is not ProviderMode.SNAPSHOT:
            raise ValueError("snapshot authorization required")
        binding = self._bind(target, provider=source)
        self._transfer_part(target, binding)
        stream = await self._provider_read(target, source)
        return await self._store(target, binding, stream, restart)

    def provider_source(self, target: IngressTarget) -> ProviderSource | None:
        """Read lineage for the exact part, paired by operation_id with its receipt."""
        with self._inbox._connect() as db:
            binding = self._read(db, target)
        self._client(target, binding.provider)
        return binding.provider

    def _transfer_part(self, target: IngressTarget, binding: _Binding) -> PartOutcome:
        part = self._part(target)
        if part.disposition == Disposition.PENDING:
            if (part.reason == Observation.UPLOAD) != (binding.session_id is not None):
                raise PermissionError("wrong file intake route")
        elif part.disposition != Disposition.ACCEPTED or binding.upload_id is None:
            raise ValueError("attachment closed")
        return part

    async def recover(self, target: IngressTarget) -> AttachmentReceipt:
        """Reconcile a lost finalize reply without reading the source again.

        A partial or uncertain transfer stays pending. A provider attempt or
        fallback can never adopt the previous attempt's late result.
        """
        with self._inbox._connect() as db:
            binding = self._read(db, target)
        client = self._client(target, binding.provider)
        self._active(binding)
        part = self._transfer_part(target, binding)
        if (
            part.disposition == Disposition.PENDING
            and binding.upload_id is not None
            and binding.part_attempt == part.attempt
        ):
            status = await client.status(binding.upload_id)
            if status.version is not None:
                return self._attach(target, binding, part, status.version)
            if status.status in ("expired", "cancelled"):
                return self.attachments.settle(target.key, part, Observation(status.status))
        return self.attachments.get(target.key)

    async def _store(
        self,
        target: IngressTarget,
        binding: _Binding,
        stream: FileStream,
        restart: bool,
    ) -> AttachmentReceipt:
        from meerkat_meta.files import FileServiceError

        part = self._transfer_part(target, binding)

        try:
            return await self._transfer(target, binding, stream, restart, part)
        except FileServiceError as error:
            # Only definitive refusals close a pending attempt. An ambiguous
            # outcome remains recoverable by its Files operation.
            refusal = {
                "owner_quota": Observation.QUOTA,
                "total_quota": Observation.QUOTA,
                "too_large": Observation.POLICY,
                "denied": Observation.POLICY,
                "expired": Observation.EXPIRED,
                "integrity": Observation.STORAGE_FAILED,
            }.get(error.code)
            if refusal is None or part.disposition != Disposition.PENDING:
                raise
            return self.attachments.settle(target.key, part, refusal)

    async def _transfer(
        self,
        target: IngressTarget,
        binding: _Binding,
        stream: FileStream,
        restart: bool,
        part: PartOutcome,
    ) -> AttachmentReceipt:
        client = self._client(target, binding.provider)
        metadata = {
            "filename": stream.filename,
            "media_type": stream.media_type,
            "size_bytes": stream.size_bytes,
            "operation_id": binding.upload_operation,
        }

        def check() -> None:
            self._active(binding)
            self._client(target, binding.provider)
            if self._part(target) != part:
                raise ValueError("attachment changed during upload")

        # Persist the canonical handle before accepting the first byte. Files
        # fences concurrent writers by its own attempt and byte offset.
        def associate(staged: FileUpload) -> None:
            nonlocal binding
            with self._inbox._connect() as db:
                db.execute("BEGIN IMMEDIATE")
                db.execute(
                    "UPDATE channel_file_bindings SET upload_id=?, part_attempt=? "
                    "WHERE operation_id=? AND (upload_id IS NULL OR upload_id=?) "
                    "AND (part_attempt IS NULL OR part_attempt<=?)",
                    (
                        staged.upload_id,
                        part.attempt,
                        target.operation_id,
                        staged.upload_id,
                        part.attempt,
                    ),
                )
                current = self._read(db, target)
                if current != replace(
                    binding, upload_id=staged.upload_id, part_attempt=part.attempt
                ):
                    raise PermissionError("file owner or intake changed")
                binding = current
            check()

        if restart and binding.upload_id is not None:
            # Verify the same owner and upload intent before discarding bytes.
            staged = await client.begin(**metadata)
            associate(staged)
            status = await client.status(staged.upload_id)
            if status.status == "uploading":
                await client.restart(status.upload)

        async def chunks() -> AsyncIterator[bytes]:
            async for chunk in stream.chunks:
                self._active(binding)
                self._client(target, binding.provider)
                yield chunk
            check()

        version = await client.upload_stream(chunks(), **metadata, on_begin=associate)
        return self._attach(target, binding, part, version)

    def _attach(
        self, target: IngressTarget, binding: _Binding, part: PartOutcome, version: FileVersion
    ) -> AttachmentReceipt:
        self._client(target, binding.provider)
        self._active(binding)
        if part.disposition == Disposition.ACCEPTED:
            if version.file.to_dict() != part.file:
                raise ValueError("conflicting attachment replay")
            return self._inbox.attachments.get(target.key)

        def guard(db: sqlite3.Connection) -> None:
            if self._read(db, target) != binding:
                raise PermissionError("file binding changed")
            self._active(binding)

        return self._inbox.attachments.settle(
            target.key,
            part,
            Observation.COMMITTED,
            file=version.file.to_dict(),
            guard=guard,
        )
