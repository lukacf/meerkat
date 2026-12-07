"""Work orders: what a party reads of its orders.

A work order is a versioned agreement between two parties about one work
item: an offerer offers, the intended acceptor accepts or declines, and the
acceptor closes the order with evidence. The RPC serves reads only
(``workgraph/orders/get`` and ``workgraph/orders/list``), and each read is
made for the party the HOST bound on the server's WorkGraph service: a party
reads its own orders and nobody else's, with the key and digest of an input
only where it made that input. No request names the party. The reads are
served where a host binds one (a gateway's own authenticated door, a mob
host for its members); a plain ``rkat-rpc`` binds none and refuses both
``actor_required``. Offering, accepting, declining, withdrawing and closing
an order are not RPC methods.

An order is checked on read. Its parties are read whole; its subject, terms,
closure, parent and decisions keep the wire shape (dicts with snake_case
keys).

- **Closed.** The order's ``state`` and ``kind``, the ``kind`` of each party
  and the ``code`` of a refusal: a value this SDK does not know fails the
  read (``INVALID_RESPONSE``). A refusal bears authority, and an order's
  state decides who holds the work, so neither is ever read as another.
- **Tolerant.** The kind of an order ledger entry: a kind this SDK does not
  know reads as ``{"unknown": <the kind>}``, so a newer server never fails a
  reader, which passes over the entries it does not know. And an order's
  ``carried`` (whether the other side of an exchange has an offer yet): a
  value this SDK does not know reads as ``not_known``, never as a failure
  and never as ``carried``.
"""

from __future__ import annotations

import sys
from typing import Any, cast, get_args

# Python 3.10's typing.TypedDict lacks what the generated types use.
if sys.version_info >= (3, 11):
    from typing import TypedDict
else:
    from typing_extensions import TypedDict

from .generated.errors import MeerkatError
from .generated.types import (
    ProposedWorkItem,
    WireWorkOrderRefusal,
    WorkMemberSeat,
    WorkOrderCarried,
    WorkOrderEventKind,
    WorkOrderKind,
    WorkOrderParty,
    WorkOrderRead,
    WorkOrderRefusalCode,
    WorkOrdersResult,
    WorkOrderState,
    WorkOwnerKey,
)


def _literal_values(alias: Any) -> frozenset[str]:
    values: set[str] = set()
    for arm in get_args(alias) or (alias,):
        args = get_args(arm)
        if args and all(isinstance(value, str) for value in args):
            values.update(args)
        elif isinstance(arm, str):
            values.add(arm)
        else:
            values.update(_literal_values(arm))
    return frozenset(values)


#: Every state of an order, as the server's closed vocabulary.
WORK_ORDER_STATES: frozenset[str] = _literal_values(WorkOrderState)
#: Every kind of order, as the server's closed vocabulary.
WORK_ORDER_KINDS: frozenset[str] = _literal_values(WorkOrderKind)
#: Every refusal code a caller may see, as the server's closed vocabulary.
WORK_ORDER_REFUSAL_CODES: frozenset[str] = _literal_values(WorkOrderRefusalCode)
#: The kinds of order ledger entry this SDK knows. The vocabulary may grow.
WORK_ORDER_EVENT_KINDS: frozenset[str] = _literal_values(WorkOrderEventKind)
#: The values of an order's ``carried`` this SDK knows. The vocabulary may
#: grow: a value outside it reads as ``not_known``.
WORK_ORDER_CARRIED: frozenset[str] = _literal_values(WorkOrderCarried)

# The kind of an order ledger entry that this SDK does not know, as the
# server sent it.
WorkOrderEventKindUnknown = TypedDict("WorkOrderEventKindUnknown", {"unknown": str})


def _invalid(context: str, message: str) -> MeerkatError:
    return MeerkatError("INVALID_RESPONSE", f"invalid {context}: {message}")


def _object(value: Any, context: str) -> dict[str, Any]:
    if not isinstance(value, dict):
        raise _invalid(context, "expected an object")
    return value


def _string(data: dict[str, Any], key: str, context: str) -> str:
    value = data.get(key)
    if not isinstance(value, str):
        raise _invalid(context, f"{key} must be a string")
    return value


def _optional_string(data: dict[str, Any], key: str, context: str) -> str | None:
    if data.get(key) is None:
        return None
    return _string(data, key, context)


def _count(data: dict[str, Any], key: str, context: str) -> int:
    value = data.get(key)
    if not isinstance(value, int) or isinstance(value, bool) or value < 0:
        raise _invalid(context, f"{key} must be a non-negative integer")
    return value


