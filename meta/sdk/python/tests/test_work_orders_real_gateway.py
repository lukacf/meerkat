"""The work order calls against a real gateway.

``test_work_orders.py`` pins each call over a scripted transport and no
gateway. These rows run the shipping path, Python SDK -> rpc_gateway -> Meta's
doors -> Core's order service: the host declares an exchange and reads it,
offers work to a member, is refused once by Core's code, accepts work a
member offered it, and withdraws what it offered.

Core refuses an offer to oneself, so the order the host ACCEPTS is offered
by another party: the mob's one member, through its own tool
(``workgraph_order_offer``). No provider key is used: the member's profile
runs on the self-hosted model route with no credential, against a local
chat-completions fake that answers a turn whose text carries
``OFFER-TO-HOST key=<k>`` with one call of that tool, once for each key, and
every other request with fixed text.

The first row needs a gateway that serves the order doors. The second row
reads ``declared_in_this_run`` and needs a gateway that answers that member
on the exchange read and on an apply's answer: against a gateway from before
the member the row fails at the member, and says so.

The third row is an order between TWO mobs of one gateway process, over the
gateway's own stores (a persistent state directory, WorkGraph on): the
operator's declaration of a pair is applied and read back; a member of the
offering mob offers across through its own tool; the accepting mob's member
sees the carried half by its own read, with only the fields the pair
discloses, and accepts through its own tool; the offering member's read of
its own order then says accepted, with nothing done in between; and the two
refusals that tell nothing are answered whole (a member the pair does not
entitle, and a member that is no party of the order). Every member acts
through its own WorkGraph order tools, on a message the host sends it: the
scripted model answers ``TOOL-STEP step=<s> tool=<name> args=<base64 JSON>``
with one call of that tool with those arguments, once for each step. The
second mob is created with the SDK's ``mobs.create``; nothing is reached
that a host and its members cannot reach.

The fourth and fifth rows are two more lives of such an order, each on a
gateway and two mobs of its own. The fourth applies the SAME declaration a
second time once an offer is carried, and reads what the accepting member
then holds: the same one receiving half, by its id, version and state. The
fifth reads ``carried`` on the sending half before the accept (the
operator's read and the offering member's own), has the accepting member
accept, record evidence and close the order completed with a result, and
reads that result on the offering member's own half. They need a gateway
whose Core answers ``carried`` and takes a close's ``result``.

Two rows, which stand after the row of a colleague's offer and are not
counted in the paragraph below, are about one spelling of Core's own
designation: an agent key whose id is a name alone, with no
``mob/<mob id>/agent/`` before it. Such a key names the member of the
handle's mob that the name names, as the member form does: the first row
offers to a member by it (a name that is no member id, and a name that is
one), and the member finds the order pending under its own key and accepts
it; the second offers to names no member holds and is answered what the
member form is answered. They need a gateway that reads such a key at the
order door: a gateway that hands it on as it was written commits an order
whose acceptor no member is.

The last four rows are about a member whose name is no member id as written.
A gateway seats a member under its name where the name is a member id: an
ASCII letter or ``_``, then letters, digits, ``-`` or ``_``, and not beginning
with ``mk--``. Any other name is seated under the id that encodes it
(``identity:lead-1`` under ``mk--identity_clead-1``, ``2nd.shift`` under
``mk--2nd_x2e_shift``), and the member's owner key holds that id. The sixth
row offers to two such members by their names, through ``work_order_member``:
each offer is admitted, the order's acceptor is the member's key, and the
member finds the order pending by its own read and accepts it by its own
tool; an offer by Core's own designation, with the key written from the name,
is stored under the same key. The seventh has a colleague offer to such a
member through its own tool, with the key written from the name
(``mob/<mob id>/agent/<member name>``). Both need a gateway that makes an
acceptor's key the member's own before the order is pinned: a gateway that
puts the name into the key as written refuses the offers
(``authority_not_live``). The eighth offers by the member id, which names the
same member on every gateway that serves the order doors, and the ninth offers
to names no member holds: each is refused with the one value, the answers do
not differ, and nothing is written.

The tenth and eleventh rows are one life of a DECLARED acceptor, read whole:
an exchange declaration names the member, the host seats the member under
its name, and the same declaration is applied again. A declared member takes
no offer until an apply reaches its seat. The tenth row writes the
declaration with a name that is no member id; the eleventh writes it with
the member id, and its readings are the ones the tenth must equal. The tenth
needs a gateway that reads a declared name as it reads a name in an offer: a
gateway that reads the declared name as a member id never finds the member
seated, and the member takes offers that no apply admitted. The twelfth and
thirteenth rows are the same pair for a member of a mob the gateway hosts
beside its launch mob (the host creates it with ``mobs.create``), every call
made through that mob's handle.

Which gateway. The Python SDK's rows read ``META_GATEWAY_BIN`` (the
TypeScript SDK's rows read ``META_RPC_GATEWAY_BIN``; neither SDK reads the
other's variable). When ``META_GATEWAY_BIN`` is set, the rows run against
the file it names, and a value that names no executable file FAILS them: a
path that was supplied and is wrong is not a reason to skip. When it is not
set, the rows look for the tree's own built ``rpc_gateway``
(``debug/rpc_gateway`` under the build root of either Cargo wrapper: Meta's
``scripts/repo-cargo``, then the repository's) and run against it where
there is one; they are skipped only where there is none, and the printed
reason says what was looked for.

Run:
    scripts/repo-cargo build -p meerkat-meta --bin rpc_gateway
    PYTHONPATH=sdk/python python3 -m pytest \
        sdk/python/tests/test_work_orders_real_gateway.py -q
"""

from __future__ import annotations

import asyncio
import base64
import json
import os
import re
from contextlib import asynccontextmanager, closing
from pathlib import Path
from typing import Any

import pytest

from meerkat_meta import Meta, WorkOrderOffer, WorkOrderRefusedError

from .test_wire_cross_mob_real_gateways import _GATEWAY_BIN, _MODEL, _NO_GATEWAY, _FakeModel, _config_toml

# What META_GATEWAY_BIN names, when it is set. ``_GATEWAY_BIN`` is what the
# rows of this tree's real-gateway files resolve: that value when it is set,
# and otherwise the tree's own built rpc_gateway, or nothing where neither
# Cargo wrapper's build root holds one.
_NAMED_BIN = os.environ.get("META_GATEWAY_BIN")


def _is_executable_file(path: str) -> bool:
    return bool(path) and os.path.isfile(path) and os.access(path, os.X_OK)


pytestmark = [
    # Skipped only where no gateway was named and the tree holds no built
    # one. A named path that is wrong is not skipped: it fails, below. The
    # reason says what was looked for and not found: each wrapper's
    # ``debug/rpc_gateway``, and the command that builds one.
    pytest.mark.skipif(
        _NAMED_BIN is None and not _is_executable_file(_GATEWAY_BIN),
        reason=_NO_GATEWAY,
    ),
    pytest.mark.asyncio,
    pytest.mark.timeout(300),
]


def _the_gateway_is_an_executable_file() -> None:
    """Fail the row for a gateway that was named and is no executable file.
    Each row calls it first, before it starts anything."""
    assert _is_executable_file(_GATEWAY_BIN), (
        f"META_GATEWAY_BIN names no executable file: {_GATEWAY_BIN}"
    )

_MEMBER = "liaison"
_PAIR = "desk-to-liaison"
_OFFER_TOOL = "workgraph_order_offer"
_TRIGGER = re.compile(r"OFFER-TO-HOST key=([a-z0-9-]+)")
# The host door's caller, as an owner of the mob's graph.
_THE_HOST = {"kind": "local", "key": {"kind": "principal", "id": "host"}}


def _mob_toml(mob_id: str) -> str:
    return f"""\
[mob]
id = "{mob_id}"

[profiles.worker]
model = "{_MODEL}"
provider = "self_hosted"
self_hosted_server_id = "local"
external_addressable = true

[profiles.worker.tools]
comms = true
workgraph = true
"""


def _declaration(mob_id: str, revision: int = 1) -> str:
    """A declaration with one row: the member is the acceptor of a pair."""
    return f"""\
[work_order_exchange]
revision = {revision}

[[work_order_exchange.pair]]
id = "{_PAIR}"
offerer_mob = "front-desk"
offerer_members = ["clerk"]
acceptor_mob = "{mob_id}"
acceptor_member = "{_MEMBER}"
"""


