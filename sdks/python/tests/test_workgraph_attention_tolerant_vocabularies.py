"""The goal status read keeps what a later host adds, in the Python SDK.

The four attention members of `workgraph/goal/status` are status values on a
read. Their vocabularies may grow: a later host can send a word or a tag this
SDK does not know. Such a value is kept as it came and never fails the
answer; the members beside it are read as before. What is not a vocabulary
stays fail-closed: a mistyped member, a missing tag and a tag that is not a
string are refused as an invalid response.
"""

import pytest

from meerkat.errors import MeerkatError
from meerkat.generated.types import GoalStatusResult

TIMESTAMP = "2026-05-12T12:00:00Z"


def _item():
    return {
        "id": "prep-dentist-ride",
        "realm_id": "example",
        "namespace": "team/appointments",
        "title": "Prep A for non-preferred dentist car",
        "status": "open",
        "priority": "high",
        "completion_policy": {"kind": "self_attest"},
        "cancelled_child_join_policy": "require_success",
        "failed_child_join_policy": "require_success",
        "labels": [],
        "revision": 1,
        "machine_state": {},
        "created_at": TIMESTAMP,
        "updated_at": TIMESTAMP,
        "external_refs": [],
        "evidence_refs": [],
    }


def _attention():
    return {
        "binding_id": "attn-1",
        "work_ref": {
            "realm_id": "example",
            "namespace": "team/appointments",
            "item_id": "prep-dentist-ride",
        },
        "target": {
            "kind": "session",
            "session_id": "019e63c2-0000-7000-8000-000000000030",
        },
        "mode": "pursue",
        "status": {"state": "active"},
        "delegated_authority": "request_closure",
        "created_at": TIMESTAMP,
        "updated_at": TIMESTAMP,
    }


def _row(**changes):
    row = {
        "ledger": "row",
        "record": "weighed",
        "starts": 2,
        "item_revision": 4,
        "started_claimed_at_utc_ms": 0,
        "incomplete_end_starts": 0,
        "marked_item_revision": 0,
        "marked_by": {"writer": "not_marked"},
        "started_over_record": "no_record",
        "started_over_item_revision": 0,
        "row_revision": 3,
        "evidence": "carried",
        "verdict": "up_to_date",
        "reconciliations": [
            {
                "item_revision": 4,
                "starts": 1,
                "reconciled_from": "started",
                "acknowledged_incomplete_end_starts": 0,
                "kept_marked_item_revision": 0,
                "principal": "operator",
                "reason": "seen by the operator",
                "at": "2026-11-29T12:00:00Z",
            }
        ],
    }
    row.update(changes)
    return row


def _continuity(**changes):
    read = {
        "continuity": "read",
        "ledger_epoch": 1,
        "ledger_starts": 2,
        "ledger_resolutions": 2,
        "enrolled": True,
        "witness": {
            "witness": "held",
            "names_ledger": True,
            "epoch": 1,
            "starts": 2,
            "resolutions": 2,
        },
        "verdict": "carried",
    }
    read.update(changes)
    return read


def _answer(**members):
    answer = {
        "item": _item(),
        "attention": _attention(),
        "attention_turn_starts": "opted_in",
        "attention_weighing": _row(),
        "attention_continuity": _continuity(),
        "attention_start_pass": {"pass": "unanswered"},
    }
    answer.update(members)
    return answer


def test_an_answer_this_sdk_knows_whole_is_read():
    status = GoalStatusResult.from_wire(_answer())
    assert status.item.id == "prep-dentist-ride"
    assert status.attention.binding_id == "attn-1"
    assert status.attention_turn_starts == "opted_in"
    assert status.attention_weighing["record"] == "weighed"
    assert status.attention_continuity["verdict"] == "carried"
    assert status.attention_start_pass == {"pass": "unanswered"}


