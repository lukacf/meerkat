"""Work orders from host code: the twelve doors under ``meta/workgraph/``.

``MobHandle`` has one call per door: the six writes on an order
(``workgraph_orders_offer``, ``workgraph_orders_withdraw``,
``workgraph_orders_accept``, ``workgraph_orders_decline``,
``workgraph_orders_close``, ``workgraph_orders_sever``), the four reads
(``workgraph_orders_get``, ``workgraph_orders_list``,
``workgraph_orders_pending``, ``workgraph_orders_pairs``), and
``workgraph_exchanges_get`` and
``workgraph_exchanges_apply``. These tests hold, over a scripted transport
and no gateway:

- what each call sends, as JSON;
- how each answer is read;
- that an order refusal (``-32061``) and an exchange error (``-32060``) are
  typed by their code and ``data.kind`` alone, never by the message;
- that a value of a Core-owned vocabulary this SDK does not list (a refusal
  kind, a standing, a state, an outcome) is kept as it was sent: no
  exception and no known value in its place;
- that every write takes the caller's ``operation_key`` and the SDK makes
  none.

The calls against a gateway's own doors are in
``test_work_orders_real_gateway.py``.
"""

from __future__ import annotations

import asyncio
import inspect
import json
from typing import Any

import pytest

import meerkat_meta
import meerkat_meta.errors as errors_module
import meerkat_meta.work_orders as work_orders_module
from meerkat_meta.errors import (
    ContractMismatchError,
    RpcError,
    WorkGraphConflictError,
    WorkOrderExchangeApplyRefusedError,
    WorkOrderExchangeError,
    WorkOrderExchangeOutcomeNotKnownError,
    WorkOrderRefusal,
    WorkOrderRefusedError,
)
from meerkat_meta.runtime import MobHandle, _rpc_error_from_payload
from meerkat_meta.types import CapabilitiesResult
from meerkat_meta.work_orders import (
    WorkOrderExchange,
    WorkOrderOffer,
    WorkOrderOutcome,
    WorkOrderPage,
    WorkOrderRead,
    work_order_member,
    work_order_reason,
)

from .test_identity_first_turn_tickets import _make_runtime

OFFER = "meta/workgraph/orders/offer"
WITHDRAW = "meta/workgraph/orders/withdraw"
ACCEPT = "meta/workgraph/orders/accept"
DECLINE = "meta/workgraph/orders/decline"
CLOSE = "meta/workgraph/orders/close"
SEVER = "meta/workgraph/orders/sever"
GET = "meta/workgraph/orders/get"
LIST = "meta/workgraph/orders/list"
PENDING = "meta/workgraph/orders/pending"
PAIRS = "meta/workgraph/orders/pairs"
EXCHANGES_GET = "meta/workgraph/exchanges/get"
EXCHANGES_APPLY = "meta/workgraph/exchanges/apply"

# The twelve doors, as the gateway names them.
DOORS = (
    OFFER,
    WITHDRAW,
    ACCEPT,
    DECLINE,
    CLOSE,
    SEVER,
    GET,
    LIST,
    PENDING,
    PAIRS,
    EXCHANGES_GET,
    EXCHANGES_APPLY,
)
# The four inputs on an existing order beside the withdrawal, each with the
# call that sends it.
INPUT_CALLS = {
    WITHDRAW: "workgraph_orders_withdraw",
    ACCEPT: "workgraph_orders_accept",
    DECLINE: "workgraph_orders_decline",
    CLOSE: "workgraph_orders_close",
    SEVER: "workgraph_orders_sever",
}

ORDER_ID = "order_0193a1b2-0000-7000-8000-000000000001"
ITEM_ID = "wi_7a1c"
HOST = {"kind": "local", "key": {"kind": "principal", "id": "host"}}
INTAKE = {
    "kind": "local",
    "key": {"kind": "mob_agent", "id": "mob-a/intake"},
    "seat": {"mob_incarnation": "inc-1", "member_generation": 2},
}


def _order(**changes: Any) -> dict[str, Any]:
    """An offered transfer as ``orders/get`` answers it (Core's read)."""
    order: dict[str, Any] = {
        "id": ORDER_ID,
        "realm_id": "realm-1",
        "namespace": "default",
        "protocol": 1,
        "version": 1,
        "kind": "transfer",
        "offerer": HOST,
        "acceptor": INTAKE,
        "subject": {"item": {"item_id": ITEM_ID, "item_revision": 4}},
        "terms": {"note": "yours if you take it"},
        "state": "offered",
        "decisions": [
            {
                "step": "offer",
                "input": "offer",
                "actor": {"party": HOST, "source": "host_principal"},
                "authority": {"kind": "namespace_grant", "realm_id": "realm-1", "namespace": "default"},
                "identity": {"key": "offer-1", "request_digest": "v1:sha256:00"},
                "order_version": 1,
                "at": "2026-11-29T10:00:00Z",
            }
        ],
        "created_at": "2026-11-29T10:00:00Z",
        "updated_at": "2026-11-29T10:00:00Z",
        "standing": "current",
    }
    order.update(changes)
    return order


def _receipt(**changes: Any) -> dict[str, Any]:
    receipt: dict[str, Any] = {
        "order_id": ORDER_ID,
        "step": "offer",
        "input": "offer",
        "identity": {"key": "offer-1", "request_digest": "v1:sha256:00"},
        "order_version": 1,
        "state": "offered",
        "at": "2026-11-29T10:00:00Z",
    }
    receipt.update(changes)
    return receipt


def _exchange(**changes: Any) -> dict[str, Any]:
    """The applied declaration as the exchange doors answer it.

    Three rows, two in force and one withdrawn. The withdrawn row stays
    among the rows with its state and revision, and the member only it names
    (``ghost``) is in no list: ``members`` lists a member only by a row in
    force.
    """
    exchange: dict[str, Any] = {
        "revision": 2,
        "pairs": [
            {
                "id": "desk-to-intake",
                "generation": 1,
                "state": {"kind": "in_force"},
                "pending": False,
                "label": None,
                "offerer_mob": "mob-a",
                "offerers": {"kind": "every_member"},
                "acceptor_mob": "mob-a",
                "acceptor_member": "intake",
                "route": {"kind": "same_host"},
                "disclose": ["title"],
            },
            {
                "id": "desk-to-ghost",
                "generation": 1,
                "state": {"kind": "withdrawn", "revision": 2},
                "pending": False,
                "label": "retired",
                "offerer_mob": "mob-a",
                "offerers": {"kind": "members", "members": ["desk"]},
                "acceptor_mob": "mob-a",
                "acceptor_member": "ghost",
                "route": {"kind": "same_host"},
                "disclose": [],
            },
            {
                "id": "desk-to-records",
                "generation": 1,
                "state": {"kind": "in_force"},
                "pending": False,
                "label": None,
                "offerer_mob": "mob-a",
                "offerers": {"kind": "members", "members": ["desk"]},
                "acceptor_mob": "mob-a",
                "acceptor_member": "records",
                "route": {"kind": "same_host"},
                "disclose": [],
            },
        ],
        "unreadable": None,
        "kept": True,
        "launch": "absent",
        "members": [
            {
                "mob": "mob-a",
                "member": "intake",
                "pairs": ["desk-to-intake"],
                "standing": "pinned",
                "seat": {"mob_incarnation": "inc-1", "member_generation": 2},
                "reason": None,
            },
            {
                "mob": "mob-a",
                "member": "records",
                "pairs": ["desk-to-records"],
                "standing": "not_pinned",
                "seat": None,
                "reason": "no_live_seat",
            },
        ],
    }
    exchange.update(changes)
    return exchange


class _Gateway:
    """A transport that records every request and answers by method.

    ``answers`` gives a method its ``{"result": ...}`` or ``{"error": ...}``;
    a method without one answers an empty result.
    """

    def __init__(self, answers: dict[str, dict[str, Any]] | None = None) -> None:
        self.requests: list[dict[str, Any]] = []
        self.request_timeout = 60.0
        self.answers = answers or {}

    def _answer(self, request: dict[str, Any]) -> dict[str, Any]:
        # As the wire carries it: what does not survive JSON was never sent.
        self.requests.append(json.loads(json.dumps(request)))
        own = self.answers.get(str(request.get("method")), {"result": {}})
        return {"jsonrpc": "2.0", "id": request.get("id"), **own}

    def sent(self) -> list[tuple[str, dict[str, Any]]]:
        return [
            (str(request.get("method")), dict(request.get("params") or {}))
            for request in self.requests
        ]

    async def send_async(self, request: dict[str, Any], *, timeout: float | None = None):
        await asyncio.sleep(0)
        return self._answer(request)

    def send_sync(self, request: dict[str, Any]):
        return self._answer(request)


def _handle(answers: dict[str, dict[str, Any]] | None = None) -> tuple[MobHandle, _Gateway]:
    gateway = _Gateway(answers)
    return _make_runtime(gateway).mob_handle(), gateway


def _error(code: int, data: Any, message: str = "refused", method: str = OFFER) -> RpcError:
    payload: dict[str, Any] = {"code": code, "message": message}
    if data is not None:
        payload["data"] = data
    return _rpc_error_from_payload(payload, request_id="r-1", method=method)


# -- The inventory ------------------------------------------------------------


def test_the_handle_has_one_call_per_door_and_the_package_exports_the_surface() -> None:
    calls = {
        "workgraph_orders_offer": OFFER,
        "workgraph_orders_withdraw": WITHDRAW,
        "workgraph_orders_accept": ACCEPT,
        "workgraph_orders_decline": DECLINE,
        "workgraph_orders_close": CLOSE,
        "workgraph_orders_sever": SEVER,
        "workgraph_orders_get": GET,
        "workgraph_orders_list": LIST,
        "workgraph_orders_pending": PENDING,
        "workgraph_orders_pairs": PAIRS,
        "workgraph_exchanges_get": EXCHANGES_GET,
        "workgraph_exchanges_apply": EXCHANGES_APPLY,
    }
    assert sorted(calls.values()) == sorted(DOORS)
    for name, method in calls.items():
        call = getattr(MobHandle, name)
        assert inspect.iscoroutinefunction(call), name
        # Each call names its door once, in full.
        assert inspect.getsource(call).count(f'"{method}"') == 1, name
    # The handle's order and exchange calls are these twelve, and no other.
    family = {
        name
        for name in vars(MobHandle)
        if name.startswith(("workgraph_orders_", "workgraph_exchanges_"))
    }
    assert family == set(calls)
    for name in (
        "WORK_ORDER_REFUSED_CODE",
        "WORK_ORDER_REFUSAL_KINDS",
        "WorkOrderRefusal",
        "WorkOrderRefusedError",
        "WORK_ORDER_EXCHANGE_REFUSED_CODE",
        "WORK_ORDER_EXCHANGE_ERROR_KINDS",
        "WORK_ORDER_EXCHANGE_APPLY_REFUSALS",
        "WorkOrderExchangeError",
        "WorkOrderExchangeApplyRefusedError",
        "WorkOrderExchangeOutcomeNotKnownError",
        "WorkOrderExchangeSeatsNotKnownError",
        *[name for name in work_orders_module.__all__ if not name.endswith("_params")],
    ):
        assert name in meerkat_meta.__all__, name
        assert getattr(meerkat_meta, name) is not None


# -- The feature capabilities -------------------------------------------------


