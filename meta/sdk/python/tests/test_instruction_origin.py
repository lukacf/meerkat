"""Private stdio archive protocol with the real callback handoff and a fake peer."""

import asyncio
import hashlib
import json
from concurrent.futures import ThreadPoolExecutor
from contextvars import ContextVar
from copy import deepcopy
from threading import BoundedSemaphore, Event

import pytest

from meerkat_meta import _instruction_origin as origin
from meerkat_meta._transport import PersistentTransport
from meerkat_meta.agent_builder import CallbackDispatcher
from meerkat_meta.decisions import _enter_tool_callback, _leave_tool_callback
from meerkat_meta.errors import DecideInsideToolCallbackError, RpcError, TransportError
from meerkat_meta.runtime import IdentitiesHandle, MetaRuntime

pytestmark = pytest.mark.asyncio

WORDS = "  Privé.\n"
PERSON = {
    "kind": "human",
    "id": "author",
    "qualification": {"kind": "qualified", "trust_domain_id": "example.test"},
}
SOURCE = {
    "speaker": PERSON,
    "channel": "private",
    "message_id": "17",
    "message_revision": "2",
    "authored_at": "2026-11-05T09:01:02Z",
    "body_bytes": len(WORDS.encode()),
    "content_sha256": "sha256:" + hashlib.sha256(WORDS.encode()).hexdigest(),
}
PRIOR = "sha256:" + "a" * 64
DIGEST = "sha256:" + "b" * 64
SAVE = {
    "name": "editor",
    "request_id": "r.1",
    "expected_spec_digest": PRIOR,
    "source": SOURCE,
    "include_forks": True,
    "words": WORDS,
}
EDIT = {
    "operation_id": "host." + "c" * 32 + ".r.1",
    "request_digest": DIGEST,
    "requester": {"kind": "host", "surface": "rpc"},
    "previous_spec_revision": 3,
    "previous_spec_digest": PRIOR,
    "source": SOURCE,
    "mob_id": "mob-b",
    "incarnation": "5190c998-bcad-4b1e-8ccb-d7cc93e4a2db",
    "member": {"identity": "editor", "generation": 0},
    "life": "0.0",
    "session_id": "7330bfe9-5724-467e-9681-ac3e31247887",
    "spec_revision": 4,
    "spec_digest": DIGEST,
    "target_generation": 8,
    "applied": {
        "namespace": "meerkat.identity.instructions",
        "key": "editor",
        "revision": 2,
        "content_sha256": DIGEST,
        "body_bytes": 30,
    },
}
LINK = {"edit": EDIT, "receipt_digest": DIGEST}
CHANGE = {
    "outcome": "done",
    "operation_id": EDIT["operation_id"],
    "agents": [
        {
            "name": "editor",
            "state": "committed",
            "spec_revision": 4,
            "spec_digest": DIGEST,
            "session_id": EDIT["session_id"],
            "instructions": {"kind": "applies_at_next_run"},
        }
    ],
}
DISCLOSE = {"action": "disclose", "reader": PERSON, "link": LINK}
YES = {"accepted": True}
NO = {"accepted": False}


class Peer(PersistentTransport):
    def __init__(self):
        super().__init__("unused")
        rt = MetaRuntime.__new__(MetaRuntime)
        rt._dispatcher = CallbackDispatcher()
        rt._transport = self
        self.dispatcher = rt._dispatcher
        self.api = IdentitiesHandle(rt)
        self.requests = asyncio.Queue()
        self.serial = 0

    async def send_async(self, request, **_kwargs):
        result = asyncio.get_running_loop().create_future()
        self.requests.put_nowait((request, result))
        return await result

    async def request(self, coro, method):
        task = asyncio.create_task(coro)
        request, reply = await asyncio.wait_for(self.requests.get(), 2)
        assert request["method"] == f"meta/identity/instruction_origin/{method}"
        return task, request, reply

    async def callback(self, req, event, **overrides):
        self.serial += 1
        msg = {
            "jsonrpc": "2.0",
            "method": "meta/instruction_origin/archive",
            "id": f"cb-origin-{self.serial}-{req['id']}",
            "params": deepcopy(event),
            **overrides,
        }
        scheduled = self._hand_on_callback(
            msg,
            process=self._process,
            handler=self.dispatcher.handle_callback,
            loop=asyncio.get_running_loop(),
        )
        return await asyncio.wrap_future(scheduled)

    def verify(self, archive):
        return self.api.instruction_origin_verify(
            reader=PERSON, link=LINK, archive=archive
        )


