"""Work order reads (`workgraph/orders/get`, `workgraph/orders/list`) send the
exact RPC literals with snake_case params and read the answer checked.

Each read is made for the party the host bound on the server's WorkGraph
service; a server that binds none (a plain ``rkat-rpc``) refuses
``actor_required``. The order's ``state`` and ``kind``, a party's ``kind``
and a refusal's ``code`` are closed: a value this SDK does not know fails the
read (``INVALID_RESPONSE``). The kind of an order ledger entry is tolerant: a
kind this SDK does not know is kept and passed over. The RPC serves no order
input: the client has no wrapper that offers, accepts, declines, withdraws
or closes an order.
"""

from __future__ import annotations

import copy
import json
from pathlib import Path
from typing import Any

import pytest

from meerkat import (
    WORK_ORDER_CARRIED,
    WORK_ORDER_EVENT_KINDS,
    WORK_ORDER_REFUSAL_CODES,
    MeerkatClient,
    MeerkatError,
    ProposedWorkItem,
    WorkMemberSeat,
    WorkOrderFilter,
    WorkOrderRead,
    WorkOrdersResult,
    WorkOwnerKey,
    parse_work_order,
    parse_work_order_event_kind,
    parse_work_order_party,
    parse_work_order_refusal,
    work_order_refusal,
)

INCARNATION = "0190a7c8-1111-4222-8333-444455556666"
ORDER_ID = "order_0001"

# The one refusal code of the order service that is the host's alone: it has
# no wire form, so no schema, no SDK vocabulary and no document names it.
HOST_ONLY_CODE = "authority_not_installed"

_REPO_ROOT = Path(__file__).resolve().parents[3]
_WIRE_TYPES = _REPO_ROOT / "artifacts" / "schemas" / "wire-types.json"


def member(name: str, generation: int) -> dict[str, Any]:
    return {
        "kind": "local",
        "key": {"kind": "agent", "id": f"mob/alpha/agent/{name}"},
        "seat": {"mob_incarnation": INCARNATION, "member_generation": generation},
    }


def member_party(name: str, generation: int) -> dict[str, Any]:
    """The party `member(name, generation)` as the SDK reads it."""
    return {
        "kind": "local",
        "key": WorkOwnerKey(kind="agent", id=f"mob/alpha/agent/{name}"),
        "seat": WorkMemberSeat(
            mob_incarnation=INCARNATION, member_generation=generation
        ),
    }


def accepted_transfer() -> dict[str, Any]:
    """An accepted transfer order as the reviewer (its acceptor) reads it:
    the key and digest of its own acceptance, and not of the liaison's offer."""
    return {
        "id": ORDER_ID,
        "realm_id": "mob.alpha",
        "namespace": "default",
        "protocol": 1,
        "version": 2,
        "kind": "transfer",
        "offerer": member("liaison", 3),
        "acceptor": member("reviewer", 1),
        "subject": {"item": {"item_id": "work_0001", "item_revision": 8}},
        "terms": {"holder_lease_seconds": 3600},
        "state": "accepted",
        "decisions": [
            {
                "step": "offer",
                "input": "offer",
                "actor": {"party": member("liaison", 3), "source": "mob_member"},
                "authority": {
                    "kind": "namespace_grant",
                    "realm_id": "mob.alpha",
                    "namespace": "default",
                },
                "order_version": 1,
                "at": "2026-11-24T17:18:00Z",
            },
            {
                "step": "decision",
                "input": "accept",
                "actor": {"party": member("reviewer", 1), "source": "mob_member"},
                "authority": {"kind": "host_fence", "reference": "declaration/7"},
                "identity": {"key": "accept-key", "request_digest": "v1:sha256:bb"},
                "order_version": 2,
                "item_revision_before": 7,
                "item_revision_after": 8,
                "at": "2026-11-24T17:18:30Z",
            },
        ],
        "created_at": "2026-11-24T17:18:00Z",
        "updated_at": "2026-11-24T17:18:30Z",
        "standing": "current",
    }


def fake_client(
    results: dict[str, Any],
) -> tuple[MeerkatClient, list[tuple[str, dict[str, Any]]]]:
    client = MeerkatClient()
    calls: list[tuple[str, dict[str, Any]]] = []

    async def fake_request(method: str, params: dict[str, Any]) -> Any:
        calls.append((method, params))
        result = results[method]
        if isinstance(result, BaseException):
            raise result
        return copy.deepcopy(result)

    client._request = fake_request  # type: ignore[assignment]
    return client, calls


