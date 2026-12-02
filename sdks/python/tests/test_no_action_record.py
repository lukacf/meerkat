"""The no-action record read (`session/no_action_record`): the wrappers send
the exact RPC literal, give the run id only when the caller names a run, and
answer the record with its run's id beside the reason, or `None`."""

from __future__ import annotations

from types import SimpleNamespace
from typing import Any

import pytest

import meerkat
from meerkat import MeerkatClient
from meerkat.errors import MeerkatError, meerkat_error_from_jsonrpc_code
from meerkat.generated import types as generated_types
from meerkat.session import DeferredSession, Session

METHOD = "session/no_action_record"
RUN_ID = "01936f8b-0000-7000-8000-000000000042"
OTHER_RUN_ID = "01936f8b-0000-7000-8000-000000000043"


def fake_client(
    result: dict[str, Any],
) -> tuple[MeerkatClient, list[tuple[str, dict[str, Any]]]]:
    client = MeerkatClient()
    calls: list[tuple[str, dict[str, Any]]] = []

    async def fake_request(method: str, params: dict[str, Any]) -> dict[str, Any]:
        calls.append((method, params))
        assert method == METHOD
        return result

    client._request = fake_request  # type: ignore[assignment]
    return client, calls


def session_over(client: MeerkatClient) -> Session:
    return Session(client, SimpleNamespace(session_id="s-1", session_ref=None))  # type: ignore[arg-type]


@pytest.mark.asyncio
async def test_the_record_is_answered_with_its_run_id_beside_the_reason() -> None:
    client, calls = fake_client(
        {"record": {"run_id": RUN_ID, "reason": "nothing_to_do"}}
    )

    record = await session_over(client).no_action_record()

    # No run was named: the request carries the session and nothing else.
    assert calls == [(METHOD, {"session_id": "s-1"})]
    assert record == meerkat.WireNoActionRecord(run_id=RUN_ID, reason="nothing_to_do")
    assert record is not None
    assert record.run_id == RUN_ID
    assert record.reason == "nothing_to_do"


@pytest.mark.asyncio
async def test_a_named_run_is_sent_and_its_record_answered() -> None:
    client, calls = fake_client(
        {"record": {"run_id": RUN_ID, "reason": "already_done"}}
    )

    record = await session_over(client).no_action_record(run_id=RUN_ID)

    assert calls == [(METHOD, {"session_id": "s-1", "run_id": RUN_ID})]
    assert record == meerkat.WireNoActionRecord(run_id=RUN_ID, reason="already_done")


@pytest.mark.asyncio
@pytest.mark.parametrize("result", [{"record": None}, {}])
async def test_no_record_answers_none(result: dict[str, Any]) -> None:
    client, calls = fake_client(result)

    assert await session_over(client).no_action_record(run_id=OTHER_RUN_ID) is None
    assert calls == [(METHOD, {"session_id": "s-1", "run_id": OTHER_RUN_ID})]


@pytest.mark.asyncio
async def test_a_reason_this_sdk_does_not_know_is_kept_as_received() -> None:
    client, _calls = fake_client(
        {"record": {"run_id": RUN_ID, "reason": "deferred_to_a_colleague"}}
    )

    record = await session_over(client).no_action_record()

    assert record is not None
    assert record.reason == "deferred_to_a_colleague"
    assert record.run_id == RUN_ID
    assert meerkat.is_known_no_action_reason(record.reason) is False


def test_the_known_reasons_are_the_five_words_in_wire_order() -> None:
    assert meerkat.NO_ACTION_REASONS == (
        "nothing_to_do",
        "already_done",
        "not_addressed_to_me",
        "waiting_on_another",
        "superseded",
    )
    for word in meerkat.NO_ACTION_REASONS:
        assert meerkat.is_known_no_action_reason(word) is True
    assert meerkat.is_known_no_action_reason("Nothing_To_Do") is False
    assert meerkat.is_known_no_action_reason("") is False