def response(req, result):
    return {"jsonrpc": "2.0", "id": req["id"], "result": result}


@pytest.mark.parametrize("retained", [False, True])
async def test_commit_and_archive_are_independent(retained):
    peer, events = Peer(), []

    def host(event):
        events.append(deepcopy(event))
        assert WORDS.strip() not in json.dumps(event, ensure_ascii=False)
        event.clear()
        return YES if retained or len(events) == 1 else NO

    task, req, reply = await peer.request(
        peer.api.instruction_origin_reserve(**SAVE, archive=host), "reserve"
    )
    assert req["params"] == SAVE
    reserve = {"action": "reserve", "edit": EDIT}
    commit = {"action": "committed", "link": LINK}
    assert await peer.callback(req, reserve) == YES
    assert await peer.callback(req, commit, id=f"cb-origin-1-{req['id']}") == NO
    assert await peer.callback(req, commit) == (YES if retained else NO)
    assert await peer.callback(req, commit) == NO
    expected = {"change": CHANGE, "pending": LINK if retained else None}
    reply.set_result(response(req, expected))
    assert await task == expected
    assert await peer.callback(req, reserve) == NO
    assert events == [reserve, commit]
    assert not peer.dispatcher._instruction_origins


@pytest.mark.parametrize("revision,linked", [(6, False), (6, True), (3, False)])
async def test_only_an_unlinked_commit_may_advance_past_the_reservation(
    revision, linked
):
    peer = Peer()
    task, req, reply = await peer.request(
        peer.api.instruction_origin_reserve(**SAVE, archive=lambda _: YES), "reserve"
    )
    assert await peer.callback(req, {"action": "reserve", "edit": EDIT}) == YES
    if linked:
        assert await peer.callback(req, {"action": "committed", "link": LINK}) == YES
    change = deepcopy(CHANGE)
    change["agents"][0]["spec_revision"] = revision
    result = {"change": change, "pending": LINK if linked else None}
    reply.set_result(response(req, result))
    if revision > EDIT["spec_revision"] and not linked:
        assert await task == result
    else:
        with pytest.raises(RpcError):
            await task


async def test_completion_returns_only_the_acknowledged_link():
    peer = Peer()
    task, req, reply = await peer.request(
        peer.api.instruction_origin_complete(pending=LINK, archive=lambda _: YES),
        "complete",
    )
    assert req["params"] == {"pending": LINK}
    assert await peer.callback(req, {"action": "complete", "link": LINK}) == YES
    reply.set_result(response(req, {"link": {**LINK, "receipt_digest": PRIOR}}))
    with pytest.raises(RpcError):
        await task


@pytest.mark.parametrize(
    "change",
    [
        {"include_forks": False},
        {"include_forks": 1},
        {"words": WORDS.strip()},
        {"source": {**SOURCE, "words": WORDS}},
        {"source": {**SOURCE, "speaker": {"kind": "human", "id": "author"}}},
        {"source": {**SOURCE, "body_bytes": len(WORDS)}},
        {"archive": None},
    ],
)
async def test_no_implicit_opt_in_or_inferred_source(change):
    peer = Peer()
    with pytest.raises(ValueError) as error:
        await peer.api.instruction_origin_reserve(
            **{**SAVE, "archive": lambda _: YES, **change}
        )
    assert WORDS.strip() not in str(error.value)
    assert peer.requests.empty()


async def test_host_tool_cannot_install_archive():
    peer = Peer()
    token = _enter_tool_callback()
    try:
        with pytest.raises(DecideInsideToolCallbackError):
            await peer.verify(lambda _: YES)
    finally:
        _leave_tool_callback(token)
    assert peer.requests.empty()


@pytest.mark.parametrize(
    "decision",
    [
        None,
        True,
        {"accepted": 1},
        {"accepted": True, "words": WORDS},
        NO,
        RuntimeError(WORDS),
    ],
)
async def test_unsafe_host_results_are_denials_and_private(decision, caplog):
    peer = Peer()

    async def host(_event):
        if isinstance(decision, Exception):
            raise decision
        return decision

    task, req, reply = await peer.request(peer.verify(host), "verify")
    assert await peer.callback(req, DISCLOSE) == NO
    reply.set_result(response(req, {"verified": True}))
    with pytest.raises(RpcError) as error:
        await task
    assert WORDS.strip() not in str(error.value) + caplog.text


