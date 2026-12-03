"""The facts of an input (``input_facts``) and the urgent notice of a keyed
send (``send(..., idempotency_key=..., notice="urgent")``).

A keyed send marked urgent is the operator's urgent notice: the member's next
turn takes it first and names it. ``input_facts`` reads, for an input named
as ``send_status`` names it, whether the input is such a notice and whether a
turn showed it, and whether the member acknowledged it. A gateway that
predates the notice would ignore the field and send ordinary work, so the SDK
refuses a notice, typed, unless the gateway advertises ``meta/input_facts``,
the read that ships with it.
"""
import asyncio

import pytest

from meerkat_meta import (
    CapabilityUnavailableError,
    InputFact,
    InputFacts,
    InputFactsResult,
    KeyedSendResult,
)
from meerkat_meta.runtime import MetaRuntime

from .test_identity_first_turn_tickets import _make_runtime

RECEIPT = {
    "delivery_id": "delivery-1",
    "committed_at_ms": 1_761_000_000_000,
    "status": {"state": "admitted", "session_id": "session-1", "input_id": "input-1"},
}
TOLD_AT = "2026-12-01T09:00:00Z"
ACKNOWLEDGED_AT = "2026-12-01T09:00:05Z"

FACTS = {
    "told": {
        "notice": {"state": "told", "at": TOLD_AT},
        "acknowledged": {"state": "not_acknowledged"},
    },
    "acknowledged": {
        "notice": {"state": "told", "at": TOLD_AT},
        "acknowledged": {"state": "acknowledged", "at": ACKNOWLEDGED_AT},
    },
    "ordinary": {
        "notice": {"state": "none"},
        "acknowledged": {"state": "not_acknowledged"},
    },
    "withheld": {
        "notice": {"state": "not_known"},
        "acknowledged": {"state": "not_known"},
    },
    # What a later gateway may answer: a state and members this SDK does not
    # know, and a fact it does not carry.
    "later": {
        "notice": {"state": "expired", "at": TOLD_AT, "by": "operator"},
        "seen_by": ["desk"],
    },
}


class NoticeTransport:
    """Answers like a gateway that serves urgent notices when ``notices`` is
    set, and like one that serves keyed sends without them otherwise."""

    def __init__(self, *, notices: bool, steer: bool = False):
        self.calls: list[dict] = []
        self.request_timeout = 60.0
        self.notices = notices
        self.steer = steer

    def sent(self, method: str) -> list[dict]:
        return [call["params"] for call in self.calls if call.get("method") == method]

    async def send_async(self, request, *, timeout=None):
        await asyncio.sleep(0)
        self.calls.append(request)
        method = request.get("method")
        params = request.get("params") or {}
        if method == "meta/capabilities":
            methods = ["meta/send", "meta/status_identity", "meta/send_status"]
            if self.notices:
                methods.append("meta/input_facts")
            result = {
                "contract_version": "0.6.0",
                "methods": methods,
                "feature_capabilities": ["keyed_send_handling_mode"] if self.steer else [],
                "loaded_modules": [],
            }
        elif method == "meta/send":
            result = {"continuation": RECEIPT} if "idempotency_key" in params else {"fencing_token": 1}
        elif method == "meta/input_facts":
            result = {"facts": FACTS.get(params["input_id"])}
        else:
            result = {}
        return {"jsonrpc": "2.0", "id": request.get("id"), "result": result}

    def is_running(self):
        return True

    def start(self):
        pass

    def stop(self):
        pass

    def set_callback_handler(self, handler):
        pass


@pytest.mark.asyncio
async def test_input_facts_reads_a_notice_told_then_acknowledged():
    transport = NoticeTransport(notices=True)
    runtime: MetaRuntime = _make_runtime(transport)

    told = await runtime.input_facts("librarian", "session-1", "told")
    acknowledged = await runtime.input_facts("librarian", "session-1", "acknowledged")

    assert isinstance(told, InputFactsResult)
    assert isinstance(told.facts, InputFacts)
    assert (told.facts.notice.state, told.facts.notice.at) == ("told", TOLD_AT)
    assert (told.facts.acknowledged.state, told.facts.acknowledged.at) == (
        "not_acknowledged",
        None,
    )
    assert acknowledged.facts is not None
    assert (acknowledged.facts.acknowledged.state, acknowledged.facts.acknowledged.at) == (
        "acknowledged",
        ACKNOWLEDGED_AT,
    )
    assert transport.sent("meta/input_facts") == [
        {"identity": "librarian", "session_id": "session-1", "input_id": "told"},
        {"identity": "librarian", "session_id": "session-1", "input_id": "acknowledged"},
    ]


