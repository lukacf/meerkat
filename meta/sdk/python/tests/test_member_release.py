"""``MobHandle.release_member`` against the member release contract.

The contract file (``crates/meerkat-meta/tests/fixtures/
release_member_contract_v1.json``) is the one the gateway rows and the
TypeScript SDK read too: the method name, the request shape, the typed
result, and a refusal that keeps the host's typed data.
"""

import json
from pathlib import Path
from unittest.mock import MagicMock

import pytest

from meerkat_meta import RpcError
from meerkat_meta.types import MemberReleaseResult

from .test_rpc_method_names import make_mock_mob_handle


def _contract():
    path = (
        Path(__file__).parents[3]
        / "crates/meerkat-meta/tests/fixtures/release_member_contract_v1.json"
    )
    return json.loads(path.read_text(encoding="utf-8"))


CONTRACT = _contract()


def _contract_reporting_members():
    return tuple(
        (member["mob_id"], member["agent_identity"])
        for member in CONTRACT["result"]["reporting_members"]
    )


@pytest.mark.asyncio
async def test_release_member_sends_the_contract_request_and_parses_its_result():
    handle, calls = make_mock_mob_handle({CONTRACT["method"]: CONTRACT["result"]})

    released = await handle.release_member(CONTRACT["request"]["member_id"])

    assert calls == [(CONTRACT["method"], CONTRACT["request"])]
    assert isinstance(released, MemberReleaseResult)
    assert released.mob_id == CONTRACT["result"]["mob_id"]
    assert released.agent_identity == CONTRACT["result"]["agent_identity"]
    assert released.reporting_members == _contract_reporting_members()
    assert len(released.reporting_members) == 1
    assert released.mob_kept is CONTRACT["result"]["mob_kept"]
    assert released.mob_kept is True


@pytest.mark.asyncio
async def test_release_member_names_the_mob_of_a_member_of_a_member_made_mob():
    handle, calls = make_mock_mob_handle({CONTRACT["method"]: CONTRACT["result"]})
    named = CONTRACT["request_in_a_member_made_mob"]

    await handle.release_member(named["member_id"], member_mob_id=named["member_mob_id"])

    assert calls == [(CONTRACT["method"], named)]


@pytest.mark.asyncio
async def test_send_names_the_mob_of_a_member_of_a_member_made_mob():
    send = CONTRACT["send_in_a_member_made_mob"]
    handle, calls = make_mock_mob_handle(
        {send["method"]: {"accepted": True, **send["member"], "session_id": "s-1"}}
    )

    sent = await handle.send(
        send["member"]["member_id"],
        "the work again",
        member_mob_id=send["member"]["member_mob_id"],
    )

    assert [method for method, _ in calls] == [send["method"]]
    params = calls[0][1]
    assert {key: params[key] for key in send["member"]} == send["member"]
    assert sent.accepted and sent.member_id == send["member"]["member_id"]


@pytest.mark.asyncio
async def test_send_refuses_attachments_with_a_member_mob_before_any_request():
    send = CONTRACT["send_in_a_member_made_mob"]
    handle, calls = make_mock_mob_handle({send["method"]: {"accepted": True}})

    with pytest.raises(ValueError, match="attachments and member_mob_id"):
        await handle.send(
            send["member"]["member_id"],
            "work",
            attachments=[b"not sent"],
            member_mob_id=send["member"]["member_mob_id"],
        )

    assert calls == []


@pytest.mark.asyncio
async def test_send_without_a_member_mob_names_none():
    send = CONTRACT["send_in_a_member_made_mob"]
    handle, calls = make_mock_mob_handle({send["method"]: {"accepted": True}})

    await handle.send(send["member"]["member_id"], "work")

    assert "member_mob_id" not in calls[0][1]


def test_release_member_result_without_mob_kept_reads_it_as_false():
    answer = {key: value for key, value in CONTRACT["result"].items() if key != "mob_kept"}

    assert MemberReleaseResult.from_dict(answer).mob_kept is False
    assert MemberReleaseResult.from_dict({**answer, "mob_kept": "yes"}).mob_kept is False


def test_release_member_result_reads_exactly_the_contract_keys():
    required = set(CONTRACT["result_keys"])
    optional = set(CONTRACT["result_optional_keys"])
    for example in ("result", "result_with_a_keep_not_recorded", "result_of_a_stale_request"):
        keys = set(CONTRACT[example])
        assert required <= keys <= required | optional, example
    for member in CONTRACT["result"]["reporting_members"]:
        assert sorted(member) == sorted(CONTRACT["reporting_member_keys"])
    released = MemberReleaseResult.from_dict(CONTRACT["result"])
    assert (released.mob_id, released.agent_identity) == (
        CONTRACT["result"]["mob_id"],
        CONTRACT["result"]["agent_identity"],
    )
    assert released.reporting_members == _contract_reporting_members()