def _closed(value: Any, known: frozenset[str], field: str, context: str) -> Any:
    if not isinstance(value, str) or value not in known:
        raise _invalid(context, f"unsupported {field} {value!r}")
    return value


def _optional_object(data: dict[str, Any], key: str, context: str) -> Any:
    if data.get(key) is None:
        return None
    return _object(data[key], f"{context}.{key}")


def parse_work_order_party(value: Any, context: str = "WorkOrderParty") -> WorkOrderParty:
    """Read one party of an order.

    Its ``kind`` is closed (``local`` or ``counterpart``): another value
    fails the read. A local party carries its owner key and, for a mob
    member, the seat it is pinned to; a counterpart carries its exchange,
    the generation of that exchange's declaration and the other side's
    party reference. A field this SDK does not know is passed over.
    """
    data = _object(value, context)
    kind = data.get("kind")
    if kind == "local":
        local: dict[str, Any] = {
            "kind": "local",
            "key": WorkOwnerKey.from_wire(data.get("key")),
        }
        if data.get("seat") is not None:
            seat = _object(data["seat"], f"{context}.seat")
            local["seat"] = WorkMemberSeat(
                mob_incarnation=_string(seat, "mob_incarnation", f"{context}.seat"),
                member_generation=_count(seat, "member_generation", f"{context}.seat"),
            )
        return cast(WorkOrderParty, local)
    if kind == "counterpart":
        return {
            "kind": "counterpart",
            "exchange": _string(data, "exchange", context),
            "generation": _count(data, "generation", context),
            "party_ref": _string(data, "party_ref", context),
        }
    raise _invalid(context, f"unsupported party kind {kind!r}")


def _subject(value: Any, context: str) -> Any:
    """What the order concerns: ``{"item": {...}}`` as it was sent, or
    ``{"proposed": ProposedWorkItem}``."""
    data = _object(value, context)
    if data.get("proposed") is not None:
        proposed = _object(data["proposed"], f"{context}.proposed")
        return {
            "proposed": ProposedWorkItem(
                title=_string(proposed, "title", f"{context}.proposed"),
                description=_optional_string(
                    proposed, "description", f"{context}.proposed"
                ),
            )
        }
    for key, entry in data.items():
        _object(entry, f"{context}.{key}")
    return data


def _decisions(data: dict[str, Any], context: str) -> Any:
    value = data.get("decisions")
    if value is None:
        return None
    if not isinstance(value, list):
        raise _invalid(context, "decisions must be a list")
    for index, entry in enumerate(value):
        where = f"{context}.decisions[{index}]"
        decision = _object(entry, where)
        actor = decision.get("actor")
        if actor is not None:
            # A decision keeps the wire shape; the party in it is still held
            # to the closed party kinds.
            parse_work_order_party(
                _object(actor, f"{where}.actor").get("party"), f"{where}.actor.party"
            )
    return value


def _carried(data: dict[str, Any], context: str) -> WorkOrderCarried | None:
    """Whether the other side of an exchange has the offer yet, where the
    server said so. Tolerant: a value this SDK does not know reads as
    ``not_known`` (the server said something this SDK cannot tell), never
    as a failure and never as ``carried``. An absent member stays absent:
    nothing was asked. A value that is not text is malformed."""
    value = data.get("carried")
    if value is None:
        return None
    if not isinstance(value, str):
        raise _invalid(context, "carried must be a string")
    if value in WORK_ORDER_CARRIED:
        return cast(WorkOrderCarried, value)
    return "not_known"


