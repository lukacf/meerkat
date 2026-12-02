"""The goal status read's continuity verdict in the Python SDK.

`attention_continuity.verdict` is a vocabulary of three values that may
grow. The third, `announcement_outstanding`, is the witness's own word: it
was told of a resolution it has not counted yet, so the answer is not
settled (read again). It is a value of its own beside `not_carried`. A word a
later host adds is kept as it came and is none of the three; a verdict that
is not a string is refused as an invalid response.
"""

import pytest

from meerkat.errors import MeerkatError
from meerkat.generated.types import parse_attention_continuity_view


def _read(verdict):
    """A `read` continuity answer, as a host sends it in that moment."""
    return {
        "continuity": "read",
        "ledger_epoch": 1,
        "ledger_starts": 1,
        "ledger_resolutions": 1,
        "enrolled": True,
        "witness": {
            "witness": "held",
            "names_ledger": False,
            "epoch": 0,
            "starts": 0,
            "resolutions": 0,
        },
        "verdict": verdict,
    }


def test_the_continuity_verdict_holds_announcement_outstanding_as_its_own_value():
    for verdict in ("carried", "not_carried", "announcement_outstanding"):
        assert parse_attention_continuity_view(_read(verdict))["verdict"] == verdict


def test_the_continuity_verdict_keeps_a_word_a_later_host_adds():
    parsed = parse_attention_continuity_view(_read("settling"))
    assert parsed["verdict"] == "settling"
    assert parsed["verdict"] not in ("carried", "not_carried", "announcement_outstanding")
    assert parsed["ledger_starts"] == 1
    with pytest.raises(MeerkatError) as error:
        parse_attention_continuity_view(_read(7))
    assert error.value.code == "INVALID_RESPONSE"
