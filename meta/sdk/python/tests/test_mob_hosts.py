"""Meta SDK wrappers of a mob's member hosts
(``meta/mob_hosts/{list, bind, revoke}``).

``MobHandle.hosts``, ``bind_host`` and ``revoke_host`` each send their
method with exactly the params they name, on the mob the handle is for: the
handle of the launch's own mob names no mob, the handle of a named mob names
it. The answers are typed, and an answer this SDK cannot read is a contract
mismatch, never an empty list or a host without facts. A refusal of the
gateway is raised with the code and data it came with. The bootstrap token of
a binding descriptor is sent once, in the bind request, and kept nowhere: no
attribute, no exception, no log record.
"""

from __future__ import annotations

import json
import logging
from typing import Any

import pytest

import meerkat_meta
from meerkat_meta import (
    MOB_HOST_BIND_PHASE_BOUND,
    MOB_HOST_BIND_PHASE_REQUESTED,
    MobBindHostResult,
    MobHostCapabilities,
    MobHostStatus,
    MobRevokeHostResult,
)
from meerkat_meta.errors import (
    MOB_HOST_OUTCOME_UNCERTAIN_KIND,
    AnnouncementRefusedError,
    CapabilityUnavailableError,
    ContractMismatchError,
    MobHostOutcomeUncertainError,
    RpcError,
)
from meerkat_meta.runtime import MobHandle

from .test_identity_first_turn_tickets import _make_runtime

TOKEN = "mob-host-bootstrap-token-9b41c07e"
HOST_ID = "ed25519:host-a"
DESCRIPTOR = {
    "kind": "host",
    "address": "tcp://127.0.0.1:4300",
    "identity": {
        "kind": "ed25519_public_key",
        "public_key": "ed25519:11qYAYKxCrfVS/7TyWQHOg7hcvPapiMlrwIaaPcHURo=",
    },
    "bootstrap_token": TOKEN,
}
CAPABILITIES = {
    "protocol_min": 4,
    "protocol_max": 4,
    "engine_version": "0.9.22",
    "durable_sessions": True,
    "autonomous_members": True,
    "hard_cancel_member": True,
    "tracked_input_cancel": True,
    "memory_store": False,
    "mcp": True,
    "resolvable_providers": ["anthropic", "openai"],
    "approval_forwarding": False,
}
BOUND_HOST = {
    "host_id": HOST_ID,
    "endpoint": "tcp://127.0.0.1:4300",
    "bind_phase": "bound",
    "authority_epoch": 3,
    "capabilities": CAPABILITIES,
    "control_reachability": "reachable",
    "last_seen_ms": 120,
    "freshness_reason": "host_status",
    "materialized_member_count": 2,
}
REQUESTED_HOST = {
    "host_id": "ed25519:host-b",
    "bind_phase": "requested",
    "materialized_member_count": 0,
}
BIND_ANSWER = {"host_id": HOST_ID, "capabilities": CAPABILITIES, "authority_epoch": 3}
REVOKE_ANSWER = {"host_id": HOST_ID, "released_members": ["worker-1", "worker-2"]}


class _Scripted:
    """A transport that records every request and answers by method.

    ``answers`` gives a method its ``{"result": ...}`` or ``{"error": ...}``;
    any other method answers an empty result. ``meta/capabilities`` answers
    the ``features`` it was given.
    """

    def __init__(
        self,
        answers: dict[str, dict[str, Any]] | None = None,
        features: tuple[str, ...] = (),
    ) -> None:
        self.requests: list[dict[str, Any]] = []
        self.timeouts: list[float | None] = []
        self.request_timeout = 60.0
        self.answers = answers or {}
        self.features = features

    def sent(self) -> list[tuple[str, dict[str, Any]]]:
        return [
            (str(request.get("method")), dict(request.get("params") or {}))
            for request in self.requests
        ]

    def _answer(self, request: dict[str, Any]) -> dict[str, Any]:
        self.requests.append(request)
        method = request.get("method")
        if method in self.answers:
            return {"jsonrpc": "2.0", "id": request.get("id"), **self.answers[method]}
        result: dict[str, Any] = {}
        if method == "meta/capabilities":
            result = {
                "contract_version": "0.9.22",
                "methods": [],
                "loaded_modules": [],
                "feature_capabilities": list(self.features),
            }
        return {"jsonrpc": "2.0", "id": request.get("id"), "result": result}

    async def send_async(self, request: dict[str, Any], *, timeout: float | None = None):
        self.timeouts.append(timeout)
        return self._answer(request)

    def send_sync(self, request: dict[str, Any]):
        self.timeouts.append(None)
        return self._answer(request)