class _OfferingModel(_FakeModel):
    """The cross-mob rows' fake, scripted to offer work to the host.

    A request whose messages carry ``OFFER-TO-HOST key=<k>`` is answered with
    one call of ``workgraph_order_offer``: an assignment of a proposed item
    to the host, under the key. Once for each key; every other request is
    answered with fixed text. ``requests`` keeps every request, so the result
    of the call is there as the model was handed it. ``offered`` keeps, for
    each request, whether the tool was among the tools the model was offered.
    """

    def __init__(self) -> None:
        self.offered: list[bool] = []
        super().__init__()

    def answer(self, body: dict) -> list[dict]:
        text = json.dumps(body.get("messages", []))
        names = [tool.get("function", {}).get("name") for tool in body.get("tools") or []]
        keys = _TRIGGER.findall(text)
        with self._lock:
            self.requests.append(text)
            self.offered.append(_OFFER_TOOL in names)
            if keys and keys[-1] not in self._sent:
                key = keys[-1]
                self._sent.add(key)
                delta = {
                    "role": "assistant",
                    "tool_calls": [
                        {
                            "index": 0,
                            "id": f"call-{key}",
                            "type": "function",
                            "function": {
                                "name": _OFFER_TOOL,
                                "arguments": json.dumps(
                                    {
                                        "kind": "assign",
                                        "acceptor": _THE_HOST,
                                        "subject": {
                                            "proposed": {"title": f"Work the member hands the host ({key})"}
                                        },
                                        "input_key": key,
                                    }
                                ),
                            },
                        }
                    ],
                }
                finish = "tool_calls"
            else:
                delta = {"role": "assistant", "content": "observed"}
                finish = "stop"
        base = {"id": "fake", "object": "chat.completion.chunk", "created": 1, "model": _MODEL}
        return [
            {**base, "choices": [{"index": 0, "delta": delta, "finish_reason": None}]},
            {**base, "choices": [{"index": 0, "delta": {}, "finish_reason": finish}]},
            {
                **base,
                "choices": [],
                "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2},
            },
        ]

    def tail(self) -> str:
        """The end of the last requests, for a failure's message."""
        with self._lock:
            return json.dumps([text[-1500:] for text in self.requests[-3:]])


@asynccontextmanager
async def _gateway(tmp_path: Path, mob_id: str, model_type: type[_FakeModel], transport_for):
    # Own the socket from creation through shutdown, including setup failures.
    with closing(model_type()) as fake:
        (tmp_path / "mob.toml").write_text(_mob_toml(mob_id))
        (tmp_path / "config.toml").write_text(_config_toml(fake.base_url))
        runtime = await (
            Meta.builder()
            .gateway(_GATEWAY_BIN)
            .gateway_transport(transport_for(_GATEWAY_BIN))
            .mob(str(tmp_path / "mob.toml"))
            .meerkat_config(tmp_path / "config.toml")
            .persistent_state(str(tmp_path / "state"))
            .workgraph(True)
            .build()
        )
        try:
            yield runtime, fake
        finally:
            await runtime.shutdown()


async def _offered_to_the_host(handle, fake: _OfferingModel, seconds: float = 90.0):
    """The orders still offered to the host, once there is one."""
    deadline = asyncio.get_running_loop().time() + seconds
    while asyncio.get_running_loop().time() < deadline:
        page = await handle.workgraph_orders_pending("acceptor")
        if page.orders:
            return page.orders
        await asyncio.sleep(0.2)
    raise AssertionError(
        "the member's offer did not reach the host: "
        f"tool offered to the model {fake.offered[-3:]}, last requests {fake.tail()}"
    )


async def test_the_host_declares_reads_offers_is_refused_by_code_and_accepts(
    tmp_path: Path, keyless_gateway_transport,
) -> None:
    """Every order call a host makes in one life of an order, against the
    gateway's doors: an apply and a read of the exchange, an offer refused by
    Core's code and admitted once the apply reached the member's seat, a
    replay, the reads, an accept of work a member offered the host, a second
    refusal by its code, and a withdrawal."""
    _the_gateway_is_an_executable_file()
    mob_id = "work-orders-real-python"
    async with _gateway(tmp_path, mob_id, _OfferingModel, keyless_gateway_transport) as (runtime, fake):
        handle = runtime.mob_handle()
        declaration = _declaration(mob_id)

        # The host declares the exchange. The row names a member that is not
        # seated yet: the apply pins nothing.
        declared = await handle.workgraph_exchanges_apply(declaration)
        assert (declared.outcome, declared.known_outcome, declared.revision) == (
            "applied",
            True,
            1,
        ), declared
        assert [row.id for row in declared.pairs] == [_PAIR], declared
        assert declared.pairs[0].in_force, declared
        before_the_seat = declared.member(_MEMBER)
        assert before_the_seat is not None, declared
        assert (before_the_seat.pinned, before_the_seat.reason, before_the_seat.known_reason) == (
            False,
            "no_live_seat",
            True,
        ), before_the_seat

        await handle.ensure_member(_MEMBER, "worker")

        # The read shows the same table, and the member seated and reached by
        # no apply.
        read = await handle.workgraph_exchanges_get()
        assert (read.revision, read.outcome) == (1, None), read
        assert [row.id for row in read.pairs] == [_PAIR], read
        unmarked = read.member(_MEMBER)
        assert unmarked is not None and not unmarked.pinned, read
        assert unmarked.known_standing and unmarked.known_reason, unmarked

        # One refusal, by Core's code: the declared member takes no offer
        # until an apply reaches its seat. Nothing is written.
        offer = WorkOrderOffer.assign(_MEMBER, "Review the release notes")
        with pytest.raises(WorkOrderRefusedError) as refused:
            await handle.workgraph_orders_offer("host-offers-1", offer)
        assert (refused.value.code, refused.value.kind, refused.value.known_kind) == (
            -32061,
            "authority_not_live",
            True,
        ), refused.value
        assert (await handle.workgraph_orders_pending()).orders == ()

        # The same declaration again is an apply to the seat the member has
        # now, and the refused key is a new attempt.
        again = await handle.workgraph_exchanges_apply(declaration)
        assert (again.outcome, again.revision) == ("unchanged", 1), again
        marked = again.member(_MEMBER)
        assert marked is not None and marked.pinned and marked.seat is not None, again
        committed = await handle.workgraph_orders_offer("host-offers-1", offer)
        assert (committed.outcome, committed.known_outcome) == ("committed", True), committed
        replayed = await handle.workgraph_orders_offer("host-offers-1", offer)
        assert replayed.outcome == "replayed", replayed
        assert replayed.receipt.order_id == committed.receipt.order_id

        # The host reads what it offered: in its pending orders and by id.
        (offered,) = (await handle.workgraph_orders_pending()).orders
        assert offered.id == committed.receipt.order_id
        assert (offered.kind, offered.state, offered.standing) == ("assign", "offered", "current")
        assert (offered.known_kind, offered.known_state, offered.known_standing) == (
            True,
            True,
            True,
        )
        by_id = await handle.workgraph_orders_get(offered.id)
        assert (by_id.id, by_id.version, by_id.state) == (offered.id, offered.version, "offered")
        assert [order.id for order in (await handle.workgraph_orders_list()).orders] == [offered.id]

        # The member offers work to the host through its own tool, and the
        # host accepts it: once under its key, and the same key again replays.
        await handle.send(_MEMBER, "OFFER-TO-HOST key=liaison-offers-1")
        (handed,) = await _offered_to_the_host(handle, fake)
        assert (handed.kind, handed.state) == ("assign", "offered"), handed
        assert handed.acceptor is not None and handed.acceptor.get("key") == _THE_HOST["key"], handed
        accepted = await handle.workgraph_orders_accept("host-accepts-1", handed.id, handed.version)
        assert accepted.outcome == "committed", accepted
        once_more = await handle.workgraph_orders_accept("host-accepts-1", handed.id, handed.version)
        assert once_more.outcome == "replayed", once_more
        held = await handle.workgraph_orders_get(handed.id)
        assert (held.state, held.known_state) == ("accepted", True), held
        assert held.version is not None and handed.version is not None
        assert held.version > handed.version, (held.version, handed.version)
        assert (await handle.workgraph_orders_pending("acceptor")).orders == ()

        # A second refusal by its code: the host is the offerer of its own
        # order, not the party it was offered to.
        with pytest.raises(WorkOrderRefusedError) as not_the_hosts:
            await handle.workgraph_orders_accept("host-accepts-own", offered.id, offered.version)
        assert (not_the_hosts.value.kind, not_the_hosts.value.known_kind) == (
            "not_intended_acceptor",
            True,
        ), not_the_hosts.value

        # The offerer withdraws the order it offered.
        withdrawn = await handle.workgraph_orders_withdraw(
            "host-withdraws-1", offered.id, offered.version, reason="no longer needed"
        )
        assert withdrawn.outcome == "committed", withdrawn
        assert (await handle.workgraph_orders_pending()).orders == ()
        assert (await handle.workgraph_orders_get(offered.id)).state == "withdrawn"


async def test_an_apply_and_the_read_say_that_this_run_declared_the_table(
    tmp_path: Path, keyless_gateway_transport,
) -> None:
    """The exchange read's ``declared_in_this_run``, against the gateway: an
    apply that answered in this run says true, on its own answer and on the
    read after it. A gateway that answers no such member reads ``None``
    here, which fails the row: it is from before the member."""
    _the_gateway_is_an_executable_file()
    mob_id = "work-orders-declared-python"
    async with _gateway(tmp_path, mob_id, _OfferingModel, keyless_gateway_transport) as (runtime, fake):
        handle = runtime.mob_handle()
        applied = await handle.workgraph_exchanges_apply(_declaration(mob_id))
        assert applied.outcome == "applied", applied
        assert applied.declared_in_this_run is True, (
            "the apply's answer does not say that this run declared the table "
            f"(None: the gateway answers no such member): {applied.declared_in_this_run!r}"
        )
        read = await handle.workgraph_exchanges_get()
        assert read.declared_in_this_run is True, read.declared_in_this_run
        assert [row.id for row in read.pairs] == [_PAIR] and read.pairs[0].in_force, read



