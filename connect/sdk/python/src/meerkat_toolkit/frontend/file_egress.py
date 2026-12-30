"""Version-pinned file replies on Connect's managed, at-most-once outbox.

Use a dedicated managed ProactiveEgress path. The host owns installation and
audience resolution, authentication, quiescence and the private download route.
The SDK rechecks file and source grants. Neither a delivery row nor a closed
order grants any rights. Import this optional module with the matching Meta SDK.
"""

from __future__ import annotations

import asyncio
import json
from collections.abc import AsyncIterator, Awaitable, Callable, Mapping
from dataclasses import dataclass
from pathlib import Path
from typing import TYPE_CHECKING, Any, Protocol
from urllib.parse import urlsplit

from .egress import (
    EgressAuthorizationDecision,
    EgressAuthorizationRefusal,
    EgressCandidate,
    EgressDeliveryContext,
    EgressDeliveryPolicy,
    EgressStatus,
    ProactiveEgress,
)

if TYPE_CHECKING:
    from meerkat_meta.files import FileClient, FileRevision, FileVersion


@dataclass(frozen=True, kw_only=True)
class FileReply:
    """One authenticated issuer's immutable reply intent.

    The recipient is the intended person. The conversation and thread are
    separate provider coordinates. Sender IDs must identify one installation.
    """

    issuer_id: str
    logical_key: str
    sender_id: str
    recipient: str
    conversation_id: str
    file: FileRevision
    thread_id: str | None = None
    caption: str | None = None

    def __post_init__(self) -> None:
        from meerkat_meta.files import FileRevision

        for value in (
            self.issuer_id,
            self.logical_key,
            self.sender_id,
            self.recipient,
            self.conversation_id,
        ):
            if (
                type(value) is not str
                or not value.strip()
                or not value.isprintable()
                or len(value.encode()) > 1024
            ):
                raise ValueError("invalid file reply identity")
        if type(self.file) is not FileRevision:
            raise ValueError("expected a pinned revision")
        if self.caption is not None and (
            type(self.caption) is not str or len(self.caption.encode()) > 160_000
        ):
            raise ValueError("invalid file caption")
        EgressCandidate(self.sender_id, self.conversation_id, self.thread_id)

    def _reference(self) -> str:
        # Opaque to the generic sender. Bind the issuing operation to this
        # exact revision and audience across recovery, without saving grants.
        return json.dumps(
            {
                "file": self.file.to_dict(),
                "recipient": self.recipient,
                "issuer_id": self.issuer_id,
                "logical_key": self.logical_key,
            },
            sort_keys=True,
            separators=(",", ":"),
        )

    @classmethod
    def _decode(
        cls,
        sender_id: str,
        recipient: str,
        thread_id: str | None,
        part: Mapping[str, Any],
    ) -> FileReply:
        from meerkat_meta.files import FileRevision

        obj = json.loads(part["media_ref"])
        reply = cls(
            file=FileRevision.from_dict(obj["file"]),
            recipient=obj["recipient"],
            issuer_id=obj["issuer_id"],
            logical_key=obj["logical_key"],
            sender_id=sender_id,
            conversation_id=recipient,
            thread_id=thread_id,
            caption=part.get("caption"),
        )
        if reply._reference() != part["media_ref"] or set(part) - {"media_ref", "caption"}:
            raise ValueError("invalid retained file reference")
        return reply


@dataclass(frozen=True)
class FileAccess:
    """A current, non-durable host decision for precisely one FileReply.

    The SDK client acts for the authenticated issuer. The host must validate
    installation, recipient, actual conversation audience, work facts and
    release scope before returning this decision, including at redemption.
    """

    client: FileClient
    allow_download: bool = False


class FileNotSent(Exception):
    """An explicit provider refusal proving no publication took place."""


class FileSender(Protocol):
    """Provider adapter. Staging alone must never publish to the audience.

    Publication is single-attempt. Return the provider's positive receipt ID,
    None for ambiguity or raise FileNotSent for a proved rejection. Never
    retry or switch destinations internally.
    """

    max_file_bytes: int

    async def stage(
        self,
        reply: FileReply,
        version: FileVersion,
        chunks: AsyncIterator[bytes],
    ) -> Callable[[], Awaitable[str | None]]: ...

    async def send_download(self, reply: FileReply, url: str) -> str | None: ...