def _handle(
    answers: dict[str, dict[str, Any]] | None = None,
    *,
    mob_id: str | None = None,
    features: tuple[str, ...] = (),
) -> tuple[MobHandle, _Scripted]:
    transport = _Scripted(answers, features)
    runtime = _make_runtime(transport)
    return (runtime.mob_handle() if mob_id is None else runtime.mob(mob_id)), transport


_ANSWERS = {
    "meta/mob_hosts/list": {"result": {"hosts": [BOUND_HOST, REQUESTED_HOST]}},
    "meta/mob_hosts/bind": {"result": BIND_ANSWER},
    "meta/mob_hosts/revoke": {"result": REVOKE_ANSWER},
}


@pytest.mark.asyncio
async def test_each_wrapper_sends_its_method_with_exactly_its_params():
    handle, transport = _handle(_ANSWERS)
    await handle.hosts()
    await handle.bind_host(DESCRIPTOR)
    await handle.revoke_host(HOST_ID)
    assert transport.sent() == [
        ("meta/mob_hosts/list", {}),
        ("meta/mob_hosts/bind", {"descriptor": DESCRIPTOR}),
        ("meta/mob_hosts/revoke", {"host_id": HOST_ID}),
    ]


@pytest.mark.asyncio
async def test_the_handle_of_a_named_mob_names_it_on_each_request():
    handle, transport = _handle(_ANSWERS, mob_id="mob-b", features=("mob_addressing",))
    await handle.hosts()
    await handle.bind_host(DESCRIPTOR)
    await handle.revoke_host(HOST_ID)
    assert transport.sent() == [
        # The one capability read of a named handle: the host's own answer.
        ("meta/capabilities", {}),
        ("meta/mob_hosts/list", {"mob_id": "mob-b"}),
        ("meta/mob_hosts/bind", {"descriptor": DESCRIPTOR, "mob_id": "mob-b"}),
        ("meta/mob_hosts/revoke", {"host_id": HOST_ID, "mob_id": "mob-b"}),
    ]


@pytest.mark.asyncio
async def test_a_named_handle_sends_nothing_to_a_gateway_that_ignores_mob_id():
    """A gateway that does not advertise ``mob_addressing`` would bind the
    host to its own mob: the named handle refuses before it sends."""
    handle, transport = _handle(_ANSWERS, mob_id="mob-b")
    with pytest.raises(CapabilityUnavailableError):
        await handle.bind_host(DESCRIPTOR)
    assert [method for method, _ in transport.sent()] == ["meta/capabilities"]
    assert TOKEN not in json.dumps(transport.sent())


@pytest.mark.asyncio
async def test_the_listing_is_typed_host_by_host():
    handle, _ = _handle(_ANSWERS)
    bound, requested = await handle.hosts()

    assert isinstance(bound, MobHostStatus)
    assert bound.host_id == HOST_ID
    assert bound.bind_phase == MOB_HOST_BIND_PHASE_BOUND and bound.bound
    assert bound.endpoint == "tcp://127.0.0.1:4300"
    assert bound.authority_epoch == 3
    assert bound.control_reachability == "reachable"
    assert bound.last_seen_ms == 120
    assert bound.freshness_reason == "host_status"
    assert bound.materialized_member_count == 2
    assert isinstance(bound.capabilities, MobHostCapabilities)
    assert bound.capabilities.protocol_min == bound.capabilities.protocol_max == 4
    assert bound.capabilities.engine_version == "0.9.22"
    assert bound.capabilities.durable_sessions is True
    assert bound.capabilities.memory_store is False
    assert bound.capabilities.tracked_input_cancel is True
    assert bound.capabilities.resolvable_providers == ("anthropic", "openai")
    assert bound.capabilities.live_endpoint is None

    # A host that is not bound holds none of the facts a bind commits, and
    # nothing was observed of it: each is absent, not an empty value.
    assert requested.host_id == "ed25519:host-b"
    assert requested.bind_phase == MOB_HOST_BIND_PHASE_REQUESTED and not requested.bound
    assert requested.endpoint is None
    assert requested.authority_epoch is None
    assert requested.capabilities is None
    assert requested.control_reachability is None
    assert requested.last_seen_ms is None
    assert requested.freshness_reason is None
    assert requested.materialized_member_count == 0


