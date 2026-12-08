"""Token usage on the terminal events of a member's runs on a real gateway.

One ``rpc_gateway`` process, one member, built through the self-hosted model
route with no credential. The gateway process gets an environment of its own
(the ``keyless_gateway_transport`` fixture): no provider key reaches it
whatever the shell holds, and its homes are directories of the test. The
model is a local chat-completions fake that reports a usage of its own for
every request it answers, or none at all.

A new member runs once when it is spawned, before anything is sent to it. A
message that carries a probe token then starts a run of two model calls: the
model first asks for the read-only ``peers`` tool and then answers with text.
So one member gives a run of one call and a run of several, on one session.

What the rows read is what the SDK's typed events carry: a ``TurnCompleted``
for every model call, with that call's counters and the provider's
accounting, and a ``RunCompleted`` with the session's total to date.
"""
from __future__ import annotations

import asyncio
import json
import os
import re
import threading
from pathlib import Path

import pytest

import meerkat_meta
from meerkat_meta import Meta
from meerkat_meta.events import RunCompleted, TurnCompleted

from .test_agent_events_real_gateway import _CONNECT_SECONDS, _RUN_SECONDS, _runs_finished
from .test_wire_cross_mob_real_gateways import (
    _GATEWAY_BIN,
    _MODEL,
    _FakeModel,
    _config_toml,
    _mob_toml,
)

pytestmark = pytest.mark.skipif(
    not (_GATEWAY_BIN and os.path.isfile(_GATEWAY_BIN)),
    reason="META_GATEWAY_BIN not set to a built rpc_gateway",
)

_PROBE = re.compile(r"USAGE-PROBE ([a-z0-9-]+)")


async def _gateway(tmp_path: Path, mob_id: str, base_url: str, transport_for):
    root = tmp_path / mob_id
    root.mkdir()
    (root / "mob.toml").write_text(_mob_toml(mob_id))
    (root / "config.toml").write_text(_config_toml(base_url))
    return await (
        Meta.builder()
        .gateway(_GATEWAY_BIN)
        .gateway_transport(transport_for(_GATEWAY_BIN))
        .mob(str(root / "mob.toml"))
        .meerkat_config(root / "config.toml")
        .console_auth_required(False)
        .build()
    )


class _MeteredModel(_FakeModel):
    """A chat-completions endpoint that reports its own usage per request.

    The n-th request it answers reports ``100 + n`` prompt tokens and
    ``10 + n`` completion tokens, so no two calls report the same counters;
    with ``reports_usage`` off it reports no usage at all. The first request
    after a message that carries ``USAGE-PROBE <token>`` is answered with a
    call of the read-only ``peers`` tool, every other request with text.
    """

    def __init__(self, *, reports_usage: bool = True) -> None:
        # What each answered request reported, in order: (prompt, completion),
        # or None for an answer without usage.
        self.reported: list[tuple[int, int] | None] = []
        self._reports_usage = reports_usage
        self._probed: set[str] = set()
        self._meter = threading.Lock()
        super().__init__()

    def answer(self, body: dict) -> list[dict]:
        text = json.dumps(body.get("messages", []))
        probes = _PROBE.findall(text)
        with self._meter:
            number = len(self.reported) + 1
            usage = (100 + number, 10 + number) if self._reports_usage else None
            self.reported.append(usage)
            if probes and probes[-1] not in self._probed:
                self._probed.add(probes[-1])
                delta = {
                    "role": "assistant",
                    "tool_calls": [
                        {
                            "index": 0,
                            "id": f"call-{probes[-1]}",
                            "type": "function",
                            "function": {"name": "peers", "arguments": "{}"},
                        }
                    ],
                }
                finish = "tool_calls"
            else:
                self.requests.append(text)
                delta = {"role": "assistant", "content": "observed"}
                finish = "stop"
        base = {"id": "fake", "object": "chat.completion.chunk", "created": 1, "model": _MODEL}
        chunks = [
            {**base, "choices": [{"index": 0, "delta": delta, "finish_reason": None}]},
            {**base, "choices": [{"index": 0, "delta": {}, "finish_reason": finish}]},
        ]
        if usage is not None:
            prompt, completion = usage
            chunks.append({
                **base,
                "choices": [],
                "usage": {
                    "prompt_tokens": prompt,
                    "completion_tokens": completion,
                    "total_tokens": prompt + completion,
                },
            })
        return chunks

    @staticmethod
    def completion(chunks: list[dict]) -> dict:
        answer = {
            "id": "fake",
            "object": "chat.completion",
            "created": 1,
            "model": _MODEL,
            "choices": [
                {
                    "index": 0,
                    "message": chunks[0]["choices"][0]["delta"],
                    "finish_reason": chunks[1]["choices"][0]["finish_reason"],
                }
            ],
        }
        if len(chunks) > 2:
            answer["usage"] = chunks[2]["usage"]
        return answer