@pytest.mark.asyncio
async def test_get_order_sends_the_order_id_and_reads_the_order() -> None:
    client, calls = fake_client({"workgraph/orders/get": accepted_transfer()})

    order = await client.get_workgraph_order(ORDER_ID)

    assert calls == [("workgraph/orders/get", {"order_id": ORDER_ID})]
    assert isinstance(order, WorkOrderRead)
    assert order.id == ORDER_ID
    assert (order.state, order.kind, order.version) == ("accepted", "transfer", 2)
    assert order.standing == "current"
    # The parties are read whole; the other nested shapes are kept as the
    # server sent them.
    assert order.offerer == member_party("liaison", 3)
    assert order.acceptor == member_party("reviewer", 1)
    assert order.offerer["key"].id == "mob/alpha/agent/liaison"
    assert order.subject == {"item": {"item_id": "work_0001", "item_revision": 8}}
    assert order.terms == {"holder_lease_seconds": 3600}
    assert order.decisions == accepted_transfer()["decisions"]
    # The reader made the acceptance and not the offer: it has the key and
    # digest of its own input only.
    assert order.decisions is not None
    assert "identity" not in order.decisions[0]
    assert order.decisions[1]["identity"]["key"] == "accept-key"
    assert order.closure is None and order.terminal_at is None


@pytest.mark.asyncio
async def test_list_orders_sends_the_filter_and_reads_the_page() -> None:
    page = {"orders": [accepted_transfer()], "next_cursor": "page-2"}
    client, calls = fake_client({"workgraph/orders/list": page})

    everything = await client.list_workgraph_orders()
    selected = await client.list_workgraph_orders(
        WorkOrderFilter(
            mine="acceptor",
            item_id="work_0001",
            states=["offered", "accepted"],
            limit=25,
            cursor="page-1",
        )
    )

    assert calls == [
        ("workgraph/orders/list", {}),
        (
            "workgraph/orders/list",
            {
                "mine": "acceptor",
                "item_id": "work_0001",
                "states": ["offered", "accepted"],
                "limit": 25,
                "cursor": "page-1",
            },
        ),
    ]
    for result in (everything, selected):
        assert isinstance(result, WorkOrdersResult)
        assert [order.id for order in result.orders] == [ORDER_ID]
        assert result.next_cursor == "page-2"

    client, _ = fake_client({"workgraph/orders/list": {"orders": []}})
    last = await client.list_workgraph_orders()
    assert last.orders == [] and last.next_cursor is None


@pytest.mark.asyncio
async def test_a_server_that_binds_no_party_refuses_actor_required() -> None:
    """A plain ``rkat-rpc`` binds no party on its WorkGraph service: both
    reads are refused ``actor_required``, typed, and nothing is read."""
    unbound = MeerkatError(
        "-32602",
        "this operation needs a host-bound actor",
        details={"work_order_refusal": {"code": "actor_required"}},
    )
    client, calls = fake_client(
        {"workgraph/orders/get": unbound, "workgraph/orders/list": unbound}
    )

    for call in (client.get_workgraph_order(ORDER_ID), client.list_workgraph_orders()):
        with pytest.raises(MeerkatError) as refused:
            await call
        assert work_order_refusal(refused.value) == {"code": "actor_required"}
    assert [method for method, _ in calls] == [
        "workgraph/orders/get",
        "workgraph/orders/list",
    ]


@pytest.mark.parametrize(
    ("path", "value"),
    [
        (("state",), "levitating"),
        (("kind",), "loan"),
        (("offerer", "kind"), "stranger"),
        (("acceptor", "kind"), "stranger"),
        (("decisions", 0, "actor", "party", "kind"), "stranger"),
    ],
    ids=["state", "kind", "offerer_kind", "acceptor_kind", "decision_actor_kind"],
)
@pytest.mark.asyncio
async def test_an_order_with_an_unknown_closed_value_fails_the_read(
    path: tuple[Any, ...], value: str
) -> None:
    order = accepted_transfer()
    target: Any = order
    for step in path[:-1]:
        target = target[step]
    target[path[-1]] = value

    client, _ = fake_client(
        {
            "workgraph/orders/get": order,
            "workgraph/orders/list": {"orders": [accepted_transfer(), order]},
        }
    )
    with pytest.raises(MeerkatError) as refused:
        await client.get_workgraph_order(ORDER_ID)
    assert refused.value.code == "INVALID_RESPONSE"
    assert value in str(refused.value)

    with pytest.raises(MeerkatError) as refused:
        await client.list_workgraph_orders()
    assert refused.value.code == "INVALID_RESPONSE"


