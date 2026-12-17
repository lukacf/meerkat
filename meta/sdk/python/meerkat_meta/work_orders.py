"""Work orders from host code: ``meta/workgraph/orders/*`` and
``meta/workgraph/exchanges/*``.

A work order is an offer of work from one owner to another, kept in the
mob's WorkGraph. A caller of these calls is a principal: the host itself.
It offers an order (a transfer of an item it holds, or an assignment of an
item the offer proposes) and withdraws one it offered; it accepts or
declines an order offered to it and closes one it holds; and it reads the
orders it is a party of (and, as an operator of the host, any one order
of the mob by its id). The calls are on a
:class:`~meerkat_meta.runtime.MobHandle`:

- ``workgraph_orders_offer``, ``workgraph_orders_withdraw``,
  ``workgraph_orders_accept``, ``workgraph_orders_decline``,
  ``workgraph_orders_close`` and ``workgraph_orders_sever`` are writes,
  each keyed by the caller's ``operation_key``. The SDK never makes a key.
  Retry with the original key: a committed write is not repeated. For the
  same input, ``replayed`` returns the original receipt only if the caller
  can still read it.
- ``workgraph_orders_get``, ``workgraph_orders_list``,
  ``workgraph_orders_pending`` and ``workgraph_orders_pairs`` are reads
  and write nothing.
- ``workgraph_exchanges_get`` and ``workgraph_exchanges_apply`` read and
  apply the host's exchange declaration: which member of which mob takes
  offers from whom. The exchange is the host's own, one for all its mobs.

An accept, a decline and a close are the acceptor's own acts and a
withdrawal the offerer's: these calls make them for the host where the host
is that party. A mob member decides and closes its own orders through its
tools, bound to its seat; no call here speaks for a member. A sever ends an
accepted order whose holder is gone: the order's offerer may ask it, and so
may the host's own connection as an operator of the host.

Orders between two mobs. A row of the exchange (a pair) can name two mobs
of the host: an offer a member of one mob makes under it is written in
that mob's WorkGraph first, and the host then carries it to the other mob.
A caller that may view both mobs of a pair follows the orders between them,
and the host's own connection follows every pair. ``workgraph_orders_pairs``
lists the pairs the caller follows at the handle's mob. At the handle of a
pair's OFFERING mob, ``workgraph_orders_list`` with the pair in ``exchange``
(and no other selection) lists the orders that mob sent under the pair, and
``workgraph_orders_get`` with the pair in ``exchange`` reads one of them:
each reduced to what the other side of the pair is told. Such a read says
of an order whose offer the host has not carried yet that it is not yet
carried (``not_yet_carried``), and nothing of why; the cause is on the
exchange's read (a pair's ``not_carried``), which only a caller with no
access view reads: the host's own connection is one.

A refused order call raises
:class:`~meerkat_meta.errors.WorkOrderRefusedError`; a refused or failed
exchange call raises :class:`~meerkat_meta.errors.WorkOrderExchangeError`
(or one of its three subclasses).

Vocabulary. The order's own values (an order's ``kind``, ``state`` and
``standing``, an outcome's ``outcome``, a refusal's kind) are Core's and
may gain values: each set here lists what this SDK knows, and a value it
does not list reaches you as the gateway sent it, with the matching
``known_*`` false. It is never an exception and never read as a known
value. The same holds for the exchange's values (``launch``, a member's
``standing`` and ``reason``, an apply's ``outcome``), for what an order's
read says of its offer (``carried``), for the ``direction``, ``cause`` and
``order_refusal`` of what a pair has not carried, for the ``side`` of a
followed pair, and for two values
inside a decision of a read, which is kept as the gateway sent it: a
reason's ``code`` (:data:`WORK_ORDER_REASON_CODES`) and a sever's
``sever_cause`` (:data:`WORK_ORDER_SEVER_CAUSES`).

Every result keeps the members this SDK does not name in ``extra``, under
the wire's names. Nested objects of an order (its parties, subject, terms,
decisions) are kept as the gateway sent them.
"""

from __future__ import annotations

import dataclasses
from dataclasses import dataclass
from typing import Any, Mapping

from .errors import WORK_ORDER_REFUSAL_KINDS, ContractMismatchError
from .files import WorkOrderFileResult, WorkOrderFiles

__all__ = [
    "WORK_ORDER_CARRIED",
    "WORK_ORDER_CLOSE_OUTCOMES",
    "WORK_ORDER_EXCHANGE_APPLY_OUTCOMES",
    "WORK_ORDER_EXCHANGE_LAUNCHES",
    "WORK_ORDER_EXCHANGE_MEMBER_REASONS",
    "WORK_ORDER_EXCHANGE_MEMBER_STANDINGS",
    "WORK_ORDER_EXCHANGE_PAIR_STATES",
    "WORK_ORDER_KINDS",
    "WORK_ORDER_NOT_CARRIED_CAUSES",
    "WORK_ORDER_NOT_CARRIED_DIRECTIONS",
    "WORK_ORDER_OUTCOMES",
    "WORK_ORDER_PAIR_SIDES",
    "WORK_ORDER_PENDING_ROLES",
    "WORK_ORDER_REASON_CODES",
    "WORK_ORDER_SEVER_CAUSES",
    "WORK_ORDER_STANDINGS",
    "WORK_ORDER_STATES",
    "WorkOrderExchange",
    "WorkOrderExchangeMember",
    "WorkOrderExchangePair",
    "WorkOrderExchangeSeat",
    "WorkOrderFileResult",
    "WorkOrderFiles",
    "WorkOrderFollowedPair",
    "WorkOrderNotCarried",
    "WorkOrderOffer",
    "WorkOrderOutcome",
    "WorkOrderPage",
    "WorkOrderRead",
    "WorkOrderReceipt",
    "work_order_filter_params",
    "work_order_followed_pairs",
    "work_order_input_params",
    "work_order_member",
    "work_order_offer_params",
    "work_order_reason",
]

# What an order is about: the whole of an existing item, or an item the
# offer proposes.
WORK_ORDER_KINDS: frozenset[str] = frozenset({"transfer", "assign"})
# The stored lifecycle state of an order. ``offered`` and ``accepted`` are
# live; every other state is terminal.
WORK_ORDER_STATES: frozenset[str] = frozenset(
    {
        "offered",
        "accepted",
        "declined",
        "withdrawn",
        "superseded",
        "expired",
        "closed",
        "lapsed",
        "severed",
    }
)
# How an order stood when it was read. A read records nothing, so an order
# can be stored in a live state and stand otherwise: ``current`` says the
# stored state is the present one. ``not_classified``: the stored record is
# one the order's lifecycle cannot classify, so nothing is said of how the
# order stands now; such a record is never read as ``current``, and every
# input on it is answered as a fault of the store.
WORK_ORDER_STANDINGS: frozenset[str] = frozenset(
    {
        "current",
        "offer_expired_unobserved",
        "holder_lapsed_unobserved",
        "item_ended_unobserved",
        "not_classified",
    }
)
# The answer of a keyed write: the key was new and the input committed, the
# key was recorded with the same content (nothing written, the first
# receipt), or the key was recorded with other content (nothing written).
WORK_ORDER_OUTCOMES: frozenset[str] = frozenset({"committed", "replayed", "conflict"})
# The part ``workgraph_orders_pending`` reads the caller's offered orders
# in. The gateway reads ``offerer`` when none is given.
WORK_ORDER_PENDING_ROLES: frozenset[str] = frozenset({"offerer", "acceptor"})
# How an accepted order ended. A holder closes with ``completed`` (which
# needs evidence), ``failed`` or ``cancelled``; ``handed_over`` is recorded
# by a successor order's acceptance and cannot be requested.
WORK_ORDER_CLOSE_OUTCOMES: frozenset[str] = frozenset(
    {"completed", "failed", "cancelled", "handed_over"}
)
# The typed cause of a reason (``code``); ``unspecified`` when none is
# stated. ``offer_expired``: the offer's stated time ran out before it
# was decided.
WORK_ORDER_REASON_CODES: frozenset[str] = frozenset(
    {"unspecified", "protocol_unsupported", "offer_expired"}
)
# Why the host severed an order (``sever_cause`` of the decision that
# severed it). A sever is the host's own act and no party's decision.
# ``exchange_withdrawn``: the host withdrew the exchange that carried
# the order between two mobs. ``party_seat_ended``: the seat of a party
# the order was pinned to, or of its holder, ended.
# ``exchange_protocol_closed``: the other side answered that it has
# closed the exchange for the protocol the order was offered under
# (defined, not produced in this release).
WORK_ORDER_SEVER_CAUSES: frozenset[str] = frozenset(
    {"exchange_withdrawn", "party_seat_ended", "exchange_protocol_closed"}
)

