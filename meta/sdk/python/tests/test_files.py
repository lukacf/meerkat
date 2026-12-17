"""Launch-mob HTTP wire tests. The server retains no file bodies."""

from __future__ import annotations

import hashlib
import io
import json
import threading
import tracemalloc
from http.server import BaseHTTPRequestHandler, HTTPServer
from uuid import uuid4

import pytest

from meerkat_meta import (
    FileClient,
    FileIntegrityError,
    FilePrincipal,
    FileRevision,
    FileServiceError,
    FileUpload,
    FileUploadInterrupted,
    FileVersion,
    MetaRuntime,
)
from meerkat_meta.errors import (
    CapabilityUnavailableError,
    ContractMismatchError,
    NotConnectedError,
)
from meerkat_meta.runtime import _MobView

FILE = FileRevision("launch", "sample", 1)
OTHER = FileRevision("launch", "report", 1)
OWNER = FilePrincipal("human", "owner", "example")
FINANCE = FilePrincipal("shared_agent", "finance", "example")
UP = FileUpload(str(uuid4()), 1, 0)
LIMITS = {
    "max_chunk_bytes": 262144,
    "max_file_bytes": 2**28,
    "max_owner_bytes": 2**30,
    "max_total_bytes": 2**33,
}
TOKEN = "test-file-session"
pytestmark = pytest.mark.asyncio


def version(size, sha256, **changes):
    return dict(
        {
            "file": FILE.to_dict(),
            "filename": "report.csv",
            "media_type": "text/csv",
            "detected_media_type": None,
            "size_bytes": size,
            "sha256": sha256,
            "owner": OWNER.to_dict(),
            "created_at_ms": 123,
            "expires_at_ms": None,
            "access_expires_at_ms": None,
            "sources": [],
            "origin": "upload",
            "rights": ["read", "derive"],
            "can_delete": True,
            "can_manage_grants": True,
            "can_create_version": True,
        },
        **changes,
    )


@pytest.fixture
def gateway():
    """Run the real transport over loopback, intercept requests at the HTTP boundary."""
    errors = []

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_POST(self):
            try:
                assert self.headers["Authorization"] == "Bearer " + TOKEN
                assert self.path.startswith("/console/files/v1/")
                route = self.path.removeprefix("/console/files/v1/")
                data = self.rfile.read(int(self.headers["Content-Length"]))
                if route.startswith("chunks/"):
                    assert self.headers["Content-Type"] == "application/octet-stream"
                    assert 0 < len(data) <= LIMITS["max_chunk_bytes"]
                else:
                    assert self.headers["Content-Type"] == "application/json"
                    assert len(data) <= 65536
                    data = json.loads(data)
                    assert "owner" not in data and "requester" not in data
                reply = server.reply(route, data)
                if reply is None:
                    # Simulate a lost response after the server accepted the request.
                    return
                status, value = reply if isinstance(reply, tuple) else (200, reply)
            except (AssertionError, KeyError, ValueError, TypeError, StopIteration) as exc:
                errors.append(exc)
                status, value = 500, {"code": "fixture", "message": "unexpected call"}
            raw = isinstance(value, bytes)
            body = value if raw else json.dumps(value).encode()
            self.send_response(status)
            self.send_header(
                "Content-Type", "application/octet-stream" if raw else "application/json"
            )
            self.send_header("Content-Length", str(len(body)))
            if status == 307:
                self.send_header("Location", "/console/files/v1/redirected")
            self.end_headers()
            self.wfile.write(body)

    with HTTPServer(("127.0.0.1", 0), Handler) as server:
        thread = threading.Thread(target=server.serve_forever, args=(0.01,), daemon=True)
        thread.start()
        runtime = MetaRuntime(None)
        server.url = f"http://127.0.0.1:{server.server_port}"
        runtime.set_rust_http_base(server.url)
        server.client = runtime.files(bearer_token=TOKEN)
        try:
            yield server
        finally:
            server.shutdown()
            thread.join()
        if errors:
            raise errors[0]


