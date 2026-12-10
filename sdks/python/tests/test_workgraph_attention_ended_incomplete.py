"""The goal status read's ended-incomplete vocabulary in the Python SDK.

`record`, `verdict`, a receipt's `reconciled_from` and a pass decision's
`kind` are vocabularies that may grow; `ended_incomplete` is a value of each.
A row carries the marker of unknown effects and the marked revision, and a
receipt the acknowledged start's count. A value a later host adds to a
vocabulary is kept as it came; a member of the wrong type is refused as an
invalid response.
"""

import pytest

from meerkat.errors import MeerkatError
from meerkat.generated.types import (
    parse_attention_start_pass_decision,
    parse_attention_weighing_view,
)


def _row(**changes):
    """An ended-incomplete row whose item moved, writer not known."""
    row = {
        "ledger": "row",
        "record": "ended_incomplete",
        "starts": 1,
        "item_revision": 4,
        "started_claimed_at_utc_ms": 0,
        "incomplete_end_starts": 1,
        "marked_item_revision": 0,
        "marked_by": {"writer": "not_marked"},
        "started_over_record": "no_record",
        "started_over_item_revision": 0,
        "row_revision": 3,
        "evidence": "carried",
        "verdict": "ended_incomplete",
        "reconciliations": [
            {
                "item_revision": 4,
                "starts": 1,
                "reconciled_from": "ended_incomplete",
                "acknowledged_incomplete_end_starts": 1,
                "kept_marked_item_revision": 0,
                "principal": "operator",
                "reason": "seen by the operator",
                "at": "2026-11-29T12:00:00Z",
            }
        ],
    }
    row.update(changes)
    return row


def test_the_row_carries_the_ended_incomplete_record_and_what_is_known_since():
    parsed = parse_attention_weighing_view(_row())
    assert parsed["record"] == "ended_incomplete"
    assert parsed["verdict"] == "ended_incomplete"
    assert parsed["incomplete_end_starts"] == 1
    assert parsed["marked_item_revision"] == 0
    receipt = parsed["reconciliations"][0]
    assert receipt.reconciled_from == "ended_incomplete"
    assert receipt.acknowledged_incomplete_end_starts == 1
    assert receipt.kept_marked_item_revision == 0
    assert receipt.at == "2026-11-29T12:00:00Z"
    assert parse_attention_start_pass_decision({"kind": "ended_incomplete"}) == {
        "kind": "ended_incomplete"
    }


def test_the_row_names_the_writer_of_a_marked_write():
    assert parse_attention_weighing_view(_row())["marked_by"] == {"writer": "not_marked"}
    member = {"writer": "member", "owner": {"kind": "agent", "id": "another-member"}}
    parsed = parse_attention_weighing_view(_row(marked_item_revision=5, marked_by=member))
    assert parsed["marked_by"]["writer"] == "member"
    operator = {"writer": "host_operator", "principal": "operator-b"}
    parsed = parse_attention_weighing_view(_row(marked_item_revision=5, marked_by=operator))
    assert parsed["marked_by"] == operator
    # A writer a later host names is kept as it came.
    later = {"writer": "somebody", "name": "x"}
    assert parse_attention_weighing_view(_row(marked_by=later))["marked_by"] == later
    assert (
        parse_attention_weighing_view({"ledger": "earlier_ledger_version", "version": 1})[
            "ledger"
        ]
        == "earlier_ledger_version"
    )


@pytest.mark.parametrize("member", ["record", "verdict"])
def test_the_row_keeps_a_word_a_later_host_adds(member):
    parsed = parse_attention_weighing_view(_row(**{member: "ended_somehow"}))
    assert parsed[member] == "ended_somehow"
    assert parsed["incomplete_end_starts"] == 1


def test_the_row_refuses_a_member_of_the_wrong_type():
    with pytest.raises(MeerkatError) as error:
        parse_attention_weighing_view(_row(incomplete_end_starts="one"))
    assert error.value.code == "INVALID_RESPONSE"


def test_a_commit_that_is_not_known_is_a_pass_decision_of_its_own():
    decision = parse_attention_start_pass_decision({"kind": "commit_not_known"})
    assert decision == {"kind": "commit_not_known"}
    assert decision != parse_attention_start_pass_decision({"kind": "store_error"})


def test_a_pass_decision_a_later_host_adds_is_kept_as_it_came():
    later = {"kind": "ended_somehow", "detail": 1}
    assert parse_attention_start_pass_decision(later) == later
    with pytest.raises(MeerkatError) as error:
        parse_attention_start_pass_decision({"detail": 1})
    assert error.value.code == "INVALID_RESPONSE"