# -- an order between two mobs of one gateway ---------------------------------

_STEP = re.compile(r"TOOL-STEP step=([a-z0-9-]+) tool=([a-z_]+) args=([A-Za-z0-9+/=]+)")


class _SteppingModel(_FakeModel):
    """The cross-mob rows' fake, scripted to make one tool call for a step.

    A request whose messages carry ``TOOL-STEP step=<s> tool=<name>
    args=<base64 JSON>`` is answered with one call of that tool with those
    arguments, under the call id ``call-<s>``; once for each step, and every
    other request with fixed text. ``results`` keeps, for each step, the
    content of the tool message that answered its call, as the model was
    handed it. One fake serves the members of every mob of the gateway, so a
    step's name is the row's own and used once.
    """

    def __init__(self) -> None:
        self.results: dict[str, str] = {}
        self.tools: list[list[str]] = []
        super().__init__()

    def answer(self, body: dict) -> list[dict]:
        messages = body.get("messages", [])
        text = json.dumps(messages)
        names = [tool.get("function", {}).get("name") for tool in body.get("tools") or []]
        with self._lock:
            self.requests.append(text)
            self.tools.append(sorted(name for name in names if isinstance(name, str)))
            for message in messages:
                if not isinstance(message, dict) or message.get("role") != "tool":
                    continue
                call = str(message.get("tool_call_id", ""))
                if call.startswith("call-") and call[5:] not in self.results:
                    content = message.get("content")
                    self.results[call[5:]] = (
                        content if isinstance(content, str) else json.dumps(content)
                    )
            waiting = [step for step in _STEP.findall(text) if step[0] not in self._sent]
            if waiting:
                step, tool, args = waiting[-1]
                self._sent.add(step)
                delta = {
                    "role": "assistant",
                    "tool_calls": [
                        {
                            "index": 0,
                            "id": f"call-{step}",
                            "type": "function",
                            "function": {
                                "name": tool,
                                "arguments": base64.b64decode(args).decode("utf-8"),
                            },
                        }
                    ],
                }
                finish = "tool_calls"
            else:
                delta = {"role": "assistant", "content": "observed"}
                finish = "stop"
        base = {"id": "fake", "object": "chat.completion.chunk", "created": 1, "model": _MODEL}
        return [
            {**base, "choices": [{"index": 0, "delta": delta, "finish_reason": None}]},
            {**base, "choices": [{"index": 0, "delta": {}, "finish_reason": finish}]},
            {
                **base,
                "choices": [],
                "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2},
            },
        ]

    def shown(self, step: str) -> str | None:
        with self._lock:
            return self.results.get(step)

    def tail(self) -> str:
        """The tools last offered and the end of the last requests, for a
        failure's message."""
        with self._lock:
            return json.dumps(
                {"tools": self.tools[-1:], "requests": [text[-1500:] for text in self.requests[-2:]]}
            )


async def _the_member_calls(
    handle, fake: _SteppingModel, member: str, step: str, tool: str, args: dict
) -> str:
    """Have the seated member ``member`` of the handle's mob call ``tool``
    with ``args`` through its own tools, on a message the host sends it, and
    return the tool's answer as the member's model was handed it (text)."""
    payload = base64.b64encode(json.dumps(args).encode("utf-8")).decode("ascii")
    await handle.send(member, f"TOOL-STEP step={step} tool={tool} args={payload}")
    deadline = asyncio.get_running_loop().time() + 90.0
    while asyncio.get_running_loop().time() < deadline:
        shown = fake.shown(step)
        if shown is not None:
            return shown
        await asyncio.sleep(0.1)
    raise AssertionError(f"the step {step} of {member} was not answered: {fake.tail()}")


def _two_mob_declaration(offering_mob: str, accepting_mob: str) -> str:
    """One pair between the two mobs: the liaison of the offering mob may offer
    to the keeper of the accepting mob, and only an offer's title crosses."""
    return f"""\
[work_order_exchange]
revision = 1

[[work_order_exchange.pair]]
id = "desk-to-vault"
offerer_mob = "{offering_mob}"
offerer_members = ["liaison"]
acceptor_mob = "{accepting_mob}"
acceptor_member = "keeper"
disclose = ["title"]
"""


def _is_the_refusal(shown: str, code: str, **fields: Any) -> None:
    """``shown``, the answer a member's tool was handed, is Core's refusal
    ``code`` with exactly the typed ``fields``: its keys, its code and its
    fields are compared with literals. The message's wording is not: a row
    compares two answers that must tell the same with each other, whole, so
    a change of wording alone turns no row red."""
    answer = json.loads(shown)
    assert sorted(answer) == ["data", "error", "message"], shown
    assert answer["error"] == "execution_failed", shown
    assert answer["data"] == {"refusal": {"code": code, **fields}}, shown
    assert isinstance(answer["message"], str) and answer["message"], shown