def test_the_two_feature_names_are_read_from_a_result_or_a_list() -> None:
    assert meerkat_meta.WORK_ORDERS_V1 == "work_orders.v1"
    assert (
        meerkat_meta.WORK_ORDERS_LAUNCH_DECLARATION_V1 == "work_orders.launch_declaration.v1"
    )
    serves = meerkat_meta.supports_work_orders
    launch = meerkat_meta.supports_work_order_launch_declaration

    both = ["mob_addressing", "work_orders.v1", "work_orders.launch_declaration.v1"]
    assert serves(both) and launch(both)
    # Each name says its own thing: neither stands for the other.
    assert serves(["work_orders.v1"]) and not launch(["work_orders.v1"])
    assert launch(("work_orders.launch_declaration.v1",))
    assert not serves(["work_orders.launch_declaration.v1"])
    # A name that only looks like one is not one.
    for near in (["work_orders"], ["work_orders.v2"], ["workgraph"], []):
        assert not serves(near) and not launch(near)

    # The version says nothing here: the listed names alone decide.
    listed = CapabilitiesResult.from_dict(
        {"contract_version": "0.9.19", "methods": [], "feature_capabilities": both}
    )
    assert serves(listed) and launch(listed)
    bare = CapabilitiesResult.from_dict({"contract_version": "0.9.19", "methods": []})
    assert not serves(bare) and not launch(bare)


@pytest.mark.asyncio
async def test_the_order_calls_send_their_request_without_reading_the_capability() -> None:
    handle, gateway = _handle({PENDING: {"result": {"orders": [], "next_cursor": None}}})

    await handle.workgraph_orders_pending()

    # The check is the caller's to make: the call itself asks nothing first.
    assert [method for method, _ in gateway.sent()] == [PENDING]


# -- orders/offer -------------------------------------------------------------


@pytest.mark.asyncio
async def test_an_offer_sends_cores_request_the_member_by_name_and_the_callers_key() -> None:
    handle, gateway = _handle(
        {OFFER: {"result": {"outcome": "committed", "receipt": _receipt()}}}
    )

    outcome = await handle.workgraph_orders_offer(
        "offer-1",
        WorkOrderOffer.transfer(
            "intake", ITEM_ID, 4, terms={"note": "yours if you take it"}
        ),
    )

    assert gateway.sent() == [
        (
            OFFER,
            {
                "operation_key": "offer-1",
                "kind": "transfer",
                "acceptor": {"kind": "member", "member": "intake"},
                "subject": {"item": {"item_id": ITEM_ID, "item_revision": 4}},
                "terms": {"note": "yours if you take it"},
            },
        )
    ]
    assert type(outcome) is WorkOrderOutcome
    assert (outcome.outcome, outcome.known_outcome) == ("committed", True)
    assert (outcome.committed, outcome.replayed, outcome.conflict) == (True, False, False)
    assert outcome.receipt is not None
    assert (outcome.receipt.order_id, outcome.receipt.order_version, outcome.receipt.state) == (
        ORDER_ID,
        1,
        "offered",
    )
    assert outcome.receipt.identity == {"key": "offer-1", "request_digest": "v1:sha256:00"}
    # The answer's order and step are the receipt's where it names none itself.
    assert (outcome.order_id, outcome.step, outcome.input_key) == (ORDER_ID, "offer", None)


@pytest.mark.asyncio
async def test_an_assign_offer_and_an_offer_given_as_cores_request_are_sent_as_they_are() -> None:
    handle, gateway = _handle({OFFER: {"result": {"outcome": "committed", "receipt": _receipt()}}})

    await handle.workgraph_orders_offer(
        "offer-2",
        WorkOrderOffer.assign(
            work_order_member("intake"),
            "Triage the queue",
            description="Everything older than a day",
            parent={"item_id": "wi_parent"},
            supersedes="wo_older",
            namespace="default",
        ),
    )
    # Core's own request, with one of its own designations and a member this
    # SDK names nowhere: sent as given.
    await handle.workgraph_orders_offer(
        "offer-3",
        {
            "kind": "transfer",
            "acceptor": {"kind": "local", "key": {"kind": "principal", "id": "ops"}},
            "subject": {"item": {"item_id": ITEM_ID, "item_revision": 4}},
            "protocol": 1,
            "a_later_member": {"kept": True},
        },
    )

    assert gateway.sent() == [
        (
            OFFER,
            {
                "operation_key": "offer-2",
                "kind": "assign",
                "acceptor": {"kind": "member", "member": "intake"},
                "subject": {
                    "proposed": {
                        "title": "Triage the queue",
                        "description": "Everything older than a day",
                    }
                },
                "parent": {"item_id": "wi_parent"},
                "supersedes": "wo_older",
                "namespace": "default",
            },
        ),
        (
            OFFER,
            {
                "operation_key": "offer-3",
                "kind": "transfer",
                "acceptor": {"kind": "local", "key": {"kind": "principal", "id": "ops"}},
                "subject": {"item": {"item_id": ITEM_ID, "item_revision": 4}},
                "protocol": 1,
                "a_later_member": {"kept": True},
            },
        ),
    ]


@pytest.mark.asyncio
@pytest.mark.parametrize("member", ["counterpart_order", "realm_id"])
async def test_an_offer_never_sends_the_other_sides_order_or_a_realm(member: str) -> None:
    handle, gateway = _handle()
    transfer = WorkOrderOffer.transfer("intake", ITEM_ID, 4)
    as_request = {**transfer.to_dict(), member: "x"}
    with_extra = WorkOrderOffer(
        kind="transfer",
        acceptor="intake",
        subject={"item": {"item_id": ITEM_ID, "item_revision": 4}},
        extra={member: "x"},
    )

    for offer in (as_request, with_extra):
        with pytest.raises(ValueError, match=member):
            await handle.workgraph_orders_offer("offer-1", offer)

    assert gateway.sent() == []
    # No offer the SDK builds carries either member.
    for built in (transfer, WorkOrderOffer.assign("intake", "A title")):
        assert not {"counterpart_order", "realm_id"} & set(built.to_dict())


@pytest.mark.asyncio
async def test_the_two_writes_take_the_callers_key_and_the_sdk_makes_none() -> None:
    handle, gateway = _handle(
        {
            OFFER: {"result": {"outcome": "replayed", "receipt": _receipt()}},
            WITHDRAW: {"result": {"outcome": "replayed", "receipt": _receipt(step="decision")}},
        }
    )
    offer = WorkOrderOffer.transfer("intake", ITEM_ID, 4)

    # The key has no default: a write without one is not a call.
    for name in ("workgraph_orders_offer", *INPUT_CALLS.values()):
        key = inspect.signature(getattr(handle, name)).parameters["operation_key"]
        assert key.default is inspect.Parameter.empty, name
    with pytest.raises(TypeError):
        await handle.workgraph_orders_offer(offer=offer)  # type: ignore[call-arg]
    with pytest.raises(TypeError):
        await handle.workgraph_orders_withdraw(order_id=ORDER_ID, expected_version=1)  # type: ignore[call-arg]
    # A key that is no text, or blank, is refused before anything is sent.
    for not_a_key in (None, 7, b"offer-1"):
        with pytest.raises(TypeError):
            await handle.workgraph_orders_offer(not_a_key, offer)  # type: ignore[arg-type]
        with pytest.raises(TypeError):
            await handle.workgraph_orders_withdraw(not_a_key, ORDER_ID, 1)  # type: ignore[arg-type]
    for blank in ("", "   "):
        with pytest.raises(ValueError):
            await handle.workgraph_orders_offer(blank, offer)
        with pytest.raises(ValueError):
            await handle.workgraph_orders_withdraw(blank, ORDER_ID, 1)
    # The key is the call's own argument, never a member of the offer.
    with pytest.raises(ValueError, match="operation_key"):
        await handle.workgraph_orders_offer("offer-1", {**offer.to_dict(), "operation_key": "x"})
    assert gateway.sent() == []

    # A retry is the same call again: the same key leaves, and the second
    # answer is the first receipt.
    first = await handle.workgraph_orders_offer("offer-1", offer)
    second = await handle.workgraph_orders_offer("offer-1", offer)
    await handle.workgraph_orders_withdraw("withdraw-1", ORDER_ID, 1)
    await handle.workgraph_orders_withdraw("withdraw-1", ORDER_ID, 1)

    sent = gateway.sent()
    assert [params["operation_key"] for _, params in sent] == [
        "offer-1",
        "offer-1",
        "withdraw-1",
        "withdraw-1",
    ]
    assert sent[0] == sent[1] and sent[2] == sent[3]
    assert first == second and second.replayed


# -- orders/withdraw ----------------------------------------------------------


@pytest.mark.asyncio
async def test_a_withdrawal_sends_the_key_the_order_and_the_version_it_read() -> None:
    handle, gateway = _handle(
        {
            WITHDRAW: {
                "result": {
                    "outcome": "committed",
                    "receipt": _receipt(
                        step="decision", input="withdraw", order_version=2, state="withdrawn"
                    ),
                }
            }
        }
    )

    outcome = await handle.workgraph_orders_withdraw("withdraw-1", ORDER_ID, 1)

    assert gateway.sent() == [
        (WITHDRAW, {"operation_key": "withdraw-1", "order_id": ORDER_ID, "expected_version": 1})
    ]
    assert outcome.committed
    assert outcome.receipt is not None
    assert (outcome.receipt.input, outcome.receipt.order_version, outcome.receipt.state) == (
        "withdraw",
        2,
        "withdrawn",
    )

    for not_a_version in (None, "1", 1.0, True):
        with pytest.raises(TypeError):
            await handle.workgraph_orders_withdraw("withdraw-2", ORDER_ID, not_a_version)  # type: ignore[arg-type]
    with pytest.raises(ValueError):
        await handle.workgraph_orders_withdraw("withdraw-2", ORDER_ID, -1)
    with pytest.raises(TypeError):
        await handle.workgraph_orders_withdraw("withdraw-2", 7, 1)  # type: ignore[arg-type]
    assert len(gateway.sent()) == 1


def test_a_conflict_is_an_outcome_with_what_owns_the_key_and_no_receipt() -> None:
    outcome = WorkOrderOutcome.from_dict(
        {"outcome": "conflict", "input_key": "offer-1", "order_id": ORDER_ID, "step": "offer"}
    )

    assert (outcome.outcome, outcome.conflict, outcome.known_outcome) == ("conflict", True, True)
    assert outcome.receipt is None
    assert (outcome.input_key, outcome.order_id, outcome.step) == ("offer-1", ORDER_ID, "offer")


def test_an_outcome_this_sdk_does_not_list_is_kept_as_it_was_sent() -> None:
    outcome = WorkOrderOutcome.from_dict(
        {"outcome": "held", "receipt": _receipt(state="parked"), "until": "a decision"}
    )

    # Not an exception, and not one of the three this SDK knows.
    assert (outcome.outcome, outcome.known_outcome) == ("held", False)
    assert (outcome.committed, outcome.replayed, outcome.conflict) == (False, False, False)
    assert outcome.receipt is not None and outcome.receipt.state == "parked"
    assert outcome.extra == {"until": "a decision"}
    assert work_orders_module.WORK_ORDER_OUTCOMES == frozenset(
        {"committed", "replayed", "conflict"}
    )


@pytest.mark.parametrize("answer", [None, [], "committed", {}, {"outcome": 3}])
def test_an_answer_that_names_no_outcome_is_not_read_as_one(answer: Any) -> None:
    with pytest.raises(ContractMismatchError):
        WorkOrderOutcome.from_dict(answer)


# -- orders/accept, decline, close and sever ----------------------------------

# The arguments each input call takes beside the key, the order and the
# version, for a call that states as little as it may.
INPUT_ARGUMENTS: dict[str, dict[str, Any]] = {
    WITHDRAW: {},
    ACCEPT: {},
    DECLINE: {"reason": "not the host's to do"},
    CLOSE: {"outcome": "cancelled"},
    SEVER: {},
}
# What those arguments put on the wire beside the three.
INPUT_MEMBERS: dict[str, dict[str, Any]] = {
    WITHDRAW: {},
    ACCEPT: {},
    DECLINE: {"reason": {"note": "not the host's to do"}},
    CLOSE: {"outcome": "cancelled"},
    SEVER: {},
}


