"""Product guidance on the Python SDK.

`session/guidance_status` reads where a session stands with each guidance the
product gives it. The read sends the exact RPC literal with snake_case params
and keeps the wire shape. Its vocabularies may grow: a status, a road or a
reason this SDK does not know reads as ``{"unknown": <the value>}`` and never
fails the read, and is never read as a value the SDK knows.
"""

from __future__ import annotations

import json
from types import SimpleNamespace
from typing import Any

import pytest

from meerkat import MeerkatClient
from meerkat.errors import MeerkatError
from meerkat.session import Session

SESSION_ID = "019a2b3c-0000-7000-8000-000000000001"
DIGEST = "sha256:" + "a" * 64


def record(**fields: Any) -> dict[str, Any]:
    return {
        "guidance": "work-orders",
        "version": 1,
        "content_sha256": DIGEST,
        **fields,
    }


def status_of(*records: dict[str, Any]) -> dict[str, Any]:
    return {"session_id": SESSION_ID, "guidance": list(records)}


def fake_client(
    results: dict[str, dict[str, Any]],
) -> tuple[MeerkatClient, list[tuple[str, dict[str, Any]]]]:
    client = MeerkatClient()
    calls: list[tuple[str, dict[str, Any]]] = []

    async def fake_request(method: str, params: dict[str, Any]) -> dict[str, Any]:
        calls.append((method, params))
        return json.loads(json.dumps(results[method]))

    client._request = fake_request  # type: ignore[assignment]
    return client, calls


def test_the_sdk_exposes_the_guidance_read() -> None:
    assert callable(getattr(MeerkatClient, "session_guidance_status", None))
    assert callable(getattr(Session, "guidance_status", None))


@pytest.mark.asyncio
async def test_the_read_sends_the_exact_request_and_keeps_every_known_form() -> None:
    wire = status_of(
        record(status="given", road="birth"),
        record(guidance="b", status="given", road="run_start"),
        record(guidance="c", status="deferred", reason="awaiting_run_start"),
        record(guidance="d", status="deferred", reason="folded"),
        record(guidance="d2", status="deferred", reason="awaiting_first_run"),
        record(guidance="e", status="unavailable", reason="governed_host"),
        record(guidance="f", status="unavailable", reason="skills_unavailable"),
        record(guidance="g", status="unavailable", reason="unresolved"),
        record(guidance="h", status="not_applicable"),
    )
    client, calls = fake_client({"session/guidance_status": wire})
    session = Session(client, SimpleNamespace(session_id=SESSION_ID, session_ref=None))  # type: ignore[arg-type]

    status = await session.guidance_status()

    assert calls == [("session/guidance_status", {"session_id": SESSION_ID})]
    assert status == wire


@pytest.mark.asyncio
async def test_a_session_no_guidance_was_matched_to_reads_an_empty_list() -> None:
    client, _ = fake_client({"session/guidance_status": status_of()})

    status = await client.session_guidance_status(SESSION_ID)

    assert status == {"session_id": SESSION_ID, "guidance": []}


@pytest.mark.asyncio
async def test_unknown_statuses_roads_and_reasons_read_as_the_unknown_form() -> None:
    client, _ = fake_client(
        {
            "session/guidance_status": status_of(
                record(status="postponed", reason="awaiting_the_tide"),
                record(guidance="b", status="given", road="carrier_pigeon"),
            )
        }
    )

    status = await client.session_guidance_status(SESSION_ID)

    assert status["guidance"][0]["status"] == {"unknown": "postponed"}
    assert status["guidance"][0]["reason"] == {"unknown": "awaiting_the_tide"}
    assert "road" not in status["guidance"][0]
    assert status["guidance"][1]["status"] == "given"
    assert status["guidance"][1]["road"] == {"unknown": "carrier_pigeon"}


@pytest.mark.asyncio
@pytest.mark.parametrize(
    "broken",
    [
        {"session_id": SESSION_ID},
        {"session_id": SESSION_ID, "guidance": {}},
        status_of({"guidance": "work-orders", "version": 1, "status": "given"}),
        status_of(record(status=7)),
        status_of(record(status="given", version=-1)),
        status_of(record(status="given", version=True)),
        {"guidance": []},
    ],
)
async def test_a_malformed_result_fails_the_read(broken: dict[str, Any]) -> None:
    client, _ = fake_client({"session/guidance_status": broken})

    with pytest.raises(MeerkatError) as refused:
        await client.session_guidance_status(SESSION_ID)
    assert refused.value.code == "INVALID_RESPONSE"
