"""The member inbox read (`mob/member_inbox`): the wrapper sends the exact RPC
literal, and its parser keeps a part's three states apart (observed, not
observed with its cause, hidden), keeps the words that may grow, and refuses
an answer whose part names none of the three."""

from __future__ import annotations

import copy
from typing import Any

import pytest

import meerkat
from meerkat import MeerkatClient, Mob
from meerkat.errors import MeerkatError, meerkat_error_from_jsonrpc_code
from meerkat.generated import types as generated_types
from meerkat.member_inbox import parse_member_inbox

METHOD = "mob/member_inbox"
CONTEXT = "Invalid mob/member_inbox response"
CLOCK = "2026-01-02T03:04:05.006Z"

SCOUT = {"kind": "member", "agent_identity": "scout"}

COMPLETE_ANSWER: dict[str, Any] = {
    "mob_id": "mob-1",
    "agent_identity": "desk",
    "completeness": "complete",
    "queued": {
        "state": "observed",
        "value": [
            {"from": SCOUT, "kind": "request", "interaction_id": "i-1", "queued_at": CLOCK}
        ],
    },
    "waiting": {
        "state": "observed",
        "value": [
            {
                "input_id": "in-1",
                "from": {"kind": "peer", "peer_id": "peer-1", "display_name": "Outside"},
                "phase": "queued",
                "admitted_at": CLOCK,
                "updated_at": CLOCK,
                "admission_sequence": 7,
            }
        ],
    },
    "running": {"state": "observed", "value": []},
    "delivered": {
        "state": "observed",
        "value": [
            {
                "from": SCOUT,
                "kind": "message",
                "interaction_id": "i-0",
                "queued_at": CLOCK,
                "delivered_at": CLOCK,
                "outcome": {"by": "runtime", "answer": "accepted"},
                "input_id": "in-0",
            },
            {"from": {"kind": "no_peer"}, "kind": "plain_event", "outcome": {"by": "control"}},
        ],
    },
    "ended": {
        "state": "observed",
        "value": [
            {
                "input_id": "in-0",
                "from": {"kind": "not_known"},
                "phase": "abandoned",
                "admitted_at": CLOCK,
                "updated_at": CLOCK,
                "admission_sequence": 6,
                "outcome": {
                    "outcome_type": "abandoned",
                    "reason": {"max_attempts_exhausted": {"attempts": 3}},
                },
            }
        ],
    },
    "senders": [
        {
            "from": SCOUT,
            "queued": {"state": "observed", "value": 1},
            "waiting": {"state": "observed", "value": 0},
            "running": {"state": "observed", "value": 0},
            "delivered_kept": {"state": "observed", "value": 1},
        }
    ],
}

RESTRICTED_ANSWER: dict[str, Any] = {
    "mob_id": "mob-1",
    "agent_identity": "desk",
    "completeness": "may_be_incomplete",
    "queued": {"state": "observed", "value": []},
    "waiting": {"state": "not_observed", "cause": "no_runtime_adapter"},
    "running": {"state": "not_observed", "cause": "no_runtime_adapter"},
    "delivered": {"state": "hidden"},
    "ended": {"state": "hidden"},
    "senders": [
        {
            "from": SCOUT,
            "queued": {"state": "observed", "value": 0},
            "waiting": {"state": "not_observed", "cause": "no_runtime_adapter"},
            "running": {"state": "not_observed", "cause": "no_runtime_adapter"},
            "delivered_kept": {"state": "hidden"},
        }
    ],
}

# A member that is not built: nothing was read, so the answer names no
# senders at all. An absent list is not an empty one.
UNREAD_ANSWER: dict[str, Any] = {
    "mob_id": "mob-1",
    "agent_identity": "desk",
    "completeness": "complete",
    "queued": {"state": "not_observed", "cause": "member_not_built"},
    "waiting": {"state": "not_observed", "cause": "member_not_built"},
    "running": {"state": "not_observed", "cause": "member_not_built"},
    "delivered": {"state": "not_observed", "cause": "member_not_built"},
    "ended": {"state": "not_observed", "cause": "member_not_built"},
}


def fake_client(
    result: dict[str, Any],
) -> tuple[MeerkatClient, list[tuple[str, dict[str, Any]]]]:
    client = MeerkatClient()
    calls: list[tuple[str, dict[str, Any]]] = []

    async def fake_request(method: str, params: dict[str, Any]) -> dict[str, Any]:
        calls.append((method, params))
        assert method == METHOD
        return copy.deepcopy(result)

    client._request = fake_request  # type: ignore[assignment]
    return client, calls


def mob_over(client: MeerkatClient) -> Mob:
    return Mob(client, "mob-1")


