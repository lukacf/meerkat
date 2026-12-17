"""Joint Connect, SDK, Meta and WorkGraph acceptance against a local gateway.

Run at repository root with the two Python SDKs, pytest-asyncio, pytest-timeout
and HTTPX. No service credentials, hosted model or Slack account are used.

    META_GATEWAY_BIN=/path/to/rpc_gateway PYTHONPATH=.:connect/sdk/python/src:meta/sdk/python \
        python -m pytest -q connect/sdk/python/tests/test_files_joint_gateway.py
"""

from __future__ import annotations

import asyncio
import csv
import hashlib
import json
import os
import time
from collections import Counter
from contextlib import asynccontextmanager, closing
from dataclasses import replace
from pathlib import Path
from uuid import uuid4

import httpx
import pytest
from meerkat_meta import FileRevision, FileServiceError, Meta
from test_egress_topics import binding, managed
from test_file_egress import Slack

from meerkat_toolkit.connectors._httpx_stream import prepare_httpx_client
from meerkat_toolkit.frontend.attachments import AttachmentPart, AttachmentSource, PartPolicy
from meerkat_toolkit.frontend.egress import (
    EgressAuthorizationDecision,
    EgressAuthorizationRefusal,
    ProactiveEgress,
)
from meerkat_toolkit.frontend.file_egress import FileAccess, FileEgress, FileReply, SlackFileSender
from meerkat_toolkit.frontend.file_ingress import FileIngress, FileStream, IngressTarget
from meerkat_toolkit.frontend.inbox import InboxSourceProvenance, SQLiteChannelInbox

# Standalone Connect runs do not need the Meta source tree. A named binary
# means run the actual integration, even when its path is invalid.
GATEWAY = os.environ.get("META_GATEWAY_BIN")
if GATEWAY is None:
    pytest.skip(
        "Set META_GATEWAY_BIN for the local shared-files integration", allow_module_level=True
    )

from meta.sdk.python.tests import conftest as gateway_fixtures
from meta.sdk.python.tests.test_console_mcp_real_gateway import (
    _PERSON,
    _SIGNING_KEY,
    _sign_in_token,
)
from meta.sdk.python.tests.test_work_orders_real_gateway import (
    _config_toml,
    _mob_toml,
    _SteppingModel,
    _the_member_calls,
)

transport_factory = gateway_fixtures.keyless_gateway_transport
MOB = "connect-files"
OTHER = "stranger@example.test"
STATEMENT_SHA = "51b4be3900702b776222afa1d79e88026530176658721bf6eb665fbbfedd3716"
TOTALS = b"category,sum_minor\r\nAlpha,682665000\r\nBeta,-150186300\r\nGamma,5461320\r\n"
BINARY = b"BLENDER-v300" + bytes(range(256)) * 4097


async def statement():
    """The separately hashed 100 MiB fixture, in 400 bounded frames."""
    frame = bytearray(b"row_id,category,amount_minor,description,synthetic_record_label\n")
    groups = (("Alpha", 1250), ("Beta", -275), ("Gamma", 10))
    for index in range(1, 1_638_400):
        group, amount = groups[(index - 1) % 3]
        value = "invalid" if index in (1, 819_200, 1_638_399) else str(amount)
        prefix = f'{index},{group},{value},"item, {index}",'.encode("ascii")
        frame.extend(prefix.ljust(63, b"x") + b"\n")
        if len(frame) == 256 << 10:
            yield bytes(frame)
            frame.clear()
    assert not frame


async def chunks(data):
    for pos in range(0, len(data), 256 << 10):
        yield data[pos : pos + (256 << 10)]