async def test_an_order_between_two_mobs_of_one_gateway_and_the_refusals_that_tell_nothing(
    tmp_path: Path, keyless_gateway_transport,
) -> None:
    """One gateway process, two mobs, real stores, supported doors only: a
    declared pair is applied and read back; the offering mob's member offers
    across by its own tool; the accepting mob's member reads the carried
    half with only what the pair discloses and accepts it by its own tool;
    the offerer's own read then says accepted; a member the pair does not
    entitle and a member that is no party are each answered whole, with
    nothing of the order or of the other mob, and nothing is written."""
    _the_gateway_is_an_executable_file()
    desk_mob, vault_mob = "work-orders-two-mobs-desk-python", "work-orders-two-mobs-vault-python"
    pair = "desk-to-vault"
    title = "Count what the vault holds"
    description = "the-desks-own-description-7c1"
    note = "the-desks-own-note-4e9"

    def withholds(shown: str, what: str) -> None:
        """An answer the accepting side gets about the carried half holds
        nothing the pair withholds: neither the desk's description nor its
        note, and no description and no terms at all."""
        for withheld in (description, note, '"description"', '"terms"'):
            assert withheld not in shown, (what, withheld, shown)

    def kept(order: dict, when: str) -> None:
        """The offering member's own order still holds what it wrote: the
        withholding is on the carried half, and nothing was lost."""
        assert order["subject"] == {
            "proposed": {"title": title, "description": description}
        }, (when, order)
        assert order.get("terms") == {"note": note}, (when, order)

    async with _gateway(tmp_path, desk_mob, _SteppingModel, keyless_gateway_transport) as (runtime, fake):
        # Two mobs of one gateway: the launch's, and one the host creates.
        desk = runtime.mob_handle()
        created = await runtime.mobs.create(_mob_toml(vault_mob))
        assert (created.mob_id, created.default) == (vault_mob, False), created
        vault = runtime.mob(vault_mob)
        await desk.ensure_member("liaison", "worker")
        await desk.ensure_member("clerk", "worker")
        await vault.ensure_member("keeper", "worker")

        # 1. The operator's declaration of a pair between the two mobs is
        # applied, and read back through the other mob's handle: the exchange
        # is the host's own.
        applied = await desk.workgraph_exchanges_apply(_two_mob_declaration(desk_mob, vault_mob))
        assert (applied.outcome, applied.revision) == ("applied", 1), applied
        read = await vault.workgraph_exchanges_get()
        for answered in (applied, read):
            (row,) = answered.pairs
            assert (row.id, row.in_force, row.offerer_mob, row.acceptor_mob, row.acceptor_member) == (
                pair,
                True,
                desk_mob,
                vault_mob,
                "keeper",
            ), answered
            assert row.offerers == {"kind": "members", "members": ["liaison"]}, answered
            assert row.disclose == ("title",), answered
            keeper = answered.member("keeper", mob=vault_mob)
            liaison = answered.offerer("liaison", mob=desk_mob)
            assert keeper is not None and keeper.pinned and keeper.pairs == (pair,), answered
            assert liaison is not None and liaison.pinned and liaison.pairs == (pair,), answered
            assert len(answered.members) == 1 and len(answered.offerers) == 1, answered
        assert (read.revision, read.outcome) == (1, None), read

        # 2. A member of the offering mob offers across through its own tool,
        # to the pair's counterpart.
        across = {"kind": "counterpart", "exchange": pair, "party_ref": "keeper"}
        offered = json.loads(
            await _the_member_calls(
                desk,
                fake,
                "liaison",
                "liaison-offers-across",
                "workgraph_order_offer",
                {
                    "kind": "assign",
                    "acceptor": across,
                    "subject": {"proposed": {"title": title, "description": description}},
                    "terms": {"note": note},
                    "input_key": "liaison-offers-across",
                },
            )
        )
        assert offered["outcome"] == "committed", offered
        assert offered["receipt"]["state"] == "offered", offered
        sent_id = offered["receipt"]["order_id"]
        # The offering member's own read of its order holds the description
        # and the note it wrote.
        after_the_offer = json.loads(
            await _the_member_calls(
                desk,
                fake,
                "liaison",
                "liaison-reads-after-the-offer",
                "workgraph_order_get",
                {"order_id": sent_id},
            )
        )
        assert after_the_offer["order"]["id"] == sent_id, after_the_offer
        kept(after_the_offer["order"], "after the offer")

        # 3. The accepting mob's member sees the carried half by its own
        # read, with only the fields the pair discloses: the title, and
        # neither the description nor the terms. The host carries the half
        # by itself, so the member reads until it is there. The read asks
        # for the whole orders (`answer: "full"`): the default answer is one
        # short row per order, and this row judges what the whole document
        # discloses.
        pending: dict = {}
        shown = ""
        for attempt in range(40):
            shown = await _the_member_calls(
                vault,
                fake,
                "keeper",
                f"keeper-reads-{attempt}",
                "workgraph_order_pending",
                {"answer": "full"},
            )
            pending = json.loads(shown)
            if pending.get("orders"):
                break
            await asyncio.sleep(0.5)
        (received,) = pending["orders"]
        assert (received["kind"], received["state"], received["standing"]) == (
            "assign",
            "offered",
            "current",
        ), received
        assert received["subject"] == {"proposed": {"title": title}}, received
        assert "terms" not in received, received
        withholds(shown, "the accepting member's pending read")
        # What the half states beside the disclosed fields: the pair, the
        # name the offering mob holds the offerer under, and the other side's
        # order.
        assert received["offerer"] == {
            "kind": "counterpart",
            "exchange": pair,
            "generation": 1,
            "party_ref": "liaison",
        }, received
        assert received["counterpart_order"] == sent_id, received
        assert received["acceptor"]["key"] == {
            "kind": "agent",
            "id": f"mob/{vault_mob}/agent/keeper",
        }, received
        received_id = received["id"]
        assert received_id != sent_id
        # Its read of the half by id is the same order, and withholds the
        # same.
        shown = await _the_member_calls(
            vault,
            fake,
            "keeper",
            "keeper-reads-by-id",
            "workgraph_order_get",
            {"order_id": received_id},
        )
        assert json.loads(shown) == {"order": received}, shown
        withholds(shown, "the accepting member's read by id")

        # 5a. A member the pair does not entitle offers across: answered
        # `authority_not_live`, the whole answer, the same in every byte as
        # an offer under a pair that does not exist.
        not_entitled = await _the_member_calls(
            desk,
            fake,
            "clerk",
            "clerk-offers-across",
            "workgraph_order_offer",
            {
                "kind": "assign",
                "acceptor": across,
                "subject": {"proposed": {"title": "Not the clerk's to send"}},
                "input_key": "clerk-offers-across",
            },
        )
        no_such_pair = await _the_member_calls(
            desk,
            fake,
            "clerk",
            "clerk-offers-nowhere",
            "workgraph_order_offer",
            {
                "kind": "assign",
                "acceptor": {"kind": "counterpart", "exchange": "no-such-pair", "party_ref": "keeper"},
                "subject": {"proposed": {"title": "Not the clerk's to send"}},
                "input_key": "clerk-offers-nowhere",
            },
        )
        _is_the_refusal(not_entitled, "authority_not_live")
        assert not_entitled == no_such_pair, (not_entitled, no_such_pair)
        # The answer names no pair, no party and no mob.
        for named in (pair, "keeper", "liaison", desk_mob, vault_mob):
            assert named not in not_entitled, (named, not_entitled)

        # 5b. A member that is no party of the order reads it by id: answered
        # exactly what an order that does not exist is answered, with the id
        # it asked and nothing of the order or of the other mob. Both halves,
        # and an id no order has.
        no_order_id = sent_id[:-4] + ("0000" if not sent_id.endswith("0000") else "ffff")
        answers = {}
        for name, order_id in (("sent", sent_id), ("received", received_id), ("none", no_order_id)):
            answers[name] = await _the_member_calls(
                desk, fake, "clerk", f"clerk-reads-{name}", "workgraph_order_get", {"order_id": order_id}
            )
            _is_the_refusal(answers[name], "order_not_found", order_id=order_id)
        assert answers["sent"] == answers["none"].replace(no_order_id, sent_id)
        assert answers["received"] == answers["none"].replace(no_order_id, received_id)
        for answer in answers.values():
            for told in (vault_mob, desk_mob, "keeper", "liaison", pair, title):
                assert told not in answer, (told, answer)

        # 4. The accepting member accepts through its own tool, and the
        # offering side's read of its own half says accepted, by itself:
        # nothing is done between the accept and the reads.
        shown = await _the_member_calls(
            vault,
            fake,
            "keeper",
            "keeper-accepts",
            "workgraph_order_accept",
            {
                "order_id": received_id,
                "expected_version": received["version"],
                "input_key": "keeper-accepts",
            },
        )
        accepted = json.loads(shown)
        assert accepted["outcome"] == "committed", accepted
        assert accepted["receipt"]["state"] == "accepted", accepted
        withholds(shown, "the accept's own answer")
        shown = await _the_member_calls(
            vault,
            fake,
            "keeper",
            "keeper-reads-after-the-accept",
            "workgraph_order_get",
            {"order_id": received_id},
        )
        assert json.loads(shown)["order"]["state"] == "accepted", shown
        withholds(shown, "the accepting member's read by id after the accept")
        own: dict = {}
        for attempt in range(40):
            own = json.loads(
                await _the_member_calls(
                    desk,
                    fake,
                    "liaison",
                    f"liaison-reads-{attempt}",
                    "workgraph_order_get",
                    {"order_id": sent_id},
                )
            )
            if own["order"]["state"] != "offered":
                break
            await asyncio.sleep(0.5)
        assert (own["order"]["id"], own["order"]["state"]) == (sent_id, "accepted"), own
        assert own["order"]["acceptor"] == {
            "kind": "counterpart",
            "exchange": pair,
            "generation": 1,
            "party_ref": "keeper",
        }, own
        # The offerer's own half keeps what it wrote, after the accept too.
        kept(own["order"], "after the accept")

        # The operator's read of each half by its id, naming its mob, through
        # the SDK: the same two orders, each in its own mob.
        sending = await desk.workgraph_orders_get(sent_id)
        receiving = await vault.workgraph_orders_get(received_id)
        assert (sending.state, sending.kind, sending.counterpart_order) == ("accepted", "assign", None)
        assert (receiving.state, receiving.kind, receiving.counterpart_order) == (
            "accepted",
            "assign",
            sent_id,
        )
        assert sending.acceptor == own["order"]["acceptor"], sending
        assert receiving.offerer == received["offerer"], receiving

        # Nothing was written by the refused offers, on either side, by the
        # end of the row: each member's own list holds what it held. A list
        # answers one short row per order by default; a row names its order.
        of_the_clerk = json.loads(
            await _the_member_calls(desk, fake, "clerk", "clerk-lists", "workgraph_order_list", {})
        )
        of_the_liaison = json.loads(
            await _the_member_calls(desk, fake, "liaison", "liaison-lists", "workgraph_order_list", {})
        )
        shown = await _the_member_calls(
            vault, fake, "keeper", "keeper-lists", "workgraph_order_list", {}
        )
        of_the_keeper = json.loads(shown)
        # A short row holds neither a description nor terms, whatever the pair
        # discloses: of the withholding, this pins only that a row leaks
        # nothing.
        withholds(shown, "the accepting member's list of short rows")
        assert of_the_clerk["rows"] == [], of_the_clerk
        assert [row["id"] for row in of_the_liaison["rows"]] == [sent_id], of_the_liaison
        assert [row["id"] for row in of_the_keeper["rows"]] == [received_id], of_the_keeper
        # The whole orders of the same list are what the pair's withholding
        # is judged on.
        shown = await _the_member_calls(
            vault,
            fake,
            "keeper",
            "keeper-lists-the-whole-orders",
            "workgraph_order_list",
            {"answer": "full"},
        )
        withholds(shown, "the accepting member's whole list")
        assert [order["id"] for order in json.loads(shown)["orders"]] == [received_id], shown


# -- a second apply, and the result read ---------------------------------------
#
# Both rows need a gateway whose Core answers `carried` on an order's read
# and takes a `result` on a completed close.
#
# Where a red in them is a fact of the fixture before it is the product's.
# Each of these is read from the source:
# - The member adds its evidence at the item revision the host read. Any
#   other write of the accepted item between that read and the add refuses
#   the add, and the row asserts the add's receipt: one evidence on the item.
# - The member rows of the second apply's answer equal those of the read
#   before it only where both members, having run turns, are still read as
#   seated in the same seats.
# - That the accepting member is offered `workgraph_add_evidence` beside the
#   order tools is read from the tool surface its profile turns on
#   (`tools.workgraph`), not from a member's composed tool list.