def _input_call(handle: MobHandle, method: str) -> Any:
    return getattr(handle, INPUT_CALLS[method])


@pytest.mark.asyncio
@pytest.mark.parametrize("method", sorted(INPUT_CALLS))
async def test_an_input_sends_the_key_the_order_the_version_and_its_own_members(
    method: str,
) -> None:
    handle, gateway = _handle(
        {method: {"result": {"outcome": "committed", "receipt": _receipt(step="decision")}}}
    )

    outcome = await _input_call(handle, method)(
        "input-1", ORDER_ID, 3, **INPUT_ARGUMENTS[method]
    )

    assert gateway.sent() == [
        (
            method,
            {
                "operation_key": "input-1",
                "order_id": ORDER_ID,
                "expected_version": 3,
                **INPUT_MEMBERS[method],
            },
        )
    ]
    # The method names the input: no request names a kind.
    assert "kind" not in gateway.sent()[0][1]
    assert type(outcome) is WorkOrderOutcome and outcome.committed


@pytest.mark.asyncio
async def test_an_accept_has_no_members_of_its_own_and_reads_the_receipt() -> None:
    handle, gateway = _handle(
        {
            ACCEPT: {
                "result": {
                    "outcome": "committed",
                    "receipt": _receipt(
                        step="decision",
                        input="accept",
                        order_version=2,
                        state="accepted",
                        item={"item_id": ITEM_ID, "revision_before": 4, "revision_after": 5},
                    ),
                }
            }
        }
    )

    outcome = await handle.workgraph_orders_accept("host-accepts", ORDER_ID, 1)

    assert gateway.sent() == [
        (ACCEPT, {"operation_key": "host-accepts", "order_id": ORDER_ID, "expected_version": 1})
    ]
    assert outcome.receipt is not None
    assert (outcome.receipt.input, outcome.receipt.state, outcome.receipt.order_version) == (
        "accept",
        "accepted",
        2,
    )
    assert outcome.receipt.item == {
        "item_id": ITEM_ID,
        "revision_before": 4,
        "revision_after": 5,
    }
    # An accept takes nothing but the three and what Core may add later.
    parameters = set(inspect.signature(handle.workgraph_orders_accept).parameters)
    assert parameters == {"operation_key", "order_id", "expected_version", "extra"}


@pytest.mark.asyncio
async def test_a_decline_needs_a_reason_a_note_or_cores_object() -> None:
    handle, gateway = _handle(
        {DECLINE: {"result": {"outcome": "committed", "receipt": _receipt(state="declined")}}}
    )

    await handle.workgraph_orders_decline("d-1", ORDER_ID, 1, "not the host's to do")
    await handle.workgraph_orders_decline(
        "d-2", ORDER_ID, 1, work_order_reason("another protocol", code="protocol_unsupported")
    )
    # A reason that states nothing is still the decline's reason.
    await handle.workgraph_orders_decline("d-3", ORDER_ID, 1, reason={})
    # A code this SDK does not list is the gateway's to judge.
    await handle.workgraph_orders_decline("d-4", ORDER_ID, 1, {"code": "too_busy"})

    assert [params["reason"] for _, params in gateway.sent()] == [
        {"note": "not the host's to do"},
        {"code": "protocol_unsupported", "note": "another protocol"},
        {},
        {"code": "too_busy"},
    ]
    assert work_orders_module.WORK_ORDER_REASON_CODES == frozenset(
        {"unspecified", "protocol_unsupported", "offer_expired"}
    )

    # A decline without its reason is not a call, and sends nothing.
    with pytest.raises(TypeError):
        await handle.workgraph_orders_decline("d-5", ORDER_ID, 1)  # type: ignore[call-arg]
    for not_a_reason in (None, 7, ["busy"]):
        with pytest.raises(TypeError):
            await handle.workgraph_orders_decline("d-5", ORDER_ID, 1, not_a_reason)  # type: ignore[arg-type]
    with pytest.raises(ValueError):
        await handle.workgraph_orders_decline("d-5", ORDER_ID, 1, "")
    assert len(gateway.sent()) == 4


@pytest.mark.asyncio
async def test_a_close_sends_its_outcome_and_evidence_by_id_or_as_cores_object() -> None:
    handle, gateway = _handle(
        {CLOSE: {"result": {"outcome": "committed", "receipt": _receipt(state="closed")}}}
    )
    digest = {"kind": "counterpart_digest", "evidence_kind": "report", "digest": "sha256:00"}

    await handle.workgraph_orders_close(
        "c-1", ORDER_ID, 2, "completed", evidence=["ev-1", digest]
    )
    await handle.workgraph_orders_close(
        "c-2", ORDER_ID, 2, "failed", reason="the upstream API is gone"
    )
    await handle.workgraph_orders_close("c-3", ORDER_ID, 2, outcome="cancelled")
    # An outcome this SDK does not list is the gateway's to judge.
    await handle.workgraph_orders_close("c-4", ORDER_ID, 2, "postponed")

    assert gateway.sent() == [
        (
            CLOSE,
            {
                "operation_key": "c-1",
                "order_id": ORDER_ID,
                "expected_version": 2,
                "outcome": "completed",
                # An id names evidence on the subject item.
                "evidence": [{"kind": "item", "evidence_id": "ev-1"}, digest],
            },
        ),
        (
            CLOSE,
            {
                "operation_key": "c-2",
                "order_id": ORDER_ID,
                "expected_version": 2,
                "outcome": "failed",
                "reason": {"note": "the upstream API is gone"},
            },
        ),
        # No evidence and no reason: neither member is sent.
        (
            CLOSE,
            {"operation_key": "c-3", "order_id": ORDER_ID, "expected_version": 2, "outcome": "cancelled"},
        ),
        (
            CLOSE,
            {"operation_key": "c-4", "order_id": ORDER_ID, "expected_version": 2, "outcome": "postponed"},
        ),
    ]
    assert work_orders_module.WORK_ORDER_CLOSE_OUTCOMES == frozenset(
        {"completed", "failed", "cancelled", "handed_over"}
    )

    # A close without its outcome is not a call; evidence is a list.
    with pytest.raises(TypeError):
        await handle.workgraph_orders_close("c-5", ORDER_ID, 2)  # type: ignore[call-arg]
    for not_an_outcome in (None, 7):
        with pytest.raises(TypeError):
            await handle.workgraph_orders_close("c-5", ORDER_ID, 2, not_an_outcome)  # type: ignore[arg-type]
    for not_a_list in ("ev-1", {"kind": "item", "evidence_id": "ev-1"}, [7]):
        with pytest.raises(TypeError):
            await handle.workgraph_orders_close(
                "c-5", ORDER_ID, 2, "completed", evidence=not_a_list  # type: ignore[arg-type]
            )
    assert len(gateway.sent()) == 4


@pytest.mark.asyncio
async def test_a_sever_and_a_withdrawal_send_a_reason_only_when_it_is_given() -> None:
    handle, gateway = _handle(
        {
            # What the commit records follows from what it finds: a sever
            # can end the order as a lapse.
            SEVER: {
                "result": {
                    "outcome": "committed",
                    "receipt": _receipt(step="closure", input="lapse", state="lapsed"),
                }
            },
            WITHDRAW: {"result": {"outcome": "committed", "receipt": _receipt(state="withdrawn")}},
        }
    )

    ended = await handle.workgraph_orders_sever("s-1", ORDER_ID, 2)
    await handle.workgraph_orders_sever("s-2", ORDER_ID, 2, reason="the clerk was retired")
    await handle.workgraph_orders_withdraw("w-1", ORDER_ID, 1, reason=work_order_reason("no longer needed"))

    assert gateway.sent() == [
        (SEVER, {"operation_key": "s-1", "order_id": ORDER_ID, "expected_version": 2}),
        (
            SEVER,
            {
                "operation_key": "s-2",
                "order_id": ORDER_ID,
                "expected_version": 2,
                "reason": {"note": "the clerk was retired"},
            },
        ),
        (
            WITHDRAW,
            {
                "operation_key": "w-1",
                "order_id": ORDER_ID,
                "expected_version": 1,
                "reason": {"note": "no longer needed"},
            },
        ),
    ]
    # The receipt says what was recorded, whatever the call was named.
    assert ended.receipt is not None
    assert (ended.receipt.input, ended.receipt.state) == ("lapse", "lapsed")


@pytest.mark.asyncio
@pytest.mark.parametrize("method", sorted(INPUT_CALLS))
@pytest.mark.parametrize(
    "member", ["kind", "realm_id", "operation_key", "order_id", "expected_version"]
)
async def test_an_input_never_sends_a_kind_a_realm_or_a_second_copy_of_its_arguments(
    method: str, member: str
) -> None:
    handle, gateway = _handle()

    with pytest.raises(ValueError, match=member):
        await _input_call(handle, method)(
            "input-1", ORDER_ID, 1, **INPUT_ARGUMENTS[method], extra={member: "accept"}
        )

    assert gateway.sent() == []


@pytest.mark.asyncio
@pytest.mark.parametrize("method", sorted(INPUT_CALLS))
async def test_an_input_takes_the_callers_key_a_text_order_and_a_whole_version(
    method: str,
) -> None:
    handle, gateway = _handle(
        {method: {"result": {"outcome": "replayed", "receipt": _receipt(step="decision")}}}
    )
    call = _input_call(handle, method)
    more = INPUT_ARGUMENTS[method]

    with pytest.raises(TypeError):
        await call(order_id=ORDER_ID, expected_version=1, **more)
    for not_a_key in (None, 7, b"input-1"):
        with pytest.raises(TypeError):
            await call(not_a_key, ORDER_ID, 1, **more)
    for blank in ("", "   "):
        with pytest.raises(ValueError):
            await call(blank, ORDER_ID, 1, **more)
    with pytest.raises(TypeError):
        await call("input-1", 7, 1, **more)
    for not_a_version in (None, "1", 1.0, True):
        with pytest.raises(TypeError):
            await call("input-1", ORDER_ID, not_a_version, **more)
    with pytest.raises(ValueError):
        await call("input-1", ORDER_ID, -1, **more)
    assert gateway.sent() == []

    # A retry is the same call again: the same key leaves, and the second
    # answer is the first receipt. A further member of Core's input is sent
    # under its own name.
    first = await call("input-1", ORDER_ID, 1, **more)
    second = await call("input-1", ORDER_ID, 1, **more)
    await call("input-2", ORDER_ID, 1, **more, extra={"a_later_member": True})

    sent = gateway.sent()
    assert sent[0] == sent[1] and sent[0][1]["operation_key"] == "input-1"
    assert first == second and second.replayed
    assert sent[2][1]["a_later_member"] is True


@pytest.mark.asyncio
@pytest.mark.parametrize(
    ("method", "kind", "fields"),
    [
        (WITHDRAW, "not_offerer", {}),
        (ACCEPT, "not_intended_acceptor", {}),
        (ACCEPT, "offer_expired", {"order_id": ORDER_ID, "expired_at": "2026-11-29T10:00:00Z"}),
        (DECLINE, "stale_order_version", {"order_id": ORDER_ID, "expected": 1, "current": 2}),
        (CLOSE, "evidence_required", {}),
        (CLOSE, "evidence_unknown", {"evidence_id": "ev-9"}),
        # A sever while the holder sits in the seat the order pinned.
        (
            SEVER,
            "order_state_mismatch",
            {"order_id": ORDER_ID, "state": "accepted", "version": 2, "holder": INTAKE},
        ),
        # A caller that is neither the offerer nor an operator of the host.
        (SEVER, "order_not_found", {"order_id": ORDER_ID}),
        # A kind this SDK does not list, on a door this SDK knows.
        (SEVER, "holder_seat_not_known_ended", {"order_id": ORDER_ID}),
    ],
)
async def test_a_refused_input_raises_the_refusal_with_its_kind_and_fields(
    method: str, kind: str, fields: dict[str, Any]
) -> None:
    refusal = {"code": -32061, "message": "the door's sentence", "data": {"kind": kind, **fields}}
    handle, gateway = _handle({method: {"error": refusal}})

    with pytest.raises(WorkOrderRefusedError) as refused:
        await _input_call(handle, method)("input-1", ORDER_ID, 1, **INPUT_ARGUMENTS[method])

    assert (refused.value.kind, refused.value.details, refused.value.method) == (
        kind,
        fields,
        method,
    )
    assert refused.value.known_kind == (kind in errors_module.WORK_ORDER_REFUSAL_KINDS)
    assert [sent_method for sent_method, _ in gateway.sent()] == [method]


