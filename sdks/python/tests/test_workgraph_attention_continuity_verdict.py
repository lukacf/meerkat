"""The goal status read's continuity verdict in the Python SDK.

`attention_continuity.verdict` is a vocabulary of four values that may grow.
Two close the store until a declared restore, each with its own cause:
`not_carried` (the witness does not carry the ledger) and
`store_written_past` (the witness carries the ledger and the store was
written past it by a writer that knows no ledger). The fourth,
`announcement_outstanding`, is the witness's own word: it was told of a
resolution it has not counted yet, so the answer is not settled (read
again). It is a value of its own beside `not_carried`. A word a later host
adds is kept as it came and is none of the four; a verdict that is not a
string is refused as an invalid response.
"""

import pytest

from meerkat.errors import MeerkatError
from meerkat.generated.types import (
    parse_attention_continuity_view,
    parse_attention_start_pass_decision,
)


def _read(verdict, names_ledger=False):
    """A `read` continuity answer, as a host sends it in that moment."""
    return {
        "continuity": "read",
        "ledger_epoch": 1,
        "ledger_starts": 1,
        "ledger_resolutions": 1,
        "enrolled": True,
        "witness": {
            "witness": "held",
            "names_ledger": names_ledger,
            "epoch": 1 if names_ledger else 0,
            "starts": 1 if names_ledger else 0,
            "resolutions": 1 if names_ledger else 0,
        },
        "verdict": verdict,
    }


def test_the_continuity_verdict_holds_announcement_outstanding_as_its_own_value():
    for verdict in ("carried", "not_carried", "announcement_outstanding"):
        assert parse_attention_continuity_view(_read(verdict))["verdict"] == verdict


def test_the_continuity_verdict_holds_store_written_past_as_its_own_value():
    # The witness still names the ledger: the cause is the store, not the
    # witness, and the answer reads as itself, never as `not_carried`.
    parsed = parse_attention_continuity_view(_read("store_written_past", names_ledger=True))
    assert parsed["verdict"] == "store_written_past"
    assert parsed["witness"]["names_ledger"] is True


def test_a_store_written_past_the_ledger_is_a_pass_decision_of_its_own():
    # What a host's start pass records for a binding of such a store: a kind
    # of its own, apart from `continuity_not_carried`.
    decision = parse_attention_start_pass_decision({"kind": "store_written_past_the_ledger"})
    assert decision == {"kind": "store_written_past_the_ledger"}
    assert decision != parse_attention_start_pass_decision({"kind": "continuity_not_carried"})


def test_the_continuity_verdict_keeps_a_word_a_later_host_adds():
    parsed = parse_attention_continuity_view(_read("settling"))
    assert parsed["verdict"] == "settling"
    assert parsed["verdict"] not in (
        "carried",
        "not_carried",
        "store_written_past",
        "announcement_outstanding",
    )
    assert parsed["ledger_starts"] == 1
    with pytest.raises(MeerkatError) as error:
        parse_attention_continuity_view(_read(7))
    assert error.value.code == "INVALID_RESPONSE"