@pytest.mark.parametrize(
    "broken",
    [
        None,
        [],
        {key: value for key, value in accepted_transfer().items() if key != "id"},
        {key: value for key, value in accepted_transfer().items() if key != "standing"},
        {**accepted_transfer(), "version": "2"},
        {**accepted_transfer(), "offerer": "liaison"},
        {**accepted_transfer(), "decisions": {}},
    ],
    ids=[
        "null",
        "list",
        "no_id",
        "no_standing",
        "text_version",
        "text_party",
        "decisions_object",
    ],
)
def test_a_malformed_order_fails_the_read(broken: Any) -> None:
    with pytest.raises(MeerkatError) as refused:
        parse_work_order(broken)
    assert refused.value.code == "INVALID_RESPONSE"


def test_a_party_is_read_whole_and_its_kind_is_closed() -> None:
    counterpart = {
        "kind": "counterpart",
        "exchange": "release-exchange",
        "generation": 4,
        "party_ref": "other-mob/reviewer",
    }
    assert parse_work_order_party(counterpart) == counterpart
    principal = {"kind": "local", "key": {"kind": "principal", "id": "ops"}}
    assert parse_work_order_party(principal) == {
        "kind": "local",
        "key": WorkOwnerKey(kind="principal", id="ops"),
    }

    for broken in (
        {"kind": "stranger"},
        {"kind": "local"},
        {"kind": "local", "key": {"kind": "agent"}},
        {"kind": "local", "key": {"kind": "agent", "id": "x"}, "seat": {}},
        {"kind": "counterpart", "exchange": "x", "party_ref": "y"},
        "liaison",
    ):
        with pytest.raises(MeerkatError) as refused:
            parse_work_order_party(broken)
        assert refused.value.code == "INVALID_RESPONSE"


def test_a_proposed_subject_is_read_as_the_proposed_item() -> None:
    order = accepted_transfer()
    order["kind"] = "assign"
    order["state"] = "offered"
    order["subject"] = {"proposed": {"title": "Write the release notes"}}

    read = parse_work_order(order)

    assert read.subject == {"proposed": ProposedWorkItem(title="Write the release notes")}


def test_an_order_keeps_a_nested_value_this_sdk_does_not_know() -> None:
    """Only the order's state and kind and a party's kind are closed: a
    nested vocabulary that grows (a reason code, an authority kind) does not
    fail the read, and how the order stood is kept as the server sent it."""
    order = accepted_transfer()
    order["state"] = "declined"
    order["standing"] = "a_standing_added_later"
    order["decisions"][1]["input"] = "decline"
    order["decisions"][1]["reason"] = {"code": "a_reason_added_later"}
    order["decisions"][1]["authority"] = {"kind": "an_authority_added_later"}

    read = parse_work_order(order)

    assert read.state == "declined"
    assert read.standing == "a_standing_added_later"
    assert read.decisions is not None
    assert read.decisions[1]["reason"] == {"code": "a_reason_added_later"}
    assert read.decisions[1]["authority"] == {"kind": "an_authority_added_later"}


def test_an_order_event_kind_this_sdk_does_not_know_is_kept_and_passed_over() -> None:
    """The ledger's kind vocabulary may grow. A kind this SDK does not know
    does not fail the reader: it is kept as it was sent, and a reader that
    shows the kinds it knows passes over it."""
    ledger = ["offered", "renegotiated", "accepted", "a_kind_added_later"]

    kinds = [parse_work_order_event_kind(kind) for kind in ledger]

    assert kinds == [
        "offered",
        {"unknown": "renegotiated"},
        "accepted",
        {"unknown": "a_kind_added_later"},
    ]
    shown = [kind for kind in kinds if isinstance(kind, str)]
    assert shown == ["offered", "accepted"]
    for kind in sorted(WORK_ORDER_EVENT_KINDS):
        assert parse_work_order_event_kind(kind) == kind

    # Tolerant is not shapeless: a kind that is not text is malformed.
    for broken in (7, None, {"kind": "offered"}):
        with pytest.raises(MeerkatError) as refused:
            parse_work_order_event_kind(broken)
        assert refused.value.code == "INVALID_RESPONSE"