async def _no_run_is_open(handle, *members: str, seconds: float = 90.0) -> None:
    """Wait until the mob says of each of ``members`` that it owns no open
    run (``meta/member_status``: ``progress.run_state`` is ``idle``).

    A member's tool step is seen as soon as its tool answered, and its turn
    ends after that. The row reads the members' seats once no run of theirs
    is open, so both reads are made of members at rest. Whether a run in
    flight changes what those reads answer was not shown."""
    deadline = asyncio.get_running_loop().time() + seconds
    for member in members:
        while True:
            status = await handle.member_status(member)
            if status.progress is not None and status.progress.run_state == "idle":
                break
            assert asyncio.get_running_loop().time() < deadline, (
                f"{member} still owns an open run: {status}"
            )
            await asyncio.sleep(0.1)


async def _a_pair_applied_and_an_offer_carried(
    runtime, desk_mob: str, vault_mob: str, fake: _SteppingModel, title: str
) -> tuple[Any, Any, str, str, dict, dict]:
    """Two mobs of the gateway (the launch's, and one the host creates) with
    the pair between them applied once, and one offer of the offering mob's
    liaison carried to the accepting mob's keeper. Returns the two handles, the
    declaration's text, the sending half's id, the receiving half as the
    keeper's own read by id holds it, and the short row the keeper's pending
    read answers for it."""
    desk = runtime.mob_handle()
    created = await runtime.mobs.create(_mob_toml(vault_mob))
    assert (created.mob_id, created.default) == (vault_mob, False), created
    vault = runtime.mob(vault_mob)
    await desk.ensure_member("liaison", "worker")
    await vault.ensure_member("keeper", "worker")
    declaration = _two_mob_declaration(desk_mob, vault_mob)
    applied = await desk.workgraph_exchanges_apply(declaration)
    assert (applied.outcome, applied.revision) == ("applied", 1), applied
    offered = json.loads(
        await _the_member_calls(
            desk,
            fake,
            "liaison",
            "liaison-offers-across",
            "workgraph_order_offer",
            {
                "kind": "assign",
                "acceptor": {
                    "kind": "counterpart",
                    "exchange": "desk-to-vault",
                    "party_ref": "keeper",
                },
                "subject": {"proposed": {"title": title}},
                "input_key": "liaison-offers-across",
            },
        )
    )
    assert offered["outcome"] == "committed", offered
    sent_id = offered["receipt"]["order_id"]
    # The host carries the half by itself, so the member reads until it is
    # there. A pending read answers one short row per order.
    pending: dict = {}
    shown = ""
    for attempt in range(40):
        shown = await _the_member_calls(
            vault, fake, "keeper", f"keeper-reads-{attempt}", "workgraph_order_pending", {}
        )
        pending = json.loads(shown)
        if pending.get("rows"):
            break
        await asyncio.sleep(0.5)
    (row,) = pending["rows"]
    assert (row["state"], row["kind"]) == ("offered", "assign"), shown
    # The row names the order. The whole half is the member's read by id; it
    # states the other side's order, which a row does not.
    shown = await _the_member_calls(
        vault,
        fake,
        "keeper",
        "keeper-reads-the-carried-half",
        "workgraph_order_get",
        {"order_id": row["id"]},
    )
    received = json.loads(shown)["order"]
    assert (
        received["id"],
        received["version"],
        received["state"],
        received["counterpart_order"],
    ) == (row["id"], row["version"], "offered", sent_id), shown
    return desk, vault, declaration, sent_id, received, row


async def test_the_same_declaration_applied_again_leaves_the_receiving_half_as_it_was(
    tmp_path: Path, keyless_gateway_transport,
) -> None:
    """A re-apply, through the real gateway. The two-mob declaration is
    applied, an offer is carried, and the SAME declaration is applied a second
    time. That apply makes a pass of its own before it answers, and the pass
    writes nothing twice: the accepting member then holds the same one
    receiving half (its id, its version, its state), read as pending, by id
    and in its list, and the second apply's answer names nothing left not
    carried. The operator's read of the sending half says its offer is
    carried: the pass the apply made read the half with its receiving half."""
    _the_gateway_is_an_executable_file()
    desk_mob, vault_mob = "work-orders-reapply-desk-python", "work-orders-reapply-vault-python"
    pair = "desk-to-vault"
    async with _gateway(tmp_path, desk_mob, _SteppingModel, keyless_gateway_transport) as (runtime, fake):
        (
            desk,
            vault,
            declaration,
            sent_id,
            received,
            pending_row,
        ) = await _a_pair_applied_and_an_offer_carried(
            runtime, desk_mob, vault_mob, fake, "Count what the vault holds"
        )
        received_id = received["id"]

        # The same declaration again: the table is unchanged, both declared
        # members are pinned, and nothing is left not carried under the pair.
        # Both declared members have run turns. Neither owns an open run
        # when its seat is read, by the read before the apply or by the apply.
        await _no_run_is_open(desk, "liaison")
        await _no_run_is_open(vault, "keeper")
        before = await desk.workgraph_exchanges_get()
        again = await desk.workgraph_exchanges_apply(declaration)
        assert (again.outcome, again.revision) == ("unchanged", 1), again
        (row,) = again.pairs
        assert (row.id, row.in_force, row.not_carried) == (pair, True, ()), again
        # The answer's rows of the declared members: the one acceptor and the
        # one offerer the row names, each pinned in the seat it has, with no
        # reason. They are the rows of the read before the apply: the seats
        # are the same seats.
        (keeper,) = again.members
        (liaison,) = again.offerers
        assert (keeper.mob, keeper.member, keeper.pairs, keeper.standing, keeper.reason) == (
            vault_mob,
            "keeper",
            (pair,),
            "pinned",
            None,
        ), again
        assert (liaison.mob, liaison.member, liaison.pairs, liaison.standing, liaison.reason) == (
            desk_mob,
            "liaison",
            (pair,),
            "pinned",
            None,
        ), again
        assert keeper.seat is not None and liaison.seat is not None, again
        assert (again.members, again.offerers) == (before.members, before.offerers), (
            before,
            again,
        )

        # What the accepting member holds after the second apply: the same
        # receiving half and no other. Pending (the same one short row, with
        # the half's id, version and state), by id, and its whole list.
        shown = await _the_member_calls(
            vault,
            fake,
            "keeper",
            "keeper-pending-after-the-second-apply",
            "workgraph_order_pending",
            {},
        )
        rows_after = json.loads(shown)["rows"]
        assert rows_after == [pending_row], shown
        assert [(row["id"], row["version"], row["state"]) for row in rows_after] == [
            (received_id, received["version"], "offered")
        ], shown
        shown = await _the_member_calls(
            vault,
            fake,
            "keeper",
            "keeper-reads-after-the-second-apply",
            "workgraph_order_get",
            {"order_id": received_id},
        )
        assert json.loads(shown) == {"order": received}, shown
        shown = await _the_member_calls(
            vault,
            fake,
            "keeper",
            "keeper-lists-after-the-second-apply",
            "workgraph_order_list",
            {},
        )
        assert [
            (row["id"], row["version"], row["state"]) for row in json.loads(shown)["rows"]
        ] == [(received_id, received["version"], "offered")], shown

        # The operator's read of each half through the SDK: one order in each
        # mob, as before, and the sending half's offer read as carried.
        receiving = await vault.workgraph_orders_get(received_id)
        assert (
            receiving.id,
            receiving.version,
            receiving.state,
            receiving.counterpart_order,
        ) == (received_id, received["version"], "offered", sent_id), receiving
        sending = await desk.workgraph_orders_get(sent_id)
        assert (sending.state, sending.carried, sending.known_carried) == (
            "offered",
            "carried",
            True,
        ), sending
        shown = await _the_member_calls(
            desk, fake, "liaison", "liaison-lists-after-the-second-apply", "workgraph_order_list", {}
        )
        assert [row["id"] for row in json.loads(shown)["rows"]] == [sent_id], shown


