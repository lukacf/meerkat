"""Connect dispatch intent recovery with the real inbox and SDK wire codecs."""

from __future__ import annotations

import asyncio
from dataclasses import replace
from uuid import UUID

import pytest
from meerkat_meta.files import FileClient, FilePrincipal, FileRevision
from test_file_ingress import CSV, REVISION, Files, Host, csv

from meerkat_toolkit.frontend.attachments import AttachmentPart, AttachmentSource, PartPolicy
from meerkat_toolkit.frontend.file_handoff import FileHandoff
from meerkat_toolkit.frontend.file_ingress import IngressTarget
from meerkat_toolkit.frontend.inbox import InboxSourceProvenance

MEMBER = FilePrincipal("personal_agent", "member", "host")
INPUT = FileRevision.from_dict(REVISION)
OUTPUT = FileRevision("test", "result", 1)
POLICY = {"member": "personal", "expected_member": MEMBER, "policy_id": "policy"}
SHARE = {**POLICY, "rights": ["read"], "expires_at_ms": 2_000_000_000_000}


class Routing(FileClient):
    def __init__(self, host):
        self.host = host
        self.member_seat = MEMBER
        self.calls = []
        self.operations = {}
        self.lose = None
        self.allowed = True
        self.sources = [INPUT]
        self.order_id = "order"
        self.owner = replace(MEMBER, id="specialist")
        self.rights = ["read", "deliver"]

    def authorize(self, target, request):
        if not self.allowed or request.policy_id != "policy":
            raise PermissionError("denied")
        return self

    def handoff(self):
        return FileHandoff(self.host.ingress, authorize=self.authorize)

    async def _post(self, route, body):
        self.calls.append(route)
        if route == "member":
            return {"principal": self.member_seat.to_dict()}
        if route == "stat":
            return {
                **self.host.files.version,
                "file": body["file"],
                "work_order_id": self.order_id,
                "rights": self.rights,
                "owner": self.owner.to_dict(),
                "sources": [pin.to_dict() for pin in self.sources],
            }
        assert route in ("send", "share")
        operation = body["operation_id"]
        assert UUID(operation).version == 4
        assert self.operations.setdefault(operation, (route, body)) == (route, body)
        if route == self.lose:
            self.lose = None
            raise ConnectionError("accepted before lost reply")
        if route == "share":
            return {**body, "grant_id": f"grant-{operation}"}
        return {
            "identity": body["member"],
            "interaction_id": operation,
            "input_frame_id": "frame",
            "cursor": "cursor",
            "status": "accepted",
        }


@pytest.fixture
async def routed(tmp_path):
    host = Host(tmp_path / "inbox.sqlite")
    host.admit()
    await host.ingress.channel(host.target, csv())
    return Routing(host)


@pytest.mark.parametrize("lost", ["share", "send"])
async def test_rejoin_after_crash_keeps_one_grant_and_one_turn(routed, lost):
    host = routed.host
    routed.lose = lost
    with pytest.raises(ConnectionError):
        await routed.handoff().dispatch(host.target, **SHARE)
    assert host.inbox.event("channel", host.target.key).state == "accepted"
    host.reopen()
    with pytest.raises(ValueError, match="conflicting"):
        await routed.handoff().dispatch(host.target, **dict(SHARE, expires_at_ms=2_000_000_000_001))
    recovered = await routed.handoff().recover(host.target)
    assert recovered.grant.expires_at_ms == SHARE["expires_at_ms"]
    assert recovered.grant.grantee == MEMBER
    assert host.inbox.event("channel", host.target.key).state == "dispatched"
    host.reopen()
    again = await routed.handoff().dispatch(host.target, **SHARE)
    assert again == recovered
    assert len(routed.operations) == 2
    route, delivery = routed.operations[again.message.interaction_id]
    assert route == "send"
    assert delivery["files"] == [REVISION]
    assert delivery["message"] == "Original caption"
    assert delivery["expected_member"] == MEMBER.to_dict()