# What became of the declaration the launch's options carried. ``absent``:
# they carried none; a table an earlier run applied is kept and admits
# nothing in this run until an apply in it.
WORK_ORDER_EXCHANGE_LAUNCHES: frozenset[str] = frozenset(
    {
        "absent",
        "applied",
        "same_as_applied",
        "older_than_applied",
        "conflicts_with_applied",
        "too_many_withdrawn",
        "not_applied_by_a_candidate",
        "not_applied",
    }
)
# The state of a row of the applied declaration (the kind of a pair's
# ``state``). ``not_served``: a stored row whose other mob is another
# gateway's. The gateway serves no such row: it admits no use.
WORK_ORDER_EXCHANGE_PAIR_STATES: frozenset[str] = frozenset(
    {"in_force", "withdrawn", "not_served"}
)
# How a declared member stands at the read. ``pinned``: an apply made in
# this load of its mob pinned the seat the member has now. ``not_pinned``:
# none did, and the reason says which reading was made. ``not_known``: the
# read says neither that the member is pinned nor that it is not, as an
# offer to it would be told to ask again. Either its mob could not answer
# for it at this read, or the member is seated and the exchange does not
# know (an apply is being recorded or is still owed, or the member's pin was
# made under a table this run no longer declares, with no apply owed);
# asking again answers in every case but that last one, which only an
# operator's apply ends.
WORK_ORDER_EXCHANGE_MEMBER_STANDINGS: frozenset[str] = frozenset(
    {"pinned", "not_pinned", "not_known"}
)
# The reason beside a standing that is not ``pinned``. With ``not_pinned``,
# one of four readings that were made: ``mob_not_loaded``;
# ``no_live_seat``; ``no_apply_in_this_load``: the member is seated and no
# apply was made in this load of its mob; every load begins so, also where
# the launch carried the declaration; ``private_member``: the member is
# private to a person, and no apply marks the seat of such a member. With
# ``not_known``, the one reason ``seat_not_known``, whichever of its two
# causes it has.
WORK_ORDER_EXCHANGE_MEMBER_REASONS: frozenset[str] = frozenset(
    {
        "mob_not_loaded",
        "no_live_seat",
        "no_apply_in_this_load",
        "private_member",
        "seat_not_known",
    }
)
# What an apply did: it applied the declaration, or the declaration was the
# applied one already (its members are pinned again all the same).
WORK_ORDER_EXCHANGE_APPLY_OUTCOMES: frozenset[str] = frozenset({"applied", "unchanged"})
# Whether the other side of a pair has an offer the reader sent it, as the
# host answers at the read (an order's ``carried``). ``not_yet``: the offer
# is admitted here and its receiving half is not written on the other side
# yet; no cause is given. ``not_known``: the host cannot tell now, which is
# never ``carried`` in its place.
WORK_ORDER_CARRIED: frozenset[str] = frozenset({"carried", "not_yet", "not_known"})
# What the host has not carried to the other side of a pair: an offer, or
# what the other side did and the sending half does not read yet.
WORK_ORDER_NOT_CARRIED_DIRECTIONS: frozenset[str] = frozenset({"offer", "decision"})
# Why it is not carried. ``refused``: Core refused the host's input, and
# ``order_refusal`` holds Core's refusal code. ``failed``: a read or a
# store failed in that pass; the host's next pass tries again, and a pass
# is started by an event (a moved order, an apply), never by a timer.
WORK_ORDER_NOT_CARRIED_CAUSES: frozenset[str] = frozenset(
    {
        "offering_mob_not_loaded",
        "accepting_mob_not_loaded",
        "accepting_mob_has_no_workgraph",
        "refused",
        "failed",
    }
)
# The side of a followed pair the handle's mob is on.
WORK_ORDER_PAIR_SIDES: frozenset[str] = frozenset({"offerer", "acceptor"})

# Members the offer door refuses as invalid params: the other side's order is
# set by host code that admits a counterpart's offer, and the realm is the
# runtime's own. The SDK sends neither.
_OFFER_NEVER_SENT: frozenset[str] = frozenset({"counterpart_order", "realm_id"})
# The realm is the runtime's own on a read too.
_FILTER_NEVER_SENT: frozenset[str] = frozenset({"realm_id"})
# Members an input on an existing order never carries beside its own: the
# method names the input's kind, the key, the order and the version are the
# call's own arguments, and the realm is the runtime's own.
_INPUT_NEVER_SENT: frozenset[str] = frozenset(
    {"kind", "realm_id", "operation_key", "order_id", "expected_version"}
)
_OFFER_NAMED: tuple[str, ...] = (
    "namespace",
    "kind",
    "acceptor",
    "subject",
    "parent",
    "terms",
    "supersedes",
    "protocol",
)


def _text(value: Any) -> str | None:
    return value if isinstance(value, str) else None


def _count(value: Any) -> int | None:
    if isinstance(value, bool) or not isinstance(value, int):
        return None
    return value


def _object(value: Any) -> dict[str, Any] | None:
    return dict(value) if isinstance(value, dict) else None


def _rest(data: Mapping[str, Any], named: frozenset[str]) -> dict[str, Any]:
    return {key: value for key, value in data.items() if key not in named}


def _answer(data: Any, what: str) -> dict[str, Any]:
    # An answer that is no object is one this SDK does not read: the
    # gateway's doing, not a mistake in the caller's arguments.
    if not isinstance(data, dict):
        raise ContractMismatchError(f"{what} must be an object, got {type(data).__name__}")
    return data


# -- Requests -----------------------------------------------------------------


def work_order_member(member: str) -> dict[str, str]:
    """The acceptor of an offer, by the name of a member of the handle's mob.

    The gateway lowers the name to the member's owner key of that mob. It
    reads the name by the mob's name rule: a name that is a member id names
    that member, and a name that is none (``team:alice``: a colon, a dot,
    another character a member id cannot hold, or a leading digit) names the
    member seated under the id the rule gives the name
    (``mk--team_calice``). A member id in that form (a string that begins
    with ``mk--``) is read as it is written. A 0.9.21 or 0.9.22 gateway took
    every name as it was written, so for such a member only the member id
    was admitted.

    It does not look the member up: a name no member holds is answered with
    the one refusal about an acceptor (``authority_not_live``), as every
    other failure on the acceptor's side of a new offer is.
    """
    if not isinstance(member, str):
        raise TypeError("member must be a string")
    if not member.strip():
        raise ValueError("member must not be empty")
    return {"kind": "member", "member": member}


def _acceptor(acceptor: Any) -> dict[str, Any]:
    if isinstance(acceptor, str):
        return work_order_member(acceptor)
    if isinstance(acceptor, Mapping):
        return dict(acceptor)
    raise TypeError("acceptor must be a member name or a designation object")


