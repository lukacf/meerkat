"""`mob/reconcile` on a mob that does not run is refused.

A stopped, completed or destroyed mob answers `mob/reconcile` with the
refusal a spawn on it gets: JSON-RPC code -32602 and the text
`invalid state transition: <state> -> Running`
(`MobError::InvalidTransition` in crates/meerkat-mob/src/error.rs). The
client sends the request over its stdio transport and reads the answer
through its stdout dispatcher; the refusal reaches the caller as a
`MeerkatError` and no report is returned.
"""

from __future__ import annotations

import asyncio
import json
from types import SimpleNamespace
from typing import Any

import pytest

from meerkat import MeerkatClient
from meerkat.errors import MeerkatError
from meerkat.streaming import _StdoutDispatcher


class _RefusingStdin:
    """The child's stdin: every request is answered with `refusal` on stdout."""

    def __init__(self, stdout: asyncio.StreamReader, refusal: dict[str, Any]) -> None:
        self._stdout = stdout
        self._refusal = refusal
        self.requests: list[dict[str, Any]] = []

    def write(self, data: bytes) -> None:
        request = json.loads(data)
        self.requests.append(request)
        answer = {"jsonrpc": "2.0", "id": request["id"], "error": self._refusal}
        self._stdout.feed_data((json.dumps(answer) + "\n").encode())

    async def drain(self) -> None:
        return None


@pytest.mark.asyncio
@pytest.mark.parametrize("state", ["Stopped", "Completed", "Destroyed"])
async def test_mob_reconcile_on_a_mob_that_does_not_run_raises_the_refusal(
    state: str,
) -> None:
    refusal = {
        "code": -32602,
        "message": f"invalid state transition: {state} -> Running",
    }
    stdout = asyncio.StreamReader()
    stdin = _RefusingStdin(stdout, refusal)
    dispatcher = _StdoutDispatcher(stdout)
    dispatcher.start()
    client = MeerkatClient()
    client._process = SimpleNamespace(stdin=stdin)  # type: ignore[assignment]
    client._dispatcher = dispatcher

    try:
        with pytest.raises(MeerkatError) as exc_info:
            await client.mob_reconcile(
                "mob-1",
                [{"profile": "worker", "agent_identity": "worker-1"}],
                {"retire_stale": True},
            )
    finally:
        await dispatcher.stop()

    assert [(r["method"], r["params"]) for r in stdin.requests] == [
        (
            "mob/reconcile",
            {
                "mob_id": "mob-1",
                "desired": [{"profile": "worker", "agent_identity": "worker-1"}],
                "options": {"retire_stale": True},
            },
        )
    ]
    assert exc_info.value.code == "-32602"
    assert f"{state} -> Running" in str(exc_info.value)