@pytest.mark.parametrize(
    "bad",
    [
        {"action": "complete", "link": LINK},
        {**DISCLOSE, "reader": {**PERSON, "id": "other"}},
        {**DISCLOSE, "link": {**LINK, "edit": {**EDIT, "words": WORDS}}},
        {
            **DISCLOSE,
            "link": {
                **LINK,
                "edit": {**EDIT, "member": {"identity": "editor", "generation": False}},
            },
        },
        {**DISCLOSE, "words": WORDS},
    ],
)
async def test_unrelated_callback_never_reaches_the_archive(bad):
    peer, events = Peer(), []
    task, req, reply = await peer.request(peer.verify(events.append), "verify")
    assert await peer.callback(req, bad) == NO
    reply.set_result(response(req, {"verified": True}))
    with pytest.raises(RpcError):
        await task
    assert events == []


async def test_concurrent_identical_requests_use_distinct_per_call_grants():
    peer, seen = Peer(), []

    async def yes(event):
        seen.append(event)
        return YES

    first, a, reply_a = await peer.request(peer.verify(yes), "verify")
    second, b, reply_b = await peer.request(peer.verify(lambda _: NO), "verify")
    assert a["id"] != b["id"]
    assert a["params"] == b["params"] == {"reader": PERSON, "link": LINK}
    assert await peer.callback(a, DISCLOSE, id="cb-1") == NO
    assert await peer.callback(a, DISCLOSE, jsonrpc="1.0") == NO
    assert await peer.callback(b, DISCLOSE) == NO
    assert await peer.callback(a, DISCLOSE) == YES
    assert await peer.callback(a, DISCLOSE) == NO
    reply_b.set_result(response(b, {"verified": True}))
    reply_a.set_result(response(a, {"verified": True}))
    assert await first == {"verified": True}
    with pytest.raises(RpcError):
        await second
    assert seen == [DISCLOSE]


async def test_cancellation_revokes_callback_even_while_it_is_running():
    peer, started = Peer(), asyncio.Event()

    async def slow(_event):
        started.set()
        try:
            await asyncio.Future()
        except asyncio.CancelledError:
            return YES

    task, req, _ = await peer.request(peer.verify(slow), "verify")
    callback = asyncio.create_task(peer.callback(req, DISCLOSE))
    await asyncio.wait_for(started.wait(), 2)
    task.cancel()
    with pytest.raises(asyncio.CancelledError):
        await task
    assert await asyncio.wait_for(callback, 2) == NO
    assert not peer.dispatcher._instruction_origins
    another, new_req, reply = await peer.request(peer.verify(lambda _: YES), "verify")
    assert await peer.callback(req, DISCLOSE) == NO
    assert await peer.callback(new_req, DISCLOSE) == YES
    reply.set_result(response(new_req, {"verified": True, "text": WORDS}))
    with pytest.raises(RpcError):
        await another


async def test_gateway_and_transport_errors_cannot_echo_archived_words():
    peer = Peer()
    task, req, reply = await peer.request(peer.verify(lambda _: YES), "verify")
    reply.set_result(
        {
            "jsonrpc": "2.0",
            "id": req["id"],
            "error": {
                "code": -32004,
                "message": WORDS,
                "data": {
                    "kind": "instruction_origin_sections_unsupported",
                    "detail": WORDS,
                },
            },
        }
    )
    with pytest.raises(RpcError) as error:
        await task
    assert error.value.data == {"kind": "instruction_origin_sections_unsupported"}
    assert WORDS.strip() not in str(error.value)
    task, _, reply = await peer.request(peer.verify(lambda _: YES), "verify")
    reply.set_exception(RuntimeError(WORDS))
    with pytest.raises(TransportError) as transport:
        await task
    assert transport.value.__context__ is None
    assert WORDS.strip() not in str(transport.value)
    assert not peer.dispatcher._instruction_origins


@pytest.mark.parametrize(
    "mismatch",
    [
        {"operation_id": EDIT["operation_id"] + "x"},
        {"previous_spec_digest": DIGEST},
        {"source": {**SOURCE, "message_revision": "3"}},
        {"requester": {"kind": "human", "principal": "unknown"}},
        {"applied": {**EDIT["applied"], "key": "someone-else"}},
    ],
)
async def test_reserve_binds_native_operation_and_source(mismatch):
    peer, seen = Peer(), []
    task, req, reply = await peer.request(
        peer.api.instruction_origin_reserve(**SAVE, archive=seen.append), "reserve"
    )
    assert (
        await peer.callback(req, {"action": "reserve", "edit": {**EDIT, **mismatch}})
        == NO
    )
    assert not seen
    reply.set_result(response(req, {"change": CHANGE, "pending": LINK}))
    with pytest.raises(RpcError):
        await task