def _work_order_operation_key(operation_key: Any) -> str:
    """The key of a keyed order write, as the caller gave it.

    The caller owns the key: the SDK makes none, so that a retry of a write
    can only be made under the key of its first attempt. A key that is no
    text, or blank, is refused here and nothing is sent."""
    if not isinstance(operation_key, str):
        raise TypeError("operation_key must be a string")
    if not operation_key.strip():
        raise ValueError("operation_key must not be empty")
    return operation_key


@dataclass(frozen=True)
class WorkOrderOffer:
    """The content of an offer: Core's offer request, as the gateway reads
    it.

    ``kind`` is ``transfer`` or ``assign``. ``acceptor`` is a member name
    (see :func:`work_order_member`) or a designation object: ``{"kind":
    "member", "member": name}``, or Core's own designation of an owner of
    this graph (``{"kind": "local", "key": {...}}``; the host's principal
    is ``{"kind": "principal", "id": "host"}``). The gateway refuses a
    designation of kind ``counterpart`` as invalid params: an order
    between two mobs is offered by a member's own tool, never through
    these calls.
    ``subject`` is ``{"item": {"item_id": ..., "item_revision": ...}}`` for
    a transfer and ``{"proposed": {"title": ..., "description": ...}}`` for
    an assign. ``parent`` (``{"item_id": ..., "order_id": ...}``) makes an
    assign a delegated child of an item the offerer holds. ``terms`` are
    ``offer_expires_at``, ``holder_lease_seconds`` and ``note``.
    ``supersedes`` names a still-offered order of the same offerer that
    this offer replaces. ``protocol`` and ``namespace`` are sent only when
    set. ``extra`` holds any further member of Core's request, sent under
    its own name.

    A local assignment can also request a temporary grant for its pinned
    inputs with WorkOrderFiles.

    The offerer is the caller and never a member of the offer. The other
    side's order (``counterpart_order``) and the realm (``realm_id``) are
    never sent: the gateway refuses both, and an offer that names either
    raises ``ValueError`` here and sends nothing.
    """

    kind: str
    acceptor: str | Mapping[str, Any]
    subject: Mapping[str, Any]
    parent: Mapping[str, Any] | None = None
    terms: Mapping[str, Any] | None = None
    supersedes: str | None = None
    protocol: int | None = None
    namespace: str | None = None
    extra: Mapping[str, Any] = dataclasses.field(default_factory=dict)

    @classmethod
    def transfer(
        cls,
        acceptor: str | Mapping[str, Any],
        item_id: str,
        item_revision: int,
        *,
        terms: Mapping[str, Any] | None = None,
        supersedes: str | None = None,
        namespace: str | None = None,
    ) -> WorkOrderOffer:
        """Offer the whole of the item ``item_id``, as it is at
        ``item_revision``, to ``acceptor``. The offerer must hold the item's
        claim; an item that moved past the revision refuses the acceptance."""
        if not isinstance(item_id, str):
            raise TypeError("item_id must be a string")
        if isinstance(item_revision, bool) or not isinstance(item_revision, int):
            raise TypeError("item_revision must be an integer")
        return cls(
            kind="transfer",
            acceptor=acceptor,
            subject={"item": {"item_id": item_id, "item_revision": item_revision}},
            terms=terms,
            supersedes=supersedes,
            namespace=namespace,
        )

    @classmethod
    def assign(
        cls,
        acceptor: str | Mapping[str, Any],
        title: str,
        *,
        description: str | None = None,
        parent: Mapping[str, Any] | None = None,
        terms: Mapping[str, Any] | None = None,
        files: WorkOrderFiles | None = None,
        supersedes: str | None = None,
        namespace: str | None = None,
    ) -> WorkOrderOffer:
        """Offer a proposed item titled ``title`` to ``acceptor``. Nothing
        is created until the offer is accepted. Optional file terms request
        access to pinned inputs. They confer no access on their own."""
        if files is not None:
            if terms is not None and "files" in terms:
                raise ValueError("supply file terms only once")
            terms = {**(terms or {}), "files": files.to_dict()}
        if not isinstance(title, str):
            raise TypeError("title must be a string")
        proposed: dict[str, Any] = {"title": title}
        if description is not None:
            proposed["description"] = description
        return cls(
            kind="assign",
            acceptor=acceptor,
            subject={"proposed": proposed},
            parent=parent,
            terms=terms,
            supersedes=supersedes,
            namespace=namespace,
        )

    def to_dict(self) -> dict[str, Any]:
        """The offer as the wire carries it, without the operation key."""
        params: dict[str, Any] = {
            "kind": self.kind,
            "acceptor": self.acceptor,
            "subject": dict(self.subject),
        }
        if self.parent is not None:
            params["parent"] = dict(self.parent)
        if self.terms is not None:
            params["terms"] = dict(self.terms)
        if self.supersedes is not None:
            params["supersedes"] = self.supersedes
        if self.protocol is not None:
            params["protocol"] = self.protocol
        if self.namespace is not None:
            params["namespace"] = self.namespace
        for key, value in self.extra.items():
            if key in _OFFER_NAMED:
                raise ValueError(f"extra names {key}, a member the offer has a field for")
            params[key] = value
        return work_order_offer_params(params)


def work_order_offer_params(offer: WorkOrderOffer | Mapping[str, Any]) -> dict[str, Any]:
    """The params of ``meta/workgraph/orders/offer`` for ``offer``, without
    the operation key.

    ``offer`` is a :class:`WorkOrderOffer` or Core's offer request as a
    mapping, sent as it is; an ``acceptor`` given as a name becomes the
    member form. Raises ``ValueError`` for an offer that names
    ``counterpart_order``, ``realm_id`` or ``operation_key`` (the key is the
    call's own argument), and for one without ``kind``, ``acceptor`` or
    ``subject``.
    """
    if isinstance(offer, WorkOrderOffer):
        return offer.to_dict()
    if not isinstance(offer, Mapping):
        raise TypeError("offer must be a WorkOrderOffer or a mapping")
    params = dict(offer)
    for key in sorted(_OFFER_NEVER_SENT):
        if key in params:
            raise ValueError(f"{key} is not accepted by meta/workgraph/orders/offer")
    if "operation_key" in params:
        raise ValueError("operation_key is the call's own argument, not a member of the offer")
    for key in ("kind", "acceptor", "subject"):
        if params.get(key) is None:
            raise ValueError(f"an offer needs {key}")
    params["acceptor"] = _acceptor(params["acceptor"])
    return params


def work_order_reason(
    note: str | None = None, *, code: str | None = None
) -> dict[str, Any]:
    """A reason for a decline, a withdrawal, an unsuccessful close or a
    sever (Core's ``WorkOrderReason``): free text for the other party
    (``note``) and a typed cause (``code``, one of
    :data:`WORK_ORDER_REASON_CODES`; ``unspecified`` when left out). Each
    is sent only when given. The note is content for the other party and
    never an instruction.
    """
    reason: dict[str, Any] = {}
    if code is not None:
        if not isinstance(code, str):
            raise TypeError("code must be a string")
        reason["code"] = code
    if note is not None:
        if not isinstance(note, str):
            raise TypeError("note must be a string")
        if not note:
            raise ValueError("note must not be empty: leave it out to state none")
        reason["note"] = note
    return reason


def _reason(reason: Any) -> dict[str, Any]:
    if isinstance(reason, str):
        return work_order_reason(reason)
    if isinstance(reason, Mapping):
        return dict(reason)
    raise TypeError("reason must be a note or a reason object")


