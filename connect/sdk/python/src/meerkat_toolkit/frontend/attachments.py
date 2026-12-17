"""Per-attachment admission owned by the Connect channel inbox.

Adapters report provider facts. The host supplies policy and committed revision
receipts. Intake, dispatch and the reply are separate durable operations. No
file bytes, temporary paths or download credentials belong in this contract.
"""

from __future__ import annotations

import hashlib
import json
import sqlite3
import time
from collections.abc import Callable, Mapping
from dataclasses import asdict, dataclass, field, replace
from enum import StrEnum
from types import MappingProxyType
from typing import TYPE_CHECKING
from urllib.parse import urlsplit
from uuid import NAMESPACE_URL, uuid5

if TYPE_CHECKING:
    from .egress import EgressStatus, ProactiveEgress
    from .inbox import InboxSourceProvenance, SQLiteChannelInbox


def _encode(value: object) -> str:
    return json.dumps(
        value, sort_keys=True, separators=(",", ":"), ensure_ascii=False, allow_nan=False
    )


def _identifier(value: str) -> None:
    if (
        not isinstance(value, str)
        or not value.strip()
        or not value.isprintable()
        or len(value.encode()) > 1024
    ):
        raise ValueError("invalid attachment identity")


def _size(value: int) -> None:
    if type(value) is not int or not 0 <= value < 2**53:
        raise ValueError("invalid attachment size")


@dataclass(frozen=True)
class AttachmentPart:
    part_id: str
    media_type: str | None = None
    size_bytes: int | None = None
    fetch_supported: bool = True
    source_fingerprint: str | None = None
    # Provider lookup alone never confers download authority. Only retain
    # non-credential IDs for an outstanding fetch, never provider URLs.
    fetch_id: str | None = field(default=None, repr=False)
    filename: str | None = None

    def __post_init__(self) -> None:
        _identifier(self.part_id)
        if self.source_fingerprint is not None:
            _identifier(self.source_fingerprint)
        if self.fetch_id is not None and (
            not self.source_fingerprint
            or not self.fetch_supported
            or not isinstance(self.fetch_id, str)
            or not self.fetch_id.strip()
            or len(self.fetch_id.encode()) > 4096
            or not self.fetch_id.isprintable()
        ):
            raise ValueError("invalid attachment fetch reference")
        if self.filename is not None:
            _identifier(self.filename)
        if type(self.fetch_supported) is not bool:
            raise ValueError("expected provider retrieval capability")
        if self.media_type is not None:
            _identifier(self.media_type)
        if self.size_bytes is not None:
            _size(self.size_bytes)


@dataclass(frozen=True)
class AttachmentSource:
    provider: str
    event_id: str
    sender_id: str
    conversation: str
    thread_id: str | None
    caption: str
    parts: tuple[AttachmentPart, ...]
    group_id: str | None = None

    def __post_init__(self) -> None:
        for value in (self.provider, self.event_id, self.sender_id, self.conversation):
            _identifier(value)
        for value in (self.thread_id, self.group_id):
            if value is not None:
                _identifier(value)
        if not isinstance(self.caption, str) or len(self.caption.encode()) > 1_048_576:
            raise ValueError("invalid attachment caption")
        if (
            not isinstance(self.parts, tuple)
            or not self.parts
            or not all(isinstance(p, AttachmentPart) for p in self.parts)
            or len({p.part_id for p in self.parts}) != len(self.parts)
        ):
            raise ValueError("expected distinct attachment parts")

    def without_fetch_ids(self) -> AttachmentSource:
        return replace(self, parts=tuple(replace(p, fetch_id=None) for p in self.parts))

    @property
    def partition(self) -> str:
        """The same partition fields the native channel owner witnesses."""
        return _encode(
            {
                "group_id": self.group_id,
                "recipient_or_chat_id": self.conversation,
                "thread_id": self.thread_id,
            }
        )


