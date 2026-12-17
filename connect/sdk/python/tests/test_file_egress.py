"""Exercise Connect's real SQLite owner, Meta SDK stream and Slack HTTP adapter."""

import asyncio
import hashlib
import json
from dataclasses import replace
from urllib.parse import parse_qs

import httpx
import pytest
import pytest_asyncio
from meerkat_meta.files import (
    FileClient,
    FileLimits,
    FilePrincipal,
    FileRevision,
    FileServiceError,
    FileVersion,
)

from meerkat_toolkit.connectors._httpx_stream import prepare_httpx_client
from meerkat_toolkit.frontend.egress import (
    EgressAuthorizationRefusal,
    EgressMigrationBinding,
    ProactiveEgress,
)
from meerkat_toolkit.frontend.file_egress import FileAccess, FileEgress, FileReply, SlackFileSender

REPORT = FileRevision("realm", "result", 1)
SOURCES = (FileRevision("realm", "first", 1), FileRevision("realm", "second", 1))
REPLY = FileReply(
    issuer_id="personal",
    logical_key="order-7/result",
    sender_id="workspace-1",
    recipient="U1",
    conversation_id="D1",
    thread_id="100.01",
    file=REPORT,
    caption="Completed totals",
)


class Files(FileClient):
    """Use the SDK's real bounded download loop over a synthetic gateway."""

    def __init__(self):
        self.content = b"item,total\ntea,125\n"
        self.filename = "report.csv"
        self.sources = SOURCES
        self.granted = set(SOURCES)
        self.rights = ("read", "deliver")
        self.revoked = False
        self.corrupt = False
        self.reads = []

    async def stat(self, file):
        assert file == REPORT
        if self.revoked:
            raise FileServiceError(404, "unavailable", "unavailable")
        return FileVersion(
            file,
            self.filename,
            "application/octet-stream",
            None,
            len(self.content),
            hashlib.sha256(self.content).hexdigest(),
            FilePrincipal("agent", "personal", "t"),
            1,
            None,
            self.sources,
            "upload",
            self.rights if set(self.sources) <= self.granted else ("read",),
            can_delete=False,
            can_manage_grants=False,
            can_create_version=False,
            derived=None,
            access_expires_at_ms=None,
            work_order_id="order-7",
        )

    async def limits(self):
        return FileLimits(262144, 2**30, 2**30, 2**30)

    async def read_range(self, file, offset, length):
        assert file == REPORT and length <= 262144
        self.reads.append((offset, length))
        return b"x" * length if self.corrupt else self.content[offset : offset + length]


class Slack(httpx.AsyncBaseTransport):
    """Consume the actual request stream without HTTPX MockTransport buffering."""

    def __init__(self):
        self.admissions = []
        self.publications = []
        self.messages = []
        self.chunks = []
        self.loss = False
        self.mismatch = False
        self.reject_staging = False
        self.after_staging = lambda: None
        self.upload_url = "https://files.slack.com/upload/v1/fixture"

    async def handle_async_request(self, request):
        assert request.method == "POST"
        if request.url.host == "files.slack.com":
            assert "authorization" not in request.headers
            assert "cookie" not in request.headers
            assert "transfer-encoding" not in request.headers
            digest = hashlib.sha256()
            async for block in request.stream:
                self.chunks.append(len(block))
                digest.update(block)
            self.digest = digest.hexdigest()
            self.after_staging()
            return httpx.Response(503 if self.reject_staging else 200)
        assert request.url.host == "slack.com"
        assert request.headers["authorization"] == "Bearer synthetic"
        data = await request.aread()
        if request.url.path == "/api/chat.postMessage":
            self.messages.append(json.loads(data))
            return httpx.Response(
                200,
                json={
                    "ok": True,
                    "ts": "101.05",
                    "channel": "D1",
                    "message": {"ts": "101.05", "thread_ts": "100.01"},
                },
            )
        form = parse_qs(data.decode())
        if request.url.path == "/api/files.getUploadURLExternal":
            self.admissions.append(form)
            return httpx.Response(
                200,
                json={
                    "ok": True,
                    "file_id": "F42",
                    "upload_url": self.upload_url,
                },
            )
        assert request.url.path == "/api/files.completeUploadExternal"
        self.publications.append(form)
        if self.loss:
            raise httpx.ReadError("lost after acceptance")
        return httpx.Response(
            200,
            json={
                "ok": True,
                "files": [{"id": "F99" if self.mismatch else "F42"}],
            },
        )