def test_a_refusal_reads_typed_from_the_error_data() -> None:
    missing = MeerkatError(
        "-32602",
        f"work order {ORDER_ID} not found",
        details={
            "work_order_refusal": {"code": "order_not_found", "order_id": ORDER_ID}
        },
    )
    held = MeerkatError(
        "-32602",
        "state",
        details={
            "work_order_refusal": {
                "code": "order_state_mismatch",
                "order_id": ORDER_ID,
                "state": "accepted",
                "version": 2,
                "holder": member("reviewer", 1),
            }
        },
    )

    assert work_order_refusal(missing) == {
        "code": "order_not_found",
        "order_id": ORDER_ID,
    }
    refusal = work_order_refusal(held)
    assert refusal is not None and refusal["code"] == "order_state_mismatch"
    assert refusal["holder"] == member_party("reviewer", 1)

    # An error that carries no order refusal is not one.
    assert work_order_refusal(MeerkatError("-32602", "plain")) is None
    assert work_order_refusal(MeerkatError("-32020", "x", details={"kind": "y"})) is None
    assert work_order_refusal(MeerkatError("-32603", "the server's fault")) is None
    assert work_order_refusal(ValueError("not an rpc error")) is None


@pytest.mark.parametrize(
    "refusal",
    [
        {"code": "invented_code"},
        {"code": "order_not_found_v2", "order_id": ORDER_ID},
        {"code": HOST_ONLY_CODE},
        {"code": 7},
        {},
        "order_not_found",
        {
            "code": "order_state_mismatch",
            "order_id": ORDER_ID,
            "state": "renegotiating",
            "version": 2,
        },
        {
            "code": "not_holder",
            "order_id": ORDER_ID,
            "holder": {"kind": "stranger"},
        },
    ],
    ids=[
        "unknown_code",
        "unknown_code_with_fields",
        "host_only_code",
        "code_not_text",
        "no_code",
        "not_an_object",
        "unknown_state",
        "unknown_holder_kind",
    ],
)
def test_a_refusal_outside_the_closed_vocabulary_is_an_error_never_another_code(
    refusal: Any,
) -> None:
    """The refusal vocabulary is closed: a code this SDK does not know is
    neither dropped (read as no refusal) nor read as another."""
    with pytest.raises(MeerkatError) as refused:
        parse_work_order_refusal(refusal)
    assert refused.value.code == "INVALID_RESPONSE"

    error = MeerkatError("-32602", "refused", details={"work_order_refusal": refusal})
    with pytest.raises(MeerkatError) as refused:
        work_order_refusal(error)
    assert refused.value.code == "INVALID_RESPONSE"


def test_the_refusal_codes_are_the_schemas_closed_vocabulary() -> None:
    """The codes this SDK accepts are exactly the tags of the emitted refusal
    schema, each of them reads, and the code that is the host's alone is in
    neither."""
    wire = json.loads(_WIRE_TYPES.read_text(encoding="utf-8"))
    tags = {
        variant["properties"]["code"]["const"]
        for variant in wire["WireWorkOrderRefusal"]["oneOf"]
    }
    assert WORK_ORDER_REFUSAL_CODES == tags
    assert len(tags) == 27
    assert "authority_not_live" in WORK_ORDER_REFUSAL_CODES
    assert HOST_ONLY_CODE not in WORK_ORDER_REFUSAL_CODES
    assert HOST_ONLY_CODE not in _WIRE_TYPES.read_text(encoding="utf-8")
    fields = {
        "not_holder": {"order_id": ORDER_ID, "holder": member("reviewer", 1)},
        "order_state_mismatch": {"order_id": ORDER_ID, "state": "offered", "version": 1},
    }
    for code in sorted(WORK_ORDER_REFUSAL_CODES):
        refusal = {"code": code, **fields.get(code, {})}
        assert parse_work_order_refusal(refusal)["code"] == code