@dataclass(frozen=True)
class PartPolicy:
    """Host decisions for this part. An offer is an existing, bound upload session."""

    transport_limit: int | None = None
    upload_url: str | None = None
    allowed: bool = True
    quota: bool = True
    smaller_allowed: bool = False
    text_allowed: bool = False

    def __post_init__(self) -> None:
        if self.transport_limit is not None:
            _size(self.transport_limit)
        if any(
            type(v) is not bool
            for v in (self.allowed, self.quota, self.smaller_allowed, self.text_allowed)
        ):
            raise ValueError("invalid attachment policy")
        if self.upload_url is not None:
            _validate_offer(self.upload_url)


def _validate_offer(value: str) -> None:
    _identifier(value)
    url = urlsplit(value)
    if (
        url.scheme not in {"https", "http"}
        or not url.hostname
        or url.username is not None
        or any(c.isspace() for c in value)
    ):
        raise ValueError("invalid host upload offer")


class Disposition(StrEnum):
    ACCEPTED = "accepted"
    PENDING = "pending"
    REJECTED = "rejected"
    FAILED = "failed"


class Observation(StrEnum):
    FETCH = "fetch"
    RETRY = "retry"
    UPLOAD = "upload"
    COMMITTED = "committed"
    TRANSPORT_LIMIT = "transport_limit"
    UNSUPPORTED = "unsupported"
    POLICY = "policy"
    QUOTA = "quota"
    DOWNLOAD_FAILED = "download_failed"
    STORAGE_FAILED = "storage_failed"
    CANCELLED = "cancelled"
    EXPIRED = "expired"


# Generate the complete legal transition relation once. No transition leaves
# a terminal observation. The operation fingerprint fences stale completions.
def _transitions():
    initial = (None,)
    fetching = (Observation.FETCH, Observation.RETRY)
    active = (*fetching, Observation.UPLOAD)
    rules = (
        (initial, (Observation.FETCH,), Disposition.PENDING),
        (fetching, (Observation.RETRY,), Disposition.PENDING),
        ((*initial, *fetching), (Observation.UPLOAD,), Disposition.PENDING),
        (
            (*initial, *fetching),
            (Observation.TRANSPORT_LIMIT, Observation.UNSUPPORTED),
            Disposition.REJECTED,
        ),
        ((*initial, *active), (Observation.POLICY, Observation.QUOTA), Disposition.REJECTED),
        (active, (Observation.CANCELLED, Observation.EXPIRED), Disposition.REJECTED),
        (fetching, (Observation.DOWNLOAD_FAILED,), Disposition.FAILED),
        (active, (Observation.STORAGE_FAILED,), Disposition.FAILED),
        (active, (Observation.COMMITTED,), Disposition.ACCEPTED),
    )
    table = {}
    for origins, events, target in rules:
        for origin in origins:
            for event in events:
                if (origin, event) in table:
                    raise RuntimeError("ambiguous attachment transition")
                table[origin, event] = target
    if {event for _, event in table} != set(Observation):
        raise RuntimeError("incomplete attachment transition table")
    return MappingProxyType(table)


_TRANSITIONS = _transitions()
_TARGETS = frozenset((event, target) for (_, event), target in _TRANSITIONS.items())


@dataclass(frozen=True)
class PartOutcome:
    part_id: str
    operation_id: str
    attempt: int
    disposition: Disposition
    reason: Observation
    limit_bytes: int | None = None
    file: dict | None = None

    def __post_init__(self) -> None:
        _size(self.attempt)
        if not self.attempt or (self.reason, self.disposition) not in _TARGETS:
            raise ValueError("inconsistent attachment disposition")
        if self.disposition == Disposition.ACCEPTED:
            if not isinstance(self.file, dict) or set(self.file) != {
                "realm",
                "artifact_id",
                "revision",
            }:
                raise ValueError("committed file revision required")
            _identifier(self.file["realm"])
            _identifier(self.file["artifact_id"])
            _size(self.file["revision"])
            if not self.file["revision"]:
                raise ValueError("invalid file revision")
        elif self.file is not None:
            raise ValueError("unexpected file evidence")
        if self.limit_bytes is not None:
            _size(self.limit_bytes)
            if self.reason not in (
                Observation.TRANSPORT_LIMIT,
                Observation.UPLOAD,
                Observation.QUOTA,
            ):
                raise ValueError("unexpected limit")

    def _advance(
        self,
        event: Observation,
        *,
        file: dict | None,
        limit_bytes: int | None,
    ) -> PartOutcome:
        disposition = _TRANSITIONS.get((self.reason, event))
        if disposition is None:
            raise ValueError("illegal attachment transition")
        return replace(
            self,
            reason=event,
            disposition=disposition,
            file=file,
            limit_bytes=limit_bytes,
            attempt=self.attempt + int(disposition == Disposition.PENDING),
        )