@pytest.mark.asyncio
async def test_a_mob_without_hosts_lists_none():
    handle, _ = _handle({"meta/mob_hosts/list": {"result": {"hosts": []}}})
    assert await handle.hosts() == []


@pytest.mark.asyncio
async def test_a_bind_and_a_revoke_answer_typed():
    handle, _ = _handle(_ANSWERS)
    bound = await handle.bind_host(DESCRIPTOR)
    assert isinstance(bound, MobBindHostResult)
    assert bound.host_id == HOST_ID
    assert bound.authority_epoch == 3
    assert bound.capabilities == MobHostCapabilities.from_dict(CAPABILITIES)

    revoked = await handle.revoke_host(HOST_ID)
    assert isinstance(revoked, MobRevokeHostResult)
    assert revoked.host_id == HOST_ID
    assert revoked.released_members == ("worker-1", "worker-2")


def test_a_phase_or_a_provider_this_sdk_does_not_know_is_kept():
    host = MobHostStatus.from_dict(
        {**BOUND_HOST, "bind_phase": "rebinding", "control_reachability": "degraded"}
    )
    assert host.bind_phase == "rebinding" and not host.bound
    assert host.control_reachability == "degraded"
    capabilities = MobHostCapabilities.from_dict(
        {**CAPABILITIES, "resolvable_providers": ["a-later-provider"], "a_later_flag": True}
    )
    assert capabilities.resolvable_providers == ("a-later-provider",)


def test_a_host_that_states_no_tracked_cancel_has_none():
    stated = dict(CAPABILITIES)
    del stated["tracked_input_cancel"]
    del stated["resolvable_providers"]
    capabilities = MobHostCapabilities.from_dict({**stated, "live_endpoint": "ws://127.0.0.1:1"})
    assert capabilities.tracked_input_cancel is False
    assert capabilities.resolvable_providers == ()
    assert capabilities.live_endpoint == "ws://127.0.0.1:1"


def test_a_host_that_declared_member_work_orders_is_read_with_it():
    """A member host states ``member_work_orders`` only when its operator
    declared it. A host that states nothing has none, a stated one is read
    from a capability record and from a listed host, and a value that is no
    boolean is a contract mismatch."""
    assert MobHostCapabilities.from_dict(CAPABILITIES).member_work_orders is False

    declared = {**CAPABILITIES, "member_work_orders": True}
    assert MobHostCapabilities.from_dict(declared).member_work_orders is True
    host = MobHostStatus.from_dict({**BOUND_HOST, "capabilities": declared})
    assert host.bound and host.capabilities.member_work_orders is True

    with pytest.raises(ContractMismatchError):
        MobHostCapabilities.from_dict({**CAPABILITIES, "member_work_orders": "yes"})


def test_a_host_whose_engine_version_is_empty_is_still_read():
    """The wire states only that the version is a string. A host that
    reports an empty one is read with it, so that one such host does not
    turn the whole listing into a contract mismatch; a version that is no
    string is one."""
    capabilities = MobHostCapabilities.from_dict({**CAPABILITIES, "engine_version": ""})
    assert capabilities.engine_version == ""
    host = MobHostStatus.from_dict(
        {**BOUND_HOST, "capabilities": {**CAPABILITIES, "engine_version": ""}}
    )
    assert host.bound and host.capabilities.engine_version == ""
    with pytest.raises(ContractMismatchError):
        MobHostCapabilities.from_dict({**CAPABILITIES, "engine_version": 9})


@pytest.mark.asyncio
@pytest.mark.parametrize(
    "answer",
    [
        None,
        {},
        {"hosts": None},
        {"hosts": [{"host_id": HOST_ID}]},
        {"hosts": [{**REQUESTED_HOST, "host_id": ""}]},
        {"hosts": [{**REQUESTED_HOST, "materialized_member_count": "0"}]},
        {"hosts": [{**BOUND_HOST, "authority_epoch": True}]},
        {"hosts": [{**BOUND_HOST, "capabilities": {"protocol_min": 4}}]},
        {"hosts": [{**BOUND_HOST, "endpoint": 7}]},
    ],
)
async def test_a_listing_this_sdk_cannot_read_is_a_contract_mismatch(answer):
    """Never a mob without hosts, and never a host without its facts."""
    handle, _ = _handle({"meta/mob_hosts/list": {"result": answer}})
    with pytest.raises(ContractMismatchError):
        await handle.hosts()


