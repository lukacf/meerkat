"""The no-action record: a run that ended by declaring no action.

An agent can end a run by declaring that it takes no action, with a reason.
The session keeps one record of it: which run, and the reason. Read it with
:meth:`meerkat.Session.no_action_record` or
:meth:`meerkat.MeerkatClient.no_action_record`. The answer is the record with
its run's id beside the reason, or ``None``.
"""

from __future__ import annotations

from typing import Any

from .errors import MeerkatError
from .generated.types import WireNoActionRecord

NO_ACTION_REASONS: tuple[str, ...] = (
    "nothing_to_do",
    "already_done",
    "not_addressed_to_me",
    "waiting_on_another",
    "superseded",
)
"""The reasons this SDK knows, in wire order. The set is open: a server may
send a word that is not listed here, and the SDK keeps it as received (see
:func:`is_known_no_action_reason`)."""


def is_known_no_action_reason(reason: str) -> bool:
    """Whether ``reason`` is one of :data:`NO_ACTION_REASONS`.

    Treat a word that is not among them as a reason this SDK does not know
    yet, not as an error.
    """
    return reason in NO_ACTION_REASONS


def parse_no_action_record(value: Any, context: str) -> WireNoActionRecord | None:
    """Parse the ``record`` member of a ``session/no_action_record`` answer.

    ``None`` when the member is absent or null: nothing is on record. A
    member that is present must be an object with a ``run_id`` that names a
    run and a string ``reason``; anything else raises :class:`MeerkatError`
    (``INVALID_RESPONSE``), so an unreadable record is never taken for no
    record. A reason this SDK does not know is kept as received, and members
    it does not know beside the two are accepted.
    """
    if value is None:
        return None
    if not isinstance(value, dict):
        raise MeerkatError("INVALID_RESPONSE", f"{context}: record must be an object")
    run_id = value.get("run_id")
    if not isinstance(run_id, str) or not run_id:
        raise MeerkatError(
            "INVALID_RESPONSE", f"{context}: record.run_id must name a run"
        )
    reason = value.get("reason")
    if not isinstance(reason, str):
        raise MeerkatError(
            "INVALID_RESPONSE", f"{context}: record.reason must be a string"
        )
    return WireNoActionRecord(run_id=run_id, reason=reason)