def test_a_word_a_later_host_adds_is_kept_and_the_answer_is_read():
    """One unknown word in every string vocabulary of the four members."""
    receipt = dict(_row()["reconciliations"][0], reconciled_from="later_record")
    status = GoalStatusResult.from_wire(
        _answer(
            attention_turn_starts="later_switch_answer",
            attention_weighing=_row(
                record="later_record",
                verdict="later_verdict",
                evidence="later_evidence",
                started_over_record="later_record",
                reconciliations=[receipt],
            ),
            attention_continuity=_continuity(verdict="later_continuity_verdict"),
            attention_start_pass={"pass": "not_run", "reason": "later_reason"},
        )
    )
    assert status.attention_turn_starts == "later_switch_answer"
    row = status.attention_weighing
    assert row["record"] == "later_record"
    assert row["verdict"] == "later_verdict"
    assert row["evidence"] == "later_evidence"
    assert row["started_over_record"] == "later_record"
    assert row["reconciliations"][0].reconciled_from == "later_record"
    assert status.attention_continuity["verdict"] == "later_continuity_verdict"
    assert status.attention_start_pass == {"pass": "not_run", "reason": "later_reason"}
    # The known members beside them are read as before.
    assert status.item.id == "prep-dentist-ride"
    assert status.attention.binding_id == "attn-1"
    assert row["ledger"] == "row"
    assert row["starts"] == 2
    assert row["reconciliations"][0].principal == "operator"
    assert status.attention_continuity["ledger_starts"] == 2
    assert status.attention_continuity["witness"]["witness"] == "held"


def test_a_tag_a_later_host_adds_is_kept_as_it_came_and_the_answer_is_read():
    """One unknown tag in every tagged union of the four members."""
    later_ledger = {"ledger": "later_ledger", "detail": {"n": 1}}
    later_continuity = {"continuity": "later_continuity", "epoch": 7}
    later_pass = {"pass": "later_pass", "pass_id": "p-9"}
    status = GoalStatusResult.from_wire(
        _answer(
            attention_weighing=later_ledger,
            attention_continuity=later_continuity,
            attention_start_pass=later_pass,
        )
    )
    assert status.attention_weighing == later_ledger
    assert status.attention_continuity == later_continuity
    assert status.attention_start_pass == later_pass
    assert status.item.id == "prep-dentist-ride"
    assert status.attention_turn_starts == "opted_in"

    # A later tag inside a variant this SDK knows: the variant is read and
    # the inner value is kept as it came.
    later_writer = {"writer": "later_writer", "name": "somebody"}
    later_witness = {"witness": "later_witness", "place": "elsewhere"}
    later_decision = {"kind": "later_kind", "detail": "x"}
    status = GoalStatusResult.from_wire(
        _answer(
            attention_weighing=_row(marked_item_revision=5, marked_by=later_writer),
            attention_continuity=_continuity(witness=later_witness),
            attention_start_pass={
                "pass": "complete",
                "pass_id": "p-1",
                "started_at": TIMESTAMP,
                "ended_at": TIMESTAMP,
                "decision": later_decision,
            },
        )
    )
    assert status.attention_weighing["marked_by"] == later_writer
    assert status.attention_weighing["marked_item_revision"] == 5
    assert status.attention_weighing["record"] == "weighed"
    assert status.attention_continuity["witness"] == later_witness
    assert status.attention_continuity["verdict"] == "carried"
    assert status.attention_start_pass["decision"] == later_decision
    assert status.attention_start_pass["pass_id"] == "p-1"


@pytest.mark.parametrize(
    "members",
    [
        # A member of a known variant with the wrong type.
        {"attention_weighing": _row(incomplete_end_starts="one")},
        # A word that is not a string.
        {"attention_weighing": _row(record=7)},
        {"attention_turn_starts": 7},
        # A union without its tag, and with a tag that is not a string.
        {"attention_weighing": {"detail": 1}},
        {"attention_start_pass": {"pass": 7}},
        {"attention_continuity": _continuity(witness={"names_ledger": True})},
        # A known variant that lacks a member it requires.
        {"attention_start_pass": {"pass": "in_progress"}},
    ],
)
def test_what_is_not_a_vocabulary_stays_refused(members):
    with pytest.raises(MeerkatError) as error:
        GoalStatusResult.from_wire(_answer(**members))
    assert error.value.code == "INVALID_RESPONSE"
