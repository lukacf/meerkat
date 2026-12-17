"""Recoverable handoff from a verified Connect event to a Files-capable member.

The inbox freezes one intent before external effects. The Files and Console
owners reconcile their own effects by operation ID. The host checks current
account, audience, policy and any release scope on each call. Nothing here
creates a work order or delegates a right implicitly.
"""

from __future__ import annotations

from collections.abc import Callable, Sequence
from dataclasses import asdict, dataclass, replace
from typing import Any
from uuid import UUID, uuid4

from meerkat_meta.files import (
    FILE_RIGHTS,
    ConsoleInteractionAccepted,
    FileClient,
    FileGrant,
    FilePrincipal,
    FileRevision,
    FileRight,
)

from .attachments import AttachmentReceipt, Disposition, _identifier, _size
from .file_egress import FileReply
from .file_ingress import FileIngress, IngressTarget
from .inbox import InboxRow


@dataclass(frozen=True)
class HandoffRequest:
    member: str
    expected_member: FilePrincipal
    rights: tuple[FileRight, ...]
    expires_at_ms: int | None
    policy_id: str
    file: FileRevision
    reply_file: FileRevision | None = None
    order_id: str | None = None

    def __post_init__(self) -> None:
        _identifier(self.member)
        _identifier(self.policy_id)
        if FilePrincipal.from_dict(self.expected_member.to_dict()) != self.expected_member:
            raise ValueError("qualified member required")
        if self.rights:
            if (
                "read" not in self.rights
                or len(self.rights) != len(set(self.rights))
                or any(right not in FILE_RIGHTS for right in self.rights)
            ):
                raise ValueError("invalid handoff rights")
            if self.expires_at_ms is None:
                raise ValueError("a new grant needs an absolute expiry")
            _size(self.expires_at_ms)
        elif self.expires_at_ms is not None:
            raise ValueError("an existing right cannot be extended by dispatch")
        if self.order_id is not None:
            _identifier(self.order_id)


@dataclass(frozen=True)
class FileDispatch:
    message: ConsoleInteractionAccepted
    grants: tuple[FileGrant, ...]

    @property
    def grant(self) -> FileGrant | None:
        if len(self.grants) > 1:
            raise ValueError("multiple grants, use grants")
        return self.grants[0] if self.grants else None


@dataclass(frozen=True)
class _Source:
    receipt: AttachmentReceipt
    row: InboxRow
    targets: tuple[IngressTarget, ...]
    files: tuple[FileRevision, ...]


@dataclass(frozen=True)
class _Plan:
    requests: tuple[HandoffRequest, ...]
    send_id: str
    share_ids: tuple[str, ...]


def _intent(source: _Source, request: HandoffRequest) -> dict[str, Any]:
    return {
        "kind": "file_handoff_v1",
        "member": request.member,
        "expected_member": request.expected_member.to_dict(),
        "rights": list(request.rights),
        "expires_at_ms": request.expires_at_ms,
        "policy_id": request.policy_id,
        "account_id": source.targets[0].account_id,
        "reply_sender": source.receipt.reply_sender,
        "parts": [target.part_id for target in source.targets],
        "files": [file.to_dict() for file in source.files],
    }