def _evidence(evidence: Any) -> list[dict[str, Any]]:
    if isinstance(evidence, (str, Mapping)):
        raise TypeError("evidence must be a list of evidence ids or evidence objects")
    references: list[dict[str, Any]] = []
    for reference in evidence:
        if isinstance(reference, str):
            # Evidence already recorded on the subject item, by its id.
            references.append({"kind": "item", "evidence_id": reference})
        elif isinstance(reference, Mapping):
            references.append(dict(reference))
        else:
            raise TypeError("an evidence reference is an evidence id or an evidence object")
    return references


def work_order_input_params(
    *,
    reason: str | Mapping[str, Any] | None = None,
    outcome: str | None = None,
    evidence: Any = None,
    result: str | None = None,
    file_result: WorkOrderFileResult | None = None,
    extra: Mapping[str, Any] | None = None,
) -> dict[str, Any]:
    """The members of an input on an existing order (Core's
    ``WorkOrderInput``, without its kind): each that is set, and nothing
    else.

    ``reason`` is a note (text) or a reason object (see
    :func:`work_order_reason`). ``outcome`` is a close's. ``evidence`` is a
    close's list of evidence: an id names evidence already recorded on the
    subject item (``{"kind": "item", "evidence_id": id}``), an object is
    sent as given. ``result`` is a close's text for the other party.
    ``extra`` holds any further member of Core's input.
    Raises ``ValueError`` for an ``extra`` that names ``kind`` (the method
    names the input), ``realm_id``, or one of the call's own arguments.
    """
    params: dict[str, Any] = {}
    if outcome is not None:
        if not isinstance(outcome, str):
            raise TypeError("outcome must be a string")
        params["outcome"] = outcome
    if evidence is not None:
        params["evidence"] = _evidence(evidence)
    if reason is not None:
        params["reason"] = _reason(reason)
    if result is not None:
        if not isinstance(result, str):
            raise TypeError("result must be a string")
        if not result:
            raise ValueError("result must not be empty: leave it out to state none")
        params["result"] = result
    if file_result is not None:
        params["file_result"] = file_result.to_dict()
    for key, value in (extra or {}).items():
        if key in _INPUT_NEVER_SENT:
            raise ValueError(f"{key} is not a member of an order input")
        if key in params:
            raise ValueError(f"extra names {key}, a member the call has an argument for")
        params[key] = value
    return params


def work_order_filter_params(
    *,
    namespace: str | None = None,
    mine: str | None = None,
    acceptor: str | Mapping[str, Any] | None = None,
    offerer: Mapping[str, Any] | None = None,
    item_id: str | None = None,
    parent_item_id: str | None = None,
    exchange: str | None = None,
    counterpart_order: str | None = None,
    states: Any = None,
    limit: int | None = None,
    cursor: str | None = None,
    extra: Mapping[str, Any] | None = None,
) -> dict[str, Any]:
    """Core's order filter as the wire carries it: each member that is set,
    and nothing else. ``extra`` holds any further member of Core's filter.
    Raises ``ValueError`` for a filter that names ``realm_id``: the realm is
    the runtime's own, and the gateway refuses another.

    ``acceptor`` and ``offerer`` take Core's designation, and its key is
    compared as an order stores it: a mob member's key holds the member id,
    as the order answers show it (``mk--team_calice`` for a member named
    ``team:alice``). A name is not read in a filter in this release: a key
    that holds one selects no order, and no error is answered.
    """
    params: dict[str, Any] = {}
    if namespace is not None:
        params["namespace"] = namespace
    if mine is not None:
        params["mine"] = mine
    if acceptor is not None:
        # A filter selects by Core's designation; a name is a member of the
        # mob only at the offer door, so it is not lowered here.
        if isinstance(acceptor, str):
            raise TypeError("a filter's acceptor is a designation object, not a name")
        params["acceptor"] = dict(acceptor)
    if offerer is not None:
        params["offerer"] = dict(offerer)
    if item_id is not None:
        params["item_id"] = item_id
    if parent_item_id is not None:
        params["parent_item_id"] = parent_item_id
    if exchange is not None:
        params["exchange"] = exchange
    if counterpart_order is not None:
        params["counterpart_order"] = counterpart_order
    if states is not None:
        if isinstance(states, str):
            raise TypeError("states must be a list of states, not one text")
        params["states"] = list(states)
    if limit is not None:
        params["limit"] = limit
    if cursor is not None:
        params["cursor"] = cursor
    for key, value in (extra or {}).items():
        if key in params:
            raise ValueError(f"extra names {key}, a member the filter has an argument for")
        params[key] = value
    for key in sorted(_FILTER_NEVER_SENT):
        if key in params:
            raise ValueError(f"{key} is not accepted: work orders are read in the runtime's realm")
    return params


# -- Orders -------------------------------------------------------------------

_ORDER_NAMED: frozenset[str] = frozenset(
    {
        "id",
        "realm_id",
        "namespace",
        "protocol",
        "version",
        "kind",
        "offerer",
        "acceptor",
        "subject",
        "parent",
        "terms",
        "state",
        "closure",
        "supersedes",
        "superseded_by",
        "counterpart_order",
        "decisions",
        "created_at",
        "updated_at",
        "terminal_at",
        "standing",
        "files_unavailable",
        "carried",
        "not_yet_carried",
    }
)


