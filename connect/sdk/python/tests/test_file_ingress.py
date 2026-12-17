"""Real SQLite intake and Python SDK, with a bounded in-process Files transport."""

from __future__ import annotations

import hashlib
import json
from dataclasses import replace
from uuid import UUID

import pytest
from meerkat_meta.files import (
    FileClient,
    FileIntegrityError,
    FileServiceError,
    FileUploadInterrupted,
)

from meerkat_toolkit.frontend.attachments import (
    AttachmentPart,
    AttachmentSource,
    Disposition,
    Observation,
    PartPolicy,
)
from meerkat_toolkit.frontend.file_ingress import (
    FileIngress,
    FileStream,
    IngressTarget,
    ProviderMode,
    ProviderRead,
    ProviderSource,
    SourceChanged,
    UploadExpired,
)
from meerkat_toolkit.frontend.inbox import InboxSourceProvenance, SQLiteChannelInbox

MIB = 1024 * 1024
REVISION = {"realm": "test", "artifact_id": "statement", "revision": 1}
CSV = b"item,quantity\nfigs,20\n"


class Files(FileClient):
    """Single upload fixture. Only hashes and sizes survive an SDK frame."""

    def __init__(self):
        self.intent = None
        self.version = None
        self.hasher = hashlib.sha256()
        self.staged = {"upload_id": "stage", "attempt": 1, "offset": 0}
        self.cancelled = False
        self.lost_reply = False
        self.frames = 0
        self.after_finalize = lambda: None

    async def _post(self, route, body):
        if route == "limits":
            return {
                "max_chunk_bytes": MIB // 4,
                "max_file_bytes": 128 * MIB,
                "max_owner_bytes": 256 * MIB,
                "max_total_bytes": 512 * MIB,
            }
        if route == "begin":
            assert UUID(body["operation_id"]).version == 4
            if self.intent is None:
                self.intent = body
            assert self.intent == body
            return self.staged
        if route == "status":
            assert body == {"upload_id": "stage"}
            if self.cancelled:
                return {"status": "cancelled"}
            if self.version is not None:
                return {"status": "committed", "version": self.version}
            return {"status": "uploading", "upload": self.staged}
        if route.startswith("chunks/"):
            assert not self.cancelled and self.version is None
            assert route == f"chunks/stage/{self.staged['attempt']}/{self.staged['offset']}"
            assert isinstance(body, bytes) and 0 < len(body) <= MIB // 4
            self.staged["offset"] += len(body)
            self.hasher.update(body)
            self.frames += 1
            return self.staged
        assert body["upload_id"] == "stage" and body["attempt"] == self.staged["attempt"]
        if route == "cancel":
            self.cancelled = True
            return {"cancelled": True}
        if route == "restart":
            self.hasher = hashlib.sha256()
            self.staged.update(offset=0, attempt=1 + self.staged["attempt"])
            return self.staged
        assert route == "finalize" and self.version is None
        assert self.staged["offset"] == body["size_bytes"] == self.intent["size_bytes"]
        assert body["sha256"] == self.hasher.hexdigest()
        self.version = {
            "file": REVISION,
            **self.intent,
            "sha256": body["sha256"],
            "detected_media_type": None,
            "created_at_ms": 10,
            "expires_at_ms": None,
            "access_expires_at_ms": None,
            "derived": [],
            "origin": "upload",
            "sources": [],
            "rights": ["read"],
            "can_delete": False,
            "can_manage_grants": False,
            "can_create_version": False,
            "owner": {
                "kind": "personal_agent",
                "id": "principal",
                "qualification": {"kind": "qualified", "trust_domain_id": "host"},
            },
        }
        self.after_finalize()
        if self.lost_reply:
            raise ConnectionError("lost response")
        return self.version


async def chunks(*blocks):
    for block in blocks:
        yield block


def csv(data=CSV):
    return FileStream("statement.csv", "text/csv", len(data), chunks(data))


