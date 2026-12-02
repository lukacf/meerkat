"""``MobHandle.wire_cross_mob`` and the wake contact: what each ``wire_local``
is sent.

A gateway's ``meta/cross_mob/peer_info`` answer for a member with a socket
endpoint carries the mob's wake contact as four text values. The helper
passes each side the other side's contact, whole or not at all, and an
unwire takes none. Offline: each handle's runtime is a recorder.
"""

from __future__ import annotations

from typing import Any

import pytest

from meerkat_meta.runtime import MobHandle

_CONTACT_KEYS = (
    "wake_contact_name",
    "wake_contact_peer_id",
    "wake_contact_address",
    "wake_contact_pubkey_b64",
)


class _Recorder:
    """A runtime that answers ``peer_info`` with ``info`` and records calls."""

    def __init__(self, info: dict[str, str], refuse: tuple[str, ...] = ()) -> None:
        self.info = info
        self.refuse = refuse
        self.calls: list[tuple[str, dict[str, Any]]] = []

    async def _rpc(self, method: str, params: dict[str, Any] | None = None) -> Any:
        self.calls.append((method, dict(params or {})))
        if method in self.refuse:
            raise RuntimeError(f"{method} refused")
        if method == "meta/cross_mob/peer_info":
            return dict(self.info)
        if method == "meta/get_member":
            return {
                "agent_identity": self.info["member_id"],
                "role": "worker",
                "state": "active",
                "wired_to": [],
            }
        return {}

    def sent(self, method: str) -> list[dict[str, Any]]:
        return [params for name, params in self.calls if name == method]


def _peer(mob: str, member: str, port: int) -> dict[str, str]:
    name = f"{mob}/worker/{member}"
    return {
        "member_id": member,
        "mob_id": mob,
        "comms_name": name,
        "peer_id": f"{member}-peer-id",
        "address": f"inproc://{name}",
        "pubkey_b64": f"{member}-key",
        "dialable_address": f"tcp://127.0.0.1:{port}",
    }


def _contact(mob: str, port: int) -> dict[str, str]:
    return {
        "wake_contact_name": f"{mob}/supervisor",
        "wake_contact_peer_id": f"{mob}-supervisor-id",
        "wake_contact_address": f"tcp://127.0.0.1:{port}",
        "wake_contact_pubkey_b64": f"{mob}-supervisor-key",
    }


def _socket_wire(local: str, remote: dict[str, str]) -> dict[str, str]:
    return {
        "local_member_id": local,
        "remote_comms_name": remote["comms_name"],
        "remote_peer_id": remote["peer_id"],
        "remote_address": remote["dialable_address"],
        "remote_pubkey_b64": remote["pubkey_b64"],
    }


def _with_contact(wire: dict[str, str], contact: dict[str, str]) -> dict[str, str]:
    return {**wire, **{f"remote_{name}": contact[name] for name in _CONTACT_KEYS}}


@pytest.mark.asyncio
async def test_each_side_is_passed_the_contact_the_other_sides_answer_gives() -> None:
    alice_contact, bob_contact = _contact("mob-a", 4201), _contact("mob-b", 4202)
    alice = {**_peer("mob-a", "alice", 4101), **alice_contact}
    bob = {**_peer("mob-b", "bob", 4102), **bob_contact}
    local, remote = _Recorder(alice), _Recorder(bob)

    await MobHandle(local).wire_cross_mob("alice", "bob", MobHandle(remote))  # type: ignore[arg-type]

    assert local.sent("meta/cross_mob/wire_local") == [
        _with_contact(_socket_wire("alice", bob), bob_contact)
    ]
    assert remote.sent("meta/cross_mob/wire_local") == [
        _with_contact(_socket_wire("bob", alice), alice_contact)
    ]


@pytest.mark.asyncio
async def test_an_answer_without_a_contact_or_with_part_of_one_passes_none_on() -> None:
    part = _contact("mob-a", 4201)
    del part["wake_contact_pubkey_b64"]
    alice = {**_peer("mob-a", "alice", 4101), **part}
    bob = _peer("mob-b", "bob", 4102)
    local, remote = _Recorder(alice), _Recorder(bob)

    await MobHandle(local).wire_cross_mob("alice", "bob", MobHandle(remote))  # type: ignore[arg-type]

    # What a caller of the release before the contact sends, on both sides.
    assert local.sent("meta/cross_mob/wire_local") == [_socket_wire("alice", bob)]
    assert remote.sent("meta/cross_mob/wire_local") == [_socket_wire("bob", alice)]


@pytest.mark.asyncio
async def test_a_refused_second_wire_undoes_the_first_side_without_the_contact() -> None:
    bob_contact = _contact("mob-b", 4202)
    alice = _peer("mob-a", "alice", 4101)
    bob = {**_peer("mob-b", "bob", 4102), **bob_contact}
    local = _Recorder(alice)
    remote = _Recorder(bob, refuse=("meta/cross_mob/wire_local",))

    with pytest.raises(RuntimeError, match="wire_local refused"):
        await MobHandle(local).wire_cross_mob("alice", "bob", MobHandle(remote))  # type: ignore[arg-type]

    assert local.sent("meta/cross_mob/wire_local") == [
        _with_contact(_socket_wire("alice", bob), bob_contact)
    ]
    # An unwire takes the endpoint and no contact.
    assert local.sent("meta/cross_mob/unwire_local") == [_socket_wire("alice", bob)]


@pytest.mark.asyncio
async def test_wire_local_sends_the_four_values_of_a_contact_it_is_given() -> None:
    contact = _contact("mob-b", 4202)
    bob = _peer("mob-b", "bob", 4102)
    local = _Recorder(_peer("mob-a", "alice", 4101))

    await MobHandle(local).wire_local(  # type: ignore[arg-type]
        "alice",
        bob["comms_name"],
        bob["peer_id"],
        bob["dialable_address"],
        remote_pubkey_b64=bob["pubkey_b64"],
        remote_wake_contact=contact,
    )

    assert local.sent("meta/cross_mob/wire_local") == [
        _with_contact(_socket_wire("alice", bob), contact)
    ]