@pytest.mark.asyncio
@pytest.mark.parametrize(
    "method, answer",
    [
        ("meta/mob_hosts/bind", {}),
        ("meta/mob_hosts/bind", {**BIND_ANSWER, "capabilities": None}),
        ("meta/mob_hosts/bind", {**BIND_ANSWER, "authority_epoch": -1}),
        ("meta/mob_hosts/revoke", {}),
        ("meta/mob_hosts/revoke", {"host_id": HOST_ID}),
        ("meta/mob_hosts/revoke", {"host_id": HOST_ID, "released_members": [7]}),
    ],
)
async def test_a_bind_or_revoke_answer_this_sdk_cannot_read_is_a_contract_mismatch(
    method, answer
):
    handle, _ = _handle({method: {"result": answer}})
    with pytest.raises(ContractMismatchError) as raised:
        if method.endswith("/bind"):
            await handle.bind_host(DESCRIPTOR)
        else:
            await handle.revoke_host(HOST_ID)
    assert TOKEN not in str(raised.value)


@pytest.mark.asyncio
async def test_a_candidate_launch_refusal_is_raised_typed():
    refusal = {
        "error": {
            "code": -32047,
            "message": "meta/mob_hosts/bind is refused: this gateway is a candidate launch",
            "data": {"kind": "candidate_launch"},
        }
    }
    handle, transport = _handle(
        {
            "meta/mob_hosts/bind": refusal,
            "meta/mob_hosts/revoke": refusal,
            "meta/mob_hosts/list": {"result": {"hosts": []}},
        }
    )
    for call in (handle.bind_host(DESCRIPTOR), handle.revoke_host(HOST_ID)):
        with pytest.raises(AnnouncementRefusedError) as raised:
            await call
        assert raised.value.code == -32047
        assert raised.value.kind == "candidate_launch"
        assert raised.value.data == {"kind": "candidate_launch"}
    # The listing is a read: a candidate serves it.
    assert await handle.hosts() == []
    assert [method for method, _ in transport.sent()] == [
        "meta/mob_hosts/bind",
        "meta/mob_hosts/revoke",
        "meta/mob_hosts/list",
    ]


@pytest.mark.asyncio
@pytest.mark.parametrize(
    "code, data",
    [
        # A caller without the mob's host scope.
        (-32025, {"required": "admin_host", "presented": ["list"]}),
        # A host whose address took no connection: nothing was sent to it.
        (-32026, {"host": HOST_ID}),
        # A request the mob could not send within its wait: nothing was sent,
        # and this shape names no host.
        (-32026, {"timeout_ms": 60000}),
        # A host that has since ended the binding the mob's entry names.
        (-32028, {}),
        # A host that refused the proof made from the token: no data.
        (-32602, None),
        # A mob this gateway does not serve.
        (
            -32602,
            {"kind": "foreign_mob_target", "requested_mob_id": "mob-z", "gateway_mob_id": "mob-a"},
        ),
    ],
)
async def test_a_refusal_of_the_mob_is_raised_with_the_code_and_data_it_came_with(code, data):
    error = {"code": code, "message": "refused"}
    if data is not None:
        error["data"] = data
    refusal = {"error": error}
    handle, _ = _handle({"meta/mob_hosts/bind": refusal, "meta/mob_hosts/revoke": refusal})
    for call in (handle.bind_host(DESCRIPTOR), handle.revoke_host(HOST_ID)):
        with pytest.raises(RpcError) as raised:
            await call
        assert raised.value.code == code
        assert raised.value.data == data
        # A refusal is no unknown outcome.
        assert not isinstance(raised.value, MobHostOutcomeUncertainError)


def _uncertain(command: str) -> dict:
    """What a gateway answers for a command that was sent to a member host
    and whose outcome is not known."""
    return {
        "code": -32602,
        "message": (
            f"{command} outcome for host '{HOST_ID}' is uncertain after request send: "
            "peer delivery acknowledgement was not observed"
        ),
        "data": {
            "kind": "mob_host_command_outcome_uncertain",
            "command": command,
            "host_id": HOST_ID,
            "cause": "peer delivery acknowledgement was not observed",
            "cause_data": None,
            "actor_stopped": True,
        },
    }


