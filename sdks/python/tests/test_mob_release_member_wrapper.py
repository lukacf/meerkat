"""The member release wrapper (`mob/release_member`) and the member retire
wrappers (`mob/retire`) send the exact RPC literal with snake_case params, on
the client and on the mob handle. The release and the `*_with_result` retire
methods answer the typed result, whose `reporting_members` names the members
that reported their work to the member. The retire wrappers of the last
release (`retire_mob_member`, `Mob.retire`) return nothing and do not read
the answer, as they did there."""

from __future__ import annotations

import inspect
from typing import Any, get_type_hints

import pytest

from meerkat import (
    MeerkatClient,
    MeerkatError,
    MobKeepNotRecorded,
    MobReleaseMemberResult,
    MobReportingMember,
    MobRetireMemberResult,
)
from meerkat.mob import Mob


def fake_client(
    results: dict[str, dict[str, Any]],
) -> tuple[MeerkatClient, list[tuple[str, dict[str, Any]]]]:
    client = MeerkatClient()
    calls: list[tuple[str, dict[str, Any]]] = []

    async def fake_request(method: str, params: dict[str, Any]) -> dict[str, Any]:
        calls.append((method, params))
        return results[method]

    client._request = fake_request  # type: ignore[assignment]
    return client, calls


REPORTING = [{"mob_id": "mob-2", "agent_identity": "worker-2"}]
RELEASED = {
    "mob/release_member": {
        "mob_id": "mob-1",
        "agent_identity": "worker-1",
        "release": "released",
        "session_id": "session-1",
        "reporting_members": REPORTING,
        "mob_kept": True,
    }
}
RETIRED = {"mob/retire": {"retired": True, "reporting_members": REPORTING}}
EXPECTED_REPORTING = [MobReportingMember(mob_id="mob-2", agent_identity="worker-2")]


@pytest.mark.asyncio
async def test_client_release_mob_member_issues_the_release() -> None:
    client, calls = fake_client(RELEASED)

    result = await client.release_mob_member("mob-1", "worker-1")

    assert calls == [
        ("mob/release_member", {"mob_id": "mob-1", "agent_identity": "worker-1"})
    ]
    assert result == MobReleaseMemberResult(
        mob_id="mob-1",
        agent_identity="worker-1",
        release="released",
        session_id="session-1",
        reporting_members=EXPECTED_REPORTING,
        mob_kept=True,
        keep_not_recorded=None,
    )


@pytest.mark.asyncio
async def test_the_expected_session_is_sent_only_when_given() -> None:
    client, calls = fake_client(
        {
            "mob/release_member": {
                "mob_id": "mob-1",
                "agent_identity": "worker-1",
                "release": "stale",
            }
        }
    )
    mob = Mob(client, "mob-1")

    by_client = await client.release_mob_member(
        "mob-1", "worker-1", expected_session_id="session-0"
    )
    by_mob = await mob.release_member("worker-1", expected_session_id="session-0")

    conditioned = {
        "mob_id": "mob-1",
        "agent_identity": "worker-1",
        "expected_session_id": "session-0",
    }
    assert calls == [("mob/release_member", conditioned)] * 2
    # A stale expectation released nobody: no session, nothing kept, and no
    # word about a keep.
    for result in (by_client, by_mob):
        assert result.release == "stale"
        assert result.session_id is None
        assert result.mob_kept is False
        assert result.keep_not_recorded is None
        assert result.reporting_members == []


@pytest.mark.asyncio
async def test_the_keep_member_is_read_as_sent() -> None:
    """Three answers a reader may meet: no keep member, a keep member with a
    reason this SDK knows, and one with a reason it does not know. A reason
    is passed on as sent and is never read as kept."""
    base = {"mob_id": "mob-1", "agent_identity": "worker-1", "release": "released"}
    absent, _ = fake_client({"mob/release_member": dict(base)})
    known, _ = fake_client(
        {"mob/release_member": {**base, "keep_not_recorded": {"reason": "record_failed"}}}
    )
    unknown, _ = fake_client(
        {
            "mob/release_member": {
                **base,
                "release": "a_word_from_a_later_host",
                "keep_not_recorded": {"reason": "a_reason_from_a_later_host"},
            }
        }
    )

    without = await absent.release_mob_member("mob-1", "worker-1")
    with_known = await known.release_mob_member("mob-1", "worker-1")
    with_unknown = await unknown.release_mob_member("mob-1", "worker-1")

    assert without.keep_not_recorded is None
    assert without.mob_kept is False
    assert with_known.keep_not_recorded == MobKeepNotRecorded(reason="record_failed")
    assert with_known.mob_kept is False
    assert with_unknown.release == "a_word_from_a_later_host"
    assert with_unknown.keep_not_recorded == MobKeepNotRecorded(
        reason="a_reason_from_a_later_host"
    )
    assert with_unknown.mob_kept is False


@pytest.mark.asyncio
async def test_a_malformed_release_answer_is_refused() -> None:
    base = {"mob_id": "mob-1", "agent_identity": "worker-1", "release": "released"}
    for broken in (
        {"mob_id": "mob-1", "agent_identity": "worker-1"},
        {**base, "session_id": 7},
        {**base, "keep_not_recorded": "record_failed"},
        {**base, "keep_not_recorded": {}},
    ):
        client, _ = fake_client({"mob/release_member": broken})
        with pytest.raises(MeerkatError) as refused:
            await client.release_mob_member("mob-1", "worker-1")
        assert refused.value.code == "INVALID_RESPONSE"


