"""FILE-01. Real ingress, SQLite inbox, dispatch membership and durable egress."""

import sqlite3
from concurrent.futures import ThreadPoolExecutor
from dataclasses import replace

import pytest
from test_egress_topics import managed
from test_slack_frontend import event as slack_event
from test_slack_frontend import verify
from test_telegram_inbound_content import VIDEO, file, update

from meerkat_toolkit.frontend import slack
from meerkat_toolkit.frontend import telegram_adapter as telegram
from meerkat_toolkit.frontend.attachments import (
    AttachmentPart,
    Disposition,
    Observation,
    PartPolicy,
)
from meerkat_toolkit.frontend.egress import (
    EgressAuthorizationDecision,
    EgressAuthorizationRefusal,
    EgressDeliveryPolicy,
)
from meerkat_toolkit.frontend.inbox import InboxSourceProvenance, SQLiteChannelInbox

LIMIT = 20 * 1024**2
REVISION = {"realm": "test", "artifact_id": "fixture", "revision": 1}
URL = "https://host.invalid/authenticated-uploads/fixture"


def telegram_source(size=512, **fields):
    document = file(mime_type="text/csv", file_name="example.csv", file_size=size)
    return telegram.attachment_source(
        telegram.normalize_update(update(document=document, caption="only for the agent", **fields))
    )


def provenance(source, account="account"):
    return InboxSourceProvenance(
        "channel",
        "adapter",
        "svc:host",
        account,
        "principal",
        source.sender_id,
        source.partition,
        "policy",
    )


def submit(inbox, source, policy, **kwargs):
    return inbox.attachments.admit(
        source, provenance(source), policies={"0": policy}, reply_sender="s", **kwargs
    )


@pytest.mark.parametrize(
    "size,policy,reason,explanation",
    [
        (10, PartPolicy(allowed=False, text_allowed=True), Observation.POLICY, "text summary"),
        (
            100 * 1024**2,
            PartPolicy(transport_limit=LIMIT),
            Observation.TRANSPORT_LIMIT,
            "20,971,520",
        ),
        (LIMIT + 1, PartPolicy(transport_limit=LIMIT, upload_url=URL), Observation.UPLOAD, URL),
        (
            LIMIT + 1,
            PartPolicy(transport_limit=LIMIT, smaller_allowed=True),
            Observation.TRANSPORT_LIMIT,
            "smaller file",
        ),
        (10, PartPolicy(quota=False), Observation.QUOTA, "quota"),
    ],
)
async def test_one_same_thread_explanation_before_agent_dispatch(
    tmp_path, size, policy, reason, explanation
):
    inbox = SQLiteChannelInbox(path=tmp_path / "in")
    source = telegram_source(size)
    receipt = submit(inbox, source, policy)
    assert receipt.parts[0].reason == reason
    assert receipt.parts[0].disposition == (
        Disposition.PENDING if reason == Observation.UPLOAD else Disposition.REJECTED
    )
    assert receipt.source.caption == ""
    assert receipt.source.parts[0].fetch_id is None
    assert "only for the agent" not in receipt.notice
    assert explanation in receipt.notice
    if not policy.upload_url:
        assert "https://" not in receipt.notice
    if not policy.smaller_allowed:
        assert "smaller file" not in receipt.notice
    assert inbox.claim_next(channel_id="channel") is None
    inbox.commit_cursor(channel_id="channel", cursor="42")

    restarted = SQLiteChannelInbox(path=inbox.path)
    assert restarted.attachments.outstanding() == (receipt,)
    calls = []

    def send(*, thread_id, **kwargs):
        calls.append(dict(thread_id=thread_id, **kwargs))
        return {"outcome": "sent", "provider_message_id": "1"}

    out = managed(
        tmp_path / "out",
        send,
        authorization_mode="enforced",
        authorize_delivery=lambda _: EgressAuthorizationDecision.ALLOWED,
    )
    first = await restarted.attachments.deliver_notice(receipt.key, out)
    assert first.delivery_state == "provider_accepted"
    replay = submit(restarted, source, policy)
    assert replay.output_id == first.output_id
    assert await restarted.attachments.deliver_notice(receipt.key, out) == first
    assert len(calls) == 1 and calls[0]["recipient"] == "-99" and calls[0]["thread_id"] == "12"
    assert calls[0]["part"]["text"] == receipt.notice
    assert restarted.claim_next(channel_id="channel") is None