async def test_the_offerer_reads_the_result_the_other_side_closed_with(
    tmp_path: Path, keyless_gateway_transport,
) -> None:
    """The result of an order between two mobs, through the real gateway.
    Before the accept, the operator's read of the sending half and the
    offering member's own read say whether the other side has the offer
    (``carried``); the accepting member's read of its half never holds that
    member, and once the half is accepted nothing is asked. The accepting
    member accepts, records evidence on the item the accept created, and
    closes the order completed with a result. The offering member's own read
    of its half then says closed with that result, by itself; of the evidence
    only its kind and a digest crossed."""
    _the_gateway_is_an_executable_file()
    desk_mob, vault_mob = "work-orders-result-desk-python", "work-orders-result-vault-python"
    result = "the-vault-holds-41-crates-b7e"
    finding = "the-keepers-own-finding-9d2"
    async with _gateway(tmp_path, desk_mob, _SteppingModel, keyless_gateway_transport) as (runtime, fake):
        desk, vault, _, sent_id, received, _ = await _a_pair_applied_and_an_offer_carried(
            runtime, desk_mob, vault_mob, fake, "Count what the vault holds"
        )
        received_id = received["id"]
        assert "carried" not in received, received

        # Before the accept. The operator's read of the sending half holds
        # `carried` while the half is offered, always one of the listed
        # values; it says carried once a pass of the host read the half with
        # its receiving half. The offering member's own read says the same.
        sending = await desk.workgraph_orders_get(sent_id)
        for _ in range(40):
            assert sending.state == "offered", sending
            assert sending.carried is not None and sending.known_carried, sending
            if sending.carried == "carried":
                break
            await asyncio.sleep(0.5)
            sending = await desk.workgraph_orders_get(sent_id)
        assert sending.carried == "carried", sending
        own = json.loads(
            await _the_member_calls(
                desk,
                fake,
                "liaison",
                "liaison-reads-before-the-accept",
                "workgraph_order_get",
                {"order_id": sent_id},
            )
        )["order"]
        assert (own["state"], own["carried"]) == ("offered", "carried"), own

        # The accepting member accepts through its own tool; the accept
        # creates the item it now holds.
        accepted = json.loads(
            await _the_member_calls(
                vault,
                fake,
                "keeper",
                "keeper-accepts",
                "workgraph_order_accept",
                {
                    "order_id": received_id,
                    "expected_version": received["version"],
                    "input_key": "keeper-accepts",
                },
            )
        )
        assert (accepted["outcome"], accepted["receipt"]["state"]) == (
            "committed",
            "accepted",
        ), accepted
        item_id = accepted["receipt"]["item"]["item_id"]
        version = accepted["receipt"]["order_version"]
        # Once the sending half reads accepted, nothing is asked about it.
        sending = await desk.workgraph_orders_get(sent_id)
        for _ in range(40):
            if sending.state != "offered":
                break
            await asyncio.sleep(0.5)
            sending = await desk.workgraph_orders_get(sent_id)
        assert (sending.state, sending.carried) == ("accepted", None), sending

        # The accepting member records evidence on the item and closes the
        # order completed, with what it found said to the other side. The
        # item's revision is read by the host, through the accepting mob's
        # handle.
        item = await vault.workgraph_get(item_id)
        evidenced = json.loads(
            await _the_member_calls(
                vault,
                fake,
                "keeper",
                "keeper-adds-evidence",
                "workgraph_add_evidence",
                {
                    "id": item_id,
                    "expected_revision": item.revision,
                    "evidence": {"kind": "finding", "id": "keepers-count-1", "summary": finding},
                },
            )
        )
        # A member's own write answers a receipt: what the write changed.
        changed = evidenced["receipt"]["changed"]
        assert (
            changed["kind"],
            changed["evidence_id"],
            changed["evidence_kind"],
            changed["evidence_count"],
        ) == ("evidence_added", "keepers-count-1", "finding", 1), evidenced
        closed = json.loads(
            await _the_member_calls(
                vault,
                fake,
                "keeper",
                "keeper-closes",
                "workgraph_order_close",
                {
                    "order_id": received_id,
                    "expected_version": version,
                    "outcome": "completed",
                    "evidence_ids": ["keepers-count-1"],
                    "result": result,
                    "input_key": "keeper-closes",
                },
            )
        )
        assert (closed["outcome"], closed["receipt"]["state"]) == ("committed", "closed"), closed
        held = json.loads(
            await _the_member_calls(
                vault,
                fake,
                "keeper",
                "keeper-reads-after-the-close",
                "workgraph_order_get",
                {"order_id": received_id},
            )
        )["order"]
        assert held["closure"] == {
            "outcome": "completed",
            "evidence": [{"kind": "item", "evidence_id": "keepers-count-1"}],
            "result": result,
        }, held

        # The offering member's own read of its half says closed, with the
        # result, by itself: nothing is done between the close and the reads.
        shown = ""
        own = {}
        for attempt in range(40):
            shown = await _the_member_calls(
                desk,
                fake,
                "liaison",
                f"liaison-reads-{attempt}",
                "workgraph_order_get",
                {"order_id": sent_id},
            )
            own = json.loads(shown)["order"]
            if own["state"] != "accepted":
                break
            await asyncio.sleep(0.5)
        assert (own["id"], own["state"]) == (sent_id, "closed"), own
        assert "carried" not in own, own
        closure = own["closure"]
        assert (closure["outcome"], closure["result"]) == ("completed", result), own
        # Of the evidence, its kind and a digest; never what it says, nor its id.
        (digest,) = closure["evidence"]
        assert sorted(digest) == ["digest", "evidence_kind", "kind"], own
        assert (digest["kind"], digest["evidence_kind"]) == ("counterpart_digest", "finding"), own
        assert isinstance(digest["digest"], str) and digest["digest"].startswith("sha256:"), own
        for stays in (finding, "keepers-count-1"):
            assert stays not in shown, (stays, shown)

        # The operator's read of each half through the SDK holds the same
        # result.
        sending = await desk.workgraph_orders_get(sent_id)
        receiving = await vault.workgraph_orders_get(received_id)
        assert (sending.state, sending.carried) == ("closed", None), sending
        assert sending.closure is not None and sending.closure.get("result") == result, sending
        assert (receiving.state, receiving.counterpart_order) == ("closed", sent_id), receiving
        assert receiving.closure is not None and receiving.closure.get("result") == result


# -- an offer to a member whose name is no member id as written ---------------

# Names the gateway seats under an id that encodes the name, and those ids: a
# name with a colon, and a name with a leading digit and a dot. A second name
# with a colon is a colleague's.
_NAMED = "identity:lead-1"
_NAMED_ID = "mk--identity_clead-1"
_NAMED_TOO = "2nd.shift"
_NAMED_TOO_ID = "mk--2nd_x2e_shift"
_COLLEAGUE = "team:alice"


def _the_key_of(mob_id: str, member_id: str) -> dict[str, str]:
    """The owner key of the member of ``mob_id`` seated under ``member_id``."""
    return {"kind": "agent", "id": f"mob/{mob_id}/agent/{member_id}"}


async def _the_member_finds_and_accepts(
    handle, fake: _SteppingModel, mob_id: str, member: str, member_id: str, order_id: str, step: str
) -> None:
    """The member named ``member``, seated under ``member_id``, finds the
    order ``order_id`` pending by its own read, with its own key as the
    acceptor, and accepts it by its own tool; the host's read of the order
    then says accepted."""
    shown = await _the_member_calls(
        handle, fake, member, f"{step}-reads-pending", "workgraph_order_pending", {"answer": "full"}
    )
    orders = json.loads(shown).get("orders")
    assert orders is not None and len(orders) == 1, shown
    (received,) = orders
    assert (received["id"], received["state"], received["standing"]) == (
        order_id,
        "offered",
        "current",
    ), shown
    assert received["acceptor"]["key"] == _the_key_of(mob_id, member_id), shown
    shown = await _the_member_calls(
        handle,
        fake,
        member,
        f"{step}-accepts",
        "workgraph_order_accept",
        {
            "order_id": order_id,
            "expected_version": received["version"],
            "input_key": f"{step}-accepts",
        },
    )
    accepted = json.loads(shown)
    assert accepted.get("outcome") == "committed", shown
    assert accepted["receipt"]["state"] == "accepted", shown
    held = await handle.workgraph_orders_get(order_id)
    assert (held.state, held.known_state) == ("accepted", True), held


async def test_a_member_whose_name_is_no_member_id_is_offered_work_by_its_name(
    tmp_path: Path, keyless_gateway_transport,
) -> None:
    """``work_order_member`` with a name the gateway seats under an encoded
    id, for two shapes of such a name: the offer is admitted, the order's
    acceptor is the member's key (the id it is seated under, not the name as
    written), and the member finds the order pending by its own read and
    accepts it by its own tool. An offer by Core's own designation, with the
    key written from the name, is stored under the same key. A gateway that
    puts the name into the key as written refuses the first offer
    (``authority_not_live``), and the row fails there."""
    _the_gateway_is_an_executable_file()
    mob_id = "work-orders-named-python"
    async with _gateway(tmp_path, mob_id, _SteppingModel, keyless_gateway_transport) as (runtime, fake):
        handle = runtime.mob_handle()
        for member in (_NAMED, _NAMED_TOO):
            await handle.ensure_member(member, "worker")

        for member, member_id, step in (
            (_NAMED, _NAMED_ID, "named"),
            (_NAMED_TOO, _NAMED_TOO_ID, "named-too"),
        ):
            # The host offers by the member's name.
            committed = await handle.workgraph_orders_offer(
                f"host-offers-to-{step}", WorkOrderOffer.assign(member, "Check the figures")
            )
            assert (committed.outcome, committed.known_outcome) == ("committed", True), (
                member,
                committed,
            )
            order_id = committed.receipt.order_id

            # The stored acceptor is the member's key.
            stored = await handle.workgraph_orders_get(order_id)
            assert (stored.kind, stored.state, stored.standing) == (
                "assign",
                "offered",
                "current",
            ), stored
            assert stored.acceptor is not None, stored
            assert stored.acceptor.get("key") == _the_key_of(mob_id, member_id), (member, stored)
            assert [order.id for order in (await handle.workgraph_orders_pending()).orders] == [
                order_id
            ]

            # The member finds it and accepts it, by its own tools.
            await _the_member_finds_and_accepts(
                handle, fake, mob_id, member, member_id, order_id, step
            )
            assert (await handle.workgraph_orders_pending()).orders == ()

        # The door's other form of an acceptor, Core's own designation of an
        # owner of this graph, with the member's key written from its name:
        # the same member, and the stored key is the member's.
        by_key = await handle.workgraph_orders_offer(
            "host-offers-by-the-key-of-the-name",
            WorkOrderOffer.assign(
                {"kind": "local", "key": _the_key_of(mob_id, _NAMED)}, "Check the totals"
            ),
        )
        assert (by_key.outcome, by_key.known_outcome) == ("committed", True), by_key
        second = await handle.workgraph_orders_get(by_key.receipt.order_id)
        assert second.acceptor is not None, second
        assert second.acceptor.get("key") == _the_key_of(mob_id, _NAMED_ID), second