def test_a_reason_is_a_note_a_code_or_both_and_states_only_what_it_is_given() -> None:
    assert work_order_reason() == {}
    assert work_order_reason("why") == {"note": "why"}
    assert work_order_reason(code="protocol_unsupported") == {"code": "protocol_unsupported"}
    assert work_order_reason("why", code="unspecified") == {"code": "unspecified", "note": "why"}
    with pytest.raises(ValueError):
        work_order_reason("")
    for not_text in (7, b"why"):
        with pytest.raises(TypeError):
            work_order_reason(not_text)  # type: ignore[arg-type]
        with pytest.raises(TypeError):
            work_order_reason(code=not_text)  # type: ignore[arg-type]


# -- orders/get ---------------------------------------------------------------


@pytest.mark.asyncio
async def test_a_get_names_the_order_and_reads_cores_read() -> None:
    handle, gateway = _handle({GET: {"result": _order()}})

    order = await handle.workgraph_orders_get(ORDER_ID)

    assert gateway.sent() == [(GET, {"order_id": ORDER_ID})]
    assert type(order) is WorkOrderRead
    assert (order.id, order.version, order.protocol) == (ORDER_ID, 1, 1)
    assert (order.kind, order.state, order.standing) == ("transfer", "offered", "current")
    assert (order.known_kind, order.known_state, order.known_standing) == (True, True, True)
    assert (order.realm_id, order.namespace) == ("realm-1", "default")
    # The parties, the subject, the terms and the decisions are the gateway's.
    assert order.offerer == HOST and order.acceptor == INTAKE
    assert order.subject == {"item": {"item_id": ITEM_ID, "item_revision": 4}}
    assert order.terms == {"note": "yours if you take it"}
    assert len(order.decisions) == 1
    assert order.decisions[0]["identity"] == {"key": "offer-1", "request_digest": "v1:sha256:00"}
    assert (order.parent, order.closure, order.counterpart_order, order.terminal_at) == (
        None,
        None,
        None,
        None,
    )
    assert order.extra == {}

    with pytest.raises(TypeError):
        await handle.workgraph_orders_get(7)  # type: ignore[arg-type]
    assert len(gateway.sent()) == 1


@pytest.mark.parametrize(
    "standing",
    [
        "offer_expired_unobserved",
        "holder_lapsed_unobserved",
        "item_ended_unobserved",
        "not_classified",
    ],
)
def test_the_standings_this_sdk_knows_are_read_as_known(standing: str) -> None:
    order = WorkOrderRead.from_dict(_order(standing=standing))

    assert (order.standing, order.known_standing) == (standing, True)
    assert standing in work_orders_module.WORK_ORDER_STANDINGS


def test_an_order_the_lifecycle_cannot_classify_reads_its_own_standing() -> None:
    # The stored record is no state of the lifecycle: the read says so in
    # ``standing`` and hands the state and the version on as stored.
    order = WorkOrderRead.from_dict(
        _order(standing="not_classified", state="accepted", version=3)
    )

    assert (order.standing, order.known_standing) == ("not_classified", True)
    assert (order.state, order.version) == ("accepted", 3)
    # The listed standings, whole: a value added or dropped changes this row.
    assert work_orders_module.WORK_ORDER_STANDINGS == frozenset(
        {
            "current",
            "offer_expired_unobserved",
            "holder_lapsed_unobserved",
            "item_ended_unobserved",
            "not_classified",
        }
    )


def test_a_standing_a_state_and_a_kind_this_sdk_does_not_list_are_kept_as_sent() -> None:
    order = WorkOrderRead.from_dict(
        _order(
            standing="seat_ended_unobserved",
            state="suspended",
            kind="lend",
            a_later_member=[1, 2],
        )
    )

    # Each is the gateway's text: no exception, and none of the known values.
    assert (order.standing, order.known_standing) == ("seat_ended_unobserved", False)
    assert (order.state, order.known_state) == ("suspended", False)
    assert (order.kind, order.known_kind) == ("lend", False)
    assert order.standing not in work_orders_module.WORK_ORDER_STANDINGS
    # A member this SDK names nowhere is kept under the wire's name.
    assert order.extra == {"a_later_member": [1, 2]}


# -- an order ended without a decision of either party --------------------------

# The host's sever as Core writes it into a record: made by no party.
SEVER_DECISION = {
    "step": "decision",
    "input": "sever",
    "authority": {"kind": "host_fence", "reference": "desk-to-ghost/3"},
    "order_version": 2,
    "at": "2026-11-29T10:05:00Z",
}
# The other side of a declared pair, as the party of a decision it made.
COUNTERPART = {
    "party": {"kind": "counterpart", "exchange": "desk-to-ghost", "generation": 3, "party_ref": "ghost"},
    "source": "counterpart",
}


def _ended(state: str, last: dict[str, Any], **changes: Any) -> dict[str, Any]:
    """An order that ended at its second version, as ``orders/get`` answers
    it: its offer, then ``last``."""
    return _order(
        state=state,
        version=2,
        decisions=[_order()["decisions"][0], last],
        updated_at="2026-11-29T10:05:00Z",
        terminal_at="2026-11-29T10:05:00Z",
        **changes,
    )


def _declined(reason: dict[str, Any]) -> dict[str, Any]:
    return _ended(
        "declined",
        {
            "step": "decision",
            "input": "decline",
            "actor": COUNTERPART,
            "authority": {"kind": "host_fence", "reference": "desk-to-ghost/3"},
            "order_version": 2,
            "reason": reason,
            "at": "2026-11-29T10:05:00Z",
        },
    )


@pytest.mark.parametrize(
    "cause", ["exchange_withdrawn", "party_seat_ended", "exchange_protocol_closed"]
)
def test_a_severed_order_says_its_cause_on_its_last_decision(cause: str) -> None:
    order = WorkOrderRead.from_dict(_ended("severed", {**SEVER_DECISION, "sever_cause": cause}))

    assert (order.state, order.known_state, order.version) == ("severed", True, 2)
    assert order.terminal_at == "2026-11-29T10:05:00Z"
    # The sever is the last decision, as the gateway sent it; no party made it.
    last = order.decisions[-1]
    assert last == {**SEVER_DECISION, "sever_cause": cause}
    assert "actor" not in last
    assert last["sever_cause"] in work_orders_module.WORK_ORDER_SEVER_CAUSES
    # The offer before it is kept too, in the order made.
    assert [decision["input"] for decision in order.decisions] == ["offer", "sever"]


def test_the_sever_causes_this_sdk_lists_are_cores() -> None:
    assert work_orders_module.WORK_ORDER_SEVER_CAUSES == frozenset(
        {"exchange_withdrawn", "party_seat_ended", "exchange_protocol_closed"}
    )
    assert meerkat_meta.WORK_ORDER_SEVER_CAUSES is work_orders_module.WORK_ORDER_SEVER_CAUSES


def test_a_sever_cause_this_sdk_does_not_list_is_kept_as_sent() -> None:
    order = WorkOrderRead.from_dict(
        _ended("severed", {**SEVER_DECISION, "sever_cause": "host_retired", "a_later_member": 1})
    )

    # The gateway's text: no exception, and none of the listed causes.
    last = order.decisions[-1]
    assert last["sever_cause"] == "host_retired"
    assert last["sever_cause"] not in work_orders_module.WORK_ORDER_SEVER_CAUSES
    assert last["a_later_member"] == 1


def test_an_offer_whose_time_ran_out_on_the_other_side_reads_declined_with_its_code() -> None:
    reason = {"code": "offer_expired", "note": "the offer's time ran out before the other side accepted"}

    order = WorkOrderRead.from_dict(_declined(reason))

    assert (order.state, order.known_state) == ("declined", True)
    last = order.decisions[-1]
    assert (last["input"], last["actor"]) == ("decline", COUNTERPART)
    # The code says why; the note is text for a person.
    assert last["reason"] == reason
    assert last["reason"]["code"] in work_orders_module.WORK_ORDER_REASON_CODES
    assert "sever_cause" not in last
    # The code is one a caller's own reason may state as well.
    assert work_order_reason(code="offer_expired") == {"code": "offer_expired"}


def test_an_offer_taken_back_for_an_ended_seat_reads_declined_with_a_note_and_no_code_of_its_own() -> None:
    reason = {"code": "unspecified", "note": "the seat this work was offered to has ended"}

    order = WorkOrderRead.from_dict(_declined(reason))

    # No code states the ended seat: the reason is kept as sent, and nothing
    # here reads the note.
    assert order.state == "declined"
    assert order.decisions[-1]["reason"] == reason


def test_a_reason_code_this_sdk_does_not_list_is_kept_as_sent() -> None:
    order = WorkOrderRead.from_dict(_declined({"code": "holder_busy"}))

    assert order.decisions[-1]["reason"] == {"code": "holder_busy"}
    assert "holder_busy" not in work_orders_module.WORK_ORDER_REASON_CODES


@pytest.mark.parametrize("answer", [None, [], "wo_1", {}, {"id": 7}])
def test_an_order_without_its_id_is_not_read_as_an_order(answer: Any) -> None:
    with pytest.raises(ContractMismatchError):
        WorkOrderRead.from_dict(answer)


# -- orders/list and orders/pending -------------------------------------------


@pytest.mark.asyncio
async def test_a_list_sends_cores_filter_and_reads_a_page() -> None:
    handle, gateway = _handle(
        {LIST: {"result": {"orders": [_order(), _order(id="wo_2", state="accepted")], "next_cursor": "c-2"}}}
    )

    everything = await handle.workgraph_orders_list()
    page = await handle.workgraph_orders_list(
        namespace="default",
        mine="offerer",
        acceptor={"kind": "local", "key": {"kind": "mob_agent", "id": "mob-a/intake"}},
        offerer={"kind": "local", "key": {"kind": "principal", "id": "host"}},
        item_id=ITEM_ID,
        parent_item_id="wi_parent",
        exchange="desk-to-intake",
        counterpart_order="order_remote_9",
        states=["offered", "accepted"],
        limit=20,
        cursor="c-1",
        extra={"a_later_member": True},
    )

    assert gateway.sent() == [
        # No filter: an empty object, and nothing the caller did not set.
        (LIST, {}),
        (
            LIST,
            {
                "namespace": "default",
                "mine": "offerer",
                "acceptor": {"kind": "local", "key": {"kind": "mob_agent", "id": "mob-a/intake"}},
                "offerer": {"kind": "local", "key": {"kind": "principal", "id": "host"}},
                "item_id": ITEM_ID,
                "parent_item_id": "wi_parent",
                "exchange": "desk-to-intake",
                "counterpart_order": "order_remote_9",
                "states": ["offered", "accepted"],
                "limit": 20,
                "cursor": "c-1",
                "a_later_member": True,
            },
        ),
    ]
    assert type(page) is WorkOrderPage and page == everything
    assert [order.id for order in page.orders] == [ORDER_ID, "wo_2"]
    assert [order.state for order in page.orders] == ["offered", "accepted"]
    assert page.next_cursor == "c-2"