@pytest.mark.parametrize(
    "transport,expected",
    [("known_not_sent", "failed"), ("unknown", "unknown"), ("refuse", "refused")],
)
async def test_notice_is_separate_from_file_disposition(tmp_path, transport, expected):
    inbox = SQLiteChannelInbox(path=tmp_path / "in")
    receipt = submit(inbox, telegram_source(), PartPolicy(allowed=False))
    calls = []

    def send(*, thread_id, **kwargs):
        calls.append(dict(thread_id=thread_id, **kwargs))
        return {"outcome": transport}

    def authorize(context):
        assert context.recipient == "-99" and context.thread_id == "12"
        if transport == "refuse":
            return EgressAuthorizationRefusal("revoked")
        return EgressAuthorizationDecision.ALLOWED

    out = managed(
        tmp_path / "out",
        send,
        authorization_mode="enforced",
        authorize_delivery=authorize,
        delivery_policy=EgressDeliveryPolicy("at_least_once", 2),
    )
    status = await inbox.attachments.deliver_notice(receipt.key, out)
    assert status.delivery_state == expected
    assert inbox.attachments.get(receipt.key).parts[0].disposition == Disposition.REJECTED
    await out.recover_pending(previous_dispatches_quiesced=True)
    if transport == "unknown":
        assert len(calls) == 1
    if transport == "refuse":
        assert not calls


@pytest.mark.parametrize("require_all", [True, False])
@pytest.mark.parametrize(
    "failure", [Observation.DOWNLOAD_FAILED, Observation.STORAGE_FAILED, Observation.POLICY]
)
def test_mixed_attachment_set_has_one_dispatch_only_for_independent_work(
    tmp_path, require_all, failure
):
    payload = slack_event()
    payload["event"].update(
        subtype="file_share",
        files=[
            {"id": "F1", "size": 500, "url_private": "not retained"},
            {"id": "F2", "size": 12, "mimetype": "text/csv"},
        ],
    )
    source = slack.attachment_source(verify(payload))
    assert source.thread_id == payload["event"]["ts"]
    assert "not retained" not in repr(source)
    inbox = SQLiteChannelInbox(path=tmp_path / "in")
    receipt = inbox.attachments.admit(
        source,
        provenance(source),
        policies={"F1": PartPolicy(), "F2": PartPolicy()},
        reply_sender="s",
        keep_caption=True,
        require_all=require_all,
    )
    owner = inbox.attachments
    key = receipt.key
    one, two = receipt.parts
    partial = owner.settle(key, two, failure)
    assert not partial.dispatch_id and not partial.notice
    assert inbox.claim_next(channel_id="channel") is None
    final = owner.settle(key, one, Observation.COMMITTED, file=REVISION)
    assert final.notice.count("Attachment ") == 2
    assert "Attachment 1 — received" in final.notice
    assert final.parts[0].disposition == Disposition.ACCEPTED
    assert final.parts[1].disposition == (
        Disposition.REJECTED if failure == Observation.POLICY else Disposition.FAILED
    )
    replay = SQLiteChannelInbox(path=inbox.path)
    assert replay.attachments.settle(key, one, Observation.COMMITTED, file=REVISION) == final
    row = replay.claim_next(channel_id="channel")
    if require_all:
        assert row is None and final.dispatch_id is None
        assert "needs every attachment" in final.notice
    else:
        assert row.source_event_id == final.dispatch_id
        assert row.envelope["text"] == source.caption
        assert row.envelope["attachments"][0]["file"] == REVISION
        assert row.envelope["attachments"][1]["file"] is None
        assert row.source_provenance == provenance(source)
        group = replay.freeze_dispatch_group(channel_id="channel", rows=[row], identity="finance")
        assert len(group.rows) == 1
        replay.freeze_dispatch_payload(
            channel_id="channel",
            source_event_id=key,
            identity="finance",
            payload={"text": source.caption, "attachments": row.envelope["attachments"]},
        )
        replay.mark_dispatch_group_dispatched(channel_id="channel", source_event_id=key)
        assert replay.claim_next(channel_id="channel") is None