async def test_existing_grant_path_never_issues_a_right_on_send_or_recovery(routed):
    target = routed.host.target
    dispatched = await routed.handoff().dispatch(target, **POLICY)
    assert dispatched.grant is None
    assert dispatched == await routed.handoff().recover(target)
    assert set(routed.calls) == {"member", "send"}
    assert len(routed.operations) == 1


async def test_changed_seat_destination_or_policy_stops_before_external_effect(routed):
    target = routed.host.target
    with pytest.raises(PermissionError):
        await routed.handoff().dispatch(replace(target, account_id="other"), **SHARE)
    with pytest.raises(PermissionError):
        await routed.handoff().dispatch(target, **dict(SHARE, member="other"))
    assert routed.calls == []
    routed.member_seat = replace(MEMBER, id="new")
    with pytest.raises(PermissionError):
        await routed.handoff().dispatch(target, **SHARE)
    assert routed.calls == ["member"]
    routed.allowed = False
    with pytest.raises(PermissionError):
        await routed.handoff().recover(target)
    assert routed.operations == {}


async def test_reply_requires_accepted_input_exact_lineage_and_private_original_thread(routed):
    host = routed.host
    target = host.target
    with pytest.raises(ValueError):
        await routed.handoff().reply(target, file=OUTPUT, order_id="order")
    await routed.handoff().dispatch(target, **POLICY)
    with pytest.raises(PermissionError):
        await routed.handoff().reply(target, file=OUTPUT, order_id="different")
    routed.sources.append(FileRevision("test", "unrelated", 1))
    with pytest.raises(PermissionError):
        await routed.handoff().reply(target, file=OUTPUT, order_id="order")
    routed.sources = [INPUT]
    reply = await routed.handoff().reply(target, file=OUTPUT, order_id="order", caption="Done")
    assert (reply.sender_id, reply.issuer_id, reply.recipient) == ("bot", "person", "sender")
    assert (reply.conversation_id, reply.thread_id) == ("chat", "thread")
    host.reopen()
    assert (
        await routed.handoff().reply(target, file=OUTPUT, order_id="order", caption="Done") == reply
    )
    assert (await routed.handoff().reply(target, file=INPUT)).logical_key == reply.logical_key
    routed.allowed = False
    with pytest.raises(PermissionError):
        await routed.handoff().reply(target, file=INPUT)


@pytest.mark.parametrize("reject_second", [True, False])
async def test_ordered_parts_must_be_named_and_rejected_siblings_stay_out(tmp_path, reject_second):
    host = Host(tmp_path / "inbox.sqlite")
    source = AttachmentSource(
        "telegram",
        "multiple",
        "user",
        "group",
        "topic",
        "See files",
        tuple(AttachmentPart(p, "text/csv", len(CSV)) for p in ("a", "b")),
        group_id="group",
    )
    provenance = InboxSourceProvenance(
        "channel", "extension", "subject", "bot", "user", "user", source.partition, "digest"
    )
    first, second = (
        IngressTarget.for_source(
            source, provenance, part_id=p, agent_id="personal", account_id="person"
        )
        for p in ("a", "b")
    )
    host.ingress.attachments.admit(
        source,
        provenance,
        policies={"a": PartPolicy(), "b": PartPolicy(allowed=not reject_second)},
        reply_sender="bot",
        keep_caption=True,
    )
    await host.ingress.channel(first, csv())
    route = Routing(host)
    extra = []
    if not reject_second:
        host.files = Files()
        host.files.after_finalize = lambda: host.files.version.update(file=OUTPUT.to_dict())
        await host.ingress.channel(second, csv())
        with pytest.raises(ValueError, match="every accepted"):
            await route.handoff().dispatch(first, **SHARE)
        extra = [second]
    dispatched = await route.handoff().dispatch(first, **SHARE, additional_targets=extra)
    assert len(dispatched.grants) == 1 + len(extra)
    assert route.operations[dispatched.message.interaction_id][1]["files"] == (
        [REVISION] if reject_second else [REVISION, OUTPUT.to_dict()]
    )
    with pytest.raises(PermissionError, match="private"):
        await route.handoff().reply(first, file=INPUT)