def test_no_stored_order_record_has_a_wire_type() -> None:
    """A read is made for its reader: neither the stored order record nor
    its ledger entry is an emitted contract or a generated SDK type."""
    import meerkat
    import meerkat.generated.types as generated

    wire = json.loads(_WIRE_TYPES.read_text(encoding="utf-8"))
    for stored in ("WorkOrder", "WorkOrderEvent", "WorkOrderDecision"):
        assert stored not in wire
        assert not hasattr(generated, stored)
        assert not hasattr(meerkat, stored)
    assert set(wire["WorkOrderEventKind"]["oneOf"][0]) >= {"const"}
    assert WORK_ORDER_EVENT_KINDS == {
        variant["const"] for variant in wire["WorkOrderEventKind"]["oneOf"]
    }


def test_the_client_has_no_order_input_wrapper() -> None:
    """Offer, accept, decline, withdraw and close are not on the public RPC,
    so the client names none of them."""
    order_methods = sorted(
        name for name in dir(MeerkatClient) if "workgraph_order" in name
    )
    assert order_methods == ["get_workgraph_order", "list_workgraph_orders"]


def offered_to_the_other_side(**members: Any) -> dict[str, Any]:
    """An offer sent to the other side of an exchange, still offered, as
    its offerer (the member `liaison`) reads it."""
    order = accepted_transfer()
    order.update(
        {
            "kind": "assign",
            "version": 1,
            "acceptor": {
                "kind": "counterpart",
                "exchange": "release-exchange",
                "generation": 4,
                "party_ref": "other-mob/reviewer",
            },
            "subject": {"proposed": {"title": "Look into the report"}},
            "state": "offered",
            "decisions": order["decisions"][:1],
            "updated_at": order["created_at"],
        }
    )
    del order["terms"]
    order.update(members)
    return order


@pytest.mark.parametrize(
    ("sent", "read"),
    [
        ("carried", "carried"),
        ("not_yet", "not_yet"),
        ("not_known", "not_known"),
        # A value a later server may send: this SDK cannot tell what it says,
        # so it reads as "not known", never as a failure and never as
        # "carried".
        ("a_value_added_later", "not_known"),
    ],
    ids=["carried", "not_yet", "not_known", "unknown_value"],
)
@pytest.mark.asyncio
async def test_an_offerer_reads_whether_the_other_side_has_its_offer_yet(
    sent: str, read: str
) -> None:
    order = offered_to_the_other_side(carried=sent)
    client, _ = fake_client(
        {
            "workgraph/orders/get": order,
            "workgraph/orders/list": {"orders": [accepted_transfer(), order]},
        }
    )

    by_id = await client.get_workgraph_order(ORDER_ID)
    listed = await client.list_workgraph_orders()

    assert by_id.state == "offered"
    assert by_id.carried == read
    assert [entry.carried for entry in listed.orders] == [None, read]
    assert parse_work_order(order).carried == read
    assert read in WORK_ORDER_CARRIED
    assert (sent in WORK_ORDER_CARRIED) == (sent == read)


@pytest.mark.asyncio
async def test_an_order_without_carried_reads_none_and_never_carried() -> None:
    """An absent member, or a null one, says that nothing was asked: it
    reads as ``None``. Tolerant is not shapeless: a value that is not text
    is malformed."""
    for order in (
        offered_to_the_other_side(),
        offered_to_the_other_side(carried=None),
        accepted_transfer(),
    ):
        client, _ = fake_client({"workgraph/orders/get": order})
        assert (await client.get_workgraph_order(ORDER_ID)).carried is None

    for mistyped in (True, 1, ["not_yet"], {"value": "not_yet"}):
        with pytest.raises(MeerkatError) as refused:
            parse_work_order(offered_to_the_other_side(carried=mistyped))
        assert refused.value.code == "INVALID_RESPONSE"


def test_the_values_of_carried_are_the_schemas() -> None:
    """The values this SDK knows are exactly the emitted ones."""
    wire = json.loads(_WIRE_TYPES.read_text(encoding="utf-8"))
    carried = wire["WorkOrderRead"]["$defs"]["WorkOrderCarried"]
    assert WORK_ORDER_CARRIED == {variant["const"] for variant in carried["oneOf"]}
    assert WORK_ORDER_CARRIED == {"carried", "not_yet", "not_known"}
