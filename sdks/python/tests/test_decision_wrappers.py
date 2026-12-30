"""Durable decision wrappers (`decision/*`) send the exact RPC literals with
snake_case params and pass the server's answer through. A server too old to
serve a method answers method not found, raised naming the method."""

from __future__ import annotations

import asyncio
import copy
import json
from collections.abc import Awaitable, Callable
from typing import Any

import pytest

from meerkat import MeerkatClient, MeerkatError
from meerkat.errors import meerkat_error_from_jsonrpc_code
from meerkat.generated.types import (
    DecisionPresentationRequest,
    WireCanonicalPart,
    WirePresentationLink,
)
from meerkat.streaming import _StdoutDispatcher

DECISION_ID = "decision:" + "fe421f09" * 8
SUBJECT_DIGEST = "sha256:" + "55c20681" * 8

DECISION = {
    "decision_id": DECISION_ID,
    "kind": "release",
    "subject_key": "build-7",
    "operation_id": "release:build-7",
    "request_digest": "sha256:" + "7c02a5ba" * 8,
    "requester": 'principal:["personal_agent","example.org","builder"]',
    "approver_id": "team:owners",
    "phase": "open",
    "stage": "human",
    "notice": "not_due",
    "deadline_at_ms": 1_761_739_200_000,
    "created_at_ms": 1_761_735_600_000,
    "subject_digest": SUBJECT_DIGEST,
    "renderer": "render.v1",
    "permit_issued": False,
    "revision": 1,
}

PRESENTATION = {
    "audience": {"kind": "approver", "approver_id": "team:owners"},
    "subject_digest": SUBJECT_DIGEST,
    "parts_shown": [{"index": 0, "count": 1, "part_digest": SUBJECT_DIGEST}],
    "channel_ref": "chat:owners",
    "message_ref": "message-1",
    "at_ms": 2_000,
}


def fake_client(
    results: dict[str, dict[str, Any]],
) -> tuple[MeerkatClient, list[tuple[str, dict[str, Any]]]]:
    client = MeerkatClient()
    calls: list[tuple[str, dict[str, Any]]] = []

    async def fake_request(method: str, params: dict[str, Any]) -> dict[str, Any]:
        calls.append((method, params))
        return results[method]

    client._request = fake_request  # type: ignore[assignment]
    return client, calls


@pytest.mark.asyncio
async def test_list_decisions_sends_only_the_filters_it_was_given() -> None:
    listing = {"decisions": [DECISION], "unreadable": [], "next_after": DECISION_ID}
    client, calls = fake_client({"decision/list": listing})

    assert await client.list_decisions() == listing
    result = await client.list_decisions(
        kind="release",
        phase="open",
        approver_id="team:owners",
        requester=DECISION["requester"],
        after=DECISION_ID,
        limit=50,
    )

    assert calls == [
        ("decision/list", {}),
        (
            "decision/list",
            {
                "kind": "release",
                "phase": "open",
                "approver_id": "team:owners",
                "requester": DECISION["requester"],
                "after": DECISION_ID,
                "limit": 50,
            },
        ),
    ]
    assert result == listing


@pytest.mark.asyncio
async def test_get_decision_asks_for_the_request_only_when_told() -> None:
    client, calls = fake_client({"decision/get": {"decision": DECISION}})

    assert await client.get_decision(DECISION_ID) == {"decision": DECISION}
    await client.get_decision(DECISION_ID, include_request=True)

    assert calls == [
        ("decision/get", {"decision_id": DECISION_ID}),
        ("decision/get", {"decision_id": DECISION_ID, "include_request": True}),
    ]


@pytest.mark.asyncio
async def test_decision_rendering_sends_its_part_size() -> None:
    rendering = {
        "decision_id": DECISION_ID,
        "rendering": "Release build 7 to production.",
        "renderer": "render.v1",
        "subject_digest": SUBJECT_DIGEST,
        "max_part_bytes": 16,
        "parts": [{"index": 0, "count": 2, "part_digest": SUBJECT_DIGEST}],
    }
    client, calls = fake_client({"decision/rendering": rendering})

    await client.decision_rendering(DECISION_ID)
    result = await client.decision_rendering(DECISION_ID, max_part_bytes=16)

    assert calls == [
        ("decision/rendering", {"decision_id": DECISION_ID}),
        ("decision/rendering", {"decision_id": DECISION_ID, "max_part_bytes": 16}),
    ]
    assert result == rendering


@pytest.mark.asyncio
async def test_present_decision_sends_the_presentation_unchanged() -> None:
    presented = dict(DECISION, first_presented_to_approver_at_ms=2_000)
    client, calls = fake_client({"decision/present": {"decision": presented}})

    result = await client.present_decision(DECISION_ID, PRESENTATION)

    assert calls == [
        (
            "decision/present",
            {"decision_id": DECISION_ID, "presentation": PRESENTATION},
        )
    ]
    assert result == {"decision": presented}