class Host:
    def __init__(self, path):
        self.path = path
        self.healthy = []
        self.incidents = []
        self.links = []
        self.held = False
        self.audience = {REPLY.recipient}
        self.fallback_allowed = True
        self.files = Files()
        self.slack = Slack()

    async def authorize(self, reply):
        if self.held:
            return None
        if reply != REPLY or self.audience != {reply.recipient}:
            return EgressAuthorizationRefusal("audience_denied")
        return FileAccess(self.files, allow_download=self.fallback_allowed)

    async def offer(self, reply):
        self.links.append(reply)
        return "https://private.invalid/authorized/7"

    def reopen(self, *, limit=2**30):
        return FileEgress(
            path=self.path,
            authorize=self.authorize,
            private_download=self.offer,
            senders={REPLY.sender_id: SlackFileSender(self.api, self.upload, max_file_bytes=limit)},
            health_sink=self.healthy.append,
            incident_sink=self.incidents.append,
            sleep=lambda _: asyncio.sleep(0),
        )


@pytest_asyncio.fixture
async def host(tmp_path):
    path = tmp_path / "files"
    ProactiveEgress.migrate_format(
        path=path,
        expected=ProactiveEgress.inspect_format(path=path),
        binding=EgressMigrationBinding("1" * 64, "2" * 64, "3" * 64),
    )
    host = Host(path)
    async with (
        httpx.AsyncClient(
            transport=host.slack,
            base_url="https://slack.com/",
            headers={"Authorization": "Bearer synthetic"},
        ) as api,
        httpx.AsyncClient(transport=host.slack) as upload,
    ):
        host.api = prepare_httpx_client(api)
        host.upload = prepare_httpx_client(upload)
        yield host


@pytest.mark.parametrize("binary", [False, True])
async def test_restart_hold_release_and_identical_replay(host, binary):
    if binary:
        host.files.filename = "original.blend"
        host.files.sources = ()
        host.files.content = bytes(range(256)) * 4097
    # A closed work order is correlation only. Delivery uses independent
    # current access by the issuer, without a specialist's temporary grant.
    host.held = True
    output = host.reopen().queue(REPLY)
    after_restart = host.reopen()
    await after_restart.outbox.recover_pending(previous_dispatches_quiesced=True)
    assert after_restart.outbox.status(output_id=output).delivery_state == "queued"
    assert after_restart.outbox.attempt_count(output_id=output) == 0
    assert not host.files.reads and not host.slack.admissions
    host.held = False
    first, second = await asyncio.gather(after_restart.send(REPLY), host.reopen().send(REPLY))
    receipt = await host.reopen().send(REPLY)
    assert first.output_id == second.output_id == receipt.output_id == output
    assert receipt.part_states == ("sent",)
    assert receipt.provider_message_ids == ("F42",)
    assert host.slack.admissions == [
        {
            "filename": [host.files.filename],
            "length": [str(len(host.files.content))],
        }
    ]
    assert sum(host.slack.chunks) == len(host.files.content)
    assert max(host.slack.chunks) <= 262144
    assert host.slack.digest == hashlib.sha256(host.files.content).hexdigest()
    assert len(host.slack.publications) == 1
    shared = host.slack.publications[0]
    assert json.loads(shared.pop("files")[0]) == [{"id": "F42", "title": host.files.filename}]
    assert shared == {
        "channel_id": ["D1"],
        "thread_ts": ["100.01"],
        "initial_comment": ["Completed totals"],
    }
    assert not host.links and not host.slack.messages
    for changed in (
        {"recipient": "U2"},
        {"thread_id": "101.01"},
        {"conversation_id": "G1"},
        {"file": replace(REPORT, revision=2)},
        {"caption": "changed"},
    ):
        with pytest.raises(ValueError, match="logical-key reuse"):
            await host.reopen().send(replace(REPLY, **changed))
    assert len(host.slack.publications) == 1
    db = host.path.read_bytes()
    assert b"synthetic" not in db and host.files.content not in db and b"report.csv" not in db