class Host:
    def __init__(self, path):
        self.path = path
        self.files = Files()
        self.now = 10
        self.authorized = True
        self.provider = ProviderSource("drive", "opaque", "r1", ProviderMode.LIVE, "private")
        self.resolutions = 0
        self.reopen()

    def reopen(self):
        self.inbox = SQLiteChannelInbox(path=self.path)
        self.ingress = FileIngress(
            self.inbox, authorize=self.authorize, resolve=self.resolve, clock_ms=lambda: self.now
        )

    def authorize(self, target, provider):
        if not self.authorized:
            raise PermissionError("access revoked")
        return self.files

    async def resolve(self, target, provider):
        self.resolutions += 1
        return ProviderRead(self.provider, csv())

    def admit(self, size=None, *, limit=20 * MIB, media_type="text/csv"):
        if size is None:
            size = len(CSV)
        self.source = AttachmentSource(
            "telegram",
            "event",
            "sender",
            "chat",
            "thread",
            "Original caption",
            (AttachmentPart("part", media_type, size),),
        )
        self.provenance = InboxSourceProvenance(
            "channel",
            "extension",
            "subject",
            "bot",
            "user",
            "sender",
            self.source.partition,
            "digest",
        )
        self.target = IngressTarget.for_source(
            self.source, self.provenance, part_id="part", agent_id="personal", account_id="person"
        )
        url = None
        if size > limit:
            self.offer = self.ingress.offer(
                self.target, expires_at_ms=100, upload_url=lambda sid: "https://host/upload/" + sid
            )
            url = self.offer.url
        return self.inbox.attachments.admit(
            self.source,
            self.provenance,
            policies={"part": PartPolicy(limit, url)},
            reply_sender="bot",
            keep_caption=True,
        )

    async def upload(self, stream, **kwargs):
        return await self.ingress.upload(self.target, self.offer.session_id, stream, **kwargs)


@pytest.fixture
def host(tmp_path):
    return Host(tmp_path / "inbox.sqlite")