async def test_a_colleague_offers_work_to_a_member_by_the_key_of_its_name(
    tmp_path: Path, keyless_gateway_transport,
) -> None:
    """A member offers work to a colleague through its own tool
    (``workgraph_order_offer``), with the colleague's key written from its
    name, ``mob/<mob id>/agent/<member name>``: the offer is admitted, the
    order's acceptor is the colleague's key, and the colleague finds the order
    pending by its own read and accepts it. The offering member's own name is
    no member id either. A gateway that hands the key to the order service as
    the member wrote it answers the member the refusal ``authority_not_live``,
    and the row fails there."""
    _the_gateway_is_an_executable_file()
    mob_id = "work-orders-colleague-python"
    async with _gateway(tmp_path, mob_id, _SteppingModel, keyless_gateway_transport) as (runtime, fake):
        handle = runtime.mob_handle()
        await handle.ensure_member(_NAMED, "worker")
        await handle.ensure_member(_COLLEAGUE, "worker")

        shown = await _the_member_calls(
            handle,
            fake,
            _COLLEAGUE,
            "colleague-offers-by-name",
            "workgraph_order_offer",
            {
                "kind": "assign",
                "acceptor": {"kind": "local", "key": _the_key_of(mob_id, _NAMED)},
                "subject": {"proposed": {"title": "Count the stock"}},
                "input_key": "colleague-offers-by-name",
            },
        )
        offered = json.loads(shown)
        assert offered.get("outcome") == "committed", shown
        assert offered["receipt"]["state"] == "offered", shown
        order_id = offered["receipt"]["order_id"]

        # The stored acceptor is the colleague's key.
        stored = await handle.workgraph_orders_get(order_id)
        assert (stored.kind, stored.state) == ("assign", "offered"), stored
        assert stored.acceptor is not None, stored
        assert stored.acceptor.get("key") == _the_key_of(mob_id, _NAMED_ID), stored

        # The colleague finds it and accepts it, by its own tools.
        await _the_member_finds_and_accepts(
            handle, fake, mob_id, _NAMED, _NAMED_ID, order_id, "offered-by-a-colleague"
        )


def _an_agent_key_that_holds_the_name_alone(name: str) -> dict[str, Any]:
    """Core's own designation of an owner of this graph, with an agent key
    whose id is a name alone: no ``mob/<mob id>/agent/`` stands before it."""
    return {"kind": "local", "key": {"kind": "agent", "id": name}}


async def test_an_offer_by_an_agent_key_that_holds_a_name_alone_reaches_the_member(
    tmp_path: Path, keyless_gateway_transport,
) -> None:
    """An offer whose acceptor is Core's own designation with an agent key
    that holds a name alone names the member of the handle's mob that the
    name names: the offer is committed, the order's acceptor is the member's
    key with its seat, and the member finds the order pending by its own
    read and accepts it by its own tool. For a name that is no member id and
    for a name that is one. A gateway that hands such a key on as it was
    written commits an order no member can find: its acceptor is the key as
    written, with no seat."""
    _the_gateway_is_an_executable_file()
    mob_id = "work-orders-bare-key-python"
    async with _gateway(tmp_path, mob_id, _SteppingModel, keyless_gateway_transport) as (runtime, fake):
        handle = runtime.mob_handle()
        members = ((_NAMED, _NAMED_ID, "name"), ("clerk", "clerk", "member-id"))
        for member, _member_id, _step in members:
            await handle.ensure_member(member, "worker")

        readings: dict[str, Any] = {}
        wanted: dict[str, Any] = {}
        order_ids: dict[str, str] = {}
        for member, member_id, step in members:
            committed = await handle.workgraph_orders_offer(
                f"host-offers-by-a-bare-key-{step}",
                WorkOrderOffer.assign(
                    _an_agent_key_that_holds_the_name_alone(member), "Check the figures"
                ),
            )
            order_id = committed.receipt.order_id
            order_ids[member] = order_id
            stored = await handle.workgraph_orders_get(order_id)
            acceptor = stored.acceptor or {}
            pending = json.loads(
                await _the_member_calls(
                    handle,
                    fake,
                    member,
                    f"bare-key-{step}-looks",
                    "workgraph_order_pending",
                    {"answer": "full"},
                )
            ).get("orders")
            readings[member] = {
                "outcome": committed.outcome,
                "acceptor key": acceptor.get("key"),
                "acceptor has a seat": acceptor.get("seat") is not None,
                "the member finds the order pending": [order["id"] for order in pending or []]
                == [order_id],
            }
            wanted[member] = {
                "outcome": "committed",
                "acceptor key": _the_key_of(mob_id, member_id),
                "acceptor has a seat": True,
                "the member finds the order pending": True,
            }
        assert readings == wanted, readings

        # Each member accepts its order by its own tool.
        for member, member_id, step in members:
            await _the_member_finds_and_accepts(
                handle, fake, mob_id, member, member_id, order_ids[member], f"bare-key-{step}"
            )


async def test_an_offer_by_an_agent_key_that_holds_a_name_nobody_holds_is_refused_as_the_member_form_is(
    tmp_path: Path, keyless_gateway_transport,
) -> None:
    """An agent key that holds a name alone, where no member of the handle's
    mob holds the name, is answered what the member form is answered for that
    name: the one refusal about an acceptor (``authority_not_live``), the
    same in every field, and nothing is written. A gateway that hands such a
    key on as it was written commits the offer."""
    _the_gateway_is_an_executable_file()
    mob_id = "work-orders-bare-nobody-python"
    async with _gateway(tmp_path, mob_id, _SteppingModel, keyless_gateway_transport) as (runtime, _fake):
        handle = runtime.mob_handle()
        # The mob seats a member: the answers below are about the names.
        await handle.ensure_member(_NAMED, "worker")

        async def answered(operation_key: str, acceptor: Any) -> list[Any]:
            try:
                committed = await handle.workgraph_orders_offer(
                    operation_key, WorkOrderOffer.assign(acceptor, "Nobody's work")
                )
            except WorkOrderRefusedError as refused:
                return ["refused", refused.code, refused.kind, refused.details, str(refused)]
            return [committed.outcome]

        readings: dict[str, Any] = {}
        wanted: dict[str, Any] = {}
        for attempt, nobody in enumerate(("ghost", "identity:nobody")):
            by_the_member_form = await answered(f"host-offers-to-nobody-{attempt}-member", nobody)
            assert by_the_member_form[:3] == ["refused", -32061, "authority_not_live"], (
                nobody,
                by_the_member_form,
            )
            readings[nobody] = await answered(
                f"host-offers-to-nobody-{attempt}-bare-key",
                _an_agent_key_that_holds_the_name_alone(nobody),
            )
            wanted[nobody] = by_the_member_form
        readings["orders written"] = len((await handle.workgraph_orders_list()).orders)
        wanted["orders written"] = 0
        assert readings == wanted, readings


async def test_a_member_offered_work_by_its_member_id_is_the_member_its_name_names(
    tmp_path: Path, keyless_gateway_transport,
) -> None:
    """The id a member is seated under names it as well: an offer by
    ``work_order_member`` with that id is admitted, the order's acceptor is
    the same key as an offer by the name gets, and the member finds the order
    pending by its own read and accepts it."""
    _the_gateway_is_an_executable_file()
    mob_id = "work-orders-member-id-python"
    async with _gateway(tmp_path, mob_id, _SteppingModel, keyless_gateway_transport) as (runtime, fake):
        handle = runtime.mob_handle()
        await handle.ensure_member(_NAMED, "worker")

        committed = await handle.workgraph_orders_offer(
            "host-offers-by-member-id", WorkOrderOffer.assign(_NAMED_ID, "Check the figures")
        )
        assert (committed.outcome, committed.known_outcome) == ("committed", True), committed
        order_id = committed.receipt.order_id
        stored = await handle.workgraph_orders_get(order_id)
        assert stored.acceptor is not None, stored
        assert stored.acceptor.get("key") == _the_key_of(mob_id, _NAMED_ID), stored

        await _the_member_finds_and_accepts(
            handle, fake, mob_id, _NAMED, _NAMED_ID, order_id, "offered-by-id"
        )