async def stream(*blocks):
    for block in blocks:
        yield block


async def test_bounded_transfer_and_exact_ranges(gateway):
    # Distinct first and last records make a wrong byte offset observable.
    chunk = LIMITS["max_chunk_bytes"]
    block = b"a,12345\n" * (chunk // 8)
    client = gateway.client

    async def transfer(size):
        op = str(uuid4())
        digest = hashlib.sha256()
        received = 0
        requested = 0
        committed = None
        upload = vars(UP).copy()

        def sample(offset, length):
            data = block[:length]
            if offset == 0:
                data = b"b" + data[1:]
            if offset + length == size:
                data = data[:-2] + b"6\n"
            return data

        def reply(route, body):
            nonlocal received, requested, committed
            if route == "limits":
                return LIMITS
            if route == "begin":
                assert body == {
                    "filename": "report.csv",
                    "size_bytes": size,
                    "media_type": "text/csv",
                    "operation_id": op,
                }
                return upload
            if route == "status":
                return {"status": "uploading", "upload": upload}
            if route.startswith("chunks/"):
                assert route == f"chunks/{UP.upload_id}/1/{received}"
                digest.update(body)
                received += len(body)
                upload["offset"] = received
                return upload
            if route == "finalize":
                assert body == {
                    "upload_id": UP.upload_id,
                    "attempt": 1,
                    "size_bytes": size,
                    "sha256": digest.hexdigest(),
                }
                assert received == size
                committed = version(size, digest.hexdigest())
                return committed
            if route == "stat":
                return committed
            assert route == "range" and body["file"] == FILE.to_dict()
            assert body["length"] <= chunk
            requested += body["length"]
            return sample(body["offset"], body["length"])

        gateway.reply = reply

        async def source():
            for offset in range(0, size, chunk):
                yield sample(offset, chunk)

        tracemalloc.start()
        try:
            receipt = await client.upload_stream(
                source(),
                filename="report.csv",
                media_type="text/csv",
                size_bytes=size,
                operation_id=op,
            )
            assert receipt.file == FILE and receipt.owner == OWNER
            assert await client.read_range(FILE, 0, 65536) == sample(0, 65536)
            assert await client.read_range(FILE, size - 65536, 65536) == sample(size - 65536, 65536)
            assert requested == 131072
            count = 0
            async for data in client.download(FILE):
                assert data == sample(count, len(data))
                count += len(data)
            assert count == size and requested == size + 131072
            return tracemalloc.get_traced_memory()[1]
        finally:
            tracemalloc.stop()

    small = await transfer(1 << 20)
    large = await transfer(100 << 20)
    print(f"Peak traced bytes for 1 and 100 MiB: {small}, {large}")
    assert large < small + 4 * 1024 * 1024


async def test_committed_replay_checks_even_opaque_local_bytes(gateway, tmp_path):
    data = bytes(range(256))
    path = tmp_path / "file.blend"
    path.write_bytes(data)
    op = str(uuid4())
    media_type = "application/octet-stream"
    receipt = version(
        len(data),
        hashlib.sha256(data).hexdigest(),
        filename=path.name,
        media_type=media_type,
    )

    def reply(route, body):
        if route == "limits":
            return LIMITS
        if route == "begin":
            assert body == {
                "filename": path.name,
                "media_type": media_type,
                "size_bytes": len(data),
                "operation_id": op,
            }
            return dict(vars(UP), offset=len(data))
        assert route == "status"
        return {"status": "committed", "version": receipt}

    gateway.reply = reply
    actual = await gateway.client.upload(path, media_type=media_type, operation_id=op)
    assert actual == FileVersion.from_dict(receipt)
    path.write_bytes(data[::-1])
    with pytest.raises(FileIntegrityError):
        await gateway.client.upload(path, media_type=media_type, operation_id=op)


async def test_interruption_requires_explicit_reconciliation(gateway):
    client = gateway.client
    intent = {
        "filename": "x",
        "media_type": "test/data",
        "size_bytes": 3,
        "operation_id": str(uuid4()),
    }
    observed = dict(vars(UP), offset=1)

    def reply(route, body):
        if route == "limits":
            return LIMITS
        if route == "begin":
            assert body == intent
            return observed
        if route == "status":
            return {"status": "uploading", "upload": observed}
        if route == "restart":
            assert body == {"upload_id": UP.upload_id, "attempt": 1}
            return dict(vars(UP), attempt=2)
        if route == "cancel":
            assert body == {"upload_id": UP.upload_id, "attempt": 2}
            return {"cancelled": True}
        assert route == "chunks/" + UP.upload_id + "/2/0"
        return dict(observed, attempt=1)  # stale attempt

    gateway.reply = reply
    with pytest.raises(FileUploadInterrupted) as exc:
        await client.upload_stream(stream(b"abc"), **intent)
    next_attempt = await client.restart(exc.value.upload)
    with pytest.raises(ContractMismatchError):
        await client.append(next_attempt, b"x")
    await client.cancel(next_attempt)
    for name in ("expired", "cancelled", "verifying"):
        gateway.reply = lambda route, body, name=name: {"status": name}
        state = await client.status(UP.upload_id)
        assert state.status == name and state.version is None and state.upload is None
    gateway.reply = lambda route, body: {"status": "future_state"}
    with pytest.raises(ContractMismatchError):
        await client.status(UP.upload_id)


async def test_lifecycle_permissions_and_server_owned_facts(gateway):
    client = gateway.client
    data = version(0, hashlib.sha256().hexdigest(), derived=[OTHER.to_dict()])
    grant = {
        "grant_id": "grant",
        "grantee": FINANCE.to_dict(),
        "rights": ["read"],
        "expires_at_ms": 200,
    }
    op = str(uuid4())
    requests = iter(
        [
            ("member", {"member": "team:finance"}, {"principal": FINANCE.to_dict()}),
            ("list", {"limit": 1}, {"files": [data], "next_cursor": FILE.to_dict()}),
            (
                "versions",
                {"file": FILE.to_dict(), "after": FILE.to_dict()},
                {"files": [], "next_cursor": None},
            ),
            (
                "share",
                {
                    "file": FILE.to_dict(),
                    "operation_id": op,
                    "grantee": FINANCE.to_dict(),
                    "rights": ["read"],
                    "expires_at_ms": 200,
                },
                grant,
            ),
            ("grants", {"file": FILE.to_dict()}, {"grants": [grant]}),
            ("revoke", {"file": FILE.to_dict(), "grant_id": "grant"}, {"revoked": True}),
            ("delete", {"file": FILE.to_dict()}, {"deleted": False}),
            (
                "usage",
                {},
                {
                    "logical_bytes": 0,
                    "physical_bytes": None,
                    "pending_bytes": 5,
                    "reclaimable_bytes": 0,
                },
            ),
        ]
    )

    def reply(route, body):
        expected, params, response = next(requests)
        assert (route, body) == (expected, params)
        return response

    gateway.reply = reply
    principal = await client.member("team:finance")
    assert principal == FINANCE
    page = await client.list(limit=1)
    assert page.files[0].derived == (OTHER,)
    assert (await client.versions(FILE, after=page.next_cursor)).next_cursor is None
    actual = await client.share(
        FILE, principal, rights=["read"], expires_at_ms=200, operation_id=op
    )
    assert await client.grants(FILE) == (actual,)
    await client.revoke(FILE, actual.grant_id)
    with pytest.raises(ContractMismatchError):
        await client.delete(FILE)
    usage = await client.usage()
    assert usage.physical_bytes is None and usage.pending_bytes == 5


async def test_no_redirect_no_implicit_authority_and_refusal_codes(gateway):
    with pytest.raises(NotConnectedError):
        MetaRuntime(None).files(bearer_token=TOKEN)
    with pytest.raises(CapabilityUnavailableError):
        _MobView(MetaRuntime(None), "other").files(bearer_token=TOKEN)
    for invalid in ("", "token\nextra", "b token"):
        with pytest.raises(ValueError):
            FileClient(gateway.url, bearer_token=invalid)

    def reply(route, body):
        assert route == "stat"
        return 307, {"code": "redirect", "message": "cannot redirect"}

    gateway.reply = reply
    with pytest.raises(FileServiceError) as exc:
        await gateway.client.stat(FILE)
    assert exc.value.status == 307 and exc.value.service_code is None
    gateway.reply = lambda route, body: (403, {"code": "denied", "message": "not allowed"})
    with pytest.raises(FileServiceError) as exc:
        await gateway.client.read_range(FILE, 0, 16)
    assert exc.value.status == 403 and exc.value.code == exc.value.service_code == "denied"
    assert TOKEN not in str(exc.value)


async def test_malformed_responses_and_changed_bytes_fail(gateway):
    client = gateway.client
    record = version(4, hashlib.sha256(b"safe").hexdigest())
    for change in (
        {"size_bytes": False},
        {"can_delete": 1},
        {"rights": ["invented"]},
        {"file": OTHER.to_dict()},
        {"owner": {"kind": "human", "id": "test"}},
    ):
        gateway.reply = lambda route, body, change=change: dict(record, **change)
        with pytest.raises(ContractMismatchError):
            await client.stat(FILE)
    gateway.reply = lambda route, body: {"stat": record, "limits": LIMITS, "range": b"evil"}[route]
    with pytest.raises(FileIntegrityError):
        async for _ in client.download(FILE):
            pass
    with pytest.raises(ContractMismatchError):
        await client.read_range(FILE, 0, 8)
    with pytest.raises(ContractMismatchError):
        await client.read_range(FILE, 0, 3)
    with pytest.raises(ValueError):
        await client.read_range(FILE, 0, 1 << 30)


async def test_begin_notification_failure_stops_before_transfer(gateway):
    actual = []

    def reply(route, body):
        actual.append(route)
        if route == "limits":
            return LIMITS
        assert route == "begin"
        return vars(UP)

    def remember(upload):
        assert upload == UP
        actual.append("remember")
        raise RuntimeError("persistence failed")

    gateway.reply = reply
    with pytest.raises(RuntimeError, match="persistence failed"):
        await gateway.client.upload_stream(
            stream(b"a"),
            filename="x",
            media_type="test/data",
            size_bytes=1,
            operation_id=str(uuid4()),
            on_begin=remember,
        )
    assert actual == ["limits", "begin", "remember"]


async def test_existing_blob_retrieval_keeps_its_json_rpc_shape(monkeypatch):
    runtime = MetaRuntime(None)
    blob = {"data": "cG5n", "media_type": "image/png", "size": 3}

    async def rpc(method, params):
        assert method == "meta/blob/get" and params == {"blob_id": "sha256:abc"}
        return blob

    monkeypatch.setattr(runtime, "_rpc", rpc)
    assert await runtime.mob_handle().get_blob("sha256:abc") == blob


async def test_overlong_or_short_source_cannot_finalize(gateway):
    client = gateway.client
    intent = {
        "filename": "input",
        "media_type": "test/data",
        "size_bytes": 3,
        "operation_id": str(uuid4()),
    }

    def reply(route, body):
        if route == "limits":
            return LIMITS
        if route == "begin":
            return vars(UP)
        assert route == "status"
        return {"status": "uploading", "upload": vars(UP)}

    gateway.reply = reply
    for block in (b"", b"four"):
        with pytest.raises(FileIntegrityError):
            await client.upload_stream(stream(block), **intent)


async def test_transport_ambiguity_has_no_automatic_retry(gateway):
    from meerkat_meta.errors import TransportError

    calls = []

    def lost(route, body):
        calls.append((route, body))

    gateway.reply = lost
    with pytest.raises(TransportError, match="outcome unknown"):
        await gateway.client.delete(FILE)
    assert calls == [("delete", {"file": FILE.to_dict()})]


async def test_send_keeps_a_reference_separate_and_never_implies_a_grant(gateway):
    op = str(uuid4())

    def reply(route, body):
        assert route == "send"
        assert body == {
            "member": "finance",
            "expected_member": FINANCE.to_dict(),
            "message": "Review",
            "files": [FILE.to_dict()],
            "operation_id": op,
        }
        return {
            "interaction_id": "op-1",
            "identity": "finance",
            "input_frame_id": "frame-1",
            "cursor": "console:3",
            "status": "dispatching",
        }

    gateway.reply = reply
    receipt = await gateway.client.send("finance", "Review", [FILE], op, expected_member=FINANCE)
    assert receipt.status == "dispatching" and receipt.conversation_id is None
    gateway.reply = lambda route, body: (403, {"code": "denied", "message": "denied"})
    with pytest.raises(FileServiceError):
        await gateway.client.send("finance", "Review", [OTHER], str(uuid4()))


async def test_order_writes_and_reads_keep_the_exact_file_evidence(monkeypatch):
    from meerkat_meta import (
        WorkOrderFileResult,
        WorkOrderFiles,
        WorkOrderOffer,
        WorkOrderRead,
    )

    runtime = MetaRuntime(None)
    sent = []

    async def rpc(method, params):
        sent.append((method, params))
        return {"outcome": "conflict"}

    monkeypatch.setattr(runtime, "_rpc", rpc)
    handle = runtime.mob_handle()
    terms = WorkOrderFiles(
        (FILE,), ("read", "derive"), 777, OWNER, "reconcile", True, grant_temporary=True
    )
    assignment = WorkOrderOffer.assign("finance", "Review", terms={"note": "today"}, files=terms)
    await handle.workgraph_orders_offer("request", assignment)
    offered = sent[0][1]["terms"]
    assert offered == {
        "note": "today",
        "files": {
            "inputs": [FILE.to_dict()],
            "rights": ["read", "derive"],
            "expires_at_ms": 777,
            "return_to": OWNER.to_dict(),
            "purpose": "reconcile",
            "result_required": True,
            "grant_temporary": True,
        },
    }
    with pytest.raises(ValueError, match="only once"):
        WorkOrderOffer.assign("finance", "Review", terms=offered, files=terms)
    result = WorkOrderFileResult(OTHER, "evidence", str(uuid4()))
    await handle.workgraph_orders_close(
        "done",
        "order",
        2,
        "completed",
        evidence=["evidence"],
        file_result=result,
    )
    closure = sent[1][1]
    assert closure["evidence"] == [{"kind": "item", "evidence_id": "evidence"}]
    assert closure["file_result"] == result.to_dict()
    order = WorkOrderRead.from_dict({"id": "order", "terms": offered, "closure": closure})
    assert order.files == terms and order.file_result == result
    withheld = WorkOrderRead.from_dict({"id": "order", "files_unavailable": True})
    assert withheld.files_unavailable and withheld.files is None and withheld.file_result is None
    basic = WorkOrderOffer.assign("finance", "Review")
    assert "terms" not in basic.to_dict()


async def test_verifying_replay_retries_only_matching_finalization(gateway):
    payload = b"receipt"
    digest = hashlib.sha256(payload).hexdigest()

    def reply(route, body):
        if route == "limits":
            return LIMITS
        if route == "begin":
            return dict(vars(UP), offset=len(payload))
        if route == "status":
            return {"status": "verifying"}
        assert route == "finalize"
        assert body == {
            "upload_id": UP.upload_id,
            "attempt": UP.attempt,
            "size_bytes": len(payload),
            "sha256": digest,
        }
        return version(len(payload), digest)

    gateway.reply = reply
    result = await gateway.client.upload_stream(
        stream(payload),
        filename="report.csv",
        media_type="text/csv",
        size_bytes=len(payload),
        operation_id=str(uuid4()),
    )
    assert result.file == FILE


async def test_binary_handles_need_no_seek_and_support_partial_writes(gateway):
    data = b"abcde" * 70000
    digest = hashlib.sha256(data).hexdigest()
    receipt = version(len(data), digest)

    class Source(io.BytesIO):
        def read(self, n=-1):
            assert 0 < n <= LIMITS["max_chunk_bytes"]
            return super().read(n)

        def seek(self, *args):
            raise AssertionError("not seekable")

    class Sink(io.BytesIO):
        def write(self, chunk):
            return super().write(chunk[:4096])

    def reply(route, body):
        if route == "limits":
            return LIMITS
        if route == "begin":
            return vars(UP)
        if route == "status":
            return {"status": "uploading", "upload": vars(UP)}
        if route.startswith("chunks/"):
            offset = int(route.split("/")[-1])
            assert body == data[offset : offset + len(body)]
            return dict(vars(UP), offset=offset + len(body))
        if route == "range":
            start = body["offset"]
            return data[start : start + body["length"]]
        assert route in ("stat", "finalize")
        return receipt

    gateway.reply = reply
    source = Source(data)
    target = Sink()
    stored = await gateway.client.upload_from(
        source,
        filename="report.csv",
        media_type="text/csv",
        size_bytes=len(data),
        operation_id=str(uuid4()),
    )
    assert await gateway.client.download_to(stored.file, target) == stored
    assert target.getvalue() == data and not source.closed


async def test_derived_output_requires_exact_sources_including_on_replay(gateway):
    data = b"checked"
    intent = {
        "filename": "report.csv",
        "media_type": "text/csv",
        "operation_id": str(uuid4()),
        "size_bytes": len(data),
    }
    receipt = version(len(data), hashlib.sha256(data).hexdigest(), sources=[OTHER.to_dict()])

    def reply(route, body):
        if route == "limits":
            return LIMITS
        if route == "begin_result":
            assert body == dict(intent, sources=[OTHER.to_dict()])
            return dict(vars(UP), offset=len(data))
        assert route == "status"
        return {"status": "committed", "version": receipt}

    gateway.reply = reply
    with pytest.raises(ValueError):
        await gateway.client.begin(**intent, sources=[])
    with pytest.raises(ValueError):
        await gateway.client.begin(**intent, sources=[OTHER], expected_head=FILE)
    result = await gateway.client.upload_from(io.BytesIO(data), **intent, sources=[OTHER])
    assert result.sources == (OTHER,)
    receipt["sources"] = []
    with pytest.raises(ContractMismatchError):
        await gateway.client.upload_from(io.BytesIO(data), **intent, sources=[OTHER])


@pytest.mark.parametrize("refusal", ["too_large", "owner_quota", "total_quota"])
async def test_refused_reservation_never_consumes_source(gateway, refusal):
    def reply(route, body):
        if route == "limits":
            return LIMITS
        assert route == "begin"
        return (413 if refusal == "too_large" else 507), {"code": refusal, "message": "refused"}

    async def source():
        pytest.fail("a refused transfer read its source")
        yield b""

    gateway.reply = reply
    with pytest.raises(FileServiceError) as error:
        await gateway.client.upload_stream(
            source(),
            filename="opaque",
            media_type="application/octet-stream",
            size_bytes=10,
            operation_id=str(uuid4()),
        )
    assert error.value.service_code == refusal


async def test_revocation_between_ranges_stops_download(gateway):
    requests = []

    def reply(route, body):
        if route == "stat":
            return version(8, hashlib.sha256(b"abcdabcd").hexdigest())
        if route == "limits":
            return dict(LIMITS, max_chunk_bytes=4)
        assert route == "range"
        requests.append(body["offset"])
        if body["offset"] == 0:
            return b"abcd"
        return 404, {"code": "not_found", "message": "unavailable"}

    gateway.reply = reply
    staged = io.BytesIO()
    with pytest.raises(FileServiceError) as error:
        await gateway.client.download_to(FILE, staged)
    assert error.value.service_code == "not_found"
    assert requests == [0, 4] and staged.tell() == 4