@asynccontextmanager
async def gateway(root, model, transport, *, crash):
    mob = root / "mob.toml"
    config = root / "config.toml"
    mob.write_text(_mob_toml(MOB) + 'rust_bundles = ["shared_files"]\n')
    config.write_text(_config_toml(model.base_url))
    child = transport(GATEWAY)
    runtime = await (
        Meta.builder()
        .gateway(GATEWAY)
        .gateway_transport(child)
        .mob(str(mob))
        .meerkat_config(config)
        .persistent_state(str(root / "state"))
        .workgraph(True)
        .auth(
            {
                "provider": "jwt",
                "shared_secret": _SIGNING_KEY,
                "email_allowlist": [_PERSON, OTHER],
                "accounts": "personal",
            }
        )
        .build()
    )
    try:
        handle = runtime.mob_handle()
        for name in ("personal", "finance", "unrelated"):
            await handle.ensure_member(name, "worker")
        yield (
            handle,
            runtime.files(bearer_token=_sign_in_token()),
            runtime.files(bearer_token=_sign_in_token(OTHER)),
        )
        if crash:
            # Kill only the test-owned gateway after its durable effect. A
            # graceful shutdown could flush state lost in this window.
            process = child._process
            assert process.poll() is None
            process.kill()
            assert await asyncio.to_thread(process.wait, 10) != 0
    finally:
        await runtime.shutdown()


async def accept_input(root, files, model, binary):
    if binary:
        content = FileStream(
            "project.blend", "application/octet-stream", len(BINARY), chunks(BINARY)
        )
        caption = "Check preview support and return my unchanged file."
    else:
        content = FileStream("statement.csv", "text/csv", 100 << 20, statement())
        caption = "Compute totals by category and return a private report."
    source = AttachmentSource(
        "slack",
        "event-1",
        "U1",
        "D1",
        "100.01",
        caption,
        (AttachmentPart("p", content.media_type, content.size_bytes, filename=content.filename),),
    )
    provenance = InboxSourceProvenance(
        "channel",
        "slack",
        "svc:host",
        "workspace",
        "principal",
        source.sender_id,
        source.partition,
        "policy",
    )
    target = IngressTarget.for_source(
        source, provenance, part_id="p", agent_id="personal", account_id=_PERSON
    )

    def authorize(actual, provider):
        if actual != target or provider is not None:
            raise PermissionError
        return files

    inbox = SQLiteChannelInbox(path=root / "inbox.sqlite")
    ingress = FileIngress(inbox, authorize=authorize)
    offer = (
        None
        if binary
        else ingress.offer(
            target,
            expires_at_ms=int(time.time() * 1000) + 300_000,
            upload_url=lambda sid: "https://files.invalid/upload/" + sid,
        )
    )

    def admit():
        return inbox.attachments.admit(
            source,
            provenance,
            policies={"p": PartPolicy(20 << 20, offer and offer.url)},
            reply_sender="s",
            keep_caption=True,
        )

    pending = admit()
    assert pending.dispatch_id is None
    if binary:
        receipt = await ingress.channel(target, content)
    else:
        notices = []

        def send(*, thread_id, **kwargs):
            notices.append(dict(thread_id=thread_id, **kwargs))
            return {"outcome": "sent", "provider_message_id": "1"}

        out = managed(
            root / "notices",
            send,
            authorization_mode="enforced",
            authorize_delivery=lambda _: EgressAuthorizationDecision.ALLOWED,
        )
        assert "20,971,520" in pending.notice and offer.url in pending.notice
        notice = await inbox.attachments.deliver_notice(pending.key, out)
        assert notice.delivery_state == "provider_accepted"
        assert await inbox.attachments.deliver_notice(admit().key, out) == notice
        assert len(notices) == 1
        assert (notices[0]["recipient"], notices[0]["thread_id"]) == ("D1", "100.01")
        assert not model.requests
        with pytest.raises(PermissionError):
            ingress.target_for_session(
                offer.session_id, account_id=OTHER, sender_id=source.sender_id
            )
        bound = ingress.target_for_session(
            offer.session_id, account_id=_PERSON, sender_id=source.sender_id
        )
        receipt = await ingress.upload(bound, offer.session_id, content)
    assert receipt.dispatch_id == target.key and admit() == receipt
    assert inbox.event_count("channel", target.key) == 1
    envelope = inbox.event("channel", target.key).envelope
    assert (envelope["text"], envelope["thread_id"]) == (caption, source.thread_id)
    pin = FileRevision.from_dict(envelope["attachments"][0]["file"])
    version = await files.stat(pin)
    assert version.sha256 == (hashlib.sha256(BINARY).hexdigest() if binary else STATEMENT_SHA)
    assert version.size_bytes == content.size_bytes
    assert not model.requests
    return source, pin


