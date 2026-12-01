"""What a mob member was sent: the answer of ``mob/member_inbox``.

Read it with :meth:`meerkat.Mob.member_inbox`. The answer lists, without the
content of any message, the items the member's comms queue holds
(``queued``), its inputs that wait for a run (``waiting``) and the ones a run
has taken (``running``), the hand-offs the queue keeps (``delivered``), the
most recently ended inputs (``ended``) and counts per sender (``senders``).

Each of the five parts, and each of a sender's four counts (``queued``,
``waiting``, ``running``, ``delivered_kept``), is in one of three states, and
this module keeps them apart:

- ``{"state": "observed", "value": ...}``: the part was read;
- ``{"state": "not_observed", "cause": "..."}``: it could not be read, and
  nothing is said of its value;
- ``{"state": "hidden"}``: the caller is not shown it.

A part that is not observed is never an empty list and never a zero: use
:func:`member_inbox_part_value`, which answers ``None`` for both other
states. A sender's count is such a part, never a bare number. ``senders``
itself is ``None`` when nothing a sender is counted in was read (a member
that is not built, for one): that is not the empty list, which says senders
were looked for and none was seen. ``completeness`` says whether the answer
may leave something out because of who asked; only
:func:`member_inbox_is_complete` reads it as complete, and only for the word
``complete``.

This read follows the mob's member audience; ``mob/members`` and
``mob/member_status`` do not. A member those two list can therefore be
refused here as not found.
"""

from __future__ import annotations

from typing import Any, Callable

from .errors import MeerkatError
from .generated.types import (
    MobMemberInboxResult,
    WireMemberInboxDeliveredRow,
    WireMemberInboxInputRow,
    WireMemberInboxQueuedRow,
    WireMemberInboxSenderCounts,
)

MEMBER_INBOX_PART_STATES: tuple[str, ...] = ("observed", "not_observed", "hidden")
"""The three states of a part. A part in any other state is refused."""

MEMBER_INBOX_PARTS: tuple[str, ...] = (
    "queued",
    "waiting",
    "running",
    "delivered",
    "ended",
)
"""The five parts of the answer, each in one of the three states."""


def member_inbox_is_complete(result: MobMemberInboxResult) -> bool:
    """Whether nothing is left out of ``result`` because of who asked.

    True only for the word ``complete``. ``may_be_incomplete``, and any word
    this SDK does not know, is not complete: the answer may then leave rows
    and counts out, and it does not say whether it does.
    """
    return result.completeness == "complete"


def member_inbox_part_value(part: Any) -> Any | None:
    """The value of a part that was read, else ``None``.

    ``None`` for a part that is ``not_observed`` or ``hidden``: neither says
    anything about the value, so neither is an empty list or a zero. An
    observed empty list is returned as the empty list it is. A part in a
    state this SDK does not know raises :class:`ValueError`.
    """
    state = part.get("state") if isinstance(part, dict) else None
    if state == "observed":
        return part["value"]
    if state in ("not_observed", "hidden"):
        return None
    raise ValueError(f"a member inbox part is in no known state: {state!r}")


def _refuse(context: str, what: str) -> MeerkatError:
    return MeerkatError("INVALID_RESPONSE", f"{context}: {what}")


def _object(value: Any, context: str, what: str) -> dict[str, Any]:
    if not isinstance(value, dict):
        raise _refuse(context, f"{what} must be an object")
    return value


def _string(value: Any, context: str, what: str) -> str:
    if not isinstance(value, str):
        raise _refuse(context, f"{what} must be a string")
    return value


def _optional_string(value: Any, context: str, what: str) -> str | None:
    if value is None:
        return None
    return _string(value, context, what)


def _count(value: Any, context: str, what: str) -> int:
    if isinstance(value, bool) or not isinstance(value, int) or value < 0:
        raise _refuse(context, f"{what} must be a non-negative integer")
    return value


def _sender(value: Any, context: str, what: str) -> dict[str, Any]:
    """Who sent a row. A kind this SDK does not know is kept as it was sent."""
    sender = _object(value, context, what)
    kind = _string(sender.get("kind"), context, f"{what}.kind")
    if kind == "member":
        return {
            "kind": "member",
            "agent_identity": _string(
                sender.get("agent_identity"), context, f"{what}.agent_identity"
            ),
        }
    if kind == "peer":
        peer: dict[str, Any] = {
            "kind": "peer",
            "peer_id": _string(sender.get("peer_id"), context, f"{what}.peer_id"),
        }
        display_name = _optional_string(
            sender.get("display_name"), context, f"{what}.display_name"
        )
        if display_name is not None:
            peer["display_name"] = display_name
        return peer
    if kind in ("no_peer", "not_known"):
        return {"kind": kind}
    return dict(sender)


def _queued_row(value: Any, context: str) -> WireMemberInboxQueuedRow:
    row = _object(value, context, "a queued row")
    return WireMemberInboxQueuedRow(
        from_=_sender(row.get("from"), context, "a queued row's from"),
        kind=_string(row.get("kind"), context, "a queued row's kind"),
        interaction_id=_optional_string(
            row.get("interaction_id"), context, "a queued row's interaction_id"
        ),
        queued_at=_optional_string(
            row.get("queued_at"), context, "a queued row's queued_at"
        ),
    )