@dataclass(frozen=True)
class WorkOrderRead:
    """What a party reads of an order (Core's ``WorkOrderRead``).

    ``version`` is the order's version: a later input states the version it
    read (``workgraph_orders_withdraw`` takes it as ``expected_version``).
    ``state`` is the stored lifecycle state, one of
    :data:`WORK_ORDER_STATES`; ``standing`` says how the order stood when
    it was read, one of :data:`WORK_ORDER_STANDINGS`. A read records
    nothing, so an offer whose stated time has run out is still ``offered``
    in ``state`` and ``offer_expired_unobserved`` in ``standing``: read
    both. An order whose stored record the lifecycle cannot classify reads
    ``not_classified`` in ``standing``, with ``state`` and ``version`` as
    stored: nothing is said of how it stands now, and every input on it is
    answered as a fault of the store. A value of ``kind``, ``state`` or
    ``standing`` this SDK does not
    list is kept as the gateway sent it (:attr:`known_kind`,
    :attr:`known_state`, :attr:`known_standing` say whether it is listed).

    ``offerer`` and ``acceptor`` are the parties, ``subject`` what the order
    concerns, ``parent`` the parent of a delegated child, ``terms`` the
    offer's terms, ``closure`` how it was closed (with the holder's
    ``result`` text where a completed closure stated one), ``decisions``
    each
    decision in the order made (an input's key and digest only where the
    reader made it): all as the gateway sent them. ``counterpart_order``
    is the reference of the other side's order, for the receiving half
    of an exchange. ``extra`` holds any other member.

    An order offered to the other side of a pair is written here first
    and carried to the other side by the host. ``carried`` says whether
    the other side has the offer, one of :data:`WORK_ORDER_CARRIED`
    (:attr:`known_carried`): it is on the read of the order's offerer,
    and of an operator of the host reading one order by its id, while
    the order is stored as ``offered``; ``None`` on every other read,
    which means nothing was asked. ``not_yet_carried`` is true on a read
    that names a pair (``workgraph_orders_get`` with ``exchange``) of an
    order whose offer the host has not carried yet, and false wherever
    the gateway does not say so. False does not say that the offer is
    carried: the gateway names what the host's last pass left not
    carried, and an order offered since that pass is not named yet.
    Neither says why: the cause is on the
    exchange's read (a pair's ``not_carried``).

    An order can end without a decision of either party, and the read
    says how. ``state`` ``severed``: the host ended it, and the last
    decision's ``sever_cause`` (one of :data:`WORK_ORDER_SEVER_CAUSES`)
    says why. With the cause ``exchange_withdrawn`` the host ended an
    order between two mobs because its pair was removed (or declared
    again with other parties) or the other mob was destroyed; for the
    cause ``exchange_withdrawn`` the item, its claim and its attention
    are untouched. With the cause ``party_seat_ended`` the holder's seat
    ended and the order was ended in the holder's mob
    (``workgraph_orders_sever`` there); that sever, of the order in the
    holder's mob, releases the item's claim there, through the item's
    own lifecycle, and stops its attention. The offerer's order in
    another mob then reads ``severed`` with the same cause and touches
    no item: the offering mob holds no item of that work. ``state``
    ``declined`` with the reason code
    ``offer_expired`` (the last decision's ``reason``, ``code``): the
    offer's time ran out on the other side, or before the work reached
    it. ``declined`` with a note that says that the seat the work was
    offered to, or the seat that offered it, has ended: an offer bound
    to a seat that ended was taken back. That note is text for a person;
    no code states it.

    ``from_dict`` raises :class:`~meerkat_meta.errors.ContractMismatchError`
    for an order that is no object or has no id.
    """

    id: str
    version: int | None
    kind: str
    state: str
    standing: str
    offerer: dict[str, Any] | None
    acceptor: dict[str, Any] | None
    subject: dict[str, Any] | None
    realm_id: str | None = None
    namespace: str | None = None
    protocol: int | None = None
    parent: dict[str, Any] | None = None
    terms: dict[str, Any] | None = None
    closure: dict[str, Any] | None = None
    supersedes: str | None = None
    superseded_by: str | None = None
    counterpart_order: str | None = None
    decisions: tuple[dict[str, Any], ...] = ()
    created_at: str | None = None
    updated_at: str | None = None
    terminal_at: str | None = None
    carried: str | None = None
    not_yet_carried: bool = False
    extra: Mapping[str, Any] = dataclasses.field(default_factory=dict)
    files_unavailable: bool | None = None

    @property
    def files(self) -> WorkOrderFiles | None:
        """File terms disclosed to this reader of the order."""
        if self.terms is None or "files" not in self.terms:
            return None
        return WorkOrderFiles.from_dict(self.terms["files"])

    @property
    def file_result(self) -> WorkOrderFileResult | None:
        """A published result when the closure exposes one to this reader."""
        if self.closure is None or "file_result" not in self.closure:
            return None
        return WorkOrderFileResult.from_dict(self.closure["file_result"])

    @property
    def known_kind(self) -> bool:
        """Whether ``kind`` is one of :data:`WORK_ORDER_KINDS`."""
        return self.kind in WORK_ORDER_KINDS

    @property
    def known_carried(self) -> bool:
        """Whether ``carried`` is one of :data:`WORK_ORDER_CARRIED`; false
        when the read holds none."""
        return self.carried in WORK_ORDER_CARRIED

    @property
    def known_state(self) -> bool:
        """Whether ``state`` is one of :data:`WORK_ORDER_STATES`."""
        return self.state in WORK_ORDER_STATES

    @property
    def known_standing(self) -> bool:
        """Whether ``standing`` is one of :data:`WORK_ORDER_STANDINGS`."""
        return self.standing in WORK_ORDER_STANDINGS

    @classmethod
    def from_dict(cls, data: Any) -> WorkOrderRead:
        data = _answer(data, "a work order")
        order_id = data.get("id")
        if not isinstance(order_id, str):
            raise ContractMismatchError(
                f"a work order's id must be a string, got {type(order_id).__name__}"
            )
        decisions = data.get("decisions")
        if "files_unavailable" in data and type(data["files_unavailable"]) is not bool:
            raise ContractMismatchError("invalid file availability on work order")
        return cls(
            id=order_id,
            version=_count(data.get("version")),
            # A value that is no text reads as empty: no known value, and
            # never one this SDK chose.
            kind=_text(data.get("kind")) or "",
            state=_text(data.get("state")) or "",
            standing=_text(data.get("standing")) or "",
            offerer=_object(data.get("offerer")),
            acceptor=_object(data.get("acceptor")),
            subject=_object(data.get("subject")),
            realm_id=_text(data.get("realm_id")),
            namespace=_text(data.get("namespace")),
            protocol=_count(data.get("protocol")),
            parent=_object(data.get("parent")),
            terms=_object(data.get("terms")),
            closure=_object(data.get("closure")),
            supersedes=_text(data.get("supersedes")),
            superseded_by=_text(data.get("superseded_by")),
            counterpart_order=_text(data.get("counterpart_order")),
            decisions=tuple(
                dict(decision)
                for decision in (decisions if isinstance(decisions, list) else [])
                if isinstance(decision, dict)
            ),
            created_at=_text(data.get("created_at")),
            updated_at=_text(data.get("updated_at")),
            terminal_at=_text(data.get("terminal_at")),
            carried=_text(data.get("carried")),
            # Said only where the gateway says true: nothing else is one.
            not_yet_carried=data.get("not_yet_carried") is True,
            extra=_rest(data, _ORDER_NAMED),
            files_unavailable=data.get("files_unavailable"),
        )


_PAGE_NAMED: frozenset[str] = frozenset({"orders", "next_cursor", "not_yet_carried"})


@dataclass(frozen=True)
class WorkOrderPage:
    """One page of orders (``workgraph_orders_list``,
    ``workgraph_orders_pending``). ``next_cursor`` continues the read as
    the next call's ``cursor``; ``None`` at the last page.

    ``not_yet_carried`` holds, on a list that names a pair (``exchange``),
    the ids of the listed orders whose offer the host has not carried to
    the other side yet; empty where the gateway names none, and on every
    other page. An id it does not hold does not say that the order's
    offer is carried: the gateway names what the host's last pass left
    not carried. It gives no cause. ``extra`` holds any other member of
    the page."""

    orders: tuple[WorkOrderRead, ...]
    next_cursor: str | None = None
    not_yet_carried: tuple[str, ...] = ()
    extra: Mapping[str, Any] = dataclasses.field(default_factory=dict)

    @classmethod
    def from_dict(cls, data: Any) -> WorkOrderPage:
        data = _answer(data, "a page of work orders")
        orders = data.get("orders")
        if not isinstance(orders, list):
            raise ContractMismatchError("a page of work orders has no list of orders")
        waiting = data.get("not_yet_carried")
        return cls(
            orders=tuple(WorkOrderRead.from_dict(order) for order in orders),
            next_cursor=_text(data.get("next_cursor")),
            not_yet_carried=tuple(
                order_id
                for order_id in (waiting if isinstance(waiting, list) else [])
                if isinstance(order_id, str)
            ),
            extra=_rest(data, _PAGE_NAMED),
        )


_FOLLOWED_PAIR_NAMED: frozenset[str] = frozenset(
    {"pair", "label", "offerer_mob", "acceptor_mob", "side"}
)


@dataclass(frozen=True)
class WorkOrderFollowedPair:
    """One pair of the host's exchange in force that names the handle's
    mob and that the caller follows (``workgraph_orders_pairs``).

    ``pair`` is the pair's id: what ``workgraph_orders_list`` and
    ``workgraph_orders_get`` take as ``exchange``. ``label`` is the host's
    label for it, ``offerer_mob`` and ``acceptor_mob`` its two mobs, and
    ``side`` the side the handle's mob is on, one of
    :data:`WORK_ORDER_PAIR_SIDES` (kept as sent when not listed;
    :attr:`known_side`). The orders sent under a pair are read at the
    handle of its offering mob. ``extra`` holds any other member.

    ``from_dict`` raises :class:`~meerkat_meta.errors.ContractMismatchError`
    for a pair that is no object or has no id.
    """

    pair: str
    side: str
    label: str | None = None
    offerer_mob: str | None = None
    acceptor_mob: str | None = None
    extra: Mapping[str, Any] = dataclasses.field(default_factory=dict)

    @property
    def known_side(self) -> bool:
        """Whether ``side`` is one of :data:`WORK_ORDER_PAIR_SIDES`."""
        return self.side in WORK_ORDER_PAIR_SIDES

    @classmethod
    def from_dict(cls, data: Any) -> WorkOrderFollowedPair:
        data = _answer(data, "a followed pair")
        pair = data.get("pair")
        if not isinstance(pair, str):
            raise ContractMismatchError(
                f"a followed pair's id must be a string, got {type(pair).__name__}"
            )
        return cls(
            pair=pair,
            side=_text(data.get("side")) or "",
            label=_text(data.get("label")),
            offerer_mob=_text(data.get("offerer_mob")),
            acceptor_mob=_text(data.get("acceptor_mob")),
            extra=_rest(data, _FOLLOWED_PAIR_NAMED),
        )