@pytest.mark.asyncio
async def test_present_decision_sends_a_mapping_as_it_is() -> None:
    # A mapping is the caller's own request object: it is sent itself, not a
    # copy, and nothing in it is read or left out. A member that is None stays,
    # where the typed form leaves an option that is None out.
    with_a_null = dict(PRESENTATION, link=None)
    client, calls = fake_client({"decision/present": {"decision": DECISION}})

    await client.present_decision(DECISION_ID, PRESENTATION)
    await client.present_decision(DECISION_ID, with_a_null)

    assert [method for method, _ in calls] == ["decision/present"] * 2
    assert calls[0][1]["presentation"] is PRESENTATION
    assert calls[1][1]["presentation"] is with_a_null
    assert calls[1][1]["presentation"]["link"] is None


def typed_presentation(**changes: Any) -> DecisionPresentationRequest:
    """``PRESENTATION`` as the generated request type."""
    members: dict[str, Any] = {
        "audience": {"kind": "approver", "approver_id": "team:owners"},
        "subject_digest": SUBJECT_DIGEST,
        "parts_shown": [
            WireCanonicalPart(index=0, count=1, part_digest=SUBJECT_DIGEST)
        ],
        "channel_ref": "chat:owners",
        "message_ref": "message-1",
        "at_ms": 2_000,
    }
    members.update(changes)
    return DecisionPresentationRequest(**members)


@pytest.mark.asyncio
async def test_present_decision_sends_a_typed_presentation_as_the_same_request() -> None:
    presented = dict(DECISION, first_presented_to_approver_at_ms=2_000)
    client, calls = fake_client({"decision/present": {"decision": presented}})
    typed = typed_presentation()

    result = await client.present_decision(DECISION_ID, typed)

    # The request is the one the mapping sends, and it is JSON as it stands:
    # nothing of the typed value is left in it.
    expected = {"decision_id": DECISION_ID, "presentation": PRESENTATION}
    assert calls == [("decision/present", expected)]
    assert json.loads(json.dumps(calls[0][1])) == expected
    # The two options were not given: they are left out, not sent as null.
    assert set(calls[0][1]["presentation"]) == set(PRESENTATION)
    assert result == {"decision": presented}
    # The caller's value is as it was built.
    assert typed == typed_presentation()


@pytest.mark.asyncio
async def test_present_decision_sends_the_options_of_a_typed_presentation() -> None:
    # A summary that showed no part, with the link it carried, for a
    # reviewer, and the part size the rendering was read with.
    reviewer = {
        "kind": "reviewer",
        "reviewer": 'principal:["personal_agent","example.org","reviewer"]',
    }
    link = {
        "reference": "https://example.org/decisions/1",
        "served_digest": SUBJECT_DIGEST,
    }
    client, calls = fake_client({"decision/present": {"decision": DECISION}})

    await client.present_decision(
        DECISION_ID,
        typed_presentation(
            audience=reviewer,
            parts_shown=[],
            link=WirePresentationLink(**link),
            max_part_bytes=4096,
        ),
    )

    expected = {
        "decision_id": DECISION_ID,
        "presentation": dict(
            PRESENTATION,
            audience=reviewer,
            parts_shown=[],
            link=link,
            max_part_bytes=4096,
        ),
    }
    assert calls == [("decision/present", expected)]
    assert json.loads(json.dumps(calls[0][1])) == expected


@pytest.mark.asyncio
async def test_withdraw_decision_names_only_the_decision() -> None:
    withdrawn = dict(DECISION, phase="withdrawn")
    client, calls = fake_client({"decision/withdraw": {"decision": withdrawn}})

    result = await client.withdraw_decision(DECISION_ID)

    assert calls == [("decision/withdraw", {"decision_id": DECISION_ID})]
    assert result == {"decision": withdrawn}


@pytest.mark.asyncio
async def test_an_unknown_phase_is_kept_raw() -> None:
    # The phase vocabulary is tolerant: a phase a later server sends reaches
    # the caller as the server wrote it, neither refused nor rewritten.
    archived = dict(DECISION, phase="archived")
    client, _ = fake_client(
        {
            "decision/list": {"decisions": [archived], "unreadable": []},
            "decision/get": {"decision": archived},
        }
    )

    listing = await client.list_decisions()
    read = await client.get_decision(DECISION_ID)

    assert listing == {"decisions": [dict(DECISION, phase="archived")], "unreadable": []}
    assert read == {"decision": dict(DECISION, phase="archived")}
    assert read["decision"]["phase"] == "archived"


EXECUTED = dict(
    DECISION,
    kind="grant.child",
    phase="executed",
    effect={"grant_id": DECISION_ID + "/approval-grant"},
)