def _input_row(value: Any, context: str) -> WireMemberInboxInputRow:
    row = _object(value, context, "an input row")
    sequence = row.get("admission_sequence")
    outcome = row.get("outcome")
    if outcome is not None:
        outcome = _object(outcome, context, "an input row's outcome")
        _string(outcome.get("outcome_type"), context, "an input row's outcome_type")
        # The runtime's own form: the outcome's name and what stands beside
        # it, kept whole.
        outcome = dict(outcome)
    return WireMemberInboxInputRow(
        input_id=_string(row.get("input_id"), context, "an input row's input_id"),
        from_=_sender(row.get("from"), context, "an input row's from"),
        phase=_string(row.get("phase"), context, "an input row's phase"),
        admitted_at=_string(
            row.get("admitted_at"), context, "an input row's admitted_at"
        ),
        updated_at=_string(row.get("updated_at"), context, "an input row's updated_at"),
        admission_sequence=(
            None
            if sequence is None
            else _count(sequence, context, "an input row's admission_sequence")
        ),
        outcome=outcome,
    )


def _delivered_row(value: Any, context: str) -> WireMemberInboxDeliveredRow:
    row = _object(value, context, "a delivered row")
    outcome = _object(row.get("outcome"), context, "a delivered row's outcome")
    by = _string(outcome.get("by"), context, "a delivered row's outcome.by")
    if by == "runtime":
        outcome = {
            "by": "runtime",
            "answer": _string(
                outcome.get("answer"), context, "a delivered row's outcome.answer"
            ),
        }
    elif by in ("control", "not_known"):
        outcome = {"by": by}
    else:
        outcome = dict(outcome)
    return WireMemberInboxDeliveredRow(
        from_=_sender(row.get("from"), context, "a delivered row's from"),
        kind=_string(row.get("kind"), context, "a delivered row's kind"),
        outcome=outcome,
        interaction_id=_optional_string(
            row.get("interaction_id"), context, "a delivered row's interaction_id"
        ),
        queued_at=_optional_string(
            row.get("queued_at"), context, "a delivered row's queued_at"
        ),
        delivered_at=_optional_string(
            row.get("delivered_at"), context, "a delivered row's delivered_at"
        ),
        input_id=_optional_string(
            row.get("input_id"), context, "a delivered row's input_id"
        ),
    )


def _part(
    value: Any,
    context: str,
    name: str,
    read_value: Callable[[Any], Any],
) -> dict[str, Any]:
    """One part in exactly one of its three states.

    A part that names no state, or a state this SDK does not know, is
    refused: it is never read as observed and never as an empty value.
    """
    part = _object(value, context, name)
    state = part.get("state")
    if state == "observed":
        if "value" not in part:
            raise _refuse(context, f"an observed {name} must carry its value")
        return {"state": "observed", "value": read_value(part["value"])}
    if state == "not_observed":
        return {
            "state": "not_observed",
            "cause": _string(part.get("cause"), context, f"{name}.cause"),
        }
    if state == "hidden":
        return {"state": "hidden"}
    raise _refuse(context, f"{name} is in no state this SDK knows: {state!r}")


def _rows(
    context: str, name: str, read_row: Callable[[Any, str], Any]
) -> Callable[[Any], list[Any]]:
    def read(value: Any) -> list[Any]:
        if not isinstance(value, list):
            raise _refuse(context, f"an observed {name} must be a list")
        return [read_row(row, context) for row in value]

    return read


def _count_part(value: Any, context: str, name: str) -> dict[str, Any]:
    """A sender's count for one part: a part holding a non-negative integer.

    A bare number is refused: it could be a zero said of a part that was not
    read.
    """
    return _part(value, context, name, lambda count: _count(count, context, name))


def _sender_counts(value: Any, context: str) -> WireMemberInboxSenderCounts:
    counts = _object(value, context, "a sender's counts")
    return WireMemberInboxSenderCounts(
        from_=_sender(counts.get("from"), context, "a sender's from"),
        queued=_count_part(counts.get("queued"), context, "a sender's queued"),
        waiting=_count_part(counts.get("waiting"), context, "a sender's waiting"),
        running=_count_part(counts.get("running"), context, "a sender's running"),
        delivered_kept=_count_part(
            counts.get("delivered_kept"), context, "a sender's delivered_kept"
        ),
    )


def parse_member_inbox(result: Any, context: str) -> MobMemberInboxResult:
    """Parse a ``mob/member_inbox`` answer.

    Every part, and every count of a sender, must be in one of its three
    states, with its value when it is observed and its cause when it is not:
    an answer that says otherwise raises :class:`MeerkatError`
    (``INVALID_RESPONSE``), so a part this SDK cannot read is never returned
    as observed, empty or zero. ``senders`` is ``None`` when the answer has
    no sender list (nothing a sender is counted in was read); it is never
    made an empty list. The words that may grow (``completeness``, a cause, a
    row's ``kind`` and ``phase``, an input's outcome, a sender's or a
    hand-off's kind) are kept as they were sent. Members this SDK does not
    know are left out.
    """
    answer = _object(result, context, "the answer")
    senders = answer.get("senders")
    if senders is not None and not isinstance(senders, list):
        raise _refuse(context, "senders must be a list when the answer has one")
    return MobMemberInboxResult(
        mob_id=_string(answer.get("mob_id"), context, "mob_id"),
        agent_identity=_string(answer.get("agent_identity"), context, "agent_identity"),
        completeness=_string(answer.get("completeness"), context, "completeness"),
        queued=_part(
            answer.get("queued"), context, "queued", _rows(context, "queued", _queued_row)
        ),
        waiting=_part(
            answer.get("waiting"), context, "waiting", _rows(context, "waiting", _input_row)
        ),
        running=_part(
            answer.get("running"), context, "running", _rows(context, "running", _input_row)
        ),
        delivered=_part(
            answer.get("delivered"),
            context,
            "delivered",
            _rows(context, "delivered", _delivered_row),
        ),
        ended=_part(
            answer.get("ended"), context, "ended", _rows(context, "ended", _input_row)
        ),
        senders=(
            None
            if senders is None
            else [_sender_counts(counts, context) for counts in senders]
        ),
    )