def work_order_followed_pairs(data: Any) -> tuple[WorkOrderFollowedPair, ...]:
    """The pairs of a ``meta/workgraph/orders/pairs`` answer, in the
    gateway's order. Raises
    :class:`~meerkat_meta.errors.ContractMismatchError` for an answer that
    holds no list of pairs: it is never read as "no pair"."""
    data = _answer(data, "the pairs a caller follows")
    pairs = data.get("pairs")
    if not isinstance(pairs, list):
        raise ContractMismatchError("the answer has no list of pairs")
    return tuple(WorkOrderFollowedPair.from_dict(pair) for pair in pairs)


_RECEIPT_NAMED: frozenset[str] = frozenset(
    {
        "order_id",
        "step",
        "input",
        "identity",
        "order_version",
        "state",
        "item",
        "supersedes",
        "at",
    }
)


@dataclass(frozen=True)
class WorkOrderReceipt:
    """The receipt of one committed keyed input (Core's
    ``WorkOrderReceipt``).

    It records what the input did, not the current state. If the caller can
    still read the receipt, a replay returns it unchanged even if the order
    has since changed. ``order_id`` is the order the input
    acted on (for an offer, the order it created); ``order_version`` and
    ``state`` are the order's after the commit; ``identity`` is the input's
    key and digest; ``item`` what the commit did to the subject item.
    ``state``, ``step`` and ``input`` are kept as the gateway sent them.
    """

    order_id: str | None
    order_version: int | None
    state: str | None
    step: str | None = None
    input: str | None = None
    identity: dict[str, Any] | None = None
    item: dict[str, Any] | None = None
    supersedes: str | None = None
    at: str | None = None
    extra: Mapping[str, Any] = dataclasses.field(default_factory=dict)

    @classmethod
    def from_dict(cls, data: Any) -> WorkOrderReceipt:
        data = _answer(data, "a work order receipt")
        return cls(
            order_id=_text(data.get("order_id")),
            order_version=_count(data.get("order_version")),
            state=_text(data.get("state")),
            step=_text(data.get("step")),
            input=_text(data.get("input")),
            identity=_object(data.get("identity")),
            item=_object(data.get("item")),
            supersedes=_text(data.get("supersedes")),
            at=_text(data.get("at")),
            extra=_rest(data, _RECEIPT_NAMED),
        )


_OUTCOME_NAMED: frozenset[str] = frozenset({"outcome", "receipt", "input_key", "order_id", "step"})


@dataclass(frozen=True)
class WorkOrderOutcome:
    """The answer of a keyed order write that was not refused (Core's
    ``WorkOrderOutcome``).

    ``outcome`` is one of :data:`WORK_ORDER_OUTCOMES`:

    - ``committed``: the key was new and the input committed; ``receipt``
      is the commit's.
    - ``replayed``: the key was already recorded with the same content.
      Nothing was written; ``receipt`` is the first commit's.
    - ``conflict``: the key was already recorded with other content.
      Nothing was written; ``input_key`` is the key, ``order_id`` and
      ``step`` say what owns it. Use another key for another input.

    ``order_id`` and ``step`` are the answer's own where it has them (a
    conflict) and the receipt's otherwise. An outcome this SDK does not
    list is kept as the gateway sent it, with :attr:`known_outcome` false
    and whatever receipt it carried; ``extra`` holds its other members.

    ``from_dict`` raises :class:`~meerkat_meta.errors.ContractMismatchError`
    for an answer that is no object or names no outcome.
    """

    outcome: str
    receipt: WorkOrderReceipt | None = None
    input_key: str | None = None
    order_id: str | None = None
    step: str | None = None
    extra: Mapping[str, Any] = dataclasses.field(default_factory=dict)

    @property
    def known_outcome(self) -> bool:
        """Whether ``outcome`` is one of :data:`WORK_ORDER_OUTCOMES`."""
        return self.outcome in WORK_ORDER_OUTCOMES

    @property
    def committed(self) -> bool:
        """Whether this call's input committed (``outcome`` ``committed``)."""
        return self.outcome == "committed"

    @property
    def replayed(self) -> bool:
        """Whether the key replayed its first answer (``outcome``
        ``replayed``)."""
        return self.outcome == "replayed"

    @property
    def conflict(self) -> bool:
        """Whether the key is owned by other content (``outcome``
        ``conflict``)."""
        return self.outcome == "conflict"

    @classmethod
    def from_dict(cls, data: Any) -> WorkOrderOutcome:
        data = _answer(data, "a work order outcome")
        outcome = data.get("outcome")
        if not isinstance(outcome, str):
            raise ContractMismatchError(
                f"a work order outcome's outcome must be a string, got {type(outcome).__name__}"
            )
        raw_receipt = data.get("receipt")
        receipt = WorkOrderReceipt.from_dict(raw_receipt) if isinstance(raw_receipt, dict) else None
        order_id = _text(data.get("order_id"))
        step = _text(data.get("step"))
        if receipt is not None:
            order_id = order_id if order_id is not None else receipt.order_id
            step = step if step is not None else receipt.step
        return cls(
            outcome=outcome,
            receipt=receipt,
            input_key=_text(data.get("input_key")),
            order_id=order_id,
            step=step,
            extra=_rest(data, _OUTCOME_NAMED),
        )


# -- The exchange declaration -------------------------------------------------

_NOT_CARRIED_NAMED: frozenset[str] = frozenset(
    {"order_id", "direction", "cause", "order_refusal"}
)


@dataclass(frozen=True)
class WorkOrderNotCarried:
    """One thing the host's last pass left not carried under a pair, and
    why: an entry of :attr:`WorkOrderExchangePair.not_carried`.

    ``order_id`` is the sending half's id. ``direction`` is what waits,
    one of :data:`WORK_ORDER_NOT_CARRIED_DIRECTIONS`: the ``offer``, or
    a ``decision`` the other side made that the sending half does not
    read yet. ``cause`` is why, one of
    :data:`WORK_ORDER_NOT_CARRIED_CAUSES`. ``order_refusal`` is Core's
    refusal code where the cause is ``refused`` (one of
    :data:`~meerkat_meta.errors.WORK_ORDER_REFUSAL_KINDS`), and ``None``
    for every other cause: the gateway sends none then. A value this SDK
    does not list is kept as the gateway sent it, with the matching
    ``known_*`` false. ``extra`` holds any other member.
    """

    order_id: str | None
    direction: str
    cause: str
    order_refusal: str | None = None
    extra: Mapping[str, Any] = dataclasses.field(default_factory=dict)

    @property
    def known_direction(self) -> bool:
        """Whether ``direction`` is one of
        :data:`WORK_ORDER_NOT_CARRIED_DIRECTIONS`."""
        return self.direction in WORK_ORDER_NOT_CARRIED_DIRECTIONS

    @property
    def known_cause(self) -> bool:
        """Whether ``cause`` is one of
        :data:`WORK_ORDER_NOT_CARRIED_CAUSES`."""
        return self.cause in WORK_ORDER_NOT_CARRIED_CAUSES

    @property
    def known_order_refusal(self) -> bool:
        """Whether ``order_refusal`` is one of Core's refusal codes this
        SDK lists; false when the entry holds none."""
        return self.order_refusal in WORK_ORDER_REFUSAL_KINDS

    @classmethod
    def from_dict(cls, data: Any) -> WorkOrderNotCarried:
        data = _answer(data, "an entry of what a pair has not carried")
        return cls(
            order_id=_text(data.get("order_id")),
            direction=_text(data.get("direction")) or "",
            cause=_text(data.get("cause")) or "",
            order_refusal=_text(data.get("order_refusal")),
            extra=_rest(data, _NOT_CARRIED_NAMED),
        )