@pytest.mark.asyncio
@pytest.mark.parametrize(
    "decision",
    [
        DECISION,
        EXECUTED,
        dict(EXECUTED, effect=dict(EXECUTED["effect"], issued_at_ms=3_000)),
    ],
    ids=["without_effect", "with_effect", "effect_with_an_unknown_field"],
)
async def test_a_decision_effect_reaches_the_caller_as_the_server_wrote_it(
    decision: dict[str, Any],
) -> None:
    # An executed decision may name its effect: a decision without one, one
    # with one, and one whose effect carries a field this SDK does not know
    # all reach the caller unchanged.
    expected = copy.deepcopy(decision)
    client, _ = fake_client(
        {
            "decision/get": {"decision": decision},
            "decision/list": {"decisions": [decision], "unreadable": []},
        }
    )

    read = await client.get_decision(DECISION_ID)
    listing = await client.list_decisions()

    assert read == {"decision": expected}
    assert listing == {"decisions": [expected], "unreadable": []}
    assert read["decision"].get("effect") == expected.get("effect")


DECISION_CALLS: list[tuple[str, Callable[[MeerkatClient], Awaitable[Any]]]] = [
    ("decision/list", lambda client: client.list_decisions()),
    ("decision/get", lambda client: client.get_decision(DECISION_ID)),
    ("decision/rendering", lambda client: client.decision_rendering(DECISION_ID)),
    (
        "decision/present",
        lambda client: client.present_decision(DECISION_ID, PRESENTATION),
    ),
    ("decision/withdraw", lambda client: client.withdraw_decision(DECISION_ID)),
]


def answering(error: MeerkatError) -> MeerkatClient:
    client = MeerkatClient()

    async def fake_request(method: str, params: dict[str, Any]) -> dict[str, Any]:
        raise error

    client._request = fake_request  # type: ignore[assignment]
    return client


@pytest.mark.asyncio
@pytest.mark.parametrize(
    ("method", "call"), DECISION_CALLS, ids=[method for method, _ in DECISION_CALLS]
)
async def test_a_server_without_the_method_is_named_in_the_error(
    method: str, call: Callable[[MeerkatClient], Awaitable[Any]]
) -> None:
    # The server answers method not found in its own words, without the
    # method's name: the SDK names the method and the server it needs.
    client = answering(meerkat_error_from_jsonrpc_code(-32601, None, "Method not found"))

    with pytest.raises(MeerkatError) as raised:
        await call(client)

    assert raised.value.code == "-32601"
    assert raised.value.message == (
        f"{method} needs a Meerkat 0.9.11 or newer server: Method not found"
    )
    assert str(raised.value) == raised.value.message


@pytest.mark.asyncio
@pytest.mark.parametrize(
    ("method", "call"), DECISION_CALLS, ids=[method for method, _ in DECISION_CALLS]
)
async def test_every_other_error_reaches_the_caller_unchanged(
    method: str, call: Callable[[MeerkatClient], Awaitable[Any]]
) -> None:
    unavailable = meerkat_error_from_jsonrpc_code(
        -32020, "CAPABILITY_UNAVAILABLE", "no durable decisions"
    )
    client = answering(unavailable)

    with pytest.raises(MeerkatError) as raised:
        await call(client)

    assert raised.value is unavailable


NOTICE = {
    "notice_id": "472e7eeb-5768-494e-9e4b-4193c676f0a3",
    "decision_id": DECISION_ID,
    "kind": "release",
    "event": "presented",
    "phase": "open",
    "approver_id": "operator",
    "requester": DECISION["requester"],
    "presentation": {
        "rendering": "Release build 7 to production.",
        "renderer": "render.v1",
        "subject_digest": SUBJECT_DIGEST,
        "parts": [{"index": 0, "count": 1, "part_digest": SUBJECT_DIGEST}],
    },
}


@pytest.mark.asyncio
async def test_a_decision_notice_is_dropped_never_buffered_as_a_session_event() -> None:
    """A stdio connection shows its operator each durable decision as a
    ``decision/notice``; this client has no handler for it and drops it,
    even while a stream waits for its session, when a session event that
    names none would be buffered."""
    reader = asyncio.StreamReader()
    dispatcher = _StdoutDispatcher(reader)
    dispatcher.subscribe_pending_stream(3)
    dispatcher.start()
    for line in (
        {"jsonrpc": "2.0", "method": "decision/notice", "params": NOTICE},
        # A sentinel response orders the assertions after the notice.
        {"jsonrpc": "2.0", "id": 7, "result": {}},
    ):
        reader.feed_data((json.dumps(line) + "\n").encode())
    await asyncio.wait_for(dispatcher.expect_response(7), timeout=1.0)
    # Read before the end of input, which empties every buffer.
    assert dispatcher._unmatched_buffer == {}
    assert dispatcher._event_queues == {}
    reader.feed_eof()
    await dispatcher.stop()