@pytest.mark.asyncio
async def test_the_wrapper_names_the_mob_and_the_member_and_no_caller() -> None:
    client, calls = fake_client(COMPLETE_ANSWER)

    await mob_over(client).member_inbox("desk")
    await mob_over(client).member_inbox("desk", ended_tail=4)
    await client.mob_member_inbox("mob-1", "desk", ended_tail=0)

    assert calls == [
        (METHOD, {"mob_id": "mob-1", "agent_identity": "desk"}),
        (METHOD, {"mob_id": "mob-1", "agent_identity": "desk", "ended_tail": 4}),
        (METHOD, {"mob_id": "mob-1", "agent_identity": "desk", "ended_tail": 0}),
    ]


@pytest.mark.asyncio
async def test_a_complete_answer_is_returned_row_by_row() -> None:
    client, _calls = fake_client(COMPLETE_ANSWER)

    inbox = await mob_over(client).member_inbox("desk")

    assert isinstance(inbox, generated_types.MobMemberInboxResult)
    assert inbox.mob_id == "mob-1"
    assert inbox.agent_identity == "desk"
    assert inbox.completeness == "complete"
    assert meerkat.member_inbox_is_complete(inbox) is True

    queued = meerkat.member_inbox_part_value(inbox.queued)
    assert queued == [
        meerkat.WireMemberInboxQueuedRow(
            from_=SCOUT, kind="request", interaction_id="i-1", queued_at=CLOCK
        )
    ]
    waiting = meerkat.member_inbox_part_value(inbox.waiting)
    assert waiting == [
        meerkat.WireMemberInboxInputRow(
            input_id="in-1",
            from_={"kind": "peer", "peer_id": "peer-1", "display_name": "Outside"},
            phase="queued",
            admitted_at=CLOCK,
            updated_at=CLOCK,
            admission_sequence=7,
            outcome=None,
        )
    ]
    # Observed and empty: an empty list, which is not "hidden" and not "unread".
    assert inbox.running == {"state": "observed", "value": []}
    assert meerkat.member_inbox_part_value(inbox.running) == []

    delivered = meerkat.member_inbox_part_value(inbox.delivered)
    assert [row.outcome for row in delivered] == [
        {"by": "runtime", "answer": "accepted"},
        {"by": "control"},
    ]
    assert delivered[0].input_id == "in-0"
    assert delivered[1].from_ == {"kind": "no_peer"}
    assert delivered[1].queued_at is None and delivered[1].delivered_at is None

    ended = meerkat.member_inbox_part_value(inbox.ended)
    assert ended[0].from_ == {"kind": "not_known"}
    # The runtime's own form of the end, kept whole.
    assert ended[0].outcome == {
        "outcome_type": "abandoned",
        "reason": {"max_attempts_exhausted": {"attempts": 3}},
    }

    assert inbox.senders == [
        meerkat.WireMemberInboxSenderCounts(
            from_=SCOUT,
            queued={"state": "observed", "value": 1},
            waiting={"state": "observed", "value": 0},
            running={"state": "observed", "value": 0},
            delivered_kept={"state": "observed", "value": 1},
        )
    ]


@pytest.mark.asyncio
async def test_hidden_and_unread_parts_are_neither_empty_nor_zero() -> None:
    client, _calls = fake_client(RESTRICTED_ANSWER)

    inbox = await mob_over(client).member_inbox("desk")

    assert inbox.completeness == "may_be_incomplete"
    assert meerkat.member_inbox_is_complete(inbox) is False
    # Observed and empty.
    assert meerkat.member_inbox_part_value(inbox.queued) == []
    # Not read: the cause is kept, and no value is made up.
    assert inbox.waiting == {"state": "not_observed", "cause": "no_runtime_adapter"}
    assert meerkat.member_inbox_part_value(inbox.waiting) is None
    # Hidden: no value either.
    assert inbox.delivered == {"state": "hidden"}
    assert inbox.ended == {"state": "hidden"}
    assert meerkat.member_inbox_part_value(inbox.delivered) is None
    assert inbox.senders[0].delivered_kept == {"state": "hidden"}
    assert meerkat.member_inbox_part_value(inbox.senders[0].delivered_kept) is None
    # A sender's count for a part that was not read is no number: it takes
    # the part's state, and its value is not zero.
    sender = inbox.senders[0]
    assert sender.queued == {"state": "observed", "value": 0}
    assert meerkat.member_inbox_part_value(sender.queued) == 0
    assert sender.waiting == {"state": "not_observed", "cause": "no_runtime_adapter"}
    assert sender.running == {"state": "not_observed", "cause": "no_runtime_adapter"}
    assert meerkat.member_inbox_part_value(sender.waiting) is None
    assert meerkat.member_inbox_part_value(sender.running) is None
    # The three states stay three.
    states = {
        name: getattr(inbox, name)["state"] for name in meerkat.MEMBER_INBOX_PARTS
    }
    assert states == {
        "queued": "observed",
        "waiting": "not_observed",
        "running": "not_observed",
        "delivered": "hidden",
        "ended": "hidden",
    }
    assert set(states.values()) == set(meerkat.MEMBER_INBOX_PART_STATES)