class FileEgress:
    """Compose a managed Connect owner with current host and file authority.

    Return None from authorize to hold a queued send during an outage. Use an
    explicit EgressAuthorizationRefusal for a denied destination. A host that
    offers private_download must bind that HTTPS route to the exact reply,
    require authentication and expiry, and call open_download at redemption.
    The URL must never be a bearer capability.
    """

    def __init__(
        self,
        *,
        path: Path,
        senders: Mapping[str, FileSender],
        authorize: Callable[[FileReply], Awaitable[FileAccess | EgressAuthorizationRefusal | None]],
        incident_sink: Callable[[Mapping[str, Any]], None],
        health_sink: Callable[[Mapping[str, Any]], None],
        private_download: Callable[[FileReply], Awaitable[str]] | None = None,
        sleep: Callable[[float], Awaitable[Any]] = asyncio.sleep,
        dispatch_timeout_seconds: float = 600,
    ) -> None:
        self._senders = dict(senders)
        for sender in self._senders.values():
            if type(sender.max_file_bytes) is not int or sender.max_file_bytes < 0:
                raise ValueError("expected an explicit channel file limit")
        self._authorize = authorize
        self._private_download = private_download
        self.outbox = ProactiveEgress(
            path=path,
            schema_mode="managed",
            root_prefix="file-reply-v1",
            senders={key: self._send for key in self._senders},
            authorization_mode="enforced",
            authorize_delivery=self._admit,
            incident_sink=incident_sink,
            health_sink=health_sink,
            sleep=sleep,
            dispatch_timeout_seconds=dispatch_timeout_seconds,
        )

    def queue(self, reply: FileReply) -> str:
        """Commit before provider entry. Replays retain the original receipt."""
        if type(reply) is not FileReply or reply.sender_id not in self._senders:
            raise ValueError("expected a configured file sender and a pinned reply")
        return self.outbox.commit_output(
            issuer_id=reply.issuer_id,
            logical_key=reply.logical_key,
            candidates=[EgressCandidate(reply.sender_id, reply.conversation_id, reply.thread_id)],
            parts=[{"media_ref": reply._reference(), "caption": reply.caption}],
            incident_delivery=False,
        )

    async def send(self, reply: FileReply) -> EgressStatus:
        output_id = self.queue(reply)
        await asyncio.shield(self.outbox.spawn_dispatch(output_id))
        return self.outbox.status(output_id=output_id)

    async def _admit(
        self,
        context: EgressDeliveryContext,
    ) -> EgressAuthorizationDecision | EgressAuthorizationRefusal:
        reply = FileReply._decode(
            context.sender_id, context.recipient, context.thread_id, context.part
        )
        status = self.outbox.status(output_id=context.output_id)
        if (
            status.delivery_policy != EgressDeliveryPolicy()
            or len(status.part_states) != 1
            or context.part_index != 0
            or context.issuer_id != reply.issuer_id
            or context.logical_key != reply.logical_key
        ):
            return EgressAuthorizationRefusal("file_binding_mismatch")
        try:
            access = await self._authorize(reply)
        except PermissionError:
            return EgressAuthorizationRefusal("file_delivery_denied")
        if type(access) is EgressAuthorizationRefusal:
            return access
        if type(access) is not FileAccess:
            return EgressAuthorizationDecision.DEFERRED
        return EgressAuthorizationDecision.ALLOWED

    async def _current(self, reply: FileReply) -> tuple[FileAccess, FileVersion]:
        access = await self._authorize(reply)
        if type(access) is EgressAuthorizationRefusal:
            raise PermissionError
        if type(access) is not FileAccess:
            raise RuntimeError("authorization unavailable")
        # Effective rights include all source restrictions at this instant.
        # Read alone never authorizes a delivery, even to the same thread.
        version = await access.client.stat(reply.file)
        if version.file != reply.file or not {"read", "deliver"}.issubset(version.rights):
            raise PermissionError
        return access, version

    async def open_download(
        self,
        reply: FileReply,
        *,
        authenticated_recipient: str,
    ) -> tuple[FileVersion, AsyncIterator[bytes]]:
        """The host resolves a live route and supplies its authenticated user."""
        if self._private_download is None or authenticated_recipient != reply.recipient:
            raise PermissionError
        output = self.outbox.find_output(issuer_id=reply.issuer_id, logical_key=reply.logical_key)
        if (
            output is None
            or self.outbox.status(output_id=output).delivery_state != "provider_accepted"
        ):
            raise PermissionError
        # Existing-key replay verifies the full original request digest through
        # the owner. It never schedules a dispatch.
        try:
            if self.queue(reply) != output:
                raise PermissionError
        except ValueError:
            raise PermissionError from None
        access, version = await self._current(reply)
        if access.allow_download is not True:
            raise PermissionError
        return version, access.client.download(reply.file)

    async def _prepare(
        self,
        sender: FileSender,
        reply: FileReply,
    ) -> Callable[[], Awaitable[str | None]]:
        access, version = await self._current(reply)
        if version.size_bytes > sender.max_file_bytes:
            if access.allow_download is not True or self._private_download is None:
                raise PermissionError
            url = await self._private_download(reply)
            parts = urlsplit(url)
            if (
                parts.scheme != "https"
                or not parts.hostname
                or parts.username is not None
                or parts.fragment
                or any(c.isspace() for c in url)
            ):
                raise PermissionError
            current, _ = await self._current(reply)
            if current.allow_download is not True:
                raise PermissionError
            return lambda: sender.send_download(reply, url)

        verified = False

        async def verified_stream() -> AsyncIterator[bytes]:
            nonlocal verified
            # Exhaust the SDK's size- and digest-verifying stream before any
            # publication. A partial consumer cannot complete the upload.
            async for chunk in access.client.download(reply.file):
                yield chunk
            verified = True

        stream = verified_stream()
        try:
            publish = await sender.stage(reply, version, stream)
        finally:
            await stream.aclose()
        if not verified:
            raise ValueError("incomplete upload")
        # Private staging can take minutes. Check current file, sources and
        # audience again directly before making the bytes visible.
        await self._current(reply)
        return publish

    async def _send(
        self,
        *,
        sender_id: str,
        recipient: str,
        part_index: int,
        part: Mapping[str, Any],
        thread_id: str | None = None,
    ) -> Mapping[str, str] | EgressAuthorizationRefusal:
        from meerkat_meta.files import FileServiceError

        reply = FileReply._decode(sender_id, recipient, thread_id, part)
        try:
            publish = await self._prepare(self._senders[sender_id], reply)
        except PermissionError:
            return EgressAuthorizationRefusal("file_delivery_denied")
        except FileServiceError as exc:
            if exc.status in {401, 403, 404, 410}:
                return EgressAuthorizationRefusal("file_delivery_denied")
            return {"outcome": "known_not_sent", "error": "file_service_unavailable"}
        except Exception:  # noqa: BLE001 - isolate private adapter errors before publication
            return {"outcome": "known_not_sent", "error": "file_staging_failed"}
        # Only explicit negative provider evidence allows another attempt.
        # Propagate ambiguous exceptions to the durable delivery owner.
        try:
            receipt = await publish()
        except FileNotSent:
            return {"outcome": "known_not_sent", "error": "provider_rejected"}
        if type(receipt) is not str or not receipt.strip() or len(receipt) > 1024:
            return {"outcome": "unknown"}
        return {"outcome": "sent", "provider_message_id": receipt}