@pytest.mark.asyncio
async def test_members_this_sdk_does_not_know_are_accepted() -> None:
    client, _calls = fake_client(
        {
            "record": {
                "run_id": RUN_ID,
                "reason": "superseded",
                "declared_at": "2026-01-01T00:00:00Z",
            },
            "served_by": "a later server",
        }
    )

    record = await session_over(client).no_action_record()

    assert record == meerkat.WireNoActionRecord(run_id=RUN_ID, reason="superseded")


@pytest.mark.asyncio
@pytest.mark.parametrize(
    "result",
    [
        {"record": "nothing_to_do"},
        {"record": ["nothing_to_do"]},
        {"record": 7},
        {"record": False},
        {"record": {}},
        {"record": {"reason": "nothing_to_do"}},
        {"record": {"run_id": None, "reason": "nothing_to_do"}},
        {"record": {"run_id": 7, "reason": "nothing_to_do"}},
        {"record": {"run_id": "", "reason": "nothing_to_do"}},
        {"record": {"run_id": RUN_ID}},
        {"record": {"run_id": RUN_ID, "reason": None}},
        {"record": {"run_id": RUN_ID, "reason": 7}},
        {"record": {"run_id": RUN_ID, "reason": {"word": "nothing_to_do"}}},
    ],
)
async def test_an_unreadable_record_is_refused_never_taken_for_no_record(
    result: dict[str, Any],
) -> None:
    client, _calls = fake_client(result)

    with pytest.raises(MeerkatError) as raised:
        await session_over(client).no_action_record()

    assert raised.value.code == "INVALID_RESPONSE"
    assert raised.value.message.startswith("Invalid session/no_action_record response")


@pytest.mark.asyncio
async def test_the_client_reads_by_session_id() -> None:
    client, calls = fake_client(
        {"record": {"run_id": RUN_ID, "reason": "waiting_on_another"}}
    )

    unnamed = await client.no_action_record("s-9")
    named = await client.no_action_record("s-9", run_id=RUN_ID)

    assert calls == [
        (METHOD, {"session_id": "s-9"}),
        (METHOD, {"session_id": "s-9", "run_id": RUN_ID}),
    ]
    expected = meerkat.WireNoActionRecord(run_id=RUN_ID, reason="waiting_on_another")
    assert unnamed == expected
    assert named == expected


@pytest.mark.asyncio
async def test_the_deferred_session_reads_the_same_way() -> None:
    client, calls = fake_client({"record": None})
    deferred = DeferredSession(client, "s-2")

    assert await deferred.no_action_record() is None
    assert await deferred.no_action_record(run_id=RUN_ID) is None
    assert calls == [
        (METHOD, {"session_id": "s-2"}),
        (METHOD, {"session_id": "s-2", "run_id": RUN_ID}),
    ]


def test_the_record_type_is_the_generated_one() -> None:
    assert meerkat.WireNoActionRecord is generated_types.WireNoActionRecord
    assert [field for field in meerkat.WireNoActionRecord.__dataclass_fields__] == [
        "reason",
        "run_id",
    ]


@pytest.mark.asyncio
async def test_a_server_without_the_method_surfaces_method_not_found() -> None:
    # A server that does not serve the method answers method not found
    # (-32601). The wrapper sends the one call and the transport's error
    # reaches the caller unchanged: it is never read as "no record".
    client = MeerkatClient()
    calls: list[tuple[str, dict[str, Any]]] = []

    async def refusing_request(method: str, params: dict[str, Any]) -> dict[str, Any]:
        calls.append((method, params))
        raise meerkat_error_from_jsonrpc_code(
            -32601, None, "Method not found: session/no_action_record"
        )

    client._request = refusing_request  # type: ignore[assignment]

    with pytest.raises(MeerkatError) as raised:
        await session_over(client).no_action_record()

    assert raised.value.code == "-32601"
    assert raised.value.message == "Method not found: session/no_action_record"
    assert [method for method, _ in calls] == [METHOD]