def test_attempt_binding_and_rollback(tmp_path):
    inbox = SQLiteChannelInbox(path=tmp_path / "in")
    owner = inbox.attachments
    source = telegram_source()
    receipt = submit(inbox, source, PartPolicy())
    part = receipt.parts[0]
    key = receipt.key
    with pytest.raises(ValueError):
        owner.settle(key, part, Observation.COMMITTED)
    with pytest.raises(ValueError):
        owner.settle(key, part, Observation.COMMITTED, file={**REVISION, "revision": 0})
    retry = owner.settle(key, part, Observation.RETRY)
    assert retry.parts[0].attempt == 2
    assert owner.settle(key, part, Observation.RETRY) == retry
    with pytest.raises(ValueError):
        owner.settle(key, part, Observation.COMMITTED, file=REVISION)

    def refuse(db):
        assert db.in_transaction
        db.execute("CREATE TABLE discarded(id INTEGER)")
        raise ValueError("expired")

    with pytest.raises(ValueError, match="expired"):
        owner.settle(key, retry.parts[0], Observation.COMMITTED, file=REVISION, guard=refuse)
    assert owner.get(key) == retry and inbox.claim_next(channel_id="channel") is None
    with sqlite3.connect(inbox.path) as db:
        assert not db.execute("SELECT * FROM sqlite_master WHERE name='discarded'").fetchone()
    updated = owner.settle(key, retry.parts[0], Observation.UPLOAD, upload_url=URL, limit_bytes=30)
    assert URL in updated.notice
    cancelled = owner.settle(key, updated.parts[0], Observation.CANCELLED)
    assert not cancelled.dispatch_id
    assert URL not in cancelled.notice and "cancelled" in cancelled.notice
    with pytest.raises(ValueError):
        owner.settle(key, updated.parts[0], Observation.COMMITTED, file=REVISION)


def test_scope_replay_conflict_and_competing_deliveries(tmp_path):
    inbox = SQLiteChannelInbox(path=tmp_path / "in")
    source = telegram_source()

    def duplicate(_):
        return submit(SQLiteChannelInbox(path=inbox.path), source, PartPolicy())

    with ThreadPoolExecutor(max_workers=4) as pool:
        receipts = list(pool.map(duplicate, range(8)))
    assert len({r.key for r in receipts}) == 1
    owner = inbox.attachments
    assert owner.key(source, provenance(source, "other")) != receipts[0].key
    with pytest.raises(ValueError):
        owner.key(replace(source, conversation="other"), provenance(source))
    with pytest.raises(ValueError):
        submit(inbox, replace(source, thread_id="30"), PartPolicy())
    with pytest.raises(ValueError):
        owner.admit(source, provenance(source), policies={}, reply_sender=None)
    with pytest.raises(ValueError):
        replace(source, parts=(AttachmentPart("0"), AttachmentPart("0")))


def test_unsupported_media_is_not_downloadable_or_reply_authority(tmp_path):
    source = telegram.attachment_source(telegram.normalize_update(update(video=VIDEO)))
    inbox = SQLiteChannelInbox(path=tmp_path / "in")
    result = inbox.attachments.admit(
        source, provenance(source), policies={"0": PartPolicy()}, reply_sender=None
    )
    assert result.parts[0].reason == Observation.UNSUPPORTED and result.notice_refused
    assert result.dispatch_id is None and not inbox.attachments.outstanding()
    payload = slack_event()
    payload["event"].update(subtype="file_share", files=[{"id": "F1"}], bot_id="bot")
    with pytest.raises(ValueError):
        slack.attachment_source(verify(payload))