async def inaccessible(client, pin):
    assert pin not in [entry.file for entry in (await client.list()).files]
    with pytest.raises(FileServiceError) as hidden:
        await client.stat(pin)
    assert hidden.value.code == "not_found"
    with pytest.raises(FileServiceError) as hidden:
        await client.read_range(pin, 0, 1)
    assert hidden.value.code == "not_found"


async def invoke(handle, model, member, step, tool, **arguments):
    raw = await _the_member_calls(handle, model, member, step, tool, arguments)
    result = json.loads(raw)
    assert "error" not in result and "code" not in result, (step, result)
    return result


async def delegate(handle, model, files, source, pin, binary, expires):
    caller = await files.member("personal")
    grant = await files.share(
        pin,
        caller,
        rights=["read", "reshare"] if binary else ["read", "derive", "reshare", "deliver"],
        expires_at_ms=expires,
        operation_id=str(uuid4()),
    )
    delivery = ("personal", source.caption, [pin], str(uuid4()))
    admitted = await files.send(*delivery, expected_member=caller)
    replay = await files.send(*delivery, expected_member=caller)
    assert replay.interaction_id == admitted.interaction_id
    assert admitted.identity == "personal"
    # Observe the actual first turn before a scripted tool request can
    # introduce any other reference into the transcript.
    async with asyncio.timeout(30):
        while not model.requests:
            await asyncio.sleep(0.05)
    assert source.caption in model.requests[0] and pin.artifact_id in model.requests[0]
    visible = await invoke(handle, model, "personal", "mine", "file_list")
    assert visible["caller"] == caller.to_dict()
    assert [item["file"] for item in visible["files"]] == [pin.to_dict()]
    terms = {
        "inputs": [pin.to_dict()],
        "rights": ["read"] if binary else ["read", "derive"],
        "grant_temporary": True,
        "result_required": not binary,
        "expires_at_ms": expires - 60_000,
        "return_to": visible["caller"],
        "purpose": "Check preview availability" if binary else "Compute totals",
    }
    request = {
        "kind": "assign",
        "input_key": "offer-to-finance",
        "acceptor": {"kind": "local", "key": {"kind": "agent", "id": f"mob/{MOB}/agent/finance"}},
        "subject": {"proposed": {"title": terms["purpose"]}},
        "terms": {"files": terms},
    }
    offer = await invoke(handle, model, "personal", "offer", "workgraph_order_offer", **request)
    assert offer["outcome"] == "committed"
    order = offer["receipt"]["order_id"]
    replay = await invoke(
        handle, model, "personal", "offer-again", "workgraph_order_offer", **request
    )
    assert (replay["outcome"], replay["receipt"]["order_id"]) == ("replayed", order)
    assert await files.grants(pin) == (grant,)
    accepted = await invoke(
        handle,
        model,
        "finance",
        "accept",
        "workgraph_order_accept",
        order_id=order,
        expected_version=offer["receipt"]["order_version"],
        input_key="accept",
        answer="full",
    )
    assert accepted["order"]["terms"]["files"] == terms
    return grant, accepted["receipt"]


async def finish(handle, model, accepted, result):
    item_id = accepted["item"]["item_id"]
    item = await handle.workgraph_get(item_id)
    evidence = {"kind": "finding", "id": "outcome"}
    if result is None:
        evidence["summary"] = "No preview available."
    else:
        evidence["summary"] = "1,638,399 records scanned, 3 invalid amounts excluded."
    await invoke(
        handle,
        model,
        "finance",
        "evidence",
        "workgraph_add_evidence",
        id=item_id,
        expected_revision=item.revision,
        evidence=evidence,
    )
    close = {
        "input_key": "close",
        "order_id": accepted["order_id"],
        "expected_version": accepted["order_version"],
        "outcome": "completed",
        "evidence_ids": ["outcome"],
        "result": evidence["summary"],
    }
    if result is not None:
        close["file_result"] = {
            "file": result["file"],
            "operation_id": result["operation_id"],
            "evidence_id": "outcome",
        }
    closed = await invoke(handle, model, "finance", "close", "workgraph_order_close", **close)
    assert closed["receipt"]["state"] == "closed"
    replay = await invoke(
        handle, model, "finance", "close-replay", "workgraph_order_close", **close
    )
    assert replay["outcome"] == "replayed"
    read = await invoke(
        handle, model, "personal", "read", "workgraph_order_get", order_id=accepted["order_id"]
    )
    assert read["order"]["closure"].get("file_result") == close.get("file_result")
    assert read["order"]["closure"]["result"] == evidence["summary"]