@pytest.mark.parametrize("change", ["source", "recipient", "file", "deliver"])
@pytest.mark.parametrize("limit", [1, 2**30])
async def test_revocation_after_restart_before_release_is_terminal(host, change, limit):
    host.held = True
    queued = await host.reopen(limit=limit).send(REPLY)
    assert queued.delivery_state == "queued"
    recovered = host.reopen(limit=limit)
    if change == "source":
        host.files.granted.remove(SOURCES[1])
    elif change == "recipient":
        host.audience.add("U2")
    elif change == "file":
        host.files.revoked = True
    else:
        host.files.rights = ("read",)
    host.held = False
    await recovered.outbox.recover_pending(previous_dispatches_quiesced=True)
    assert recovered.outbox.status(output_id=queued.output_id).delivery_state == "refused"
    host.files = Files()
    host.audience = {REPLY.recipient}
    assert (await host.reopen(limit=limit).send(REPLY)).delivery_state == "refused"
    assert not host.links and not host.slack.admissions
    assert not host.slack.publications and not host.slack.messages


async def test_revocation_during_staging_prevents_publication(host):
    host.slack.after_staging = lambda: host.files.granted.discard(SOURCES[0])
    assert (await host.reopen().send(REPLY)).delivery_state == "refused"
    assert len(host.slack.admissions) == 1
    assert not host.slack.publications and not host.links


@pytest.mark.parametrize("case", ["loss", "mismatch"])
async def test_unknown_never_resends_or_falls_back_and_late_evidence_is_correlated(host, case):
    setattr(host.slack, case, True)
    unknown = await host.reopen().send(REPLY)
    assert unknown.delivery_state == "unknown"
    assert unknown.uncertain_attempts[0].attempt == 1
    current = host.reopen(limit=1)
    await current.outbox.recover_pending(previous_dispatches_quiesced=True)
    assert await current.send(REPLY) == unknown
    assert len(host.slack.publications) == 1 and not host.links
    receipt = {
        "output_id": unknown.output_id,
        "issuer_id": REPLY.issuer_id,
        "part_index": 0,
        "attempt": 1,
        "provider_message_id": "F42",
    }
    for invalid in ({"attempt": 2}, {"issuer_id": "other"}, {"part_index": 1}):
        with pytest.raises(ValueError):
            current.outbox.reconcile_acceptance(**(receipt | invalid))
    status = current.outbox.reconcile_acceptance(**receipt)
    assert status.delivery_state == "provider_accepted"
    assert status.uncertain_attempts == unknown.uncertain_attempts
    assert status.provider_message_ids == ("F42",)
    assert await host.reopen().send(REPLY) == status
    assert len(host.slack.publications) == 1 and not host.links


async def test_private_fallback_requires_live_authority_at_redemption(host):
    current = host.reopen(limit=1)
    status = await current.send(REPLY)
    assert status.provider_message_ids == ("101.05",)
    assert await host.reopen().send(REPLY) == status
    assert host.links == [REPLY] and not host.slack.admissions and not host.files.reads
    assert len(host.slack.messages) == 1
    message = host.slack.messages[0]
    assert message["text"] == "Completed totals\nhttps://private.invalid/authorized/7"
    assert message["thread_ts"] == REPLY.thread_id and message["channel"] == REPLY.conversation_id
    assert message["unfurl_links"] is message["unfurl_media"] is False
    assert b"private.invalid" not in host.path.read_bytes()
    with pytest.raises(PermissionError):
        await current.open_download(REPLY, authenticated_recipient="U2")
    version, stream = await current.open_download(REPLY, authenticated_recipient="U1")
    assert version.file == REPORT
    assert b"".join([chunk async for chunk in stream]) == host.files.content
    host.files.granted.clear()
    with pytest.raises(PermissionError):
        await current.open_download(REPLY, authenticated_recipient="U1")


