"""Product guidance: where a session stands with each guidance the product
gives it (for one, how to use work orders, given to a session whose tools
include the work order tools; the WorkGraph reference says which sessions are
not given it).

The status result keeps the wire shape (dicts with snake_case keys) and is
checked on read. The vocabularies may grow: a status, a road or a reason this
SDK does not know reads as ``{"unknown": <the value>}``, so a newer server
never fails the read. Such a value is never read as another one: a caller
that counts sessions the text reached counts ``"given"`` only.
"""

from __future__ import annotations

import sys
from typing import Any, cast

# Python 3.10 has no typing.NotRequired, and its TypedDict ignores it.
if sys.version_info >= (3, 11):
    from typing import NotRequired, TypedDict
else:
    from typing_extensions import NotRequired, TypedDict

from .generated.types import (
    WireGuidanceReason,
    WireGuidanceRoad,
    WireGuidanceStatus,
)
from .instructions import (
    _count,
    _list,
    _literal_values,
    _object,
    _string,
    _tolerant,
)

_STATUSES = _literal_values(WireGuidanceStatus)
_ROADS = _literal_values(WireGuidanceRoad)
_REASONS = _literal_values(WireGuidanceReason)

# A status, road or reason this SDK does not know, as the server sent it.
GuidanceUnknown = TypedDict("GuidanceUnknown", {"unknown": str})

# ``given``: the session was given the text at the recorded version.
# ``deferred``: the text is due and the session's next fresh run gives it.
# ``unavailable``: the text is due and cannot be given to this session.
# ``not_applicable``: the session's latest build composed no tool the
# guidance is for, and the session was never given it.
GuidanceStatus = WireGuidanceStatus | GuidanceUnknown
# How a session was given the text: ``birth`` (its first prompt holds it) or
# ``run_start`` (a fresh run carried it as one skill-context block).
GuidanceRoad = WireGuidanceRoad | GuidanceUnknown
# Why the text has not been given (``awaiting_first_run``: the session was
# created without the text in its first prompt and its first fresh run gives
# it; ``awaiting_run_start``, ``folded``: a session that existed before, whose
# next fresh run gives it) or cannot be given (``governed_host``,
# ``skills_unavailable``, ``unresolved``).
GuidanceReason = WireGuidanceReason | GuidanceUnknown


class SessionGuidance(TypedDict):
    """One guidance of a session: the version and digest its status speaks
    of, and the status. ``road`` is present for ``given``; ``reason`` for
    ``deferred`` and ``unavailable``."""

    guidance: str
    version: int
    content_sha256: str
    status: GuidanceStatus
    road: NotRequired[GuidanceRoad]
    reason: NotRequired[GuidanceReason]


class SessionGuidanceStatus(TypedDict):
    """The result of `session/guidance_status`: the session's committed
    guidance state, one record per guidance a build of the session observed,
    sorted by guidance name. Empty for a session no build matched a guidance
    to."""

    session_id: str
    guidance: list[SessionGuidance]


def parse_session_guidance_status(value: Any, context: str) -> SessionGuidanceStatus:
    """Check a `session/guidance_status` result."""
    data = _object(value, context)
    records: list[SessionGuidance] = []
    for index, raw in enumerate(_list(data, "guidance", context)):
        record_context = f"{context}: guidance[{index}]"
        record_data = _object(raw, record_context)
        record: dict[str, Any] = {
            "guidance": _string(record_data, "guidance", record_context),
            "version": _count(record_data, "version", record_context),
            "content_sha256": _string(record_data, "content_sha256", record_context),
            "status": _tolerant(
                record_data.get("status"), _STATUSES, "status", record_context
            ),
        }
        if record_data.get("road") is not None:
            record["road"] = _tolerant(
                record_data.get("road"), _ROADS, "road", record_context
            )
        if record_data.get("reason") is not None:
            record["reason"] = _tolerant(
                record_data.get("reason"), _REASONS, "reason", record_context
            )
        records.append(cast(SessionGuidance, record))
    return {
        "session_id": _string(data, "session_id", context),
        "guidance": records,
    }
