"""Real-gateway counterpart of ``test_init_protocol.py`` (#550, part 3).

A startup provider callback that issues an ordinary RPC on the runtime that
is starting gets the typed ``InitInProgressError`` at once, instead of
queueing behind init and waiting on itself. Init then settles ready and the
same RPC is served.

The gateway also names its startup phases to an ``on_init_progress`` handler,
in its own order, before ``connect()`` returns.
"""
from __future__ import annotations

import os
import time

import pytest

from meerkat_meta import InitInProgressError, InitProgress
from meerkat_meta.builder import Meta
from meerkat_meta.runtime import MetaRuntime

from .gateway_lookup import find_gateway_as_written, report

# The path META_GATEWAY_BIN names, as written, or else the gateway this tree
# built with either Cargo wrapper.
_GATEWAY = report(find_gateway_as_written())
_GATEWAY_BIN = _GATEWAY.path

_MOB_TOML = """\
[mob]
id = "init-protocol-real-gateway"

[profiles.default]
model = "gpt-5.5"
external_addressable = true
"""


class _ReentrantRoster:
    """Calls back into the starting runtime from inside the roster callback."""

    def __init__(self):
        self.runtime: MetaRuntime | None = None
        self.refusals: list[tuple[InitInProgressError, float]] = []

    async def roster(self, context):
        del context
        assert self.runtime is not None
        started = time.monotonic()
        try:
            await self.runtime._rpc("meta/status")
        except InitInProgressError as refusal:
            self.refusals.append((refusal, time.monotonic() - started))
        return []


@pytest.mark.skipif(
    not (_GATEWAY_BIN and os.path.isfile(_GATEWAY_BIN)),
    reason=_GATEWAY.missing_reason(),
)
@pytest.mark.asyncio
async def test_reentrant_rpc_from_a_startup_callback_is_refused_at_once():
    roster = _ReentrantRoster()
    runtime = MetaRuntime(
        Meta.builder().gateway(_GATEWAY_BIN).mob_inline(_MOB_TOML).roster(roster)._config
    )
    roster.runtime = runtime
    try:
        await runtime.connect()
        assert runtime.is_running
        assert roster.refusals, "the roster callback ran during init"
        for refusal, elapsed in roster.refusals:
            assert refusal.data["kind"] == "init_in_progress"
            assert refusal.data["method"] == "meta/status"
            # Refused at once, not after queueing behind init: far inside the
            # transport's request timeout.
            assert elapsed < 10, elapsed
        # After init settled, the same request is served.
        status = await runtime._rpc("meta/status")
        assert isinstance(status, dict)
    finally:
        await runtime.shutdown()


@pytest.mark.skipif(
    not (_GATEWAY_BIN and os.path.isfile(_GATEWAY_BIN)),
    reason=_GATEWAY.missing_reason(),
)
@pytest.mark.asyncio
async def test_the_gateway_names_its_startup_phases_to_the_init_progress_handler():
    seen: list[InitProgress] = []
    runtime = MetaRuntime(
        Meta.builder()
        .gateway(_GATEWAY_BIN)
        .mob_inline(_MOB_TOML)
        .on_init_progress(seen.append)
        ._config
    )
    try:
        await runtime.connect()
        assert runtime.is_running
        at_return = list(seen)
    finally:
        await runtime.shutdown()
    phases = [progress.phase for progress in at_return]
    # A start that settles ready: its first durable step first, serving
    # setup last, and no failure cleanup in between.
    assert phases[0] == "storage", phases
    assert phases[-1] == "serve", phases
    assert "cleanup" not in phases, phases
    assert len(set(phases)) == len(phases), "each phase is named once"
    assert len({progress.init_id for progress in at_return}) == 1
    assert seen == at_return, "nothing is handed over after connect() returned"