@pytest.mark.asyncio
async def test_a_read_never_sends_a_realm() -> None:
    handle, gateway = _handle()

    with pytest.raises(ValueError, match="realm_id"):
        await handle.workgraph_orders_list(extra={"realm_id": "realm-2"})
    with pytest.raises(ValueError, match="realm_id"):
        await handle.workgraph_orders_pending(extra={"realm_id": "realm-2"})
    # Neither call has an argument for one.
    for call in (handle.workgraph_orders_list, handle.workgraph_orders_pending):
        assert "realm_id" not in inspect.signature(call).parameters

    assert gateway.sent() == []


@pytest.mark.asyncio
async def test_pending_sends_the_role_only_when_it_is_given() -> None:
    handle, gateway = _handle({PENDING: {"result": {"orders": [_order()], "next_cursor": None}}})

    without = await handle.workgraph_orders_pending()
    await handle.workgraph_orders_pending("offerer")
    await handle.workgraph_orders_pending(role="acceptor", limit=5, cursor="c-1")
    # A role this SDK does not list is the gateway's to judge.
    await handle.workgraph_orders_pending("holder")

    assert gateway.sent() == [
        # No role: the gateway reads the caller's offers.
        (PENDING, {}),
        (PENDING, {"role": "offerer"}),
        (PENDING, {"role": "acceptor", "limit": 5, "cursor": "c-1"}),
        (PENDING, {"role": "holder"}),
    ]
    assert [order.id for order in without.orders] == [ORDER_ID]
    assert without.next_cursor is None
    # The part and the state are the gateway's to set: the call has no
    # argument for either.
    parameters = inspect.signature(handle.workgraph_orders_pending).parameters
    assert "mine" not in parameters and "states" not in parameters
    assert work_orders_module.WORK_ORDER_PENDING_ROLES == frozenset({"offerer", "acceptor"})

    with pytest.raises(TypeError):
        await handle.workgraph_orders_pending(7)  # type: ignore[arg-type]
    assert len(gateway.sent()) == 4


@pytest.mark.parametrize("answer", [None, [], {}, {"orders": None}, {"orders": {}}])
def test_a_page_without_its_orders_is_not_read_as_an_empty_page(answer: Any) -> None:
    with pytest.raises(ContractMismatchError):
        WorkOrderPage.from_dict(answer)


# -- exchanges/get and exchanges/apply ----------------------------------------


@pytest.mark.asyncio
async def test_the_exchange_read_sends_no_params_and_shows_how_each_member_stands() -> None:
    handle, gateway = _handle({EXCHANGES_GET: {"result": _exchange()}})

    exchange = await handle.workgraph_exchanges_get()

    assert gateway.sent() == [(EXCHANGES_GET, {})]
    assert type(exchange) is WorkOrderExchange
    assert (exchange.revision, exchange.kept, exchange.unreadable) == (2, True, None)
    assert (exchange.launch, exchange.known_launch) == ("absent", True)
    # A read has no outcome.
    assert (exchange.outcome, exchange.known_outcome) == (None, False)

    in_force, withdrawn, named = exchange.pairs
    assert (in_force.id, in_force.generation, in_force.state_kind) == ("desk-to-intake", 1, "in_force")
    assert in_force.in_force and not in_force.pending
    assert (in_force.offerer_mob, in_force.acceptor_mob, in_force.acceptor_member) == (
        "mob-a",
        "mob-a",
        "intake",
    )
    assert in_force.offerers == {"kind": "every_member"}
    assert in_force.route == {"kind": "same_host"}
    assert in_force.disclose == ("title",)
    assert withdrawn.state == {"kind": "withdrawn", "revision": 2}
    assert (withdrawn.state_kind, withdrawn.in_force, withdrawn.label) == (
        "withdrawn",
        False,
        "retired",
    )
    # The withdrawn row is still a row of the read, with the member it named.
    assert (withdrawn.id, withdrawn.acceptor_member) == ("desk-to-ghost", "ghost")
    assert (named.id, named.in_force, named.acceptor_member) == ("desk-to-records", True, "records")
    assert named.offerers == {"kind": "members", "members": ["desk"]}

    intake = exchange.member("intake")
    assert intake is not None and intake.pinned
    assert (intake.mob, intake.pairs, intake.standing, intake.reason) == (
        "mob-a",
        ("desk-to-intake",),
        "pinned",
        None,
    )
    assert intake.seat is not None
    assert (intake.seat.mob_incarnation, intake.seat.member_generation) == ("inc-1", 2)
    records = exchange.member("records", mob="mob-a")
    assert records is not None and not records.pinned
    assert (records.pairs, records.standing, records.reason, records.seat) == (
        ("desk-to-records",),
        "not_pinned",
        "no_live_seat",
        None,
    )
    assert records.known_standing and records.known_reason
    assert exchange.member("records", mob="mob-z") is None
    # Only a row in force lists a member: the withdrawn row's acceptor is
    # among the rows and not among the members.
    assert [row.member for row in exchange.members] == ["intake", "records"]
    assert exchange.member("ghost") is None


# The members that may offer under a row in force, as the exchange doors
# answer them beside ``members``: the same row shape. ``desk`` is named by
# the row ``desk-to-records``, and an apply marked it, so the row that admits
# every member of its mob is among its rows too. ``clerk`` is named by no
# row: it is listed because an apply marked it under the row that admits
# every member, and it was seated again since. The withdrawn row
# ``desk-to-ghost`` names ``desk`` too and is in neither's ``pairs``.
OFFERERS = [
    {
        "mob": "mob-a",
        "member": "clerk",
        "pairs": ["desk-to-intake"],
        "standing": "not_pinned",
        "seat": None,
        "reason": "no_apply_in_this_load",
    },
    {
        "mob": "mob-a",
        "member": "desk",
        "pairs": ["desk-to-records", "desk-to-intake"],
        "standing": "pinned",
        "seat": {"mob_incarnation": "inc-1", "member_generation": 4},
        "reason": None,
    },
]


@pytest.mark.asyncio
async def test_the_read_and_the_apply_answer_the_offerers_beside_the_members() -> None:
    handle, gateway = _handle(
        {
            EXCHANGES_GET: {"result": _exchange(offerers=OFFERERS)},
            EXCHANGES_APPLY: {"result": _exchange(offerers=OFFERERS, outcome="applied")},
        }
    )

    read = await handle.workgraph_exchanges_get()
    applied = await handle.workgraph_exchanges_apply("[work_order_exchange]\nrevision = 2\n")

    assert [method for method, _ in gateway.sent()] == [EXCHANGES_GET, EXCHANGES_APPLY]
    for exchange in (read, applied):
        clerk, desk = exchange.offerers
        # The same row type as a member, with its own standing.
        assert type(desk) is type(exchange.members[0])
        assert (desk.mob, desk.member, desk.pairs, desk.standing, desk.pinned, desk.reason) == (
            "mob-a",
            "desk",
            # Rows in force only: the withdrawn row that names it is not here.
            ("desk-to-records", "desk-to-intake"),
            "pinned",
            True,
            None,
        )
        assert desk.seat is not None
        assert (desk.seat.mob_incarnation, desk.seat.member_generation) == ("inc-1", 4)
        assert (clerk.mob, clerk.pairs, clerk.standing, clerk.pinned, clerk.reason, clerk.seat) == (
            "mob-a",
            ("desk-to-intake",),
            "not_pinned",
            False,
            "no_apply_in_this_load",
            None,
        )
        assert clerk.known_standing and clerk.known_reason
        # The two lists are apart: an offerer is found among the offerers
        # and a member among the members, by name and by mob.
        assert exchange.offerer("desk") is desk and exchange.offerer("clerk", mob="mob-a") is clerk
        assert exchange.offerer("clerk", mob="mob-b") is None
        assert exchange.member("desk") is None and exchange.offerer("intake") is None
        assert [row.member for row in exchange.members] == ["intake", "records"]
        assert "offerers" not in exchange.extra


def test_an_answer_without_offerers_reads_as_none_and_one_that_is_no_list_is_not_read() -> None:
    # A gateway from before the list: no member is marked to offer.
    assert "offerers" not in _exchange()
    assert WorkOrderExchange.from_dict(_exchange()).offerers == ()
    assert WorkOrderExchange.from_dict(_exchange(offerers=None)).offerers == ()
    assert WorkOrderExchange.from_dict(_exchange(offerers=[])).offerers == ()
    for not_a_list in ({}, "desk", 3, True):
        with pytest.raises(ContractMismatchError):
            WorkOrderExchange.from_dict(_exchange(offerers=not_a_list))
    for not_a_row in (["desk"], [None], [3]):
        with pytest.raises(ContractMismatchError):
            WorkOrderExchange.from_dict(_exchange(offerers=not_a_row))


def test_an_offerers_values_this_sdk_does_not_list_are_kept_as_sent() -> None:
    row = {**OFFERERS[0], "standing": "suspended", "reason": "pair_paused", "since_ms": 5}

    offerer = WorkOrderExchange.from_dict(_exchange(offerers=[row])).offerers[0]

    assert (offerer.standing, offerer.known_standing, offerer.pinned) == ("suspended", False, False)
    assert (offerer.reason, offerer.known_reason) == ("pair_paused", False)
    assert offerer.extra == {"since_ms": 5}


def test_a_table_an_earlier_run_applied_reads_listed_and_its_members_unmarked() -> None:
    # After a restart whose launch carried no declaration: the kept table is
    # read back, and nothing in the read admits a use of a row.
    answer = _exchange()
    answer["members"][0].update(standing="not_pinned", seat=None, reason="no_apply_in_this_load")

    exchange = WorkOrderExchange.from_dict(answer)

    assert (exchange.revision, exchange.kept, exchange.launch, exchange.known_launch) == (
        2,
        True,
        "absent",
        True,
    )
    # The rows are still listed as the earlier run applied them.
    assert [row.id for row in exchange.pairs] == [
        "desk-to-intake",
        "desk-to-ghost",
        "desk-to-records",
    ]
    assert exchange.pairs[0].in_force
    # No member is marked: a use of a row is the gateway's to refuse.
    assert [row.pinned for row in exchange.members] == [False, False]
    intake = exchange.member("intake")
    assert intake is not None
    assert (intake.pinned, intake.reason, intake.known_reason) == (
        False,
        "no_apply_in_this_load",
        True,
    )


@pytest.mark.asyncio
async def test_the_read_and_the_apply_say_whether_this_run_declared_the_table() -> None:
    handle, gateway = _handle(
        {
            EXCHANGES_GET: {"result": _exchange(declared_in_this_run=False)},
            EXCHANGES_APPLY: {
                "result": _exchange(declared_in_this_run=True, outcome="applied")
            },
        }
    )

    read = await handle.workgraph_exchanges_get()
    applied = await handle.workgraph_exchanges_apply("[work_order_exchange]\nrevision = 2\n")

    assert [method for method, _ in gateway.sent()] == [EXCHANGES_GET, EXCHANGES_APPLY]
    # A table an earlier run applied: its row still reads in force, and the
    # member says that this run did not declare it.
    assert read.declared_in_this_run is False
    assert read.pairs[0].in_force
    # An apply that answered in this run: declared.
    assert applied.declared_in_this_run is True
    assert "declared_in_this_run" not in read.extra
    assert "declared_in_this_run" not in applied.extra


def test_an_answer_that_does_not_say_whether_this_run_declared_the_table_is_not_read_as_no() -> None:
    # A gateway from before the member: not said, which is not false.
    assert "declared_in_this_run" not in _exchange()
    assert WorkOrderExchange.from_dict(_exchange()).declared_in_this_run is None
    assert WorkOrderExchange.from_dict(_exchange(declared_in_this_run=None)).declared_in_this_run is None
    for not_a_boolean in ("true", 1, 0, [], {}):
        with pytest.raises(ContractMismatchError):
            WorkOrderExchange.from_dict(_exchange(declared_in_this_run=not_a_boolean))