class SlackFileSender:
    """Slack external uploads. Only completion shares the private staging ID.

    Borrow two prepared HTTPX clients. The first is host-authenticated for
    Slack's Web API. The second is a separate, unauthenticated upload transport.
    Neither transport may retry or retarget. The host owns both lifetimes.
    """

    def __init__(self, api: Any, upload: Any, *, max_file_bytes: int) -> None:
        from ..connectors._httpx_stream import require_prepared_httpx_client
        from .slack import SlackReplyTransport

        require_prepared_httpx_client(api)
        require_prepared_httpx_client(upload)
        if (
            api is upload
            or upload.auth is not None
            or api.base_url.scheme != "https"
            or type(max_file_bytes) is not int
            or max_file_bytes < 0
        ):
            raise ValueError("invalid Slack file transport")
        self._api, self._upload = api, upload
        self._text = SlackReplyTransport(api)
        self.max_file_bytes = max_file_bytes

    async def _call(self, method: str, fields: Mapping[str, str]) -> dict[str, Any]:
        import anyio

        from ..connectors._httpx_stream import send_with_custody
        from .slack import _REFUSALS, _decode

        url = self._api.base_url.join("api/" + method)
        request = self._api.build_request(
            "POST",
            url,
            data=fields,
            headers={"Accept-Encoding": "identity"},
        )
        request.url = url
        response = await send_with_custody(self._api, request)
        try:
            if (
                response.status_code != 200
                or response.headers.get("content-encoding", "identity") != "identity"
                or response.headers.get("content-type", "").split(";")[0].strip()
                != "application/json"
            ):
                raise ValueError("invalid Slack response")
            body = bytearray()
            chunks = response.aiter_bytes() if response.is_stream_consumed else response.aiter_raw()
            async for chunk in chunks:
                if len(body) + len(chunk) > 2_097_152:
                    raise ValueError("oversize Slack response")
                body.extend(chunk)
            payload = _decode(bytes(body))
            if (
                payload is not None
                and payload.get("ok") is False
                and payload.get("error") in _REFUSALS
                and "files" not in payload
            ):
                raise FileNotSent
            if payload is None or payload.get("ok") is not True or "error" in payload:
                raise ValueError("missing Slack confirmation")
            return payload
        finally:
            with anyio.CancelScope(shield=True):
                await response.aclose()

    async def stage(
        self,
        reply: FileReply,
        version: FileVersion,
        chunks: AsyncIterator[bytes],
    ) -> Callable[[], Awaitable[str | None]]:
        import anyio
        import httpx

        from ..connectors._httpx_stream import send_with_custody
        from .slack import _CHANNEL, _id, _timestamp

        if not _CHANNEL.fullmatch(reply.conversation_id) or not _timestamp(reply.thread_id):
            raise PermissionError
        slot = await self._call(
            "files.getUploadURLExternal",
            {
                "filename": version.filename,
                "length": str(version.size_bytes),
            },
        )
        file_id = slot.get("file_id")
        url = httpx.URL(slot["upload_url"])
        if (
            not _id(file_id)
            or url.scheme != "https"
            or url.host != "files.slack.com"
            or url.port is not None
            or url.userinfo
            or url.fragment
            or not url.path.startswith("/upload/")
        ):
            raise ValueError("invalid Slack upload slot")
        # Build a standalone request so API headers, params and cookies cannot
        # travel to the upload endpoint. Disable redirects and client auth.
        request = httpx.Request(
            "POST",
            url,
            content=chunks,
            headers={
                "Content-Type": "application/octet-stream",
                "Content-Length": str(version.size_bytes),
            },
        )
        response = await send_with_custody(self._upload, request, auth=httpx.Auth())
        try:
            if response.status_code != 200:
                raise ValueError("Slack staging failed")
        finally:
            with anyio.CancelScope(shield=True):
                await response.aclose()

        async def publish() -> str | None:
            fields = {
                "files": json.dumps([{"id": file_id, "title": version.filename}]),
                "channel_id": reply.conversation_id,
                "thread_ts": reply.thread_id,
            }
            if reply.caption:
                fields["initial_comment"] = reply.caption
            result = await self._call("files.completeUploadExternal", fields)
            files = result.get("files")
            if (
                isinstance(files, list)
                and len(files) == 1
                and isinstance(files[0], dict)
                and files[0].get("id") == file_id
            ):
                return file_id
            return None

        return publish

    async def send_download(self, reply: FileReply, url: str) -> str | None:
        text = (reply.caption + "\n" if reply.caption else "") + url
        if reply.thread_id is None:
            raise ValueError("missing Slack thread")
        receipt = await self._text.send_text(reply.conversation_id, text, thread_ts=reply.thread_id)
        if receipt.outcome == "known_not_sent":
            raise FileNotSent
        return receipt.provider_message_id if receipt.outcome == "sent" else None
