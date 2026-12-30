"""``MobHandle.spawn_profile_member``: the member form of ``meta/spawn_member``.

The method sends ``profile`` and ``meerkat_id``, the first message when one
is given, and ``kickoff_notices`` only when the caller states it: a request
that states nothing is the request a gateway always took. A value outside
the option's two is refused before anything is sent.
"""

import pytest


def make_handle(answer=None):
    from unittest.mock import MagicMock

    from meerkat_meta.runtime import MobHandle

    runtime = MagicMock()
    calls = []

    async def mock_rpc(method, params=None, *, transport_timeout=None):
        calls.append((method, params))
        if answer is not None:
            return answer
        return {"accepted": True, "meerkat_id": params["meerkat_id"]}

    runtime._rpc = mock_rpc
    handle = MobHandle.__new__(MobHandle)
    handle._runtime = runtime
    return handle, calls


@pytest.mark.asyncio
async def test_a_spawn_that_states_nothing_sends_the_member_form_alone():
    handle, calls = make_handle()
    result = await handle.spawn_profile_member("worker", "worker-1")
    assert calls == [
        ("meta/spawn_member", {"profile": "worker", "meerkat_id": "worker-1"})
    ]
    from meerkat_meta import ProfileMemberSpawnResult

    assert result == ProfileMemberSpawnResult(accepted=True, meerkat_id="worker-1")


@pytest.mark.asyncio
@pytest.mark.parametrize("stated", ["wired_peers", "off"])
async def test_a_spawn_sends_the_kickoff_notices_it_states(stated):
    handle, calls = make_handle()
    await handle.spawn_profile_member(
        "worker", "worker-1", initial_message="start", kickoff_notices=stated
    )
    assert calls == [
        (
            "meta/spawn_member",
            {
                "profile": "worker",
                "meerkat_id": "worker-1",
                "initial_message": "start",
                "kickoff_notices": stated,
            },
        )
    ]


@pytest.mark.asyncio
@pytest.mark.parametrize("stated", ["OFF", "sometimes", "", True, 0])
async def test_a_kickoff_notices_value_outside_the_two_is_refused_before_anything_is_sent(
    stated,
):
    handle, calls = make_handle()
    with pytest.raises(ValueError, match="^kickoff_notices: "):
        await handle.spawn_profile_member(
            "worker", "worker-1", kickoff_notices=stated
        )
    assert calls == []


@pytest.mark.asyncio
async def test_the_result_names_the_member_the_gateway_seated():
    handle, _ = make_handle({"accepted": True, "meerkat_id": "seated-as"})
    result = await handle.spawn_profile_member("worker", "asked-for")
    assert result.meerkat_id == "seated-as"


def test_the_option_has_two_values():
    from meerkat_meta import KICKOFF_NOTICES

    assert KICKOFF_NOTICES == ("wired_peers", "off")


def test_a_members_status_carries_its_kickoff_state():
    from meerkat_meta.types import RichMemberSnapshot

    kickoff = {
        "phase": "started",
        "updated_at": {"secs_since_epoch": 1, "nanos_since_epoch": 0},
    }
    snapshot = RichMemberSnapshot.from_dict({"status": "active", "kickoff": kickoff})
    assert snapshot.kickoff == kickoff
    assert RichMemberSnapshot.from_dict({"status": "active"}).kickoff is None
    assert (
        RichMemberSnapshot.from_dict({"status": "active", "kickoff": "started"}).kickoff
        is None
    )


@pytest.mark.asyncio
async def test_member_status_answers_the_kickoff_of_a_member_whose_peers_are_told_nothing():
    handle, calls = make_handle(
        {
            "status": "active",
            "tokens_used": 0,
            "is_final": False,
            "kickoff": {"phase": "started"},
        }
    )
    status = await handle.member_status("worker-1")
    assert calls == [("meta/member_status", {"member_id": "worker-1"})]
    assert status.kickoff == {"phase": "started"}