@dataclass(frozen=True)
class AttachmentReceipt:
    key: str
    provenance: InboxSourceProvenance
    source: AttachmentSource
    parts: tuple[PartOutcome, ...]
    require_all: bool
    reply_sender: str | None
    notice: str | None = None
    output_id: str | None = None
    handoff_started: bool = False

    @property
    def dispatch_id(self) -> str | None:
        """Stable inbox source id for the logical dispatch, not proof of a turn."""
        accepted = sum(p.disposition == Disposition.ACCEPTED for p in self.parts)
        if any(p.disposition == Disposition.PENDING for p in self.parts):
            return None
        if not accepted or (self.require_all and accepted != len(self.parts)):
            return None
        return self.key

    @property
    def notice_refused(self) -> bool:
        return bool(self.notice and self.reply_sender is None)


_EXPLANATION = {
    Observation.POLICY: "not accepted by this conversation’s file policy",
    Observation.QUOTA: "not accepted because the storage quota was reached",
    Observation.TRANSPORT_LIMIT: "not received because it exceeds the channel download limit",
    Observation.UNSUPPORTED: "this channel cannot retrieve this attachment",
    Observation.UPLOAD: "waiting for private upload because the channel cannot retrieve this attachment",
    Observation.DOWNLOAD_FAILED: "could not be downloaded",
    Observation.STORAGE_FAILED: "could not be stored",
    Observation.CANCELLED: "upload cancelled",
    Observation.EXPIRED: "upload expired",
    Observation.COMMITTED: "received",
}


def _notice(receipt: AttachmentReceipt, policies: dict[str, PartPolicy]) -> str | None:
    # Freeze a single explanation once every part has an outcome, including
    # parts awaiting a human upload. A fetch retry is still an open question.
    if any(p.reason in (Observation.FETCH, Observation.RETRY) for p in receipt.parts):
        return None
    if all(p.disposition == Disposition.ACCEPTED for p in receipt.parts):
        return None
    lines = []
    for index, part in enumerate(receipt.parts, start=1):
        policy = policies[part.part_id]
        text = f"Attachment {index} — {_EXPLANATION[part.reason]}"
        if part.limit_bytes is not None:
            text += f" (limit {part.limit_bytes:,} bytes)"
        if part.reason == Observation.UPLOAD:
            text += f". Use the private upload at {policy.upload_url}"
        elif part.reason == Observation.TRANSPORT_LIMIT and policy.smaller_allowed:
            text += ". You can send a smaller file"
        elif part.disposition != Disposition.ACCEPTED and policy.text_allowed:
            text += ". You can send a text summary"
        lines.append(text)
    if receipt.require_all and receipt.dispatch_id is None:
        lines.append("This request needs every attachment. It has not reached the agent.")
    return "\n".join(lines)