@pytest.mark.asyncio
async def test_an_outcome_that_is_not_known_is_raised_typed():
    """A bind or a revoke that was sent and not settled is no refusal: the
    SDK raises its own error for it, which says which command, for which
    host, and that the mob stopped."""
    handle, _ = _handle(
        {
            "meta/mob_hosts/bind": {"error": _uncertain("bind_host")},
            "meta/mob_hosts/revoke": {"error": _uncertain("revoke_host")},
        }
    )
    for call, command in (
        (handle.bind_host(DESCRIPTOR), "bind_host"),
        (handle.revoke_host(HOST_ID), "revoke_host"),
    ):
        with pytest.raises(MobHostOutcomeUncertainError) as raised:
            await call
        error = raised.value
        assert isinstance(error, RpcError) and error.code == -32602
        assert (error.command, error.host_id, error.actor_stopped) == (command, HOST_ID, True)
        assert error.data == _uncertain(command)["data"]
        assert TOKEN not in str(error) and TOKEN not in repr(error.__dict__)


@pytest.mark.asyncio
@pytest.mark.parametrize(
    "error",
    [
        # The kind under another code is not this error.
        {"code": -32603, "message": "x", "data": {"kind": "mob_host_command_outcome_uncertain"}},
        # Another kind under the code is not this error.
        {"code": -32602, "message": "x", "data": {"kind": "mob_durability_fail_stop"}},
        # The text alone says nothing to the SDK.
        {"code": -32602, "message": "BindHost outcome for host 'h' is uncertain after request send"},
    ],
)
async def test_only_the_code_with_the_kind_is_an_unknown_outcome(error):
    handle, _ = _handle({"meta/mob_hosts/bind": {"error": error}})
    with pytest.raises(RpcError) as raised:
        await handle.bind_host(DESCRIPTOR)
    assert not isinstance(raised.value, MobHostOutcomeUncertainError)


def test_an_unknown_outcome_reads_what_the_gateway_sent_and_no_more():
    """Members the gateway did not send are not made up, and a command this
    SDK does not know is kept as it came."""
    bare = MobHostOutcomeUncertainError("x", data={"kind": MOB_HOST_OUTCOME_UNCERTAIN_KIND})
    assert (bare.command, bare.host_id, bare.actor_stopped) == (None, None, False)
    newer = MobHostOutcomeUncertainError(
        "x",
        data={
            "kind": MOB_HOST_OUTCOME_UNCERTAIN_KIND,
            "command": "probe_host",
            "host_id": 7,
            "actor_stopped": "yes",
        },
    )
    assert (newer.command, newer.host_id, newer.actor_stopped) == ("probe_host", None, False)
    assert MOB_HOST_OUTCOME_UNCERTAIN_KIND == "mob_host_command_outcome_uncertain"


@pytest.mark.asyncio
async def test_a_bind_and_a_revoke_wait_longer_than_the_gateway_waits_for_the_host():
    """The gateway waits for the member host before it answers: up to a
    minute for a bind and up to two for a revoke. The transport is told to
    wait longer than either, on both handles alike, and the listing keeps
    the transport's own wait."""
    for mob_id, features in ((None, ()), ("mob-b", ("mob_addressing",))):
        handle, transport = _handle(_ANSWERS, mob_id=mob_id, features=features)
        await handle.hosts()
        await handle.bind_host(DESCRIPTOR)
        await handle.revoke_host(HOST_ID)
        waits = {
            method: timeout
            for (method, _), timeout in zip(transport.sent(), transport.timeouts)
            if method.startswith("meta/mob_hosts/")
        }
        assert waits == {
            "meta/mob_hosts/list": None,
            "meta/mob_hosts/bind": 90.0,
            "meta/mob_hosts/revoke": 150.0,
        }, mob_id
        assert waits["meta/mob_hosts/bind"] > 60.0
        assert waits["meta/mob_hosts/revoke"] > 120.0

    # A transport configured to wait longer than that keeps its own wait.
    handle, transport = _handle(_ANSWERS)
    transport.request_timeout = 300.0
    await handle.bind_host(DESCRIPTOR)
    await handle.revoke_host(HOST_ID)
    assert transport.timeouts == [300.0, 300.0]

    # One configured between the two keeps its own wait for the bind and
    # the longer one for the revoke.
    handle, transport = _handle(_ANSWERS)
    transport.request_timeout = 120.0
    await handle.bind_host(DESCRIPTOR)
    await handle.revoke_host(HOST_ID)
    assert transport.timeouts == [120.0, 150.0]


