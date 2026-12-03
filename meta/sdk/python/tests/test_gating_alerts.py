"""An agent's alerts to a person, read and acknowledged through the SDK.

``MobHandle.gating_alerts`` reads the open alerts (``meta/gating/alerts``)
and ``MobHandle.gating_acknowledge`` acknowledges one through
``meta/gating/decide``. The transport is mocked: each row says what leaves
the SDK and how the gateway's answer is read.
"""

from __future__ import annotations

import inspect
from typing import Any
from unittest.mock import MagicMock

import pytest
from meerkat_meta import GatingAlert, GatingAlertResult, GatingOrigin
from meerkat_meta.errors import RpcError
from meerkat_meta.runtime import MobHandle, _rpc_error_from_payload

ALERT_ID = "decision:" + "a" * 64
ALERT_DIGEST = "sha256:" + "b" * 64
ALERT_WIRE = {
    "pending_id": ALERT_ID,
    "origin": {"identity": "control"},
    "text": "The nightly export stopped at row 1200.",
    "created_at_ms": 1720000000000,
    "deadline_at_ms": 1720003600000,
    "subject_digest": ALERT_DIGEST,
}
ACKNOWLEDGED_WIRE = {
    "pending_id": ALERT_ID,
    "kind": "alert",
    "outcome": "acknowledged",
    "decided_at_ms": 1720000000123,
}


def _handle(
    answers: dict[str, Any] | None = None,
    refusals: dict[str, Exception] | None = None,
) -> tuple[MobHandle, list[tuple[str, Any]]]:
    """A handle over a transport that records each request and answers it."""
    runtime = MagicMock()
    calls: list[tuple[str, Any]] = []

    async def rpc(method: str, params: Any = None, *, transport_timeout: Any = None) -> Any:
        calls.append((method, params))
        if refusals and method in refusals:
            raise refusals[method]
        if answers and method in answers:
            return answers[method]
        return {}

    runtime._rpc = rpc
    handle = MobHandle.__new__(MobHandle)
    handle._runtime = runtime
    return handle, calls


@pytest.mark.asyncio
async def test_gating_alerts_lists_the_open_alerts_and_ignores_a_member_it_does_not_know():
    handle, calls = _handle({
        "meta/gating/alerts": {
            "alerts": [
                {**ALERT_WIRE, "later_member": {"ignored": True}},
                {
                    "pending_id": "decision:" + "c" * 64,
                    "text": "Disk at 95 percent.",
                    "subject_digest": "sha256:" + "d" * 64,
                },
            ],
            "later_list": [],
        }
    })

    alerts = await handle.gating_alerts()

    assert calls == [("meta/gating/alerts", None)]
    assert alerts[0] == GatingAlert(
        pending_id=ALERT_ID,
        text="The nightly export stopped at row 1200.",
        subject_digest=ALERT_DIGEST,
        origin=GatingOrigin("control"),
        created_at_ms=1720000000000,
        deadline_at_ms=1720003600000,
    )
    # Optional members absent: no origin and no times.
    bare = alerts[1]
    assert bare.text == "Disk at 95 percent."
    assert bare.origin is None
    assert bare.created_at_ms is None
    assert bare.deadline_at_ms is None
    assert len(alerts) == 2


@pytest.mark.asyncio
@pytest.mark.parametrize("answer", [{"alerts": []}, {}])
async def test_gating_alerts_reads_an_answer_without_alerts_as_empty(answer: dict[str, Any]):
    handle, calls = _handle({"meta/gating/alerts": answer})

    assert await handle.gating_alerts() == []
    assert calls == [("meta/gating/alerts", None)]


@pytest.mark.asyncio
async def test_gating_alerts_does_not_read_the_question_sets():
    handle, calls = _handle({
        "meta/gating/alerts": {"alerts": [ALERT_WIRE]},
        "meta/gating/questions": {"question_sets": []},
    })

    assert [alert.pending_id for alert in await handle.gating_alerts()] == [ALERT_ID]
    assert await handle.gating_questions() == []
    assert [method for method, _ in calls] == ["meta/gating/alerts", "meta/gating/questions"]


@pytest.mark.asyncio
async def test_gating_acknowledge_approves_with_the_presented_digest_and_no_answers():
    handle, calls = _handle({"meta/gating/decide": ACKNOWLEDGED_WIRE})

    result = await handle.gating_acknowledge(
        ALERT_ID,
        approver_id="desk",
        presented_digest=ALERT_DIGEST,
    )

    assert calls == [
        (
            "meta/gating/decide",
            {
                "pending_id": ALERT_ID,
                "decision": "approve",
                "approver_id": "desk",
                "presented_digest": ALERT_DIGEST,
            },
        )
    ]
    assert result == GatingAlertResult(
        pending_id=ALERT_ID,
        kind="alert",
        outcome="acknowledged",
        decided_at_ms=1720000000123,
    )
    assert result.acknowledged is True


@pytest.mark.asyncio
async def test_gating_acknowledge_reads_an_answer_without_its_time():
    handle, _ = _handle({
        "meta/gating/decide": {
            "pending_id": ALERT_ID,
            "kind": "alert",
            "outcome": "acknowledged",
            "later_member": 1,
        }
    })

    result = await handle.gating_acknowledge(
        ALERT_ID, approver_id="desk", presented_digest=ALERT_DIGEST
    )

    assert result.acknowledged is True
    assert result.decided_at_ms is None


@pytest.mark.asyncio
@pytest.mark.parametrize(
    ("kind", "outcome"),
    [
        ("question_set", "answered"),
        ("question_set", "acknowledged"),
        ("alert", "timed_out"),
        ("alert", "withdrawn"),
        ("alert", "a_later_outcome"),
    ],
)
async def test_an_answer_of_another_kind_or_outcome_is_not_an_acknowledgement(
    kind: str, outcome: str
):
    handle, _ = _handle({
        "meta/gating/decide": {
            "pending_id": ALERT_ID,
            "kind": kind,
            "outcome": outcome,
            "decided_at_ms": 1720000000123,
        }
    })

    result = await handle.gating_acknowledge(
        ALERT_ID, approver_id="desk", presented_digest=ALERT_DIGEST
    )

    # The gateway's words are kept; they are not read as an acknowledgement.
    assert (result.kind, result.outcome) == (kind, outcome)
    assert result.acknowledged is False


@pytest.mark.asyncio
async def test_a_refused_acknowledgement_is_the_gateways_invalid_params_error():
    refused = _rpc_error_from_payload(
        {"code": -32602, "message": "gating decision failed"},
        request_id="r-1",
        method="meta/gating/decide",
    )
    handle, calls = _handle(refusals={"meta/gating/decide": refused})

    with pytest.raises(RpcError) as raised:
        await handle.gating_acknowledge(
            ALERT_ID, approver_id="desk", presented_digest=ALERT_DIGEST
        )

    assert type(raised.value) is RpcError
    assert raised.value.code == -32602
    assert "gating decision failed" in str(raised.value)
    assert len(calls) == 1


def test_the_handle_offers_no_call_that_rejects_an_alert():
    # One read and one act: the handle has no other call for an alert, and
    # the question set's dismiss answers a question set's result.
    assert {name for name in dir(MobHandle) if "alert" in name} == {"gating_alerts"}
    returns = {
        name: inspect.signature(getattr(MobHandle, name)).return_annotation
        for name in dir(MobHandle)
        if name.startswith("gating_")
    }
    assert [name for name, answer in returns.items() if "GatingAlertResult" in str(answer)] == [
        "gating_acknowledge"
    ]