async def test_large_fallback_is_bounded_bound_and_single_dispatch_after_restart(host):
    pending = host.admit(100 * MIB)
    assert "20,971,520" in pending.notice and host.offer.url in pending.notice
    assert pending.dispatch_id is None
    host.reopen()
    again = host.ingress.offer(
        host.target, expires_at_ms=400, upload_url=lambda sid: "https://host/upload/" + sid
    )
    assert again == host.offer

    async def rows():
        for n in range(400):
            # The next source frame is never requested before transferring the last.
            assert host.files.frames == n
            yield b"apples,01234567\n" * (MIB // 64)

    receipt = await host.upload(FileStream("statement.csv", "text/csv", 100 * MIB, rows()))
    assert host.files.frames == 400 and host.files.staged["offset"] == 100 * MIB
    assert receipt.parts[0].file == REVISION
    assert receipt.dispatch_id == host.target.key
    row = host.inbox.event("channel", receipt.dispatch_id)
    assert row.envelope["text"] == "Original caption"
    assert row.envelope["thread_id"] == "thread"
    assert row.envelope["attachments"][0]["file"] == REVISION
    assert b"apples" not in host.path.read_bytes()
    assert host.path.stat().st_size < MIB
    host.reopen()
    assert host.admit(100 * MIB) == receipt
    assert host.inbox.event_count("channel", receipt.dispatch_id) == 1


async def test_small_channel_is_the_same_receipt_and_lost_finalize_recovers_once(host):
    host.admit()
    host.files.lost_reply = True
    with pytest.raises(ConnectionError):
        await host.ingress.channel(host.target, csv())
    assert host.inbox.event("channel", host.target.key) is None
    host.reopen()
    receipt = await host.ingress.recover(host.target)
    assert receipt.parts[0].disposition == Disposition.ACCEPTED
    assert receipt.parts[0].file == REVISION
    assert await host.ingress.channel(host.target, csv()) == receipt
    with pytest.raises(FileIntegrityError):
        await host.ingress.channel(host.target, csv(CSV.replace(b"20", b"21")))
    assert host.files.frames == 1
    assert host.inbox.event_count("channel", host.target.key) == 1


async def test_session_alone_cannot_route_to_another_account_sender_agent_or_part(host):
    host.admit(limit=4)
    t = host.target
    for target in (
        replace(t, account_id="other"),
        replace(t, agent_id="other"),
        replace(t, part_id="other"),
        replace(t, key="other"),
        replace(t, provenance=replace(t.provenance, sender_id="other")),
        replace(t, provenance=replace(t.provenance, provider_account="other")),
        replace(
            t,
            provenance=replace(
                t.provenance, partition=replace(host.source, thread_id="other").partition
            ),
        ),
        replace(
            t,
            provenance=replace(
                t.provenance, partition=replace(host.source, conversation="other").partition
            ),
        ),
    ):
        with pytest.raises(PermissionError):
            await host.ingress.upload(target, host.offer.session_id, csv())
    with pytest.raises(PermissionError):
        await host.ingress.upload(t, "different-session", csv())
    host.authorized = False
    with pytest.raises(PermissionError):
        await host.upload(csv())
    assert host.files.intent is None and host.inbox.event("channel", t.key) is None


@pytest.mark.parametrize("during_commit", [False, True])
async def test_expiry_prevents_analysis_even_with_a_late_storage_receipt(host, during_commit):
    host.admit(limit=4)
    if during_commit:
        host.files.after_finalize = lambda: setattr(host, "now", 100)
    else:
        host.now = 100
    with pytest.raises(UploadExpired):
        await host.upload(csv())
    assert bool(host.files.version) == during_commit
    receipt = host.inbox.attachments.get(host.target.key)
    assert receipt.parts[0].reason == Observation.EXPIRED and receipt.dispatch_id is None
    assert host.inbox.event("channel", receipt.key).state == "rejected_known"


async def interrupted():
    yield CSV[:4]
    raise ConnectionError("interrupted")


@pytest.mark.parametrize("cancel", [False, True])
async def test_explicit_partial_upload_restart_or_cancellation_survives_reopen(host, cancel):
    host.admit(limit=4)
    with pytest.raises(ConnectionError):
        await host.upload(replace(csv(), chunks=interrupted()))
    host.reopen()
    if cancel:
        closed = await host.ingress.cancel(host.target, host.offer.session_id)
        assert closed.parts[0].reason == Observation.CANCELLED
        assert host.files.cancelled and closed.dispatch_id is None
        with pytest.raises(ValueError):
            await host.upload(csv(), restart=True)
        assert await host.ingress.cancel(host.target, host.offer.session_id) == closed
    else:
        with pytest.raises(FileUploadInterrupted):
            await host.upload(csv())
        receipt = await host.upload(csv(), restart=True)
        assert receipt.dispatch_id and host.files.staged["attempt"] == 2
        assert await host.upload(csv()) == receipt
        with pytest.raises(ValueError):
            await host.ingress.cancel(host.target, host.offer.session_id)
    assert host.inbox.event_count("channel", host.target.key) == 1


async def test_live_link_reresolves_permission_and_revision_without_snapshot(host):
    host.admit()
    expected = host.provider
    stream = await host.ingress.open_live(host.target, expected)
    assert [block async for block in stream.chunks] == [CSV]
    host.reopen()
    host.provider = replace(expected, revision="r2")
    with pytest.raises(SourceChanged):
        await host.ingress.open_live(host.target, expected)
    assert host.resolutions == 2
    host.authorized = False
    with pytest.raises(PermissionError):
        await host.ingress.open_live(host.target, expected)
    with pytest.raises(PermissionError):
        host.ingress.provider_source(host.target)
    with pytest.raises(ValueError):
        await host.ingress.snapshot(host.target, expected)
    assert host.files.intent is None


async def test_snapshot_pins_origin_checks_revision_and_keeps_provider_ids_private(host):
    host.admit()
    expected = replace(host.provider, mode=ProviderMode.SNAPSHOT)
    host.provider = replace(expected, revision="r2")
    with pytest.raises(SourceChanged):
        await host.ingress.snapshot(host.target, expected)
    assert host.files.intent is None
    host.provider = expected
    receipt = await host.ingress.snapshot(host.target, expected)
    assert receipt.parts[0].file == REVISION
    host.reopen()
    assert host.ingress.provider_source(host.target) == expected
    assert expected.object_id not in json.dumps(host.inbox.event("channel", receipt.key).envelope)
    with pytest.raises(ValueError):
        await host.ingress.snapshot(host.target, replace(expected, object_id="preview"))
    host.authorized = False
    with pytest.raises(PermissionError):
        await host.ingress.snapshot(host.target, expected)


async def test_session_lookup_after_restart_requires_current_account_and_sender(host):
    host.admit(limit=4)
    sid = host.offer.session_id
    host.reopen()
    assert (
        host.ingress.target_for_session(sid, account_id="person", sender_id="sender") == host.target
    )
    for account_id, sender_id in (("other", "sender"), ("person", "other")):
        with pytest.raises(PermissionError):
            host.ingress.target_for_session(sid, account_id=account_id, sender_id=sender_id)
    for stream in (csv(b"wrong size"), replace(csv(), media_type="application/octet-stream")):
        with pytest.raises(ValueError, match="metadata"):
            await host.upload(stream)
    assert host.files.intent is None
    host.authorized = False
    with pytest.raises(PermissionError):
        host.ingress.target_for_session(sid, account_id="person", sender_id="sender")


async def test_deadline_sweep_cancels_an_abandoned_upload_without_the_client(host):
    host.admit(limit=4)
    with pytest.raises(ConnectionError):
        await host.upload(replace(csv(), chunks=interrupted()))
    host.reopen()
    assert await host.ingress.expire_pending() == ()
    host.now = host.offer.expires_at_ms
    (expired,) = await host.ingress.expire_pending()
    assert expired.parts[0].reason == Observation.EXPIRED
    assert host.files.cancelled and expired.dispatch_id is None
    assert await host.ingress.expire_pending() == ()


@pytest.mark.parametrize(
    "code, reason",
    [
        ("owner_quota", Observation.QUOTA),
        ("total_quota", Observation.QUOTA),
        ("denied", Observation.POLICY),
        ("too_large", Observation.POLICY),
        ("unavailable", None),
        ("conflict", None),
    ],
)
async def test_only_definitive_file_service_refusals_close_a_part(host, monkeypatch, code, reason):
    async def refuse(**_kwargs):
        raise FileServiceError(403, code, "opaque diagnostic")

    host.admit()
    monkeypatch.setattr(host.files, "begin", refuse)
    if reason is None:
        with pytest.raises(FileServiceError):
            await host.ingress.channel(host.target, csv())
        receipt = host.inbox.attachments.get(host.target.key)
        assert receipt.parts[0].disposition == Disposition.PENDING
    else:
        receipt = await host.ingress.channel(host.target, csv())
        assert receipt.parts[0].reason == reason
        assert "opaque diagnostic" not in receipt.notice
    assert receipt.dispatch_id is None


async def test_partial_download_handoff_to_explicit_personal_upload_keeps_one_operation(host):
    pending = host.admit()
    with pytest.raises(ConnectionError):
        await host.ingress.channel(host.target, replace(csv(), chunks=interrupted()))
    offer = host.ingress.offer(
        host.target, expires_at_ms=100, upload_url=lambda sid: "https://host/upload/" + sid
    )
    host.inbox.attachments.settle(
        host.target.key, pending.parts[0], Observation.UPLOAD, upload_url=offer.url, limit_bytes=4
    )
    host.reopen()
    final = await host.ingress.upload(host.target, offer.session_id, csv(), restart=True)
    assert final.parts[0].file == REVISION
    assert final.parts[0].operation_id == pending.parts[0].operation_id
    assert host.inbox.event_count("channel", host.target.key) == 1


async def test_provider_revoked_between_open_and_read_emits_nothing(host):
    host.admit()
    stream = await host.ingress.open_live(host.target, host.provider)
    host.authorized = False
    with pytest.raises(PermissionError):
        await anext(aiter(stream.chunks))
    assert host.files.intent is None


async def test_late_commit_does_not_publish_against_a_different_attempt(host):
    pending = host.admit()
    host.files.lost_reply = True
    with pytest.raises(ConnectionError):
        await host.ingress.channel(host.target, csv())
    later = host.inbox.attachments.settle(host.target.key, pending.parts[0], Observation.RETRY)
    host.reopen()
    assert await host.ingress.recover(host.target) == later
    assert host.inbox.event("channel", host.target.key) is None


async def test_channel_route_is_bound_before_io_and_recovered_from_original_part(host):
    pending = host.admit()
    host.ingress.bind_channel(host.target)
    host.reopen()
    part = pending.parts[0]
    assert host.ingress.target_for_part(part) == host.target
    with pytest.raises(PermissionError):
        host.ingress.authorize_channel(replace(host.target, agent_id="another"))
    assert host.files.intent is None
    await host.ingress.channel(host.target, csv())
    with pytest.raises(ValueError, match="attempt changed"):
        host.ingress.target_for_part(part)


async def test_opaque_binary_receives_the_same_revision_contract_without_grants(host):
    payload = b"BLENDER-v300" + bytes(range(256)) * 2048
    stream = FileStream(
        "scene.blend",
        "application/octet-stream",
        len(payload),
        chunks(payload[: MIB // 4], payload[MIB // 4 :]),
    )
    host.admit(size=len(payload), media_type=stream.media_type, limit=1024)
    result = await host.upload(stream)
    assert result.parts[0].file == REVISION
    assert host.files.version["sha256"] == hashlib.sha256(payload).hexdigest()
    assert host.files.version["filename"] == stream.filename
    assert set(host.files.intent) == {"filename", "media_type", "size_bytes", "operation_id"}