@pytest.mark.asyncio
async def test_an_inbox_that_was_not_read_names_no_senders() -> None:
    client, _calls = fake_client(UNREAD_ANSWER)

    inbox = await mob_over(client).member_inbox("desk")

    # No sender list at all: not an empty one.
    assert inbox.senders is None
    for name in meerkat.MEMBER_INBOX_PARTS:
        part = getattr(inbox, name)
        assert part == {"state": "not_observed", "cause": "member_not_built"}
        assert meerkat.member_inbox_part_value(part) is None
    # An empty list is another answer: senders were looked for, none was seen.
    looked = parse_member_inbox(
        {**copy.deepcopy(COMPLETE_ANSWER), "senders": []}, CONTEXT
    )
    assert looked.senders == []


def with_member(answer: dict[str, Any], path: list[Any], value: Any) -> dict[str, Any]:
    changed = copy.deepcopy(answer)
    target: Any = changed
    for key in path[:-1]:
        target = target[key]
    if value is ...:
        del target[path[-1]]
    else:
        target[path[-1]] = value
    return changed


@pytest.mark.parametrize(
    "path,value",
    [
        # A part that names no state, or one this SDK does not know.
        (["queued"], {"value": []}),
        (["queued"], {"state": "withheld"}),
        (["queued"], {"state": "withheld", "value": []}),
        (["delivered"], {"state": "Hidden"}),
        (["ended"], {"state": None}),
        (["running"], []),
        (["running"], None),
        (["waiting"], ...),
        # A state without what it carries.
        (["queued"], {"state": "observed"}),
        (["queued"], {"state": "observed", "value": None}),
        (["queued"], {"state": "observed", "value": {}}),
        (["waiting"], {"state": "not_observed"}),
        (["waiting"], {"state": "not_observed", "cause": 7}),
        # A count part.
        (["senders", 0, "delivered_kept"], {"state": "observed"}),
        (["senders", 0, "delivered_kept"], {"state": "observed", "value": -1}),
        (["senders", 0, "delivered_kept"], {"state": "observed", "value": True}),
        (["senders", 0, "delivered_kept"], {"state": "counted", "value": 1}),
        (["senders", 0, "delivered_kept"], ...),
        (["senders", 0, "queued"], "1"),
        # A sender's count is a part in one of the three states, never a
        # bare number: a bare number could be a zero said of an unread part.
        (["senders", 0, "queued"], 1),
        (["senders", 0, "waiting"], 0),
        (["senders", 0, "running"], 0),
        (["senders", 0, "waiting"], ...),
        (["senders", 0, "running"], {"state": "counted", "value": 0}),
        (["senders"], {}),
        (["senders"], "none"),
        # Rows.
        (["queued", "value", 0], "request"),
        (["queued", "value", 0, "from"], ...),
        (["queued", "value", 0, "from"], {"agent_identity": "scout"}),
        (["queued", "value", 0, "from"], {"kind": "member"}),
        (["queued", "value", 0, "kind"], 7),
        (["waiting", "value", 0, "input_id"], ...),
        (["waiting", "value", 0, "phase"], None),
        (["waiting", "value", 0, "admission_sequence"], "7"),
        (["ended", "value", 0, "outcome"], "abandoned"),
        (["ended", "value", 0, "outcome"], {"reason": "stopped"}),
        (["delivered", "value", 0, "outcome"], ...),
        (["delivered", "value", 0, "outcome"], {"answer": "accepted"}),
        (["delivered", "value", 0, "outcome"], {"by": "runtime"}),
        # The answer itself.
        (["completeness"], ...),
        (["completeness"], True),
        (["mob_id"], 7),
        (["agent_identity"], ...),
    ],
)
def test_an_answer_the_sdk_cannot_read_is_refused(path: list[Any], value: Any) -> None:
    with pytest.raises(MeerkatError) as raised:
        parse_member_inbox(with_member(COMPLETE_ANSWER, path, value), CONTEXT)

    assert raised.value.code == "INVALID_RESPONSE"
    assert raised.value.message.startswith(CONTEXT)