class _Reader:
    """Reads a subscription until the stream ends, keeping each typed event."""

    def __init__(self, stream) -> None:
        self._events: list = []
        self._task = asyncio.ensure_future(self._read(stream))

    async def _read(self, stream) -> None:
        async for envelope in stream:
            self._events.append(envelope.event)

    async def events_once_runs_completed(self, runs: int) -> list:
        """The events received once ``runs`` runs have completed, or after
        ``_RUN_SECONDS`` without that."""
        deadline = asyncio.get_running_loop().time() + _RUN_SECONDS
        while (
            sum(isinstance(event, RunCompleted) for event in self._events) < runs
            and asyncio.get_running_loop().time() < deadline
        ):
            await asyncio.sleep(0.05)
        return list(self._events)

    async def stopped(self) -> None:
        """Call once the gateway has shut down: its end of the stream is what
        lets a read still waiting for bytes return."""
        await asyncio.wait({self._task}, timeout=_RUN_SECONDS)
        if not self._task.done():
            self._task.cancel()
        await asyncio.gather(self._task, return_exceptions=True)


def _calls(events: list) -> list[tuple[str, tuple[int, int] | None]]:
    """Every model call the events report, in order: its stop reason and the
    (input, output) counters of its usage, or None for a call without usage."""
    return [
        (
            event.stop_reason,
            None if event.usage is None
            else (event.usage.input_tokens, event.usage.output_tokens),
        )
        for event in events
        if isinstance(event, TurnCompleted)
    ]


def _totals(events: list) -> list[tuple[int, int] | None]:
    """The (input, output) counters each completed run carries, in order."""
    return [
        None if event.usage is None
        else (event.usage.input_tokens, event.usage.output_tokens)
        for event in events
        if isinstance(event, RunCompleted)
    ]


def _assert_each_call_names_its_model(events: list) -> None:
    for event in events:
        if not isinstance(event, TurnCompleted):
            continue
        usage = event.usage
        assert type(usage) is meerkat_meta.TurnUsage, event
        accounting = usage.accounting
        assert isinstance(accounting, meerkat_meta.ProviderTokenAccounting), event
        assert (accounting.provider, accounting.model) == ("self_hosted", _MODEL), event
        # This route's prompt count is the whole input presented to the model.
        assert accounting.presented_tokens == usage.input_tokens, event
        assert accounting.convention and accounting.aggregation, event


def _assert_each_total_is_a_session_total(events: list) -> None:
    for event in events:
        if isinstance(event, RunCompleted):
            assert type(event.usage) is meerkat_meta.CumulativeUsage, event