def test_a_row_of_another_gateway_reads_not_served_and_is_not_in_force() -> None:
    answer = _exchange()
    answer["pairs"][0].update(
        state={"kind": "not_served"}, route={"kind": "to_gateway", "contact": "finance-gateway"}
    )

    not_served, withdrawn, _named = WorkOrderExchange.from_dict(answer).pairs

    assert not_served.state == {"kind": "not_served"}
    assert (not_served.state_kind, not_served.known_state_kind, not_served.in_force) == (
        "not_served",
        True,
        False,
    )
    assert not_served.route == {"kind": "to_gateway", "contact": "finance-gateway"}
    assert (withdrawn.state_kind, withdrawn.known_state_kind) == ("withdrawn", True)
    assert work_orders_module.WORK_ORDER_EXCHANGE_PAIR_STATES == frozenset(
        {"in_force", "withdrawn", "not_served"}
    )
    assert (
        meerkat_meta.WORK_ORDER_EXCHANGE_PAIR_STATES
        is work_orders_module.WORK_ORDER_EXCHANGE_PAIR_STATES
    )


def test_nothing_applied_reads_as_no_revision_and_no_rows() -> None:
    exchange = WorkOrderExchange.from_dict(
        {
            "revision": None,
            "pairs": [],
            "unreadable": None,
            "kept": False,
            "launch": "absent",
            "members": [],
        }
    )

    assert (exchange.revision, exchange.pairs, exchange.members, exchange.kept) == (None, (), (), False)


@pytest.mark.parametrize(
    "reason",
    [
        "mob_not_loaded",
        "no_live_seat",
        "no_apply_in_this_load",
        "private_member",
    ],
)
def test_each_reason_a_member_is_not_pinned_is_read_as_known(reason: str) -> None:
    exchange = WorkOrderExchange.from_dict(
        _exchange(
            members=[
                {
                    "mob": "mob-a",
                    "member": "intake",
                    "pairs": ["desk-to-intake"],
                    "standing": "not_pinned",
                    "seat": None,
                    "reason": reason,
                }
            ]
        )
    )

    member = exchange.members[0]
    assert (member.standing, member.known_standing) == ("not_pinned", True)
    assert (member.reason, member.known_reason, member.pinned) == (reason, True, False)


@pytest.mark.parametrize("listed_in", ["members", "offerers"])
def test_a_member_whose_mob_could_not_answer_reads_not_known_and_not_as_not_pinned(
    listed_in: str,
) -> None:
    # The third standing: the read says neither that the member is pinned
    # nor that it is not. The row keeps its six keys, with no seat. A member
    # an apply of this run still owes its pin reads the same bytes.
    row = {
        "mob": "mob-a",
        "member": "intake",
        "pairs": ["desk-to-intake"],
        "standing": "not_known",
        "seat": None,
        "reason": "seat_not_known",
    }

    exchange = WorkOrderExchange.from_dict(_exchange(**{listed_in: [row]}))

    (member,) = getattr(exchange, listed_in)
    assert (member.standing, member.known_standing) == ("not_known", True)
    assert member.standing != "not_pinned"
    assert (member.reason, member.known_reason) == ("seat_not_known", True)
    assert (member.pinned, member.seat, member.pairs) == (False, None, ("desk-to-intake",))
    assert member.extra == {}


def test_the_member_standings_are_the_doors_three_and_the_reasons_its_five() -> None:
    assert work_orders_module.WORK_ORDER_EXCHANGE_MEMBER_STANDINGS == frozenset(
        {"pinned", "not_pinned", "not_known"}
    )
    assert work_orders_module.WORK_ORDER_EXCHANGE_MEMBER_REASONS == frozenset(
        {
            "mob_not_loaded",
            "no_live_seat",
            "no_apply_in_this_load",
            "private_member",
            "seat_not_known",
        }
    )
    # A value an earlier build of the gateway sent is read as any value
    # this SDK does not list: kept as sent, and not known.
    for reason in ("apply_pending", "launch_applies_at_first_offer"):
        earlier = WorkOrderExchange.from_dict(
            _exchange(
                members=[
                    {
                        "mob": "mob-a",
                        "member": "intake",
                        "pairs": ["desk-to-intake"],
                        "standing": "not_pinned",
                        "seat": None,
                        "reason": reason,
                    }
                ]
            )
        ).members[0]
        assert (earlier.reason, earlier.known_reason, earlier.pinned) == (reason, False, False)
    # The SDK does not check that a reason belongs to its standing: an
    # earlier build sent ``seat_not_known`` beside ``not_pinned``, and both
    # read as known, each as sent.
    earlier = WorkOrderExchange.from_dict(
        _exchange(
            members=[
                {
                    "mob": "mob-a",
                    "member": "intake",
                    "pairs": ["desk-to-intake"],
                    "standing": "not_pinned",
                    "seat": None,
                    "reason": "seat_not_known",
                }
            ]
        )
    ).members[0]
    assert (earlier.standing, earlier.known_standing) == ("not_pinned", True)
    assert (earlier.reason, earlier.known_reason) == ("seat_not_known", True)


def test_exchange_values_this_sdk_does_not_list_are_kept_as_sent() -> None:
    answer = _exchange(launch="applied_in_part", outcome="applied_in_part", a_later_member=1)
    answer["members"][1].update(standing="suspended", reason="a_later_reason", since_ms=5)
    answer["pairs"][0].update(state={"kind": "paused", "until": 3}, a_later_member="x")

    exchange = WorkOrderExchange.from_dict(answer)

    assert (exchange.launch, exchange.known_launch) == ("applied_in_part", False)
    assert (exchange.outcome, exchange.known_outcome) == ("applied_in_part", False)
    assert exchange.extra == {"a_later_member": 1}
    records = exchange.members[1]
    # Neither pinned nor one of the three standings this SDK knows.
    assert (records.standing, records.known_standing, records.pinned) == ("suspended", False, False)
    assert (records.reason, records.known_reason) == ("a_later_reason", False)
    assert records.extra == {"since_ms": 5}
    pair = exchange.pairs[0]
    assert (pair.state, pair.state_kind, pair.known_state_kind, pair.in_force) == (
        {"kind": "paused", "until": 3},
        "paused",
        False,
        False,
    )
    assert pair.extra == {"a_later_member": "x"}


@pytest.mark.asyncio
async def test_an_apply_sends_the_text_and_the_revision_only_when_given() -> None:
    declaration = '[work_order_exchange]\nrevision = 2\n'
    handle, gateway = _handle(
        {EXCHANGES_APPLY: {"result": _exchange(outcome="applied")}}
    )

    applied = await handle.workgraph_exchanges_apply(declaration)
    await handle.workgraph_exchanges_apply(declaration, revision=2)

    assert gateway.sent() == [
        (EXCHANGES_APPLY, {"declaration": declaration}),
        (EXCHANGES_APPLY, {"declaration": declaration, "revision": 2}),
    ]
    assert (applied.outcome, applied.known_outcome, applied.revision) == ("applied", True, 2)
    intake = applied.member("intake")
    assert intake is not None and intake.pinned
    unchanged = WorkOrderExchange.from_dict(_exchange(outcome="unchanged"))
    assert (unchanged.outcome, unchanged.known_outcome) == ("unchanged", True)

    # A declaration is text; a revision is a whole number.
    for not_text in (None, 7, {"revision": 2}, b"x"):
        with pytest.raises(TypeError):
            await handle.workgraph_exchanges_apply(not_text)  # type: ignore[arg-type]
    for not_a_revision in ("2", 2.0, True):
        with pytest.raises(TypeError):
            await handle.workgraph_exchanges_apply(declaration, revision=not_a_revision)  # type: ignore[arg-type]
    assert len(gateway.sent()) == 2


@pytest.mark.parametrize(
    "answer", [None, [], {}, {"pairs": []}, {"members": []}, {"pairs": {}, "members": []}]
)
def test_an_exchange_without_its_rows_is_not_read_as_an_empty_one(answer: Any) -> None:
    with pytest.raises(ContractMismatchError):
        WorkOrderExchange.from_dict(answer)


# -- The order refusal: -32061 ------------------------------------------------

# Core's refusal codes, with the fields a refusal of each carries beside its
# code (none for a code that carries none).
REFUSALS: dict[str, dict[str, Any]] = {
    "actor_required": {},
    "not_intended_acceptor": {},
    "not_offerer": {},
    "not_holder": {"order_id": ORDER_ID, "holder": INTAKE},
    "stale_order_version": {"order_id": ORDER_ID, "expected": 1, "current": 2},
    "order_state_mismatch": {
        "order_id": ORDER_ID,
        "state": "accepted",
        "version": 2,
        "holder": INTAKE,
    },
    "offer_expired": {"order_id": ORDER_ID, "expired_at": "2026-11-29T10:00:00Z"},
    "item_revision_moved": {"item_id": ITEM_ID, "pinned": 4, "current": 5},
    "old_owner_mismatch": {"item_id": ITEM_ID},
    "old_owner_lease_expired": {"item_id": ITEM_ID},
    "item_not_transferable": {"item_id": ITEM_ID, "status": "completed"},
    "acceptor_not_seated": {},
    "parent_not_held": {"item_id": "wi_parent"},
    "order_pending": {"item_id": ITEM_ID, "order_id": ORDER_ID},
    "order_held": {"item_id": ITEM_ID, "order_id": ORDER_ID},
    "order_close_required": {"item_id": ITEM_ID, "order_id": ORDER_ID},
    "evidence_required": {},
    "evidence_unknown": {"evidence_id": "ev-1"},
    "attention_target_occupied": {},
    "authority_not_live": {},
    "authority_fence_unsupported": {},
    "protocol_unsupported": {"offered": 9, "supported": 1},
    "custody_stays_local": {},
    "counterpart_decides": {"order_id": ORDER_ID},
    "order_not_found": {"order_id": ORDER_ID},
    "operation_not_served": {"operation": "offer_assign"},
    "authority_not_installed": {},
    "authority_not_known": {},
}


def test_the_refusal_kinds_this_sdk_knows_are_cores_codes() -> None:
    assert errors_module.WORK_ORDER_REFUSED_CODE == -32061
    assert errors_module.WORK_ORDER_REFUSAL_KINDS == frozenset(REFUSALS)
    assert len(REFUSALS) == 28


@pytest.mark.parametrize("kind", sorted(REFUSALS))
def test_each_refusal_is_the_one_error_with_its_kind_and_its_own_fields(kind: str) -> None:
    fields = REFUSALS[kind]
    data = {"kind": kind, **fields}

    error = _error(-32061, data, message="the door's sentence", method=WITHDRAW)

    assert type(error) is WorkOrderRefusedError
    assert isinstance(error, RpcError)
    assert (error.code, error.method, error.request_id) == (-32061, WITHDRAW, "r-1")
    assert (error.kind, error.known_kind) == (kind, True)
    # The refusal's own fields, beside its kind, under the wire's names.
    assert error.details == fields
    assert error.refusal == WorkOrderRefusal(kind=kind, details=fields)
    assert error.data == data
    assert str(error) == "the door's sentence"


def test_a_refusal_kind_this_sdk_does_not_list_is_still_the_refusal_with_its_token() -> None:
    error = _error(-32061, {"kind": "holder_seat_ended", "order_id": ORDER_ID, "since": 5})

    # Never another error and never a kind this SDK knows: the refusal, as sent.
    assert type(error) is WorkOrderRefusedError
    assert (error.kind, error.known_kind) == ("holder_seat_ended", False)
    assert error.kind not in errors_module.WORK_ORDER_REFUSAL_KINDS
    assert error.details == {"order_id": ORDER_ID, "since": 5}