def finance_job(path, output_dir):
    """Example downstream program. The gateway knows nothing about its format."""
    amounts, counts = Counter(), Counter()
    invalid = 0
    with path.open(encoding="ascii", newline="") as input_file:
        records = csv.reader(input_file)
        assert next(records)[:3] == ["row_id", "category", "amount_minor"]
        for _, group, value, _, _ in records:
            try:
                amount = int(value)
            except ValueError:
                invalid += 1
                continue
            amounts[group] += amount
            counts[group] += 1
    assert counts == {"Alpha": 546_132, "Beta": 546_132, "Gamma": 546_132}
    assert invalid == 3 and sum(counts.values()) + invalid == 1_638_399
    report = output_dir / "totals.csv"
    with report.open("x", encoding="ascii", newline="") as output:
        writer = csv.writer(output)
        writer.writerow(["category", "sum_minor"])
        writer.writerows(sorted(amounts.items()))
    assert report.read_bytes() == TOTALS


async def checkout(root, handle, model, pin, order, binary):
    reference = {"file": pin.to_dict(), "work_order_id": order}
    # The host supplies a distinct existing private directory to this
    # qualified seat. A profile name or session ID cannot confer access.
    principal = (await invoke(handle, model, "finance", "who", "file_list"))["caller"]
    workspace = root / "private-finance"
    workspace.mkdir(mode=0o700)
    config = root / "state" / "file-workspaces.json"
    config.write_text(json.dumps([{"principal": principal, "host_root": str(workspace)}]))
    config.chmod(0o600)
    # A deliberate read is the only part of the file exposed to the model.
    chunk = await invoke(
        handle,
        model,
        "finance",
        "sample",
        "file_read",
        **reference,
        offset=0,
        length=12,
        encoding="utf8",
    )
    assert chunk["untrusted_data"] == ("BLENDER-v300" if binary else "row_id,categ")
    assert chunk["length"] == chunk["next_offset"] == 12 and chunk["eof"] is False
    data = await invoke(
        handle,
        model,
        "finance",
        "checkout",
        "file_checkout",
        **reference,
        operation_id=str(uuid4()),
    )
    path = Path(data["path"]).resolve()
    output_dir = Path(data["output_dir"]).resolve()
    assert path.is_relative_to(workspace) and output_dir.is_relative_to(workspace)
    assert path.name == ("input.blend" if binary else "input.csv")
    assert not path.stat().st_mode & 0o222
    with path.open("rb") as input_file:
        digest = hashlib.file_digest(input_file, "sha256").hexdigest()
    assert data["file"] == pin.to_dict() and digest == data["sha256"]
    if binary:
        assert digest == hashlib.sha256(BINARY).hexdigest()
        return None
    assert digest == STATEMENT_SHA
    await asyncio.to_thread(finance_job, path, output_dir)
    return {
        **reference,
        "checkout_id": data["checkout_id"],
        "filename": "totals.csv",
        "media_type": "text/csv",
        "operation_id": str(uuid4()),
    }