def parse_work_order(value: Any) -> WorkOrderRead:
    """Read what a party reads of one order, from its wire form.

    Fails (``INVALID_RESPONSE``) on a missing or mistyped field and on a
    ``state``, ``kind`` or party ``kind`` this SDK does not know. The
    subject, terms, closure, parent and decisions are kept as the server
    sent them; a decision carries the key and digest of its input
    (``identity``) only where the reader made that input. ``standing`` says
    how the order stood when it was read (a read records nothing, so an
    offer that has run out can still be ``offered`` in ``state``); it is
    kept as the server sent it.

    ``carried`` is present only on an order the bound party offered to the
    other side of an exchange while it is still ``offered``: ``not_yet``
    (admitted here, not yet written on the other side), ``carried`` or
    ``not_known`` (the host cannot tell). ``None`` means that nothing was
    asked, never that the offer arrived. A value this SDK does not know
    reads as ``not_known``.
    """
    context = "WorkOrderRead"
    data = _object(value, context)
    return WorkOrderRead(
        id=_string(data, "id", context),
        realm_id=_string(data, "realm_id", context),
        namespace=_string(data, "namespace", context),
        protocol=_count(data, "protocol", context),
        version=_count(data, "version", context),
        kind=_closed(data.get("kind"), WORK_ORDER_KINDS, "kind", context),
        offerer=parse_work_order_party(data.get("offerer"), f"{context}.offerer"),
        acceptor=parse_work_order_party(data.get("acceptor"), f"{context}.acceptor"),
        subject=_subject(data.get("subject"), f"{context}.subject"),
        state=_closed(data.get("state"), WORK_ORDER_STATES, "state", context),
        standing=cast(Any, _string(data, "standing", context)),
        created_at=_string(data, "created_at", context),
        updated_at=_string(data, "updated_at", context),
        parent=_optional_object(data, "parent", context),
        terms=_optional_object(data, "terms", context),
        closure=_optional_object(data, "closure", context),
        supersedes=_optional_string(data, "supersedes", context),
        superseded_by=_optional_string(data, "superseded_by", context),
        counterpart_order=_optional_string(data, "counterpart_order", context),
        decisions=_decisions(data, context),
        terminal_at=_optional_string(data, "terminal_at", context),
        carried=_carried(data, context),
    )


def parse_work_orders_result(value: Any) -> WorkOrdersResult:
    """Read a page of ``workgraph/orders/list``: each order as
    :func:`parse_work_order` reads it, and the cursor of the next page while
    orders remain."""
    context = "WorkOrdersResult"
    data = _object(value, context)
    orders = data.get("orders")
    if not isinstance(orders, list):
        raise _invalid(context, "orders must be a list")
    return WorkOrdersResult(
        orders=[parse_work_order(order) for order in orders],
        next_cursor=_optional_string(data, "next_cursor", context),
    )


def parse_work_order_event_kind(
    value: Any,
) -> WorkOrderEventKind | WorkOrderEventKindUnknown:
    """Read the kind of an order ledger entry.

    The vocabulary is tolerant: a kind this SDK knows is returned as it is,
    and one it does not know as ``{"unknown": <the kind>}``, never as a
    failure, so a reader shows the entries it knows and passes over the
    rest. A kind that is not text is malformed and fails the read.
    """
    if not isinstance(value, str):
        raise _invalid("WorkOrderEventKind", "expected a string")
    if value in WORK_ORDER_EVENT_KINDS:
        return cast(WorkOrderEventKind, value)
    return {"unknown": value}


def parse_work_order_refusal(value: Any) -> WireWorkOrderRefusal:
    """Read a work order refusal from its wire form.

    Its ``code`` is closed: a code this SDK does not know fails the read
    (``INVALID_RESPONSE``) and is never read as another. The fields beside
    the code keep the wire shape, except the two that are closed elsewhere
    too: a ``holder`` is read as a party and an order ``state`` is held to
    the order states.
    """
    context = "WireWorkOrderRefusal"
    data = _object(value, context)
    code = _closed(data.get("code"), WORK_ORDER_REFUSAL_CODES, "refusal code", context)
    refusal = dict(data)
    if code in ("not_holder", "order_state_mismatch"):
        if refusal.get("holder") is not None:
            refusal["holder"] = parse_work_order_party(
                refusal["holder"], f"{context}.holder"
            )
        elif code == "not_holder":
            raise _invalid(context, "holder is required")
    if code == "order_state_mismatch":
        _closed(refusal.get("state"), WORK_ORDER_STATES, "state", context)
    return cast(WireWorkOrderRefusal, refusal)


def work_order_refusal(error: BaseException) -> WireWorkOrderRefusal | None:
    """The typed refusal of a refused work order call.

    A refused ``workgraph/orders/*`` call carries it in
    ``error.data.work_order_refusal``, which the SDK keeps as
    ``MeerkatError.details``: for example ``{"code": "actor_required"}``
    (the server's WorkGraph service is bound to no party) or
    ``{"code": "order_not_found", "order_id": ...}``. Branch on its
    ``code``, never on the error text. ``None`` for an error that carries no
    work order refusal.

    The code set is closed: a refusal whose code this SDK does not know
    raises ``MeerkatError("INVALID_RESPONSE", ...)``; it is never returned
    as ``None`` and never read as another code.
    """
    details = getattr(error, "details", None)
    if not isinstance(details, dict) or "work_order_refusal" not in details:
        return None
    return parse_work_order_refusal(details["work_order_refusal"])