def test_the_refusal_is_read_from_the_code_and_the_kind_and_never_from_the_message() -> None:
    # One sentence, three kinds: the kind is the data's each time.
    message = "work order wo_1 not found: order_state_mismatch (authority_not_live)"
    for kind in ("order_not_found", "stale_order_version", "a_kind_of_tomorrow"):
        error = _error(-32061, {"kind": kind}, message=message)
        assert type(error) is WorkOrderRefusedError
        assert error.kind == kind
        assert str(error) == message
    # The same sentence under another code is no order refusal.
    for code in (-32602, -32000, -32059, -32047):
        other = _error(code, {"kind": "order_not_found"}, message=message)
        assert not isinstance(other, WorkOrderRefusedError), code


@pytest.mark.parametrize("data", [None, "order_not_found", [], {}, {"kind": 3}, {"order_id": "x"}])
def test_the_refusal_code_without_a_kind_is_a_plain_rpc_error(data: Any) -> None:
    error = _error(-32061, data, message="order_not_found")

    assert type(error) is RpcError
    assert error.code == -32061


def test_other_failures_of_the_order_doors_keep_the_form_they_have_elsewhere() -> None:
    # Params the door cannot read: JSON-RPC invalid params.
    invalid = _error(-32602, None, message="Invalid params: counterpart_order is not accepted")
    assert type(invalid) is RpcError and invalid.code == -32602
    # A WorkGraph failure that is no refusal: its own code, kind workgraph_error.
    failed = _error(-32000, {"kind": "workgraph_error", "detail": "the store is closed"})
    assert type(failed) is RpcError
    assert failed.data == {"kind": "workgraph_error", "detail": "the store is closed"}
    # The WorkGraph family's own errors are untouched.
    conflict = _error(-32042, {"detail": "stale revision"})
    assert type(conflict) is WorkGraphConflictError


@pytest.mark.asyncio
async def test_a_refused_call_raises_the_refusal_and_a_refused_get_reads_nothing() -> None:
    refusal = {
        "code": -32061,
        "message": "the authority for this order input is not current",
        "data": {"kind": "authority_not_live"},
    }
    not_found = {
        "code": -32061,
        "message": f"work order {ORDER_ID} not found",
        "data": {"kind": "order_not_found", "order_id": ORDER_ID},
    }
    handle, gateway = _handle({OFFER: {"error": refusal}, GET: {"error": not_found}})

    with pytest.raises(WorkOrderRefusedError) as offered:
        await handle.workgraph_orders_offer("offer-1", WorkOrderOffer.transfer("ghost", ITEM_ID, 4))
    with pytest.raises(WorkOrderRefusedError) as read:
        await handle.workgraph_orders_get(ORDER_ID)

    assert (offered.value.kind, offered.value.details, offered.value.method) == (
        "authority_not_live",
        {},
        OFFER,
    )
    assert (read.value.kind, read.value.details) == ("order_not_found", {"order_id": ORDER_ID})
    assert [method for method, _ in gateway.sent()] == [OFFER, GET]


# -- The exchange errors: -32060 ----------------------------------------------

EXCHANGE_KINDS = (
    "exchange_apply_refused",
    "exchange_declaration_invalid",
    "exchange_declaration_unreadable",
    "exchange_candidate_launch",
    "exchange_records_keep_nothing",
    "exchange_not_recorded",
    "exchange_outcome_not_known",
    "exchange_seats_not_known",
)


def _exchange_class(kind: str) -> type:
    """The class of an exchange error by its kind: three kinds have their own."""
    own = {
        "exchange_apply_refused": "WorkOrderExchangeApplyRefusedError",
        "exchange_outcome_not_known": "WorkOrderExchangeOutcomeNotKnownError",
        "exchange_seats_not_known": "WorkOrderExchangeSeatsNotKnownError",
    }
    return getattr(errors_module, own.get(kind, "WorkOrderExchangeError"))


def test_the_exchange_kinds_this_sdk_knows_are_the_doors() -> None:
    assert errors_module.WORK_ORDER_EXCHANGE_REFUSED_CODE == -32060
    assert errors_module.WORK_ORDER_EXCHANGE_ERROR_KINDS == frozenset(EXCHANGE_KINDS)
    assert errors_module.WORK_ORDER_EXCHANGE_APPLY_REFUSALS == frozenset(
        {"older_revision", "other_content", "too_many_withdrawn", "route_not_served"}
    )


@pytest.mark.parametrize("kind", EXCHANGE_KINDS)
def test_each_exchange_kind_is_its_typed_error(kind: str) -> None:
    data = {"kind": kind, "detail": "what the gateway says"}

    error = _error(-32060, data, message="what the gateway says", method=EXCHANGES_APPLY)

    assert type(error) is _exchange_class(kind)
    assert isinstance(error, WorkOrderExchangeError) and isinstance(error, RpcError)
    assert (error.code, error.method) == (-32060, EXCHANGES_APPLY)
    assert (error.kind, error.known_kind) == (kind, True)
    assert error.detail == "what the gateway says"
    assert error.details == {}


@pytest.mark.parametrize(
    ("refusal", "member", "value"),
    [
        ("older_revision", "applied_revision", 2),
        ("other_content", "applied_revision", 2),
        ("too_many_withdrawn", "withdrawn", 65),
    ],
)
def test_a_refused_apply_says_why_with_its_own_number(refusal: str, member: str, value: int) -> None:
    error = _error(
        -32060,
        {"kind": "exchange_apply_refused", "detail": "refused", "refusal": refusal, member: value},
        method=EXCHANGES_APPLY,
    )

    assert type(error) is WorkOrderExchangeApplyRefusedError
    assert (error.refusal, error.known_refusal) == (refusal, True)
    assert getattr(error, member) == value
    other = "withdrawn" if member == "applied_revision" else "applied_revision"
    assert getattr(error, other) is None
    assert error.details == {"refusal": refusal, member: value}


def test_an_apply_refused_for_another_gateways_row_names_the_pair() -> None:
    # The sentences name another row than the member does, so a reader of
    # a sentence is told apart from a reader of the member.
    sentence = "route_not_served: the work order exchange declaration holds the pair desk-to-archive"
    error = _error(
        -32060,
        {
            "kind": "exchange_apply_refused",
            "detail": sentence,
            "refusal": "route_not_served",
            "pair": "desk-to-finance",
        },
        message=sentence,
        method=EXCHANGES_APPLY,
    )

    assert type(error) is WorkOrderExchangeApplyRefusedError
    assert (error.refusal, error.known_refusal) == ("route_not_served", True)
    # The pair is the data's own member, not the row a sentence names.
    assert error.pair == "desk-to-finance"
    assert "desk-to-archive" in error.detail and "desk-to-archive" in str(error)
    assert (error.applied_revision, error.withdrawn) == (None, None)
    assert error.details == {"refusal": "route_not_served", "pair": "desk-to-finance"}
    # Another refusal names no pair, and a pair that is no text is not one.
    other = _error(
        -32060, {"kind": "exchange_apply_refused", "refusal": "older_revision", "applied_revision": 2}
    )
    assert other.pair is None
    not_text = _error(
        -32060, {"kind": "exchange_apply_refused", "refusal": "route_not_served", "pair": 7}
    )
    assert not_text.pair is None
    # No member, and sentences that name a row: the pair is not said.
    sentences_only = _error(
        -32060,
        {"kind": "exchange_apply_refused", "detail": sentence, "refusal": "route_not_served"},
        message=sentence,
        method=EXCHANGES_APPLY,
    )
    assert type(sentences_only) is WorkOrderExchangeApplyRefusedError
    assert (sentences_only.refusal, sentences_only.pair) == ("route_not_served", None)


def test_a_refusal_of_an_apply_this_sdk_does_not_list_is_kept_as_sent() -> None:
    unknown = _error(
        -32060, {"kind": "exchange_apply_refused", "refusal": "signed_by_another_host"}
    )
    silent = _error(-32060, {"kind": "exchange_apply_refused"})

    assert type(unknown) is WorkOrderExchangeApplyRefusedError
    assert (unknown.refusal, unknown.known_refusal) == ("signed_by_another_host", False)
    # The gateway sent no sentence: the error's message stands in.
    assert unknown.detail == "refused"
    assert (silent.refusal, silent.known_refusal) == (None, False)
    assert (silent.applied_revision, silent.withdrawn, silent.pair) == (None, None, None)


def test_an_outcome_that_is_not_known_lists_the_rows_that_answer_unknown() -> None:
    pending = [
        {"pair": "desk-to-intake", "generation": 2},
        {"pair": "desk-to-ghost", "generation": 1},
    ]
    error = _error(
        -32060,
        {"kind": "exchange_outcome_not_known", "detail": "written, outcome not known", "pending": pending},
        method=EXCHANGES_APPLY,
    )

    assert type(error) is WorkOrderExchangeOutcomeNotKnownError
    assert list(error.pending) == pending
    # Not the refusal of an apply: nothing here says that nothing changed.
    assert not isinstance(error, WorkOrderExchangeApplyRefusedError)
    assert _error(-32060, {"kind": "exchange_outcome_not_known"}).pending == ()  # type: ignore[attr-defined]


def test_a_malformed_declaration_is_the_invalid_kind_with_the_doors_members() -> None:
    error = _error(
        -32060,
        {
            "kind": "exchange_declaration_invalid",
            "detail": "unknown field `surprise`",
            "refusal": "malformed",
        },
        method=EXCHANGES_APPLY,
    )

    assert type(error) is WorkOrderExchangeError
    assert (error.kind, error.detail) == ("exchange_declaration_invalid", "unknown field `surprise`")
    assert error.details == {"refusal": "malformed"}


def test_an_exchange_kind_this_sdk_does_not_list_is_still_the_exchange_error() -> None:
    error = _error(-32060, {"kind": "exchange_held_for_review", "detail": "held", "by": "ops"})

    assert type(error) is WorkOrderExchangeError
    assert (error.kind, error.known_kind) == ("exchange_held_for_review", False)
    assert error.details == {"by": "ops"}


def test_the_exchange_error_is_read_from_the_code_and_the_kind_and_never_from_the_message() -> None:
    message = "exchange_apply_refused: older_revision"
    plain = _error(-32060, {"kind": "exchange_not_recorded"}, message=message)
    assert type(plain) is WorkOrderExchangeError
    assert plain.kind == "exchange_not_recorded"
    for code in (-32602, -32061, -32000):
        other = _error(code, {"kind": "exchange_apply_refused"}, message=message)
        assert not isinstance(other, WorkOrderExchangeError), code


@pytest.mark.parametrize("data", [None, "exchange_apply_refused", [], {}, {"kind": 3}, {"detail": "x"}])
def test_the_exchange_code_without_a_kind_is_a_plain_rpc_error(data: Any) -> None:
    error = _error(-32060, data, message="exchange_apply_refused")

    assert type(error) is RpcError
    assert error.code == -32060


@pytest.mark.asyncio
async def test_a_refused_apply_raises_its_error_and_an_apply_on_another_surface_is_no_method() -> None:
    older = {
        "code": -32060,
        "message": "the work order exchange declaration is older than the applied revision 2",
        "data": {
            "kind": "exchange_apply_refused",
            "detail": "the work order exchange declaration is older than the applied revision 2",
            "refusal": "older_revision",
            "applied_revision": 2,
        },
    }
    handle, gateway = _handle({EXCHANGES_APPLY: {"error": older}})

    with pytest.raises(WorkOrderExchangeApplyRefusedError) as refused:
        await handle.workgraph_exchanges_apply("[work_order_exchange]\nrevision = 1\n")

    assert (refused.value.refusal, refused.value.applied_revision) == ("older_revision", 2)
    assert refused.value.method == EXCHANGES_APPLY
    assert [method for method, _ in gateway.sent()] == [EXCHANGES_APPLY]

    # The apply is the host's door alone: elsewhere it is no method at all.
    elsewhere, _ = _handle(
        {EXCHANGES_APPLY: {"error": {"code": -32601, "message": "Method not found"}}}
    )
    with pytest.raises(RpcError) as missing:
        await elsewhere.workgraph_exchanges_apply("[work_order_exchange]\nrevision = 1\n")
    assert type(missing.value) is RpcError and missing.value.code == -32601