@pytest.mark.asyncio
async def test_a_run_of_two_model_calls_reports_each_call_and_the_session_total(
    tmp_path, keyless_gateway_transport,
):
    model = _MeteredModel()
    runtime = reader = None
    try:
        runtime = await _gateway(
            tmp_path, "usage-agent-stream", model.base_url, keyless_gateway_transport,
        )
        handle = runtime.mob_handle()
        await handle.ensure_member("agent-1", "worker")
        assert await _runs_finished(handle, model, 1), "the member's first run did not finish"

        # The agent stream replays the member's earlier events, so the reader
        # sees the first run as well as the run the send starts.
        reader = _Reader(handle.subscribe_agent("agent-1"))
        await handle.send("agent-1", "USAGE-PROBE two-calls")
        events = await reader.events_once_runs_completed(2)
        assert await _runs_finished(handle, model, 2), "the send's run did not finish"
    finally:
        if runtime is not None:
            await runtime.shutdown()
        if reader is not None:
            await reader.stopped()
        model.close()

    # The model answered three requests: one in the first run, two in the
    # second (the tool call, then the text).
    assert model.reported == [(101, 11), (102, 12), (103, 13)]
    # Every call has a typed row with the counters that call reported.
    assert _calls(events) == [
        ("end_turn", (101, 11)),
        ("tool_use", (102, 12)),
        ("end_turn", (103, 13)),
    ], events
    _assert_each_call_names_its_model(events)
    # A completed run carries the session's total to date. After the second
    # run that is all three calls (306 in, 36 out), not the two calls of that
    # run (205 in, 25 out).
    assert _totals(events) == [(101, 11), (306, 36)], events
    _assert_each_total_is_a_session_total(events)


@pytest.mark.asyncio
async def test_the_mob_stream_carries_the_same_typed_usage(tmp_path, keyless_gateway_transport):
    model = _MeteredModel()
    runtime = reader = None
    try:
        runtime = await _gateway(
            tmp_path, "usage-mob-stream", model.base_url, keyless_gateway_transport,
        )
        handle = runtime.mob_handle()
        await handle.ensure_member("agent-1", "worker")
        assert await _runs_finished(handle, model, 1), "the member's first run did not finish"

        # The mob stream does not replay: the reader sees the send's run only.
        reader = _Reader(handle.subscribe_mob())
        await asyncio.sleep(_CONNECT_SECONDS)
        await handle.send("agent-1", "USAGE-PROBE two-calls")
        events = await reader.events_once_runs_completed(1)
        assert await _runs_finished(handle, model, 2), "the send's run did not finish"
    finally:
        if runtime is not None:
            await runtime.shutdown()
        if reader is not None:
            await reader.stopped()
        model.close()

    assert model.reported == [(101, 11), (102, 12), (103, 13)]
    assert _calls(events) == [("tool_use", (102, 12)), ("end_turn", (103, 13))], events
    _assert_each_call_names_its_model(events)
    # The total still counts the first run's call, which this reader never saw.
    assert _totals(events) == [(306, 36)], events
    _assert_each_total_is_a_session_total(events)


@pytest.mark.asyncio
async def test_a_model_that_reports_no_usage_leaves_every_call_without_usage(
    tmp_path, keyless_gateway_transport,
):
    model = _MeteredModel(reports_usage=False)
    runtime = reader = None
    try:
        runtime = await _gateway(
            tmp_path, "usage-not-reported", model.base_url, keyless_gateway_transport,
        )
        handle = runtime.mob_handle()
        await handle.ensure_member("agent-1", "worker")
        assert await _runs_finished(handle, model, 1), "the member's first run did not finish"

        reader = _Reader(handle.subscribe_agent("agent-1"))
        await handle.send("agent-1", "USAGE-PROBE two-calls")
        events = await reader.events_once_runs_completed(2)
        assert await _runs_finished(handle, model, 2), "the send's run did not finish"
    finally:
        if runtime is not None:
            await runtime.shutdown()
        if reader is not None:
            await reader.stopped()
        model.close()

    assert model.reported == [None, None, None]
    # A call whose provider reported nothing has no usage: absent, not zero.
    assert _calls(events) == [("end_turn", None), ("tool_use", None), ("end_turn", None)], events
    # The session's total is always sent, and nothing was added to it: it is
    # the runtime's own zero, with no cache or reasoning counter reported.
    # Missing and zero are told apart on the calls, not on this total.
    runs = [event for event in events if isinstance(event, RunCompleted)]
    assert len(runs) == 2, events
    for run in runs:
        assert run.usage == meerkat_meta.CumulativeUsage(0, 0), run