async def test_an_offer_to_a_name_no_member_holds_is_refused_and_writes_nothing(
    tmp_path: Path, keyless_gateway_transport,
) -> None:
    """A name no member of the mob holds is answered the one refusal about
    an acceptor (``authority_not_live``), whether it is a member id as
    written, a name that would be seated under an encoded id, or such an id.
    The three answers are one answer, and nothing is written."""
    _the_gateway_is_an_executable_file()
    mob_id = "work-orders-nobody-python"
    async with _gateway(tmp_path, mob_id, _SteppingModel, keyless_gateway_transport) as (runtime, fake):
        handle = runtime.mob_handle()
        # The mob seats a member: the refusals below are about the names.
        await handle.ensure_member(_NAMED, "worker")

        told = []
        for attempt, nobody in enumerate(("ghost", "identity:nobody", "mk--identity_cnobody")):
            with pytest.raises(WorkOrderRefusedError) as refused:
                await handle.workgraph_orders_offer(
                    f"host-offers-to-nobody-{attempt}",
                    WorkOrderOffer.assign(nobody, "Nobody's work"),
                )
            assert (refused.value.code, refused.value.kind, refused.value.known_kind) == (
                -32061,
                "authority_not_live",
                True,
            ), (nobody, refused.value)
            told.append((refused.value.details, str(refused.value)))
        # None of the answers tells which of the three the name was.
        assert told[0] == told[1] == told[2], told
        assert (await handle.workgraph_orders_pending()).orders == ()
        assert (await handle.workgraph_orders_list()).orders == ()


# -- a declaration that names its acceptor by a name that is no member id -----


def _declaration_naming(mob_id: str, member: str) -> str:
    """A declaration with one row: the acceptor of the pair is ``member`` of
    this mob, in the words the host wrote: a name, or a member id."""
    return f"""\
[work_order_exchange]
revision = 1

[[work_order_exchange.pair]]
id = "{_PAIR}"
offerer_mob = "front-desk"
offerer_members = ["clerk"]
acceptor_mob = "{mob_id}"
acceptor_member = "{member}"
"""


# What a declared member reads and answers, whichever way the declaration
# names it: it takes no offer before an apply reaches its seat.
_A_DECLARED_MEMBER_IS_HELD = {
    "apply 1": ["applied", False, "no_live_seat"],
    "read after the seat": [False, "no_apply_in_this_load"],
    "offer before the apply, by member id": "refused authority_not_live",
    "offer before the apply, by name": "refused authority_not_live",
    "orders written before the apply": 0,
    "apply 2": ["unchanged", True, None, True],
    "offer after the apply, by member id": "committed",
    "offer after the apply, by name": "committed",
    "orders under the member's key after the apply": 2,
}


async def _what_a_declared_member_reads_and_answers(
    handle, mob_id: str, declared_as: str
) -> dict[str, Any]:
    """One life of a declared acceptor, as readings: the declaration names
    the member ``declared_as``, the host seats the member under its name, and
    the same declaration is applied a second time. Each reading is taken
    whatever the one before it was, so a run that differs shows every cell.

    The member's row is looked up under the text the host declared it by, in
    the mob ``mob_id``, whose handle ``handle`` is. An offer names the member
    by its member id and by its name, from the host's door of that mob."""
    text = _declaration_naming(mob_id, declared_as)
    readings: dict[str, Any] = {}

    async def offer(when: str, spelling: str, how: str) -> str | None:
        reading = f"offer {when} the apply, {how}"
        try:
            committed = await handle.workgraph_orders_offer(
                f"{when}-the-apply-{how.replace(' ', '-')}",
                WorkOrderOffer.assign(spelling, "Check the figures"),
            )
        except WorkOrderRefusedError as refused:
            readings[reading] = f"refused {refused.kind}"
            return None
        readings[reading] = committed.outcome
        return committed.receipt.order_id

    # The first apply: the member is not seated yet.
    declared = await handle.workgraph_exchanges_apply(text)
    row = declared.member(declared_as, mob=mob_id)
    readings["apply 1"] = [
        declared.outcome,
        getattr(row, "pinned", None),
        getattr(row, "reason", None),
    ]

    # The host seats the member under its name; no apply has reached the seat.
    await handle.ensure_member(_NAMED, "worker")
    row = (await handle.workgraph_exchanges_get()).member(declared_as, mob=mob_id)
    readings["read after the seat"] = [getattr(row, "pinned", None), getattr(row, "reason", None)]
    await offer("before", _NAMED_ID, "by member id")
    await offer("before", _NAMED, "by name")
    readings["orders written before the apply"] = len(
        (await handle.workgraph_orders_list()).orders
    )

    # The same declaration again is an apply to the seat the member has now.
    again = await handle.workgraph_exchanges_apply(text)
    row = again.member(declared_as, mob=mob_id)
    readings["apply 2"] = [
        again.outcome,
        getattr(row, "pinned", None),
        getattr(row, "reason", None),
        getattr(row, "seat", None) is not None,
    ]
    key = _the_key_of(mob_id, _NAMED_ID)
    under_the_key = 0
    for order_id in (
        await offer("after", _NAMED_ID, "by member id"),
        await offer("after", _NAMED, "by name"),
    ):
        if order_id is None:
            continue
        stored = await handle.workgraph_orders_get(order_id)
        if stored.acceptor is not None and stored.acceptor.get("key") == key:
            under_the_key += 1
    readings["orders under the member's key after the apply"] = under_the_key
    return readings


async def test_a_declaration_by_a_members_name_holds_the_member_until_an_apply_reaches_its_seat(
    tmp_path: Path, keyless_gateway_transport,
) -> None:
    """A declaration that names its acceptor by a name that is no member id
    (``identity:lead-1``, seated under ``mk--identity_clead-1``) holds that
    member as a declaration written with the member id does: once the member
    is seated its row says that no apply has reached it in this load, it
    takes no offer by either spelling and nothing is written, and the second
    apply pins it, after which both offers are admitted under its key. On a
    gateway that reads the declared name as a member id, the row never leaves
    ``no_live_seat`` and the member takes offers that no apply admitted."""
    _the_gateway_is_an_executable_file()
    mob_id = "work-orders-by-name-python"
    async with _gateway(tmp_path, mob_id, _OfferingModel, keyless_gateway_transport) as (runtime, _fake):
        readings = await _what_a_declared_member_reads_and_answers(
            runtime.mob_handle(), mob_id, _NAMED
        )
    assert readings == _A_DECLARED_MEMBER_IS_HELD, readings


async def test_a_declaration_by_the_member_id_holds_the_member_until_an_apply_reaches_its_seat(
    tmp_path: Path, keyless_gateway_transport,
) -> None:
    """The same life with the declaration written with the member id: the
    readings a declaration by the name must equal."""
    _the_gateway_is_an_executable_file()
    mob_id = "work-orders-by-id-python"
    async with _gateway(tmp_path, mob_id, _OfferingModel, keyless_gateway_transport) as (runtime, _fake):
        readings = await _what_a_declared_member_reads_and_answers(
            runtime.mob_handle(), mob_id, _NAMED_ID
        )
    assert readings == _A_DECLARED_MEMBER_IS_HELD, readings


async def _a_hosted_mob(runtime, mob_id: str):
    """The handle of a mob the gateway hosts beside its launch mob: the host
    creates it with the SDK's ``mobs.create``."""
    created = await runtime.mobs.create(_mob_toml(mob_id))
    assert (created.mob_id, created.default) == (mob_id, False), created
    return runtime.mob(mob_id)


async def test_a_declaration_by_a_members_name_holds_a_member_of_a_hosted_mob(
    tmp_path: Path, keyless_gateway_transport,
) -> None:
    """The same life for a member of a mob the gateway hosts beside its
    launch mob, the declaration written with the member's name: the readings
    are those of the launch mob's member. Every call is made through the
    hosted mob's handle."""
    _the_gateway_is_an_executable_file()
    launch_mob, hosted_mob = "work-orders-by-name-launch-python", "work-orders-by-name-hosted-python"
    async with _gateway(tmp_path, launch_mob, _OfferingModel, keyless_gateway_transport) as (runtime, _fake):
        hosted = await _a_hosted_mob(runtime, hosted_mob)
        readings = await _what_a_declared_member_reads_and_answers(hosted, hosted_mob, _NAMED)
    assert readings == _A_DECLARED_MEMBER_IS_HELD, readings


async def test_a_declaration_by_the_member_id_holds_a_member_of_a_hosted_mob(
    tmp_path: Path, keyless_gateway_transport,
) -> None:
    """The hosted mob's member with the declaration written with the member
    id: the readings a declaration by the name must equal there."""
    _the_gateway_is_an_executable_file()
    launch_mob, hosted_mob = "work-orders-by-id-launch-python", "work-orders-by-id-hosted-python"
    async with _gateway(tmp_path, launch_mob, _OfferingModel, keyless_gateway_transport) as (runtime, _fake):
        hosted = await _a_hosted_mob(runtime, hosted_mob)
        readings = await _what_a_declared_member_reads_and_answers(hosted, hosted_mob, _NAMED_ID)
    assert readings == _A_DECLARED_MEMBER_IS_HELD, readings