def test_release_member_result_reads_what_the_call_did_and_the_members_session():
    released = MemberReleaseResult.from_dict(CONTRACT["result"])
    assert released.release == CONTRACT["result"]["release"] == "released"
    assert released.session_id == CONTRACT["result"]["session_id"]
    assert released.keep_not_recorded is None

    stale = MemberReleaseResult.from_dict(CONTRACT["result_of_a_stale_request"])
    assert (stale.release, stale.session_id, stale.mob_kept) == ("stale", None, False)
    assert stale.reporting_members == ()


def test_release_member_result_reads_a_keep_that_was_not_recorded_and_why():
    answer = CONTRACT["result_with_a_keep_not_recorded"]
    released = MemberReleaseResult.from_dict(answer)
    assert released.release == "released"
    assert released.mob_kept is False
    assert released.keep_not_recorded == answer["keep_not_recorded"]["reason"]
    assert released.keep_not_recorded in CONTRACT["keep_not_recorded_reasons"]


@pytest.mark.parametrize("word", [*CONTRACT["release_words"], "a_word_of_a_later_host"])
def test_release_member_result_keeps_the_hosts_release_word_as_sent(word):
    released = MemberReleaseResult.from_dict({**CONTRACT["result"], "release": word})
    assert released.release == word


@pytest.mark.parametrize(
    "reason", [*CONTRACT["keep_not_recorded_reasons"], "a_reason_of_a_later_host"]
)
def test_release_member_result_keeps_the_hosts_reason_as_sent(reason):
    answer = {**CONTRACT["result_with_a_keep_not_recorded"], "keep_not_recorded": {"reason": reason}}
    assert MemberReleaseResult.from_dict(answer).keep_not_recorded == reason


def test_release_member_result_of_an_answer_without_the_new_fields():
    older = {
        key: value
        for key, value in CONTRACT["result"].items()
        if key not in ("release", "session_id")
    }
    released = MemberReleaseResult.from_dict(older)
    assert (released.release, released.session_id, released.keep_not_recorded) == ("", None, None)
    odd = MemberReleaseResult.from_dict(
        {**older, "release": 7, "session_id": 7, "keep_not_recorded": "record_failed"}
    )
    assert (odd.release, odd.session_id, odd.keep_not_recorded) == ("", None, None)


@pytest.mark.asyncio
async def test_release_member_sends_the_session_it_expects():
    handle, calls = make_mock_mob_handle(
        {CONTRACT["method"]: CONTRACT["result_of_a_stale_request"]}
    )
    asked = CONTRACT["request_with_an_expected_session"]

    released = await handle.release_member(
        asked["member_id"], expected_session_id=asked["expected_session_id"]
    )

    assert calls == [(CONTRACT["method"], asked)]
    assert released.release == "stale"


def test_release_member_result_without_the_listing_names_nobody():
    released = MemberReleaseResult.from_dict({"mob_id": "mob-1", "agent_identity": "worker-1"})
    assert released.reporting_members == ()


@pytest.mark.asyncio
@pytest.mark.parametrize("name", sorted(CONTRACT["refusals"]))
async def test_release_member_refusal_keeps_its_typed_data(name):
    from meerkat_meta.runtime import MobHandle

    refusal = CONTRACT["refusals"][name]
    runtime = MagicMock()

    async def refusing_rpc(method, params=None, *, transport_timeout=None):
        raise RpcError(refusal["code"], "refused", method=method, data=refusal["data"])

    runtime._rpc = refusing_rpc
    handle = MobHandle.__new__(MobHandle)
    handle._runtime = runtime

    with pytest.raises(RpcError) as raised:
        await handle.release_member(CONTRACT["request"]["member_id"])

    assert raised.value.code == refusal["code"]
    assert raised.value.method == CONTRACT["method"]
    assert raised.value.data == refusal["data"]


def test_work_in_flight_refusal_is_retryable_and_retains_authority():
    data = CONTRACT["refusals"]["work_in_flight"]["data"]
    assert data["kind"] == "mob_lifecycle_operation_pending"
    assert data["retryable"] is True
    assert data["authority_retained"] is True