@pytest.mark.asyncio
async def test_mob_release_member_issues_the_release_for_its_mob() -> None:
    client, calls = fake_client(RELEASED)
    mob = Mob(client, "mob-1")

    result = await mob.release_member("worker-1")

    assert calls == [
        ("mob/release_member", {"mob_id": "mob-1", "agent_identity": "worker-1"})
    ]
    assert result.reporting_members == EXPECTED_REPORTING


@pytest.mark.asyncio
async def test_client_retire_with_result_answers_the_reporting_members() -> None:
    client, calls = fake_client(RETIRED)

    result = await client.retire_mob_member_with_result("mob-1", "worker-1")

    assert calls == [("mob/retire", {"mob_id": "mob-1", "agent_identity": "worker-1"})]
    assert result == MobRetireMemberResult(
        retired=True, reporting_members=EXPECTED_REPORTING
    )


@pytest.mark.asyncio
async def test_mob_retire_with_result_answers_the_reporting_members() -> None:
    client, calls = fake_client(RETIRED)
    mob = Mob(client, "mob-1")

    result = await mob.retire_with_result("worker-1")

    assert calls == [("mob/retire", {"mob_id": "mob-1", "agent_identity": "worker-1"})]
    assert result.retired is True
    assert result.reporting_members == EXPECTED_REPORTING


@pytest.mark.asyncio
async def test_the_released_retire_wrappers_return_nothing_and_read_nothing() -> None:
    """`retire_mob_member` and `Mob.retire` are what the last release had:
    they send the call, return None and do not read the answer, so an answer
    the `*_with_result` methods refuse (`{}`) does not raise here."""
    for answer in ({}, RETIRED["mob/retire"]):
        client, calls = fake_client({"mob/retire": answer})
        mob = Mob(client, "mob-1")

        by_client = await client.retire_mob_member("mob-1", "worker-1")
        by_mob = await mob.retire("worker-1")

        assert by_client is None
        assert by_mob is None
        assert calls == [
            ("mob/retire", {"mob_id": "mob-1", "agent_identity": "worker-1"})
        ] * 2

    # The declared return type is the released one, read from the functions
    # themselves, and the parameters are the released ones.
    none_type = type(None)
    assert get_type_hints(MeerkatClient.retire_mob_member)["return"] is none_type
    assert get_type_hints(Mob.retire)["return"] is none_type
    assert list(inspect.signature(MeerkatClient.retire_mob_member).parameters) == [
        "self",
        "mob_id",
        "agent_identity",
    ]
    assert list(inspect.signature(Mob.retire).parameters) == ["self", "agent_identity"]
    assert (
        get_type_hints(MeerkatClient.retire_mob_member_with_result)["return"]
        is MobRetireMemberResult
    )
    assert get_type_hints(Mob.retire_with_result)["return"] is MobRetireMemberResult


@pytest.mark.asyncio
async def test_retire_with_result_refuses_an_answer_without_retired() -> None:
    for broken in ({}, {"retired": "yes"}, {"reporting_members": []}):
        client, _ = fake_client({"mob/retire": broken})
        with pytest.raises(MeerkatError) as refused:
            await client.retire_mob_member_with_result("mob-1", "worker-1")
        assert refused.value.code == "INVALID_RESPONSE"


@pytest.mark.asyncio
async def test_an_answer_without_the_list_decodes_as_no_reporting_members() -> None:
    client, _ = fake_client(
        {
            "mob/release_member": {
                "mob_id": "mob-1",
                "agent_identity": "worker-1",
                "release": "nothing_to_release",
            },
            "mob/retire": {"retired": True},
        }
    )

    released = await client.release_mob_member("mob-1", "worker-1")
    retired = await client.retire_mob_member_with_result("mob-1", "worker-1")

    assert released.reporting_members == []
    assert released.mob_kept is False
    assert retired.reporting_members == []


@pytest.mark.asyncio
async def test_a_malformed_reporting_member_row_is_refused() -> None:
    client, _ = fake_client(
        {"mob/retire": {"retired": True, "reporting_members": [{"mob_id": "mob-2"}]}}
    )

    with pytest.raises(MeerkatError) as refused:
        await client.retire_mob_member_with_result("mob-1", "worker-1")

    assert refused.value.code == "INVALID_RESPONSE"

    # The released wrapper does not read the answer, so it does not judge it.
    assert await client.retire_mob_member("mob-1", "worker-1") is None


@pytest.mark.asyncio
async def test_retire_with_result_reads_the_list_from_the_answer_itself() -> None:
    """The typed contract of `mob/retire` names the released result, which
    has no list: the `*_with_result` methods read `reporting_members` from
    the answer and judge it themselves. An older server's answer, without
    the member, is an empty list; a member that is not a list of rows with a
    string `mob_id` and `agent_identity` is refused."""
    older, _ = fake_client({"mob/retire": {"retired": True}})
    by_client = await older.retire_mob_member_with_result("mob-1", "worker-1")
    by_mob = await Mob(older, "mob-1").retire_with_result("worker-1")
    for result in (by_client, by_mob):
        assert result == MobRetireMemberResult(retired=True, reporting_members=[])

    for malformed in (
        "worker-2",
        {"mob_id": "mob-2", "agent_identity": "worker-2"},
        ["worker-2"],
        [{"mob_id": "mob-2"}],
        [{"mob_id": "mob-2", "agent_identity": 2}],
        [{"mob_id": None, "agent_identity": "worker-2"}],
    ):
        client, _ = fake_client(
            {"mob/retire": {"retired": True, "reporting_members": malformed}}
        )
        for retire in (
            client.retire_mob_member_with_result("mob-1", "worker-1"),
            Mob(client, "mob-1").retire_with_result("worker-1"),
        ):
            with pytest.raises(MeerkatError) as refused:
                await retire
            assert refused.value.code == "INVALID_RESPONSE", malformed