async def test_after_dispatch_another_agent_in_the_same_seat_cannot_release_a_file(routed):
    target = routed.host.target
    await routed.handoff().dispatch(target, **POLICY)
    routed.member_seat = replace(MEMBER, trust_domain_id="different")
    routed.host.reopen()
    with pytest.raises(PermissionError, match="member changed"):
        await routed.handoff().reply(target, file=INPUT)


@pytest.mark.parametrize(
    "rights, expires",
    [
        (["read"], None),
        (["derive"], 500),
        (["read", "read"], 500),
        (["read", "other"], 500),
        ([], 500),
    ],
)
async def test_invalid_grant_request_cannot_freeze_or_share(routed, rights, expires):
    target = routed.host.target
    with pytest.raises(ValueError):
        await routed.handoff().dispatch(target, **POLICY, rights=rights, expires_at_ms=expires)
    assert routed.calls == []
    assert (
        routed.host.inbox.dispatch_group(channel_id="channel", source_event_id=target.key) is None
    )


async def test_simultaneous_hosts_get_one_delivery_and_one_grant(routed, monkeypatch):
    second = Host(routed.host.path)
    first_handoff = routed.handoff()
    second_handoff = FileHandoff(second.ingress, authorize=routed.authorize)
    ready = asyncio.Barrier(2)
    member = routed.member

    async def both_in_flight(identity):
        await ready.wait()
        return await member(identity)

    monkeypatch.setattr(routed, "member", both_in_flight)
    async with asyncio.timeout(5):
        first, again = await asyncio.gather(
            first_handoff.dispatch(routed.host.target, **SHARE),
            second_handoff.dispatch(routed.host.target, **SHARE),
        )
    assert first == again
    assert len(routed.operations) == 2
    assert second.inbox.event("channel", routed.host.target.key).state == "dispatched"


async def test_authority_rechecked_between_grant_and_send(routed, monkeypatch):
    grant = routed.share

    async def lose_access(*args, **kwargs):
        result = await grant(*args, **kwargs)
        routed.allowed = False
        return result

    monkeypatch.setattr(routed, "share", lose_access)
    with pytest.raises(PermissionError):
        await routed.handoff().dispatch(routed.host.target, **SHARE)
    assert routed.calls == ["member", "share"]
    routed.host.reopen()
    with pytest.raises(PermissionError):
        await routed.handoff().recover(routed.host.target)
    assert routed.calls == ["member", "share"]


async def test_direct_result_reply_needs_the_original_member_single_source_and_release(routed):
    target = routed.host.target
    await routed.handoff().dispatch(target, **POLICY)
    routed.order_id = None
    routed.owner = MEMBER
    reply = await routed.handoff().reply(target, file=OUTPUT)
    assert reply.file == OUTPUT and reply.thread_id == "thread"
    routed.host.reopen()
    assert await routed.handoff().reply(target, file=OUTPUT) == reply
    for changed in (
        {"owner": replace(MEMBER, id="another")},
        {"owner": replace(MEMBER, trust_domain_id="another")},
        {"sources": []},
        {"sources": [replace(INPUT, revision=2)]},
        {"sources": [INPUT, replace(INPUT, artifact_id="other")]},
        {"order_id": "hidden-work"},
        {"rights": ["read"]},
        {"rights": ["deliver"]},
    ):
        with pytest.MonkeyPatch.context() as patch:
            for field, value in changed.items():
                patch.setattr(routed, field, value)
            with pytest.raises(PermissionError):
                await routed.handoff().reply(target, file=OUTPUT)