async def test_mutated_commit_and_gateway_extras_cannot_escape():
    peer = Peer()
    task, req, reply = await peer.request(
        peer.api.instruction_origin_reserve(**SAVE, archive=lambda _: YES), "reserve"
    )
    assert await peer.callback(req, {"action": "reserve", "edit": EDIT}) == YES
    changed = {**LINK, "edit": {**EDIT, "target_generation": 9}}
    assert await peer.callback(req, {"action": "committed", "link": changed}) == NO
    leaking = {**CHANGE, "agents": [{**CHANGE["agents"][0], "words": WORDS}]}
    reply.set_result(response(req, {"change": leaking, "pending": None}))
    with pytest.raises(RpcError) as error:
        await task
    assert WORDS.strip() not in str(error.value)


async def test_sync_archive_progresses_with_one_default_worker_blocked_in_send_sync():
    context = ContextVar("host")
    loop = asyncio.get_running_loop()

    class OneWorkerPeer(Peer):
        send_async = PersistentTransport.send_async

        def send_sync(self, request, **_kwargs):
            # The reader thread has its own context. Its callback needs to
            # settle while this thread holds the only default worker.
            context.set("reader")
            callback = asyncio.run_coroutine_threadsafe(
                self.callback(request, DISCLOSE), loop
            )
            decision = callback.result(timeout=2)
            return response(request, {"verified": decision == YES})

    def host(event):
        assert event == DISCLOSE
        assert context.get() == "requester"
        assert origin.CALLBACK.get() == ("", 0.0)
        return YES

    loop.set_default_executor(ThreadPoolExecutor(max_workers=1))
    context.set("requester")
    assert await OneWorkerPeer().verify(host) == {"verified": True}


@pytest.mark.parametrize("cancel", [True, False])
async def test_queued_sync_archive_never_starts_after_revocation_or_expiry(
    monkeypatch, cancel
):
    peer, seen = Peer(), []
    queued, unblock = asyncio.Event(), Event()
    with ThreadPoolExecutor(max_workers=1) as pool:
        submit = pool.submit
        submit(unblock.wait, 3)

        def queue(*args, **kwargs):
            pending = submit(*args, **kwargs)
            queued.set()
            return pending

        monkeypatch.setattr(pool, "submit", queue)
        monkeypatch.setattr(origin, "_ARCHIVES", pool)
        task, req, reply = await peer.request(peer.verify(seen.append), "verify")
        callback = asyncio.create_task(peer.callback(req, DISCLOSE))
        try:
            await asyncio.wait_for(queued.wait(), 2)
            if cancel:
                task.cancel()
                with pytest.raises(asyncio.CancelledError):
                    await task
            else:
                # Time passed in the archive queue. Check again on the
                # worker even when the event loop has not fired its timer.
                expired = origin.monotonic() + 60
                monkeypatch.setattr(origin, "monotonic", lambda: expired)
        finally:
            unblock.set()
        assert await asyncio.wait_for(callback, 2) == NO
        if not cancel:
            reply.set_result(response(req, {"verified": True}))
            with pytest.raises(RpcError):
                await task
    assert not seen


async def test_cancelled_host_write_holds_its_slot_until_it_finishes(monkeypatch):
    peer, began, unblock = Peer(), asyncio.Event(), Event()
    loop = asyncio.get_running_loop()
    writes = []

    def host(event):
        loop.call_soon_threadsafe(began.set)
        unblock.wait(3)
        writes.append(event)
        return YES

    with ThreadPoolExecutor(max_workers=1) as pool:
        monkeypatch.setattr(origin, "_ARCHIVES", pool)
        monkeypatch.setattr(origin, "_SLOTS", BoundedSemaphore(1))
        task, req, _ = await peer.request(peer.verify(host), "verify")
        callback = asyncio.create_task(peer.callback(req, DISCLOSE))
        try:
            await asyncio.wait_for(began.wait(), 2)
            task.cancel()
            with pytest.raises(asyncio.CancelledError):
                await task
            assert await asyncio.wait_for(callback, 2) == NO
            other, req, reply = await peer.request(peer.verify(writes.append), "verify")
            assert await asyncio.wait_for(peer.callback(req, DISCLOSE), 2) == NO
            reply.set_result(response(req, {"verified": True}))
            with pytest.raises(RpcError):
                await other
            assert not writes
        finally:
            unblock.set()
    assert writes == [DISCLOSE]