@pytest.mark.parametrize("mode", ["binary", "unknown", "statement", "revoke"])
async def test_shared_files_across_gateway_restarts(tmp_path, transport_factory, mode):
    binary = mode in {"binary", "unknown"}
    expires = int(time.time() * 1000) + 600_000
    out = tmp_path / "deliveries"
    ProactiveEgress.migrate_format(
        path=out, expected=ProactiveEgress.inspect_format(path=out), binding=binding()
    )
    slack = Slack()
    slack.loss = mode == "unknown"

    def reopen(*, crash=False):
        return gateway(tmp_path, model, transport_factory, crash=crash)

    async def authorize(candidate):
        if candidate != reply:
            return EgressAuthorizationRefusal("audience_denied")
        return None if held else FileAccess(files)

    def egress():
        return FileEgress(
            path=out,
            senders={"workspace": sender},
            authorize=authorize,
            health_sink=lambda _: None,
            incident_sink=lambda _: None,
        )

    with closing(_SteppingModel()) as model:
        async with reopen() as (handle, files, stranger):
            source, pin = await accept_input(tmp_path, files, model, binary)
            await inaccessible(stranger, pin)
            assert not (await handle.workgraph_list()).items
            grant, accepted = await delegate(handle, model, files, source, pin, binary, expires)
            order = accepted["order_id"]
            assert (await handle.workgraph_orders_get(order)).state == "accepted"

        # The handoff survives a restart and the worker sees the original revision.
        async with reopen(crash=mode == "statement") as (handle, files, stranger):
            assert (await handle.workgraph_orders_get(order)).state == "accepted"
            await inaccessible(stranger, pin)
            version = await invoke(
                handle,
                model,
                "finance",
                "inspect",
                "file_work_stat",
                file=pin.to_dict(),
                work_order_id=order,
            )
            assert version["file"] == pin.to_dict()
            assert version["rights"] == (["read"] if binary else ["read", "derive"])
            assert not version["can_create_version"] and not version["can_manage_grants"]
            result = None
            output = pin
            if not binary:
                newer = b"category,amount_minor\nAlpha,1\n"
                head = await files.upload_stream(
                    chunks(newer),
                    filename="statement.csv",
                    media_type="text/csv",
                    size_bytes=len(newer),
                    operation_id=str(uuid4()),
                    expected_head=pin,
                )
                assert (
                    head.file.artifact_id == pin.artifact_id and head.file.revision > pin.revision
                )
            request = await checkout(tmp_path, handle, model, pin, order, binary)
            if request is not None:
                result = await invoke(
                    handle, model, "finance", "register", "file_register_result", **request
                )
                assert (
                    result["operation_id"] == request["operation_id"]
                    and result["order_id"] == order
                )
                output = FileRevision.from_dict(result["file"])
                await inaccessible(files, output)

        # Reconcile a committed result before posting evidence. There can only
        # be one report for this operation, even after a lost response.
        async with (
            httpx.AsyncClient(
                transport=slack,
                base_url="https://slack.com/",
                headers={"Authorization": "Bearer synthetic"},
            ) as api,
            httpx.AsyncClient(transport=slack) as upload,
        ):
            sender = SlackFileSender(
                prepare_httpx_client(api),
                prepare_httpx_client(upload),
                max_file_bytes=20 << 20,
            )
            async with reopen(crash=mode == "revoke") as (handle, files, stranger):
                if not binary:
                    replay = await invoke(
                        handle, model, "finance", "resume", "file_register_result", **request
                    )
                    assert replay == result
                await finish(handle, model, accepted, result)
                if not binary:
                    report = await invoke(
                        handle, model, "personal", "report", "file_stat", file=result["file"]
                    )
                    assert report["sources"] == [pin.to_dict()] and report["work_order_id"] == order
                    assert report["sha256"] == hashlib.sha256(TOTALS).hexdigest()
                    await invoke(
                        handle,
                        model,
                        "personal",
                        "return",
                        "file_return_to_source",
                        file=result["file"],
                        operation_id=str(uuid4()),
                        expires_at_ms=expires - 60_000,
                    )
                    assert (await files.stat(pin)).derived == (output,)
                    assert (await files.stat(output)).sources == (pin,)
                await inaccessible(stranger, output)
                reply = FileReply(
                    issuer_id=_PERSON,
                    logical_key=order,
                    sender_id="workspace",
                    recipient=source.sender_id,
                    conversation_id=source.conversation,
                    thread_id=source.thread_id,
                    file=output,
                    caption="No preview available."
                    if binary
                    else "Totals, excluding three invalid amounts.",
                )
                held = True
                queued = await egress().send(reply)
                assert queued.delivery_state == "queued"
                assert not slack.admissions

            async with reopen() as (handle, files, stranger):
                assert (await handle.workgraph_orders_get(order)).state == "closed"
                assert [item.id for item in (await handle.workgraph_list()).items] == [
                    accepted["item"]["item_id"]
                ]
                denied = await _the_member_calls(
                    handle,
                    model,
                    "finance",
                    "after-close",
                    "file_work_stat",
                    {"file": pin.to_dict(), "work_order_id": order},
                )
                assert json.loads(denied)["code"] in ("denied", "not_found")
                for member in ("finance", "unrelated"):
                    page = await invoke(handle, model, member, f"list-{member}", "file_list")
                    assert page["files"] == []
                await inaccessible(stranger, output)
                if mode == "revoke":
                    await files.revoke(pin, grant.grant_id)
                    await inaccessible(files, output)
                    assert (await files.stat(pin)).derived == ()
                held = False
                await egress().outbox.recover_pending(previous_dispatches_quiesced=True)
                receipt = await egress().send(reply)
                assert receipt.output_id == queued.output_id
                assert await egress().send(reply) == receipt
                with pytest.raises(ValueError, match="logical-key reuse"):
                    await egress().send(replace(reply, recipient="U2"))
                if mode == "revoke":
                    assert receipt.delivery_state == "refused"
                    assert not slack.admissions and not slack.publications
                else:
                    if mode == "unknown":
                        assert receipt.delivery_state == "unknown"
                        assert receipt.uncertain_attempts[0].attempt == 1
                    else:
                        assert receipt.delivery_state == "provider_accepted"
                    assert len(slack.admissions) == len(slack.publications) == 1
                    assert slack.publications[0]["channel_id"] == [source.conversation]
                    assert slack.publications[0]["thread_ts"] == [source.thread_id]
                    assert slack.publications[0]["initial_comment"] == [reply.caption]
                    assert slack.admissions[0]["filename"] == [
                        "project.blend" if binary else "totals.csv"
                    ]
                    assert slack.digest == hashlib.sha256(BINARY if binary else TOTALS).hexdigest()
                    assert max(slack.chunks) <= 256 << 10
                    await files.revoke(pin, grant.grant_id)
                    if not binary:
                        await inaccessible(files, output)
                assert not slack.messages
        for prompt in model.requests:
            assert "category,amount_minor,description" not in prompt
            assert "QkxFTkRFUi12MzAwAAECAwQF" not in prompt
            assert "Alpha,invalid," not in prompt and "files.invalid/upload/" not in prompt