async def test_no_fallback_without_explicit_release_permission(host):
    host.fallback_allowed = False
    assert (await host.reopen(limit=1).send(REPLY)).delivery_state == "refused"
    assert not host.links and not host.slack.messages and not host.files.reads


@pytest.mark.parametrize("failure", ["corrupt", "rejected", "invalid_stage"])
async def test_staging_failure_exhausts_bounded_budget_without_sharing(host, failure):
    if failure == "corrupt":
        host.files.corrupt = True
    elif failure == "rejected":
        host.slack.reject_staging = True
    else:
        host.slack.upload_url = "https://other.invalid/upload/slot"
    status = await host.reopen().send(REPLY)
    assert status.delivery_state == "failed"
    assert len(host.slack.admissions) == 4
    assert not host.slack.publications and not host.links


async def test_crash_after_acceptance_before_saving_receipt(host, monkeypatch):
    owner = host.reopen()
    update = owner.outbox._update_part

    def lose_receipt(*args, **kwargs):
        if kwargs["state"] == "sent":
            raise OSError("injected receipt write failure")
        return update(*args, **kwargs)

    monkeypatch.setattr(owner.outbox, "_update_part", lose_receipt)
    with pytest.raises(OSError, match="injected"):
        await owner.send(REPLY)
    assert len(host.slack.publications) == 1
    recovered = host.reopen(limit=1)
    await recovered.outbox.recover_pending(previous_dispatches_quiesced=True)
    status = await recovered.send(REPLY)
    assert status.delivery_state == "unknown"
    assert status.uncertain_attempts[0].reason == "result_lost"
    assert len(host.slack.publications) == 1 and not host.links


async def test_open_download_cannot_rebind_or_create_a_new_output(host):
    owner = host.reopen(limit=1)
    with pytest.raises(PermissionError):
        await owner.open_download(REPLY, authenticated_recipient="U1")
    assert (
        owner.outbox.find_output(issuer_id=REPLY.issuer_id, logical_key=REPLY.logical_key) is None
    )
    await owner.send(REPLY)
    with pytest.raises(PermissionError):
        await owner.open_download(replace(REPLY, recipient="U2"), authenticated_recipient="U2")
    assert not host.files.reads


async def test_100_mib_csv_uses_bounded_requests_and_provider_chunks(host):
    # No 100 MiB fixture, request or mock transport buffer.
    block = b"tea,125\n" * 32768
    count = 400
    expected = hashlib.sha256()
    for _ in range(count):
        expected.update(block)

    class Statement(Files):
        async def stat(self, file):
            return replace(
                await super().stat(file),
                filename="statement.csv",
                size_bytes=len(block) * count,
                sha256=expected.hexdigest(),
            )

        async def read_range(self, file, offset, length):
            assert file == REPORT and length == len(block)
            assert offset == len(self.reads) * len(block)
            self.reads.append((offset, length))
            return block

    host.files = Statement()
    receipt = await host.reopen().send(REPLY)
    assert receipt.part_states == ("sent",)
    assert len(host.files.reads) == count
    assert host.slack.chunks == [262144] * count
    assert host.slack.admissions == [{"filename": ["statement.csv"], "length": ["104857600"]}]
    assert host.slack.digest == expected.hexdigest()
    assert len(host.slack.publications) == 1 and not host.links
    assert host.path.stat().st_size < len(block)


async def test_host_denial_before_reservation_is_final(host):
    async def denied(reply):
        raise PermissionError

    host.authorize = denied
    owner = host.reopen()
    status = await owner.send(REPLY)
    assert status.delivery_state == "refused"
    assert owner.outbox.attempt_count(output_id=status.output_id) == 0
    assert not host.slack.admissions and not host.links