def _everything_held(*holders: Any) -> str:
    """Every attribute of each holder, as text."""
    return "\n".join(repr(vars(holder)) for holder in holders)


@pytest.mark.asyncio
async def test_the_bootstrap_token_is_sent_once_and_kept_nowhere(caplog):
    caplog.set_level(logging.DEBUG)
    handle, transport = _handle(_ANSWERS)
    runtime = handle._runtime
    given = json.loads(json.dumps(DESCRIPTOR))
    bound = await handle.bind_host(given)

    # Sent once: in the bind request and in no other.
    carrying = [method for method, params in transport.sent() if TOKEN in json.dumps(params)]
    assert carrying == ["meta/mob_hosts/bind"]
    # Kept nowhere: not on the handle, not on the runtime, not in the answer
    # as the SDK returns it, and the caller's own object is left as it was.
    transport.requests.clear()
    assert TOKEN not in _everything_held(handle, runtime, transport)
    assert TOKEN not in repr(bound)
    assert given == DESCRIPTOR
    assert all(TOKEN not in record.getMessage() for record in caplog.records)


@pytest.mark.asyncio
@pytest.mark.parametrize(
    "error",
    [
        {"code": -32602, "message": "Invalid params for meta/mob_hosts/bind: expected {descriptor}"},
        {"code": -32026, "message": "host did not answer", "data": {"timeout_ms": 60000}},
        {"code": -32047, "message": "refused", "data": {"kind": "candidate_launch"}},
    ],
)
async def test_a_refused_bind_carries_no_token_in_its_error_or_in_a_log_record(caplog, error):
    caplog.set_level(logging.DEBUG)
    handle, transport = _handle({"meta/mob_hosts/bind": {"error": error}})
    with pytest.raises(RpcError) as raised:
        await handle.bind_host(DESCRIPTOR)
    refused = raised.value
    assert TOKEN not in str(refused)
    assert TOKEN not in repr(refused)
    assert TOKEN not in repr(refused.data)
    assert TOKEN not in repr(refused.__dict__)
    transport.requests.clear()
    assert TOKEN not in _everything_held(handle, handle._runtime, transport)
    assert all(TOKEN not in record.getMessage() for record in caplog.records)


@pytest.mark.asyncio
@pytest.mark.parametrize(
    "descriptor",
    [json.dumps(DESCRIPTOR), json.dumps(DESCRIPTOR).encode(), [DESCRIPTOR], None],
)
async def test_a_descriptor_that_is_no_object_is_refused_without_a_word_of_it(descriptor):
    """The file's text is not the descriptor: it is refused before anything
    is sent, and the refusal quotes nothing of what it was given."""
    handle, transport = _handle(_ANSWERS)
    with pytest.raises(TypeError) as raised:
        await handle.bind_host(descriptor)
    assert TOKEN not in str(raised.value)
    assert transport.sent() == []


@pytest.mark.asyncio
@pytest.mark.parametrize("host_id", ["", None, 7, ["host-a"]])
async def test_a_revoke_takes_a_hosts_id(host_id):
    handle, transport = _handle(_ANSWERS)
    with pytest.raises(TypeError):
        await handle.revoke_host(host_id)
    assert transport.sent() == []


def test_the_types_are_exported():
    for name in (
        "MobHostStatus",
        "MobHostCapabilities",
        "MobBindHostResult",
        "MobRevokeHostResult",
        "MOB_HOST_BIND_PHASE_BOUND",
        "MOB_HOST_BIND_PHASE_REQUESTED",
        "MobHostOutcomeUncertainError",
        "MOB_HOST_OUTCOME_UNCERTAIN_KIND",
    ):
        assert hasattr(meerkat_meta, name) and name in meerkat_meta.__all__, name
    assert (MOB_HOST_BIND_PHASE_REQUESTED, MOB_HOST_BIND_PHASE_BOUND) == ("requested", "bound")