@pytest.mark.asyncio
async def test_input_facts_reads_ordinary_work_a_withheld_copy_and_an_unknown_input():
    transport = NoticeTransport(notices=True)
    runtime: MetaRuntime = _make_runtime(transport)

    ordinary = await runtime.input_facts("librarian", "session-1", "ordinary")
    withheld = await runtime.input_facts("librarian", "session-1", "withheld")
    unknown = await runtime.input_facts("librarian", "session-1", "no-such-input")

    assert ordinary.facts is not None and ordinary.facts.notice.state == "none"
    assert ordinary.facts.acknowledged.state == "not_acknowledged"
    assert withheld.facts is not None
    assert (withheld.facts.notice.state, withheld.facts.acknowledged.state) == (
        "not_known",
        "not_known",
    )
    assert unknown.facts is None, "the session holds no such input"


@pytest.mark.asyncio
async def test_input_facts_keeps_a_state_it_does_not_know_and_never_fails_on_an_added_member():
    transport = NoticeTransport(notices=True)
    runtime: MetaRuntime = _make_runtime(transport)

    later = await runtime.input_facts("librarian", "session-1", "later")

    assert later.facts is not None
    assert later.facts.notice.state == "expired", "a state this SDK does not know is kept as sent"
    assert later.facts.notice.raw == {"state": "expired", "at": TOLD_AT, "by": "operator"}
    assert later.facts.acknowledged == InputFact(), "a fact the answer does not carry is not known"
    assert later.facts.acknowledged.state == "not_known"
    assert later.facts.raw["seen_by"] == ["desk"]


def test_an_input_fact_reads_malformed_wire_values_as_not_known():
    assert InputFact.from_dict(None) == InputFact()
    assert InputFact.from_dict({"state": 7}).state == "not_known"
    assert InputFact.from_dict({"state": "told", "at": 12}).at is None
    assert InputFactsResult.from_dict({}).facts is None
    assert InputFactsResult.from_dict({"facts": None}).facts is None


@pytest.mark.asyncio
async def test_the_agent_handle_forwards_the_notice_and_the_facts_read():
    transport = NoticeTransport(notices=True)
    runtime: MetaRuntime = _make_runtime(transport)
    agent = runtime.agent("librarian")

    sent = await agent.send("Stop the rollout.", idempotency_key="urgent-1", notice="urgent")
    await agent.input_facts(sent.status.session_id, "told")

    assert isinstance(sent, KeyedSendResult)
    assert transport.sent("meta/send") == [
        {
            "identity": "librarian",
            "content": "Stop the rollout.",
            "idempotency_key": "urgent-1",
            "notice": "urgent",
        }
    ]
    assert transport.sent("meta/input_facts") == [
        {"identity": "librarian", "session_id": "session-1", "input_id": "told"}
    ]


@pytest.mark.asyncio
async def test_a_keyed_send_without_a_notice_sends_as_before():
    transport = NoticeTransport(notices=False)
    runtime: MetaRuntime = _make_runtime(transport)

    await runtime.send("librarian", "Ingest item 1.", idempotency_key="item-1")
    await runtime.agent("librarian").send("Ingest item 1.", idempotency_key="item-1")

    assert transport.sent("meta/send") == [
        {"identity": "librarian", "content": "Ingest item 1.", "idempotency_key": "item-1"}
    ] * 2, "no notice field is sent, and the notice's capability is not asked for"


@pytest.mark.asyncio
async def test_a_gateway_that_does_not_serve_notices_refuses_a_notice_typed():
    transport = NoticeTransport(notices=False)
    runtime: MetaRuntime = _make_runtime(transport)

    with pytest.raises(CapabilityUnavailableError) as refused:
        await runtime.send(
            "librarian", "Stop the rollout.", idempotency_key="urgent-2", notice="urgent"
        )

    assert refused.value.method == "meta/send"
    assert refused.value.data == {"requires": "meta/input_facts"}
    assert transport.sent("meta/send") == [], "nothing is sent as ordinary work"


@pytest.mark.asyncio
@pytest.mark.parametrize(
    ("extra", "match"),
    [
        ({}, "idempotency_key"),
        ({"idempotency_key": "urgent-3", "handling_mode": "steer"}, "steer"),
    ],
)
async def test_a_notice_without_a_key_or_with_a_steer_is_refused_before_any_call(extra, match):
    transport = NoticeTransport(notices=True, steer=True)
    runtime: MetaRuntime = _make_runtime(transport)

    with pytest.raises(ValueError, match=match):
        await runtime.send("librarian", "Stop the rollout.", notice="urgent", **extra)

    assert transport.calls == [], "refused before any call"