_PAIR_NAMED: frozenset[str] = frozenset(
    {
        "id",
        "generation",
        "state",
        "pending",
        "label",
        "offerer_mob",
        "offerers",
        "acceptor_mob",
        "acceptor_member",
        "route",
        "disclose",
        "not_carried",
    }
)


@dataclass(frozen=True)
class WorkOrderExchangePair:
    """One row of the applied exchange declaration: who may offer to which
    member.

    ``state`` is the row's state as the gateway sent it: ``{"kind":
    "in_force"}``, ``{"kind": "withdrawn", "revision": n}`` or ``{"kind":
    "not_served"}`` (a stored row whose other mob is another gateway's:
    the gateway serves no such row, and it admits no use);
    :attr:`state_kind` is its kind, one of
    :data:`WORK_ORDER_EXCHANGE_PAIR_STATES`, and :attr:`in_force` reads
    it. ``pending`` is true for a row an apply has
    marked and not swapped: it answers unknown until a declaration is
    applied again. ``offerers`` (``every_member``, ``members`` with their
    names, ``the_pair``) and ``route`` (``same_host``, ``to_gateway``,
    ``from_gateway``) are the gateway's objects; ``disclose`` lists the
    fields the row discloses.

    ``not_carried`` lists what the host's last pass left not carried
    under the row between its two mobs, each with its cause
    (:class:`WorkOrderNotCarried`). It is empty where every order of the
    row is carried: the gateway then sends no such member. Only a caller
    that came with no access view reads it (the host's own connection is
    one); for every other caller it is empty whatever waits.
    """

    id: str
    generation: int | None
    state: dict[str, Any] | None
    pending: bool
    offerer_mob: str | None
    acceptor_mob: str | None
    acceptor_member: str | None
    label: str | None = None
    offerers: dict[str, Any] | None = None
    route: dict[str, Any] | None = None
    disclose: tuple[Any, ...] = ()
    not_carried: tuple[WorkOrderNotCarried, ...] = ()
    extra: Mapping[str, Any] = dataclasses.field(default_factory=dict)

    @property
    def state_kind(self) -> str | None:
        """The kind of ``state`` (``in_force``, ``withdrawn``,
        ``not_served``, or a kind this SDK does not list, kept as sent),
        or ``None`` when the row has none."""
        return _text(self.state.get("kind")) if self.state is not None else None

    @property
    def known_state_kind(self) -> bool:
        """Whether ``state_kind`` is one of
        :data:`WORK_ORDER_EXCHANGE_PAIR_STATES`."""
        return self.state_kind in WORK_ORDER_EXCHANGE_PAIR_STATES

    @property
    def in_force(self) -> bool:
        """Whether the row is in force and no apply has marked it. A row
        of a table an earlier run of the gateway applied reads so too:
        the row admits a use only where the exchange's
        ``declared_in_this_run`` is true (see
        :class:`WorkOrderExchange`)."""
        return self.state_kind == "in_force" and not self.pending

    @classmethod
    def from_dict(cls, data: Any) -> WorkOrderExchangePair:
        data = _answer(data, "an exchange pair")
        pair_id = data.get("id")
        if not isinstance(pair_id, str):
            raise ContractMismatchError(
                f"an exchange pair's id must be a string, got {type(pair_id).__name__}"
            )
        disclose = data.get("disclose")
        waiting = data.get("not_carried")
        return cls(
            id=pair_id,
            generation=_count(data.get("generation")),
            state=_object(data.get("state")),
            pending=data.get("pending") is True,
            offerer_mob=_text(data.get("offerer_mob")),
            acceptor_mob=_text(data.get("acceptor_mob")),
            acceptor_member=_text(data.get("acceptor_member")),
            label=_text(data.get("label")),
            offerers=_object(data.get("offerers")),
            route=_object(data.get("route")),
            disclose=tuple(disclose) if isinstance(disclose, list) else (),
            # What is no list, and an entry that is no object, is read as
            # nothing waiting: never as an entry this SDK made up.
            not_carried=tuple(
                WorkOrderNotCarried.from_dict(entry)
                for entry in (waiting if isinstance(waiting, list) else [])
                if isinstance(entry, dict)
            ),
            extra=_rest(data, _PAIR_NAMED),
        )


@dataclass(frozen=True)
class WorkOrderExchangeSeat:
    """The seat an apply pinned for a declared member: the incarnation of
    its mob and the member's own generation within it."""

    mob_incarnation: str | None
    member_generation: int | None

    @classmethod
    def from_dict(cls, data: Any) -> WorkOrderExchangeSeat:
        data = _answer(data, "a declared member's seat")
        return cls(
            mob_incarnation=_text(data.get("mob_incarnation")),
            member_generation=_count(data.get("member_generation")),
        )


_MEMBER_NAMED: frozenset[str] = frozenset({"mob", "member", "pairs", "standing", "seat", "reason"})


@dataclass(frozen=True)
class WorkOrderExchangeMember:
    """One member a row in force names, and how it stands: a row of
    :attr:`WorkOrderExchange.members` (named as a row's acceptor) or of
    :attr:`WorkOrderExchange.offerers` (one that may offer under a row).
    Both lists have this one shape, and both list a member only by a row
    in force. A member only a withdrawn row names as its acceptor is not
    listed, and an offer to it is answered as an offer to a member no row
    declares; a member only a withdrawn row lets offer is not listed, and
    it offers nothing under that row.

    ``standing`` is one of :data:`WORK_ORDER_EXCHANGE_MEMBER_STANDINGS`.
    ``pinned``: an apply made in this load of the member's mob reached its
    seat (``seat``), so it takes new offers under its rows (an acceptor)
    or is marked to offer under them (an offerer). ``not_pinned``: it is
    not, and ``reason`` says why, one of four readings that were made
    (``mob_not_loaded``, ``no_live_seat``; ``no_apply_in_this_load``: the
    member is seated and no apply was made in this load of its mob, so
    apply the declaration, the same revision included;
    ``private_member``). ``not_known``: the read says neither that the
    member is pinned nor that it is not, as an offer to it would be told
    to ask again; ``reason`` is ``seat_not_known`` and ``seat`` is
    ``None``. Either the member's mob could not answer for it at this
    read. Or the member is seated and the exchange does not know: an apply
    that names a new acceptor in its mob is being recorded, or an apply of
    this run is still owed (its write has no known outcome, or its pin
    could not be made). While one is owed, a seated member no apply pinned
    reads so, and so does every member listed among the offerers; an
    acceptor an earlier apply pinned still reads ``pinned``, except where
    the record the gateway read back holds a table this run did not
    declare, and there it reads so too. The gateway makes that
    apply again by itself. Or an earlier apply pinned the member under a
    table that is no longer the one this run declared, and no apply is
    owed: it reads so until an operator applies a declaration (a member no
    apply pinned reads ``no_apply_in_this_load`` there). The seat is read
    first: a member whose mob is
    not loaded, that has no live seat or that is private to a person reads
    ``not_pinned`` with that reason whatever the exchange holds. In every
    case but the last a later read answers by itself; in the last only an
    operator's apply does. The reasons are
    listed in :data:`WORK_ORDER_EXCHANGE_MEMBER_REASONS`. Every load of a
    mob begins with no member pinned, also where the launch carried the
    declaration. A standing or reason this SDK does not list is kept as
    the gateway sent it, and the SDK does not check that a reason belongs
    to its standing. ``pairs`` are the ids of the rows that name the
    member.

    The reason is shown here and nowhere a member reads: an offer that is
    refused gets one answer whatever the cause.
    """

    mob: str | None
    member: str | None
    pairs: tuple[str, ...]
    standing: str
    seat: WorkOrderExchangeSeat | None = None
    reason: str | None = None
    extra: Mapping[str, Any] = dataclasses.field(default_factory=dict)

    @property
    def known_standing(self) -> bool:
        """Whether ``standing`` is one of
        :data:`WORK_ORDER_EXCHANGE_MEMBER_STANDINGS`."""
        return self.standing in WORK_ORDER_EXCHANGE_MEMBER_STANDINGS

    @property
    def known_reason(self) -> bool:
        """Whether ``reason`` is one of
        :data:`WORK_ORDER_EXCHANGE_MEMBER_REASONS`; false when there is
        none."""
        return self.reason in WORK_ORDER_EXCHANGE_MEMBER_REASONS

    @property
    def pinned(self) -> bool:
        """Whether the member's seat is pinned (``standing`` ``pinned``)."""
        return self.standing == "pinned"

    @classmethod
    def from_dict(cls, data: Any) -> WorkOrderExchangeMember:
        data = _answer(data, "a declared member")
        pairs = data.get("pairs")
        seat = data.get("seat")
        return cls(
            mob=_text(data.get("mob")),
            member=_text(data.get("member")),
            pairs=tuple(
                pair for pair in (pairs if isinstance(pairs, list) else []) if isinstance(pair, str)
            ),
            standing=_text(data.get("standing")) or "",
            seat=WorkOrderExchangeSeat.from_dict(seat) if isinstance(seat, dict) else None,
            reason=_text(data.get("reason")),
            extra=_rest(data, _MEMBER_NAMED),
        )