def test_the_answer_it_refuses_is_read_when_left_whole() -> None:
    # The contrast for the refusals above: the same answer, unchanged, reads.
    assert parse_member_inbox(copy.deepcopy(COMPLETE_ANSWER), CONTEXT).mob_id == "mob-1"
    assert parse_member_inbox(with_member(COMPLETE_ANSWER, ["mob_id"], "m"), CONTEXT).mob_id == "m"


def test_words_this_sdk_does_not_know_are_kept_and_never_read_as_complete() -> None:
    answer = copy.deepcopy(COMPLETE_ANSWER)
    answer["completeness"] = "complete_for_this_host"
    answer["waiting"] = {"state": "not_observed", "cause": "member_on_another_host"}
    answer["queued"]["value"][0]["kind"] = "receipt"
    answer["queued"]["value"][0]["from"] = {"kind": "schedule", "schedule_id": "s-1"}
    answer["ended"]["value"][0]["phase"] = "handed_over"
    answer["ended"]["value"][0]["outcome"] = {"outcome_type": "handed_over", "to": "x"}
    answer["delivered"]["value"][0]["outcome"] = {"by": "relay", "to": "elsewhere"}
    answer["delivered"]["value"][1]["outcome"] = {"by": "runtime", "answer": "deferred"}

    inbox = parse_member_inbox(answer, CONTEXT)

    assert inbox.completeness == "complete_for_this_host"
    assert meerkat.member_inbox_is_complete(inbox) is False
    assert inbox.waiting == {"state": "not_observed", "cause": "member_on_another_host"}
    queued = meerkat.member_inbox_part_value(inbox.queued)
    assert queued[0].kind == "receipt"
    assert queued[0].from_ == {"kind": "schedule", "schedule_id": "s-1"}
    ended = meerkat.member_inbox_part_value(inbox.ended)
    assert ended[0].phase == "handed_over"
    assert ended[0].outcome == {"outcome_type": "handed_over", "to": "x"}
    delivered = meerkat.member_inbox_part_value(inbox.delivered)
    assert delivered[0].outcome == {"by": "relay", "to": "elsewhere"}
    assert delivered[1].outcome == {"by": "runtime", "answer": "deferred"}


def test_members_this_sdk_does_not_know_are_left_out_and_nothing_is_a_total() -> None:
    answer = copy.deepcopy(RESTRICTED_ANSWER)
    answer["total"] = 9
    answer["left_out"] = 2
    answer["queued"]["total"] = 9
    answer["delivered"]["value"] = [{"from": SCOUT}]
    answer["senders"][0]["sent_ever"] = 40

    inbox = parse_member_inbox(answer, CONTEXT)

    assert not hasattr(inbox, "total") and not hasattr(inbox, "left_out")
    assert inbox.queued == {"state": "observed", "value": []}
    # A hidden part stays hidden, whatever stands beside its state.
    assert inbox.delivered == {"state": "hidden"}
    assert not hasattr(inbox.senders[0], "sent_ever")
    fields = [name for name in generated_types.MobMemberInboxResult.__dataclass_fields__]
    assert sorted(fields) == [
        "agent_identity",
        "completeness",
        "delivered",
        "ended",
        "mob_id",
        "queued",
        "running",
        "senders",
        "waiting",
    ]


def test_a_part_in_no_known_state_has_no_value() -> None:
    assert meerkat.member_inbox_part_value({"state": "observed", "value": 0}) == 0
    assert meerkat.member_inbox_part_value({"state": "hidden"}) is None
    assert meerkat.member_inbox_part_value({"state": "not_observed", "cause": "x"}) is None
    for part in ({"state": "withheld", "value": []}, {"value": []}, [], None):
        with pytest.raises(ValueError):
            meerkat.member_inbox_part_value(part)


@pytest.mark.asyncio
async def test_a_refused_member_and_a_server_without_the_method_surface_unchanged() -> None:
    # A member the mob does not hold and a member the caller is not shown
    # are refused by the server with one error; the wrapper sends the one
    # call and hands the error on. The same for method not found.
    for code, message in (
        (-32602, "member not found: kept"),
        (-32601, "Method not found: mob/member_inbox"),
    ):
        client = MeerkatClient()
        calls: list[str] = []

        async def refusing_request(
            method: str,
            params: dict[str, Any],
            code: int = code,
            message: str = message,
            calls: list[str] = calls,
        ) -> dict[str, Any]:
            calls.append(method)
            raise meerkat_error_from_jsonrpc_code(code, None, message)

        client._request = refusing_request  # type: ignore[assignment]

        with pytest.raises(MeerkatError) as raised:
            await mob_over(client).member_inbox("kept")

        expected = meerkat_error_from_jsonrpc_code(code, None, message)
        assert type(raised.value) is type(expected)
        assert raised.value.code == expected.code
        assert raised.value.message == message
        assert calls == [METHOD]