class AttachmentIngress:
    """An inbox operation family, sharing its transaction and native request fence."""

    def __init__(self, inbox: SQLiteChannelInbox):
        self._inbox = inbox

    @staticmethod
    def key(source: AttachmentSource, provenance: InboxSourceProvenance) -> str:
        if provenance.sender_id != source.sender_id or provenance.partition != source.partition:
            raise ValueError("attachment source differs from the admitted conversation")
        scope = [
            provenance.channel_id,
            provenance.provider_account,
            source.provider,
            source.event_id,
        ]
        return "attachment-v1:" + hashlib.sha256(_encode(scope).encode()).hexdigest()

    @staticmethod
    def operation_id(key: str, part_id: str) -> str:
        return str(uuid5(NAMESPACE_URL, _encode([key, part_id])))

    @staticmethod
    def _read(db: sqlite3.Connection, key: str) -> tuple[AttachmentReceipt, dict[str, PartPolicy]]:
        from .inbox import InboxSourceProvenance

        row = db.execute(
            "SELECT source, provenance, policies, parts, require_all, reply_sender, notice, output_id, handoff_started "
            "FROM channel_attachments WHERE event_key = ?",
            (key,),
        ).fetchone()
        if row is None:
            raise KeyError(key)
        source = json.loads(row[0])
        source["parts"] = tuple(AttachmentPart(**p) for p in source["parts"])
        outcomes = []
        for p in json.loads(row[3]):
            p["disposition"] = Disposition(p["disposition"])
            p["reason"] = Observation(p["reason"])
            outcomes.append(PartOutcome(**p))
        receipt = AttachmentReceipt(
            key,
            InboxSourceProvenance.decode(row[1]),
            AttachmentSource(**source),
            tuple(outcomes),
            bool(row[4]),
            row[5],
            row[6],
            row[7],
            bool(row[8]),
        )
        policies = {i: PartPolicy(**value) for i, value in json.loads(row[2]).items()}
        if (
            AttachmentIngress.key(receipt.source, receipt.provenance) != key
            or [p.part_id for p in receipt.parts] != [p.part_id for p in receipt.source.parts]
            or policies.keys() != {p.part_id for p in receipt.parts}
            or any(
                p.operation_id != AttachmentIngress.operation_id(key, p.part_id)
                for p in receipt.parts
            )
        ):
            raise ValueError("inconsistent attachment source set")
        return receipt, policies

    def get(self, key: str) -> AttachmentReceipt:
        with self._inbox._connect() as db:
            return self._read(db, key)[0]

    def transport_limit(self, key: str, part_id: str) -> int | None:
        """The original transport bound still applies to later downloads."""
        with self._inbox._connect() as db:
            return self._read(db, key)[1][part_id].transport_limit

    def outstanding(self) -> tuple[AttachmentReceipt, ...]:
        """Resume open fetch/upload intents and notice handoffs after restart."""
        with self._inbox._connect() as db:
            keys = db.execute(
                "SELECT event_key FROM channel_attachments WHERE finalized = 0 OR "
                "(notice IS NOT NULL AND reply_sender IS NOT NULL AND output_id IS NULL)"
            ).fetchall()
            return tuple(self._read(db, key)[0] for (key,) in keys)

    def admit(
        self,
        source: AttachmentSource,
        provenance: InboxSourceProvenance,
        *,
        policies: Mapping[str, PartPolicy],
        reply_sender: str | None,
        keep_caption: bool = False,
        require_all: bool = False,
    ) -> AttachmentReceipt:
        """Commit before acknowledging the event or advancing the source cursor.

        The host admits the sender and selects an authorized sender for replies
        (None if no reply is permitted). A duplicate cannot replace those facts.
        """
        key = self.key(source, provenance)
        if reply_sender is not None:
            _identifier(reply_sender)
        if type(keep_caption) is not bool or type(require_all) is not bool:
            raise ValueError("expected explicit message policy")
        if not keep_caption:
            source = replace(source, caption="")
        policies = dict(policies)
        if set(policies) != {p.part_id for p in source.parts} or any(
            type(p) is not PartPolicy for p in policies.values()
        ):
            raise ValueError("expected one host policy per attachment")
        with self._inbox._connect() as db:
            db.execute("BEGIN IMMEDIATE")
            if db.execute("SELECT 1 FROM channel_attachments WHERE event_key=?", (key,)).fetchone():
                current = self._read(db, key)[0]
                if (
                    current.source.without_fetch_ids() != source.without_fetch_ids()
                    or current.provenance != provenance
                    or current.require_all != require_all
                    or current.reply_sender != reply_sender
                ):
                    raise ValueError("conflicting attachment replay")
                return current

            outcomes = []
            for part in source.parts:
                policy = policies[part.part_id]
                limit = None
                if not policy.allowed:
                    event = Observation.POLICY
                elif not policy.quota:
                    event = Observation.QUOTA
                elif (
                    policy.transport_limit is not None
                    and part.size_bytes is not None
                    and part.size_bytes > policy.transport_limit
                ):
                    limit = policy.transport_limit
                    event = (
                        Observation.UPLOAD
                        if policy.upload_url and reply_sender
                        else Observation.TRANSPORT_LIMIT
                    )
                elif not part.fetch_supported:
                    event = (
                        Observation.UPLOAD
                        if policy.upload_url and reply_sender
                        else Observation.UNSUPPORTED
                    )
                else:
                    event = Observation.FETCH
                outcomes.append(
                    PartOutcome(
                        part.part_id,
                        self.operation_id(key, part.part_id),
                        1,
                        _TRANSITIONS[None, event],
                        event,
                        limit,
                    )
                )
            receipt = AttachmentReceipt(
                key, provenance, source, tuple(outcomes), require_all, reply_sender
            )
            db.execute(
                "INSERT INTO channel_attachments(event_key,source,provenance,require_all,reply_sender)"
                " VALUES (?,?,?,?,?)",
                (key, _encode(asdict(source)), provenance.encode(), require_all, reply_sender),
            )
            return self._publish(db, receipt, policies)

    def _publish(
        self, db: sqlite3.Connection, receipt: AttachmentReceipt, policies: dict[str, PartPolicy]
    ) -> AttachmentReceipt:
        retained = tuple(
            part
            if outcome.reason in (Observation.FETCH, Observation.RETRY)
            else replace(part, fetch_id=None)
            for part, outcome in zip(receipt.source.parts, receipt.parts, strict=True)
        )
        receipt = replace(
            receipt,
            source=replace(receipt.source, parts=retained),
            notice=receipt.notice if receipt.handoff_started else _notice(receipt, policies),
        )
        finalized = not any(p.disposition == Disposition.PENDING for p in receipt.parts)
        db.execute(
            "UPDATE channel_attachments SET source=?, parts=?, policies=?, notice=?, finalized=? "
            "WHERE event_key=?",
            (
                _encode(asdict(receipt.source)),
                _encode([asdict(p) for p in receipt.parts]),
                _encode({k: asdict(v) for k, v in policies.items()}),
                receipt.notice,
                finalized,
                receipt.key,
            ),
        )
        if finalized:
            # Expose only committed file references to ordinary dispatch. A
            # failed independent part does not take a successfully stored sibling
            # with it. The original attested partition survives group freezing.
            source = receipt.source
            channel = receipt.provenance.channel_id
            envelope = {
                **json.loads(source.partition),
                "provider": source.provider,
                "provider_event_id": source.event_id,
                "sender_id": source.sender_id,
                "text": source.caption,
                "attachments": [asdict(p) for p in receipt.parts],
                "require_all": receipt.require_all,
            }
            accepted = receipt.dispatch_id is not None
            failed = any(p.disposition == Disposition.FAILED for p in receipt.parts)
            db.execute(
                "INSERT INTO channel_inbox(channel_id,source_event_id,state,envelope,dispatch_key,"
                "reject_reason,received_at_ms,dispatch_continuity_version,source_provenance) "
                "VALUES(?,?,?,?,?,?,?,1,?)",
                (
                    channel,
                    receipt.key,
                    "accepted" if accepted else "failed" if failed else "rejected_known",
                    _encode(envelope),
                    self._inbox._dispatch_key(channel, receipt.key) if accepted else None,
                    None if accepted else "attachments_unavailable",
                    time.time_ns() // 1_000_000,
                    receipt.provenance.encode(),
                ),
            )
        return receipt

    def settle(
        self,
        key: str,
        part: PartOutcome,
        observation: Observation,
        *,
        file: dict | None = None,
        limit_bytes: int | None = None,
        upload_url: str | None = None,
        guard: Callable[[sqlite3.Connection], None] | None = None,
    ) -> AttachmentReceipt:
        """Apply host feedback to exactly the initiating part and attempt.

        COMMITTED consumes the files owner's authorized revision receipt. An
        optional guard validates the upload binding at commit under this inbox
        transaction. It may raise to reject, and must never commit or do I/O.
        """
        if type(observation) is not Observation:
            raise ValueError("invalid attachment observation")
        if upload_url is not None:
            _validate_offer(upload_url)
            if observation != Observation.UPLOAD:
                raise ValueError("unexpected upload offer")
        with self._inbox._connect() as db:
            db.execute("BEGIN IMMEDIATE")
            receipt, policies = self._read(db, key)
            current = next((p for p in receipt.parts if p.part_id == part.part_id), None)
            if (
                not current
                or current.operation_id != part.operation_id
                or self.operation_id(key, part.part_id) != part.operation_id
            ):
                raise ValueError("attachment operation mismatch")
            policy = policies[part.part_id]
            if observation == Observation.UPLOAD:
                if not receipt.reply_sender or not (upload_url or policy.upload_url):
                    raise ValueError("no authorized upload fallback")
                if upload_url:
                    policies[part.part_id] = replace(policy, upload_url=upload_url)
            updated = part._advance(
                observation,
                file=file,
                limit_bytes=limit_bytes,
            )
            if current != part:
                if current == updated and policy == policies[part.part_id]:
                    return receipt
                raise ValueError("stale or conflicting attachment feedback")
            if guard is not None:
                guard(db)
            parts = tuple(updated if p == current else p for p in receipt.parts)
            return self._publish(db, replace(receipt, parts=parts), policies)

    async def deliver_notice(self, key: str, egress: ProactiveEgress) -> EgressStatus | None:
        """Hand the frozen notice to durable egress once and return its own receipt.

        A crash before recording the output id rejoins the identical logical
        output. After handoff, egress alone recovers any pending delivery. A
        refused route is observable via receipt.notice_refused, without a send.
        """
        from .egress import EgressCandidate, EgressDeliveryPolicy

        with self._inbox._connect() as db:
            db.execute("BEGIN IMMEDIATE")
            receipt = self._read(db, key)[0]
            if receipt.notice is None or receipt.reply_sender is None:
                return None
            if not egress.authorization_enforced:
                raise ValueError("attachment notices require current host authorization")
            # Until handoff starts, expiry or completion replaces an unsent
            # offer. Once egress might have observed the notice it is immutable.
            db.execute("UPDATE channel_attachments SET handoff_started=1 WHERE event_key=?", (key,))
        if receipt.output_id is not None:
            return egress.status(output_id=receipt.output_id)
        output_id = egress.commit_output(
            issuer_id=receipt.provenance.service_subject,
            logical_key=key,
            candidates=(
                EgressCandidate(
                    receipt.reply_sender, receipt.source.conversation, receipt.source.thread_id
                ),
            ),
            parts=({"text": receipt.notice},),
            incident_delivery=False,
            delivery_policy=EgressDeliveryPolicy(),
        )
        with self._inbox._connect() as db:
            db.execute("BEGIN IMMEDIATE")
            prior = self._read(db, key)[0].output_id
            if prior is not None and prior != output_id:
                raise ValueError("conflicting notice handoff")
            db.execute(
                "UPDATE channel_attachments SET output_id=? WHERE event_key=?", (output_id, key)
            )
        if prior is None:
            import asyncio

            await asyncio.shield(egress.spawn_dispatch(output_id))
        return egress.status(output_id=output_id)