class FileHandoff:
    """Pass the current sender's Files client only after authorizing the entire request.

    The callback must check the admitted account and account-to-channel mapping,
    destination, rights, policy and, for replies, private audience and work result.
    Raise PermissionError on denial. An old payload never establishes authority.
    """

    def __init__(
        self,
        ingress: FileIngress,
        *,
        authorize: Callable[[IngressTarget, HandoffRequest], FileClient],
    ):
        self.ingress = ingress
        self._inbox = ingress.inbox
        self._authorize = authorize

    def _source(self, target: IngressTarget) -> _Source:
        receipt = self.ingress.attachments.get(target.key)
        if receipt.dispatch_id != target.key or receipt.provenance != target.provenance:
            raise PermissionError("no dispatchable attachment")
        accepted = tuple(p for p in receipt.parts if p.disposition == Disposition.ACCEPTED)
        targets = tuple(self.ingress.target_for_part(part) for part in accepted)
        if (
            not targets
            or targets[0] != target
            or any(t != replace(target, part_id=t.part_id) for t in targets)
        ):
            raise PermissionError("attachment destinations differ")
        files = tuple(FileRevision.from_dict(part.file) for part in accepted)
        if len(files) != len(set(files)):
            raise ValueError("duplicate file revision")
        row = self._inbox.event(target.provenance.channel_id, target.key)
        if (
            row is None
            or row.state not in ("accepted", "dispatched")
            or row.source_provenance != target.provenance
            or row.envelope.get("attachments") != [asdict(p) for p in receipt.parts]
            or row.envelope.get("text") != receipt.source.caption
            or row.envelope.get("sender_id") != target.provenance.sender_id
        ):
            raise PermissionError("file envelope unavailable")
        return _Source(receipt, row, targets, files)

    def _client(self, target: IngressTarget, request: HandoffRequest) -> FileClient:
        if request.member != target.agent_id:
            raise PermissionError("handoff destination changed")
        client = self._authorize(target, request)
        if not client:
            raise PermissionError("handoff denied")
        return client

    def _read(self, source: _Source) -> _Plan:
        row = source.row
        group = self._inbox.dispatch_group(
            channel_id=row.channel_id, source_event_id=row.source_event_id
        )
        if (
            group is None
            or group.payload is None
            or group.identity != source.targets[0].agent_id
            or len(group.rows) != 1
            or group.head_source_event_id != row.source_event_id
            or group.source_provenance != row.source_provenance
        ):
            raise ValueError("missing frozen file handoff")
        payload = group.payload
        intent = payload.get("intent")
        if not isinstance(intent, dict) or intent.get("kind") != "file_handoff_v1":
            raise ValueError("unexpected dispatch payload")
        requests = tuple(
            HandoffRequest(
                intent["member"],
                FilePrincipal.from_dict(intent["expected_member"]),
                tuple(intent["rights"]),
                intent["expires_at_ms"],
                intent["policy_id"],
                file,
            )
            for file in source.files
        )
        if intent != _intent(source, requests[0]):
            raise ValueError("file source changed")
        send_id, share_ids = payload["send_id"], tuple(payload["share_ids"])
        ids = (*share_ids, send_id)
        if (
            len(share_ids) != (len(requests) if requests[0].rights else 0)
            or len(set(ids)) != len(ids)
            or any(UUID(key).version != 4 or str(UUID(key)) != key for key in ids)
        ):
            raise ValueError("invalid operation binding")
        return _Plan(requests, send_id, share_ids)

    async def dispatch(
        self,
        target: IngressTarget,
        *,
        member: str,
        expected_member: FilePrincipal,
        policy_id: str,
        rights: Sequence[FileRight] = (),
        expires_at_ms: int | None = None,
        additional_targets: Sequence[IngressTarget] = (),
    ) -> FileDispatch:
        """Dispatch one event. Name every accepted part in source order.

        Empty rights require existing access. An explicit grant uses the exact
        rights and absolute expiry chosen by the host for each named part.
        """
        source = self._source(target)
        if source.targets != (target, *additional_targets):
            raise ValueError("explicitly name every accepted attachment")
        request = HandoffRequest(
            member, expected_member, tuple(rights), expires_at_ms, policy_id, source.files[0]
        )
        for dest, file in zip(source.targets, source.files, strict=True):
            self._client(dest, replace(request, file=file))
        intent = _intent(source, request)
        group = self._inbox.freeze_dispatch_group(
            channel_id=source.row.channel_id, rows=[source.row], identity=member
        )
        if group.payload is None:
            try:
                self._inbox.freeze_dispatch_payload(
                    channel_id=source.row.channel_id,
                    source_event_id=target.key,
                    identity=member,
                    payload={
                        "intent": intent,
                        "send_id": str(uuid4()),
                        "share_ids": [str(uuid4()) for _ in source.files] if request.rights else [],
                    },
                )
            except ValueError:
                # A concurrent writer may have frozen its keys first. Only an
                # exact matching plan can be adopted below.
                winner = self._inbox.dispatch_group(
                    channel_id=source.row.channel_id, source_event_id=target.key
                )
                if winner is None or winner.payload is None:
                    raise
        plan = self._read(source)
        if _intent(source, plan.requests[0]) != intent:
            raise ValueError("conflicting file handoff replay")
        return await self._deliver(source, plan)

    async def recover(self, target: IngressTarget) -> FileDispatch:
        """Reconcile the original grant and message, including a lost response."""
        source = self._source(target)
        return await self._deliver(source, self._read(source))

    def _authorized(
        self,
        source: _Source,
        plan: _Plan,
        *,
        reply_file: FileRevision | None = None,
        order_id: str | None = None,
    ) -> FileClient:
        clients = [
            self._client(dest, replace(request, reply_file=reply_file, order_id=order_id))
            for dest, request in zip(source.targets, plan.requests, strict=True)
        ]
        return clients[0]

    async def _deliver(self, source: _Source, plan: _Plan) -> FileDispatch:
        first = plan.requests[0]
        client = self._authorized(source, plan)
        if await client.member(first.member) != first.expected_member:
            raise PermissionError("handoff member changed")
        grants = []
        for index, operation_id in enumerate(plan.share_ids):
            target, request = source.targets[index], plan.requests[index]
            if request.expires_at_ms is None:
                raise ValueError("missing grant expiry")
            client = self._client(target, request)
            grant = await client.share(
                request.file,
                first.expected_member,
                rights=first.rights,
                expires_at_ms=request.expires_at_ms,
                operation_id=operation_id,
            )
            if set(grant.rights) != set(first.rights) or grant.grantee != first.expected_member:
                raise PermissionError("grant did not match authorized request")
            grants.append(grant)
        message = await self._authorized(source, plan).send(
            first.member,
            source.receipt.source.caption,
            source.files,
            plan.send_id,
            expected_member=first.expected_member,
        )
        if message.identity != first.member:
            raise ValueError("unexpected dispatch receipt")
        self._inbox.mark_dispatch_group_dispatched(
            channel_id=source.row.channel_id, source_event_id=source.row.source_event_id
        )
        return FileDispatch(message, tuple(grants))

    async def reply(
        self,
        target: IngressTarget,
        *,
        file: FileRevision,
        order_id: str | None = None,
        caption: str | None = None,
    ) -> FileReply:
        """Prepare one original-thread reply for FileEgress to authorize and deliver."""
        source = self._source(target)
        plan = self._read(source)
        original = source.receipt.source
        sender = source.receipt.reply_sender
        if source.row.state != "dispatched" or sender is None or original.group_id is not None:
            raise PermissionError("no private reply route")
        client = self._authorized(source, plan, reply_file=file, order_id=order_id)
        first = plan.requests[0]
        if await client.member(first.member) != first.expected_member:
            raise PermissionError("handoff member changed")
        version = await client.stat(file)
        if version.file != file or not {"read", "deliver"}.issubset(version.rights):
            raise PermissionError("file reply needs current read and delivery rights")
        if file not in source.files:
            if order_id is None:
                # A direct result has exactly one source and must have been
                # registered by the same qualified recipient of this event.
                related = (
                    version.work_order_id is None
                    and version.owner == first.expected_member
                    and len(source.files) == 1
                    and version.sources == source.files
                )
            else:
                related = (
                    version.work_order_id == order_id
                    and bool(version.sources)
                    and set(version.sources).issubset(source.files)
                )
            if not related:
                raise PermissionError("reply is unrelated to the dispatched files")
        return FileReply(
            issuer_id=target.account_id,
            logical_key="file-answer:" + plan.send_id,
            sender_id=sender,
            recipient=original.sender_id,
            conversation_id=original.conversation,
            thread_id=original.thread_id,
            file=file,
            caption=caption,
        )