def test_an_apply_that_could_not_read_a_seat_names_the_mob_and_the_member() -> None:
    error = _error(
        -32060,
        {
            "kind": "exchange_seats_not_known",
            "detail": "the seat of intake in mob-a could not be read",
            "mob": "mob-a",
            "member": "intake",
        },
        method=EXCHANGES_APPLY,
    )

    assert type(error) is errors_module.WorkOrderExchangeSeatsNotKnownError
    assert isinstance(error, WorkOrderExchangeError)
    assert (error.kind, error.known_kind) == ("exchange_seats_not_known", True)
    assert (error.mob, error.member) == ("mob-a", "intake")
    assert error.detail == "the seat of intake in mob-a could not be read"
    assert error.details == {"mob": "mob-a", "member": "intake"}

    # A gateway that names neither is still this error; nothing is made up.
    bare = _error(-32060, {"kind": "exchange_seats_not_known", "mob": 3}, method=EXCHANGES_APPLY)
    assert type(bare) is errors_module.WorkOrderExchangeSeatsNotKnownError
    assert (bare.mob, bare.member) == (None, None)

    # A mob whose set could not be read at that moment: the mob and no
    # member, and the SDK names none in its place.
    busy = _error(
        -32060,
        {"kind": "exchange_seats_not_known", "detail": "mob-a is busy", "mob": "mob-a"},
        method=EXCHANGES_APPLY,
    )
    assert type(busy) is errors_module.WorkOrderExchangeSeatsNotKnownError
    assert (busy.mob, busy.member) == ("mob-a", None)
    assert busy.details == {"mob": "mob-a"}


# -- Orders between two mobs: what is not carried, and the pairs a caller follows


NOT_CARRIED = [
    {
        "order_id": "order_sent_1",
        "direction": "offer",
        "cause": "accepting_mob_not_loaded",
    },
    {
        "order_id": "order_sent_2",
        "direction": "decision",
        "cause": "refused",
        "order_refusal": "authority_not_known",
    },
]


def test_the_values_of_what_is_not_carried_are_the_doors() -> None:
    assert work_orders_module.WORK_ORDER_NOT_CARRIED_DIRECTIONS == frozenset({"offer", "decision"})
    assert work_orders_module.WORK_ORDER_NOT_CARRIED_CAUSES == frozenset(
        {
            "offering_mob_not_loaded",
            "accepting_mob_not_loaded",
            "accepting_mob_has_no_workgraph",
            "refused",
            "failed",
        }
    )
    assert work_orders_module.WORK_ORDER_CARRIED == frozenset({"carried", "not_yet", "not_known"})
    assert work_orders_module.WORK_ORDER_PAIR_SIDES == frozenset({"offerer", "acceptor"})


def test_a_pair_says_what_the_host_has_not_carried_under_it_and_why() -> None:
    answer = _exchange()
    answer["pairs"][0]["not_carried"] = NOT_CARRIED

    exchange = WorkOrderExchange.from_dict(answer)

    waiting = exchange.pairs[0].not_carried
    assert [type(entry) for entry in waiting] == [work_orders_module.WorkOrderNotCarried] * 2
    first, second = waiting
    assert (first.order_id, first.direction, first.cause) == (
        "order_sent_1",
        "offer",
        "accepting_mob_not_loaded",
    )
    assert (first.known_direction, first.known_cause) == (True, True)
    # Core's code is said only where Core refused: none here, and none made up.
    assert (first.order_refusal, first.known_order_refusal) == (None, False)
    assert (second.direction, second.cause) == ("decision", "refused")
    assert (second.order_refusal, second.known_order_refusal) == ("authority_not_known", True)
    assert first.extra == {} and second.extra == {}
    assert "not_carried" not in exchange.pairs[0].extra
    # A pair under which nothing waits says nothing: no member, an empty read.
    assert exchange.pairs[1].not_carried == ()


def test_values_of_what_is_not_carried_this_sdk_does_not_list_are_kept_as_sent() -> None:
    answer = _exchange()
    answer["pairs"][0]["not_carried"] = [
        {
            "order_id": "order_sent_3",
            "direction": "notice",
            "cause": "other_host_unreachable",
            "order_refusal": "a_later_code",
            "since_ms": 5,
        },
        "not an entry",
    ]
    answer["pairs"][1]["not_carried"] = "nothing"

    exchange = WorkOrderExchange.from_dict(answer)

    (entry,) = exchange.pairs[0].not_carried
    assert (entry.direction, entry.known_direction) == ("notice", False)
    assert (entry.cause, entry.known_cause) == ("other_host_unreachable", False)
    assert (entry.order_refusal, entry.known_order_refusal) == ("a_later_code", False)
    assert entry.extra == {"since_ms": 5}
    # A value that is no list is read as nothing waiting, never as an entry.
    assert exchange.pairs[1].not_carried == ()


@pytest.mark.asyncio
async def test_a_get_names_the_pair_it_follows_only_when_one_is_given() -> None:
    handle, gateway = _handle({GET: {"result": _order(not_yet_carried=True)}})

    plain = await handle.workgraph_orders_get(ORDER_ID)
    followed = await handle.workgraph_orders_get(ORDER_ID, exchange="desk-to-intake")

    assert gateway.sent() == [
        (GET, {"order_id": ORDER_ID}),
        (GET, {"order_id": ORDER_ID, "exchange": "desk-to-intake"}),
    ]
    assert plain.not_yet_carried is True and followed.not_yet_carried is True
    assert "not_yet_carried" not in followed.extra

    with pytest.raises(TypeError):
        await handle.workgraph_orders_get(ORDER_ID, exchange=7)  # type: ignore[arg-type]
    assert len(gateway.sent()) == 2


@pytest.mark.parametrize("value", [None, False, "yes", 1])
def test_an_order_is_not_yet_carried_only_where_the_gateway_says_true(value: Any) -> None:
    changes = {} if value is None else {"not_yet_carried": value}

    assert WorkOrderRead.from_dict(_order(**changes)).not_yet_carried is False


def test_the_offerer_reads_whether_the_other_side_has_its_offer() -> None:
    for value in ("carried", "not_yet", "not_known"):
        order = WorkOrderRead.from_dict(_order(carried=value))
        assert (order.carried, order.known_carried) == (value, True)
        assert "carried" not in order.extra
    # Absent means nothing was asked: no value, and none made up.
    absent = WorkOrderRead.from_dict(_order())
    assert (absent.carried, absent.known_carried) == (None, False)
    later = WorkOrderRead.from_dict(_order(carried="carried_in_part"))
    assert (later.carried, later.known_carried) == ("carried_in_part", False)
    assert WorkOrderRead.from_dict(_order(carried=1)).carried is None


def test_a_closure_keeps_the_result_the_holder_stated() -> None:
    closed = WorkOrderRead.from_dict(
        _order(state="closed", closure={"outcome": "completed", "result": "the report is filed"})
    )

    assert closed.closure == {"outcome": "completed", "result": "the report is filed"}


@pytest.mark.asyncio
async def test_a_list_that_names_a_pair_says_which_of_its_orders_are_not_yet_carried() -> None:
    answer = {
        "orders": [_order(), _order(id="wo_2")],
        "next_cursor": None,
        "not_yet_carried": ["wo_2", 7],
        "a_later_member": {"n": 1},
    }
    handle, gateway = _handle({LIST: {"result": answer}})

    page = await handle.workgraph_orders_list(exchange="desk-to-intake")

    assert gateway.sent() == [(LIST, {"exchange": "desk-to-intake"})]
    assert [order.id for order in page.orders] == [ORDER_ID, "wo_2"]
    # The ids are the gateway's; what is no id is not read as one.
    assert page.not_yet_carried == ("wo_2",)
    # A member of the page this SDK does not name is kept.
    assert page.extra == {"a_later_member": {"n": 1}}


@pytest.mark.parametrize("value", [None, {}, "wo_2"])
def test_a_page_that_names_no_list_of_ids_reads_none_not_yet_carried(value: Any) -> None:
    answer: dict[str, Any] = {"orders": [_order()], "next_cursor": None}
    if value is not None:
        answer["not_yet_carried"] = value

    page = WorkOrderPage.from_dict(answer)

    assert page.not_yet_carried == ()
    assert page.extra == {}


@pytest.mark.asyncio
async def test_the_pairs_a_caller_follows_are_read_with_no_params() -> None:
    answer = {
        "pairs": [
            {
                "pair": "desk-to-intake",
                "label": "the desk hands work to intake",
                "offerer_mob": "mob-a",
                "acceptor_mob": "mob-b",
                "side": "offerer",
            },
            {
                "pair": "intake-to-desk",
                "label": None,
                "offerer_mob": "mob-b",
                "acceptor_mob": "mob-a",
                "side": "watcher",
                "a_later_member": 2,
            },
        ]
    }
    handle, gateway = _handle({PAIRS: {"result": answer}})

    pairs = await handle.workgraph_orders_pairs()

    assert gateway.sent() == [(PAIRS, {})]
    assert [type(pair) for pair in pairs] == [work_orders_module.WorkOrderFollowedPair] * 2
    first, second = pairs
    assert (first.pair, first.label, first.offerer_mob, first.acceptor_mob) == (
        "desk-to-intake",
        "the desk hands work to intake",
        "mob-a",
        "mob-b",
    )
    assert (first.side, first.known_side) == ("offerer", True)
    # A side this SDK does not list is kept as sent, and is neither side it knows.
    assert (second.side, second.known_side, second.label) == ("watcher", False, None)
    assert second.extra == {"a_later_member": 2}

    # A caller that follows no pair reads an empty list.
    none, _ = _handle({PAIRS: {"result": {"pairs": []}}})
    assert await none.workgraph_orders_pairs() == ()


@pytest.mark.parametrize(
    "answer", [None, [], {}, {"pairs": None}, {"pairs": {}}, {"pairs": [{"side": "offerer"}]}, {"pairs": ["x"]}]
)
def test_an_answer_without_its_pairs_is_not_read_as_no_pair(answer: Any) -> None:
    with pytest.raises(ContractMismatchError):
        work_orders_module.work_order_followed_pairs(answer)


@pytest.mark.asyncio
async def test_a_close_states_a_result_only_when_one_is_given() -> None:
    handle, gateway = _handle({CLOSE: {"result": {"outcome": "committed", "receipt": _receipt()}}})

    await handle.workgraph_orders_close("close-1", ORDER_ID, 2, "completed", evidence=["ev-1"])
    await handle.workgraph_orders_close(
        "close-2", ORDER_ID, 2, "completed", evidence=["ev-1"], result="the report is filed"
    )

    without, stated = (params for _, params in gateway.sent())
    assert "result" not in without
    assert stated["result"] == "the report is filed"
    assert stated["operation_key"] == "close-2"

    with pytest.raises(TypeError):
        await handle.workgraph_orders_close(
            "close-3", ORDER_ID, 2, "completed", evidence=["ev-1"], result=7  # type: ignore[arg-type]
        )
    with pytest.raises(ValueError, match="result"):
        await handle.workgraph_orders_close(
            "close-4", ORDER_ID, 2, "completed", evidence=["ev-1"], result=""
        )
    # The result is the call's own argument: no second copy through extra.
    with pytest.raises(ValueError, match="result"):
        await handle.workgraph_orders_close(
            "close-5", ORDER_ID, 2, "completed", evidence=["ev-1"], result="a", extra={"result": "b"}
        )
    assert len(gateway.sent()) == 2