@pytest.mark.parametrize(
    "kind", ["success", "truncated", "oversize", "descriptor_limit", "unavailable"]
)
async def test_telegram_download_and_authorized_upload_fallback(tmp_path, kind):
    from test_file_ingress import Host, IngressTarget
    from test_telegram import local_transport, reply, server

    host = Host(tmp_path / "in")
    content = b"name,amount\n" + (b"alice,1\n" * 16384)
    size = len(content)
    event = telegram.normalize_update(
        update(
            document=file(mime_type="text/csv", file_name="statement.csv"),
            caption="keep me",
        )
    )
    source = telegram.attachment_source(event)
    receipt = submit(host.inbox, source, PartPolicy(transport_limit=size), keep_caption=True)
    target = IngressTarget.for_source(
        source, receipt.provenance, part_id="0", agent_id="personal", account_id="user"
    )

    host.ingress.bind_channel(target)

    def serve(handler, _):
        if handler.path.endswith("/getFile"):
            if kind == "unavailable":
                reply(handler, 404, {"ok": False})
            else:
                reply(
                    handler,
                    body={
                        "ok": True,
                        "result": {
                            "file_path": "documents/test.csv",
                            "file_size": size + (kind == "descriptor_limit"),
                        },
                    },
                )
        else:
            actual = {"oversize": content + b"x", "truncated": content[:-1]}.get(kind, content)
            reply(handler, body=actual)

    with server(serve) as (origin, calls):
        transport = local_transport(origin)
        host.authorized = False
        with pytest.raises(PermissionError):
            await telegram.ingest_attachment(
                host.ingress, target, event, transport, max_bytes=LIMIT
            )
        assert not calls
        host.authorized = True
        changed = replace(event, media=(replace(event.media[0], provider_ref="another"),))
        with pytest.raises(ValueError, match="source changed"):
            await telegram.ingest_attachment(
                host.ingress, target, changed, transport, max_bytes=LIMIT
            )
        assert not calls
        host.reopen()
        assert host.inbox.attachments.outstanding()[0].source.parts[0].fetch_id == "opaque"
        assert host.ingress.target_for_part(receipt.parts[0]) == target
        resolved = await telegram.ingest_attachment(
            host.ingress,
            target,
            None,
            transport,
            max_bytes=LIMIT,
            upload_url=lambda session: f"https://host.invalid/upload/{session}",
            expires_at_ms=500,
        )
        assert resolved.source.caption == "keep me"
        assert resolved.source.parts[0].fetch_id is None
        (part,) = resolved.parts
        if kind == "success":
            assert part.reason == Observation.COMMITTED
            assert resolved.notice is None
            assert resolved.dispatch_id == target.key and host.files.frames == 3
            assert part.file == host.files.version["file"]
        elif kind in ("oversize", "descriptor_limit"):
            assert part.reason == Observation.UPLOAD and part.limit_bytes == size
            assert "https://host.invalid/upload/" in resolved.notice
            assert not resolved.dispatch_id
        else:
            assert part.reason == Observation.DOWNLOAD_FAILED
            assert resolved.notice and "https://" not in resolved.notice
            assert not resolved.dispatch_id
        host.reopen()
        assert (
            await telegram.ingest_attachment(
                host.ingress, target, event, transport, max_bytes=LIMIT
            )
            == resolved
        )
        assert len(calls) == (1 if kind in ("unavailable", "descriptor_limit") else 2)
        await transport.close()


async def test_notice_commit_loss_rejoins_the_durable_output(tmp_path, monkeypatch):
    inbox = SQLiteChannelInbox(path=tmp_path / "in")
    source = telegram_source()
    receipt = submit(inbox, source, PartPolicy(allowed=False))
    calls = []

    def send(*, thread_id, **kwargs):
        calls.append(thread_id)
        return {"outcome": "sent", "provider_message_id": "42"}

    out = managed(
        tmp_path / "out",
        send,
        authorization_mode="enforced",
        authorize_delivery=lambda _: EgressAuthorizationDecision.ALLOWED,
    )
    original = out.commit_output
    ids = []

    def lose_after_commit(**kwargs):
        ids.append(original(**kwargs))
        raise ConnectionError("lost receipt")

    with monkeypatch.context() as patch:
        patch.setattr(out, "commit_output", lose_after_commit)
        with pytest.raises(ConnectionError):
            await inbox.attachments.deliver_notice(receipt.key, out)
    # The durable output owner can recover independently before the inbox restarts.
    await out.recover_pending(previous_dispatches_quiesced=True)
    recovered = SQLiteChannelInbox(path=inbox.path).attachments
    assert recovered.outstanding() == (replace(receipt, handoff_started=True),)
    status = await recovered.deliver_notice(receipt.key, out)
    assert status.output_id == ids[0] and status.delivery_state == "provider_accepted"
    assert calls == ["12"] and not recovered.outstanding()


def test_cancellation_and_committed_reply_cannot_both_win(tmp_path):
    inbox = SQLiteChannelInbox(path=tmp_path / "in")
    receipt = submit(inbox, telegram_source(), PartPolicy(transport_limit=128, upload_url=URL))
    (part,) = receipt.parts

    def settle(observation):
        fresh = SQLiteChannelInbox(path=inbox.path)
        try:
            return fresh.attachments.settle(
                receipt.key,
                part,
                observation,
                file=REVISION if observation == Observation.COMMITTED else None,
            )
        except ValueError as error:
            assert "stale" in str(error)
            return None

    with ThreadPoolExecutor(max_workers=2) as pool:
        results = list(pool.map(settle, [Observation.COMMITTED, Observation.CANCELLED]))
    (winner,) = [r for r in results if r is not None]
    assert winner == inbox.attachments.get(receipt.key)
    assert bool(inbox.claim_next(channel_id="channel")) == bool(winner.dispatch_id)