async def test_agent_loses_only_the_revoked_source_and_its_descendants(tmp_path, transport_factory):
    """Every input still needs access even when the report has its own grant."""
    with closing(_SteppingModel()) as model:
        async with gateway(tmp_path, model, transport_factory, crash=False) as (
            handle,
            files,
            stranger,
        ):
            member = await files.member("finance")

            async def upload(name, data, sources=None):
                item = await files.upload_stream(
                    chunks(data),
                    filename=name,
                    size_bytes=len(data),
                    media_type="application/octet-stream",
                    operation_id=str(uuid4()),
                    sources=sources,
                )
                return item.file

            async def share(pin):
                return await files.share(
                    pin,
                    member,
                    rights=["read"],
                    expires_at_ms=int(time.time() * 1000) + 300_000,
                    operation_id=str(uuid4()),
                )

            left = await upload("a.dat", b"left")
            right = await upload("b.dat", b"right")
            report = await upload("derived.dat", b"pair", [left, right])
            await share(left)
            grant = await share(right)
            await share(report)
            shown = await invoke(
                handle, model, "finance", "before", "file_stat", file=report.to_dict()
            )
            assert shown["sources"] == [left.to_dict(), right.to_dict()]
            await inaccessible(stranger, report)
            assert not (await handle.workgraph_list()).items

        async with gateway(tmp_path, model, transport_factory, crash=False) as (
            handle,
            files,
            stranger,
        ):
            await files.revoke(right, grant.grant_id)
            page = await invoke(handle, model, "finance", "after", "file_list")
            assert [entry["file"] for entry in page["files"]] == [left.to_dict()]
            metadata = await invoke(
                handle, model, "finance", "remaining", "file_stat", file=left.to_dict()
            )
            assert metadata["derived"] == []
            denied = await _the_member_calls(
                handle,
                model,
                "finance",
                "refused",
                "file_read",
                {"file": report.to_dict(), "offset": 0, "length": 1, "encoding": "base64"},
            )
            assert json.loads(denied)["code"] == "not_found"
            assert await files.read_range(report, 0, 4) == b"pair"
            await inaccessible(stranger, report)