_EXCHANGE_NAMED: frozenset[str] = frozenset(
    {
        "revision",
        "pairs",
        "unreadable",
        "kept",
        "launch",
        "declared_in_this_run",
        "members",
        "offerers",
        "outcome",
    }
)


@dataclass(frozen=True)
class WorkOrderExchange:
    """The host's applied exchange declaration, as
    ``workgraph_exchanges_get`` reads it and ``workgraph_exchanges_apply``
    answers it.

    ``revision`` is the applied declaration's; ``None`` when none is
    applied (no row is in force). ``pairs`` are its rows, a withdrawn row
    included, with its state and revision; ``members`` each member a row
    in force names as its acceptor, with how it stands; ``offerers`` each
    member that may offer under a row in force, in the same shape. An
    apply marks offerers as it marks acceptors, and every load of a mob
    begins with no mark for them too. A row that admits every member of
    its mob names nobody: of its mob, the members an apply marked in this
    load are listed and a member with no mark is not. A member only a
    withdrawn row names is in neither list. A gateway that answers no
    ``offerers`` reads as an empty list. ``unreadable``
    says why the stored declaration is not in force when it could not be
    read. ``kept`` is whether the host's records keep an applied
    declaration past this launch. ``launch`` says what became of the
    declaration the launch's options carried, one of
    :data:`WORK_ORDER_EXCHANGE_LAUNCHES` (kept as sent when not listed).

    ``declared_in_this_run`` is whether this run of the gateway declared
    the applied table: its launch's declaration stands as the applied
    one, or an operator's apply answered in this run. A pair listed with
    a ``state`` of kind ``in_force`` admits a use only where it is true.
    It is on the read and on an apply's answer; ``None`` where the
    gateway answers no such member (one from before it), which says
    nothing either way.

    A table admits uses only in the run of the gateway that declared it.
    A kept table is read back after a restart, so ``pairs`` still lists
    its rows (``launch`` reads ``absent`` where the launch carried none)
    while ``declared_in_this_run`` is false, and every use of a row is
    refused ``authority_not_live`` until ``workgraph_exchanges_apply`` is
    called in the new run.

    ``outcome`` is an apply's: one of
    :data:`WORK_ORDER_EXCHANGE_APPLY_OUTCOMES` (``applied``, or
    ``unchanged`` for the declaration that was applied already; its members
    are pinned again all the same). ``None`` on a read.
    """

    revision: int | None
    pairs: tuple[WorkOrderExchangePair, ...]
    members: tuple[WorkOrderExchangeMember, ...]
    launch: str
    kept: bool
    offerers: tuple[WorkOrderExchangeMember, ...] = ()
    declared_in_this_run: bool | None = None
    unreadable: str | None = None
    outcome: str | None = None
    extra: Mapping[str, Any] = dataclasses.field(default_factory=dict)

    @property
    def known_launch(self) -> bool:
        """Whether ``launch`` is one of :data:`WORK_ORDER_EXCHANGE_LAUNCHES`."""
        return self.launch in WORK_ORDER_EXCHANGE_LAUNCHES

    @property
    def known_outcome(self) -> bool:
        """Whether ``outcome`` is one of
        :data:`WORK_ORDER_EXCHANGE_APPLY_OUTCOMES`; false on a read."""
        return self.outcome in WORK_ORDER_EXCHANGE_APPLY_OUTCOMES

    def member(self, member: str, mob: str | None = None) -> WorkOrderExchangeMember | None:
        """The declared member named ``member`` (of the mob ``mob`` when
        given), or ``None``."""
        for row in self.members:
            if row.member == member and (mob is None or row.mob == mob):
                return row
        return None

    def offerer(self, member: str, mob: str | None = None) -> WorkOrderExchangeMember | None:
        """The declared offerer named ``member`` (of the mob ``mob`` when
        given), or ``None``."""
        for row in self.offerers:
            if row.member == member and (mob is None or row.mob == mob):
                return row
        return None

    @classmethod
    def from_dict(cls, data: Any) -> WorkOrderExchange:
        data = _answer(data, "the exchange declaration")
        pairs = data.get("pairs")
        members = data.get("members")
        if not isinstance(pairs, list) or not isinstance(members, list):
            raise ContractMismatchError(
                "the exchange declaration has no list of pairs or no list of members"
            )
        # A gateway from before the offerers list answers none: no row,
        # which is what such a gateway marks. A value that is no list is
        # not an answer this SDK reads.
        offerers = data.get("offerers")
        if offerers is None:
            offerers = []
        if not isinstance(offerers, list):
            raise ContractMismatchError(
                "the exchange declaration's offerers must be a list"
            )
        # Whether this run declared the table is the gateway's to say. One
        # that says nothing (from before the member) leaves it unsaid:
        # never read as false. A value that is no boolean is not an
        # answer this SDK reads.
        declared = data.get("declared_in_this_run")
        if declared is not None and not isinstance(declared, bool):
            raise ContractMismatchError(
                "the exchange declaration's declared_in_this_run must be a boolean"
            )
        return cls(
            revision=_count(data.get("revision")),
            pairs=tuple(WorkOrderExchangePair.from_dict(pair) for pair in pairs),
            members=tuple(WorkOrderExchangeMember.from_dict(member) for member in members),
            launch=_text(data.get("launch")) or "",
            kept=data.get("kept") is True,
            offerers=tuple(WorkOrderExchangeMember.from_dict(row) for row in offerers),
            declared_in_this_run=declared,
            unreadable=_text(data.get("unreadable")),
            outcome=_text(data.get("outcome")),
            extra=_rest(data, _EXCHANGE_NAMED),
        )
