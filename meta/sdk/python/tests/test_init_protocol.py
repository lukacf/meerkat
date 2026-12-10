"""meta/init: accepted, then settled (#550, part 2), against stand-in gateways.

Each stand-in is a tiny script speaking the stdio protocol, so these tests
pin the SDK side of every outcome without a real gateway:
- a legal slow startup (a callback round trip, then a settlement later than
  the SDK's request timeout) settles ready;
- a failed settlement raises the typed error carrying ``durable_effects``;
- once the init request is written, a lost acceptance, a gateway exit, an
  init deadline or a foreign init id is ``InitOutcomeUnknownError``, never a
  refusal;
- stdout closing during init leaves no unretrieved settlement exception for
  asyncio to report, and the caller's typed error arrives unchanged;
- an older gateway's single response still connects;
- an ``on_init_progress`` handler is handed each startup phase in the
  gateway's order before ``connect()`` returns; what it raises or returns
  fails nothing, and an init that settled while it held the loop past the
  deadline is settled.
The real-gateway counterparts live in ``test_init_protocol_real_gateway.py``.
"""
from __future__ import annotations

import asyncio
import functools
import gc
import inspect
import json
import logging
import sys
import textwrap
import threading
import time
import warnings
import weakref
from pathlib import Path

import pytest

import meerkat_meta.runtime as runtime_module
import meerkat_meta
from meerkat_meta import (
    COMPOSITION_PROVENANCE_CODE,
    CompositionProvenanceError,
    GatewayStartupCleanupError,
    InitOutcomeUnknownError,
    InitProgress,
    RpcError,
    StorageResolutionError,
    TransportReaderFailedError,
    TransportTermination,
)
from meerkat_meta._transport import PersistentTransport
from meerkat_meta.builder import Meta
from meerkat_meta.runtime import MetaRuntime, _rpc_error_from_payload

from .test_transport_robustness import (
    _assert_settlements_retired,
    _loop_exception_reports,
)

# Every stand-in shares this prelude: it reads the init request, records it,
# and gives the scenario helpers to answer.
_PRELUDE = """
import json, pathlib, sys, time
record = pathlib.Path(sys.argv[0]).with_suffix(".record")
def emit(obj):
    sys.stdout.write(json.dumps(obj) + "\\n"); sys.stdout.flush()
def log(entry):
    with record.open("a") as f:
        f.write(json.dumps(entry) + "\\n")
init = json.loads(sys.stdin.readline())
log({"init": init})
params = init.get("params", {})
init_id = params.get("init_id")
def accepted(**extra):
    emit({"jsonrpc": "2.0", "id": init["id"], "result": {
        "init_state": "accepted", "init_id": init_id,
        "provider_callback_timeout_ms": 130000,
        "stdio_shutdown_handshake": True, "stdio_shutdown_horizon_ms": 30000, **extra}})
def progress(phase, for_init=None):
    emit({"jsonrpc": "2.0", "method": "meta/init_progress",
          "params": {"init_id": for_init or init_id, "phase": phase}})
def settled(for_init=None, **params):
    emit({"jsonrpc": "2.0", "method": "meta/init_settled",
          "params": {"init_id": for_init or init_id, **params}})
def serve_shutdown():
    for raw in sys.stdin:
        message = json.loads(raw)
        log({"after_init": message})
        if message.get("method") == "meta/shutdown":
            emit({"jsonrpc": "2.0", "id": message["id"],
                  "result": {"shutdown": True, "runtime_cleanup_completed": True}})
            return
"""


def _gateway(tmp_path: Path, name: str, body: str) -> Path:
    script = tmp_path / f"{name}.py"
    script.write_text(f"#!{sys.executable}\n{_PRELUDE}\n{textwrap.dedent(body)}")
    script.chmod(0o755)
    return script


def _records(script: Path) -> list[dict]:
    path = script.with_suffix(".record")
    if not path.exists():
        return []
    return [json.loads(line) for line in path.read_text().splitlines()]


@pytest.fixture
def short_request_timeout(monkeypatch):
    """Scale the SDK's 60 s request timeout down to 0.5 s for these tests."""
    monkeypatch.setattr(
        runtime_module,
        "PersistentTransport",
        functools.partial(PersistentTransport, timeout=0.5),
    )


async def _startup_error_behind_failed_stop(
    runtime: MetaRuntime, exit_code: int
) -> BaseException:
    """A gateway that negotiated the shutdown handshake and then exited
    leaves the runtime's stop nobody to ask, so that stop fails: the startup
    error arrives exactly, as ``startup_error`` and ``__cause__`` of the
    cleanup error, the stop's own record stays apart, and a retry has nothing
    left to clean up. Returns the original startup error."""
    with pytest.raises(GatewayStartupCleanupError) as raised:
        await runtime.connect()
    failure = raised.value
    assert failure.__cause__ is failure.startup_error
    assert "gateway shutdown failed after bounded cleanup" in str(failure.cleanup_error)
    record = TransportTermination("exited", exit_code, None, "none", "unanswered")
    assert failure.cleanup.last_termination == record
    await failure.cleanup.shutdown()
    assert runtime.last_gateway_termination == record
    assert not runtime.is_running
    return failure.startup_error


async def _refusal_of_a_failed_settlement(runtime: MetaRuntime, exit_code: int) -> RpcError:
    """A gateway whose init settled ``failed`` exits without waiting for a
    shutdown request, so the runtime's stop makes none: it ends the gateway's
    input and reaps it. The refusal is raised exactly, with no cleanup error
    around it, and the stop's record says no shutdown was asked. Returns the
    refusal."""
    with pytest.raises(RpcError) as raised:
        await runtime.connect()
    error = raised.value
    assert error.__cause__ is None
    assert runtime.last_gateway_termination == TransportTermination(
        "exited", exit_code, None, "none", "not_negotiated"
    )
    assert not runtime.is_running
    return error


def _runtime(script: Path, *, init_deadline: float | None = None) -> MetaRuntime:
    builder = Meta.builder().gateway(str(script))
    if init_deadline is not None:
        builder.init_deadline(init_deadline)
    return MetaRuntime(builder._config)


@pytest.mark.asyncio
async def test_slow_legal_startup_settles_ready_after_the_request_timeout(
    tmp_path, short_request_timeout
):
    script = _gateway(tmp_path, "slow_ready", """
        accepted()
        progress("storage")
        # A provider callback during startup: the SDK answers it while the
        # init is still settling.
        emit({"jsonrpc": "2.0", "id": "cb-1", "method": "callback/unknown_startup_probe", "params": {}})
        log({"callback_answer": json.loads(sys.stdin.readline())})
        progress("restore")
        time.sleep(1.5)  # three times the scaled request timeout
        settled(outcome="ready", http_base_url="http://127.0.0.1:9", stdio_shutdown_handshake=True)
        serve_shutdown()
    """)
    runtime = _runtime(script)
    try:
        await runtime.connect()
        assert runtime.is_running
        assert runtime.rust_http_base_url == "http://127.0.0.1:9"
    finally:
        await runtime.shutdown()
    records = _records(script)
    init_params = records[0]["init"]["params"]
    assert init_params["init_protocol"] == "accepted_then_settled"
    assert init_params["init_id"].startswith("init-")
    answer = next(entry["callback_answer"] for entry in records if "callback_answer" in entry)
    assert answer["id"] == "cb-1"


@pytest.mark.parametrize(
    ("code", "durable_effects", "error_type"),
    [
        (-32602, "none", RpcError),
        (-32014, "possible", StorageResolutionError),
    ],
)
@pytest.mark.asyncio
async def test_failed_settlement_raises_typed_error_with_durable_effects(
    tmp_path, code, durable_effects, error_type
):
    script = _gateway(tmp_path, f"failed_{durable_effects}", f"""
        accepted()
        progress("storage")
        settled(outcome="failed", code={code}, message="refused for the test",
                durable_effects="{durable_effects}")
    """)
    runtime = _runtime(script)
    error = await _refusal_of_a_failed_settlement(runtime, 0)
    assert isinstance(error, error_type)
    assert not isinstance(error, InitOutcomeUnknownError)
    assert error.code == code
    assert error.data["durable_effects"] == durable_effects


@pytest.mark.asyncio
async def test_failed_settlement_for_a_composition_refusal_carries_its_kind_and_fields(tmp_path):
    script = _gateway(tmp_path, "composition_refused", """
        accepted()
        progress("storage")
        settled(outcome="failed", code=-32019,
                message="Runtime bootstrap failed: the candidate definition differs",
                durable_effects="none",
                data={"kind": "candidate_divergent",
                      "fields": ["profiles.lead.tools.deny"]})
    """)
    runtime = _runtime(script)
    error = await _refusal_of_a_failed_settlement(runtime, 0)
    assert isinstance(error, CompositionProvenanceError)
    assert error.code == COMPOSITION_PROVENANCE_CODE == -32019
    assert error.kind == "candidate_divergent"
    assert error.fields == ["profiles.lead.tools.deny"]
    assert error.data["durable_effects"] == "none"


@pytest.mark.asyncio
async def test_failed_settlement_asks_no_shutdown_of_a_gateway_still_running(tmp_path):
    """The refusing gateway is still running when the runtime's stop begins,
    and would exit without an answer to a shutdown request. The stop makes
    none: it ends the gateway's input, and the refusal is raised exactly."""
    script = _gateway(tmp_path, "refused_still_running", """
        accepted()
        progress("storage")
        settled(outcome="failed", code=-32019, message="refused for the test",
                durable_effects="possible",
                data={"kind": "divergent", "fields": ["profiles.lead"]})
        for raw in sys.stdin:  # exits, unanswered, on anything it is sent
            log({"after_init": json.loads(raw)})
            break
        sys.exit(1)
    """)
    runtime = _runtime(script)
    error = await _refusal_of_a_failed_settlement(runtime, 1)
    assert type(error) is CompositionProvenanceError
    assert error.kind == "divergent"
    assert error.data["durable_effects"] == "possible"
    assert [entry for entry in _records(script) if "after_init" in entry] == []


class TestCompositionProvenanceError:
    def test_is_a_typed_rpc_error_exported_at_top_level(self):
        assert issubclass(CompositionProvenanceError, RpcError)
        assert meerkat_meta.CompositionProvenanceError is CompositionProvenanceError
        assert meerkat_meta.COMPOSITION_PROVENANCE_CODE == -32019

    def test_an_error_response_reifies_with_the_refusal(self):
        error = _rpc_error_from_payload(
            {
                "code": -32019,
                "message": "Runtime bootstrap failed: the composition diverged",
                "data": {
                    "kind": "divergent",
                    "fields": ["profiles.default.model", "profiles.worker"],
                    "manifest": "/state/mob.sqlite3.composition.json",
                },
            },
            request_id="init:1",
            method="meta/init",
        )
        assert isinstance(error, CompositionProvenanceError)
        assert error.kind == "divergent"
        assert error.fields == ["profiles.default.model", "profiles.worker"]
        assert error.data["manifest"] == "/state/mob.sqlite3.composition.json"
        assert error.method == "meta/init"

    def test_a_refusal_without_data_still_reifies(self):
        error = _rpc_error_from_payload(
            {"code": -32019, "message": "Runtime bootstrap failed"},
            request_id="init:1",
            method="meta/init",
        )
        assert isinstance(error, CompositionProvenanceError)
        assert error.kind is None
        assert error.fields == []

    def test_other_init_failures_do_not_reify_as_composition_refusals(self):
        for code in (-32603, -32014):
            error = _rpc_error_from_payload(
                {"code": code, "message": "refused", "data": {"kind": "divergent"}},
                request_id="init:1",
                method="meta/init",
            )
            assert not isinstance(error, CompositionProvenanceError)


@pytest.mark.asyncio
async def test_lost_acceptance_is_outcome_unknown(tmp_path, short_request_timeout):
    script = _gateway(tmp_path, "silent", """
        for raw in sys.stdin:  # hold the pipe open until the SDK closes it
            pass
    """)
    runtime = _runtime(script)
    with pytest.raises(InitOutcomeUnknownError) as raised:
        await runtime.connect()
    error = raised.value
    assert error.init_id == _records(script)[0]["init"]["params"]["init_id"]
    assert error.last_phase is None
    assert "no answer" in error.reason


@pytest.mark.asyncio
async def test_gateway_exit_after_acceptance_is_outcome_unknown_not_a_refusal(tmp_path):
    script = _gateway(tmp_path, "exits", """
        accepted()
        progress("prewarm")
        sys.exit(3)
    """)
    runtime = _runtime(script)
    error = await _startup_error_behind_failed_stop(runtime, 3)
    assert isinstance(error, InitOutcomeUnknownError)
    assert not isinstance(error, RpcError)
    assert error.last_phase == "prewarm"
    assert "closed its stdout" in error.reason


class _WatchedTransport(PersistentTransport):
    """A real transport that keeps a weak reference to each init settlement
    future it opens, so a test can prove that future was collected."""

    def __init__(self, *args, **kwargs):
        super().__init__(*args, **kwargs)
        self.settlements: list[weakref.ref] = []
        self.settled_at_close: list[bool] = []

    def open_init_watch(self, init_id):
        watch = super().open_init_watch(init_id)
        self.settlements.append(weakref.ref(watch._settlement))
        return watch

    def close_init_watch(self, watch):
        self.settled_at_close.append(watch._settlement.done())
        super().close_init_watch(watch)


class _FirstStopFailsTransport(_WatchedTransport):
    """Its first stop() stops the child, then reports a failure."""

    def __init__(self, *args, **kwargs):
        super().__init__(*args, **kwargs)
        self.stops = 0

    def stop(self):
        super().stop()
        self.stops += 1
        if self.stops == 1:
            raise RuntimeError("the first stop failed for the test")


class _ReaderFirstTransport(_WatchedTransport):
    """Returns the init response only after its reader stopped, so the
    reader's EOF fails the init watch before init closes it."""

    async def send_async(self, request, *, timeout=None):
        response = await super().send_async(request, timeout=timeout)
        if request.get("method") == "meta/init":
            await asyncio.to_thread(self._reader_thread.join, 5)
        return response


@pytest.fixture
def watched_transports(monkeypatch):
    """Make runtimes build the given transport class; returns its instances."""
    made: list[_WatchedTransport] = []

    def use(transport_class):
        def build(*args, **kwargs):
            transport = transport_class(*args, **kwargs)
            made.append(transport)
            return transport

        monkeypatch.setattr(runtime_module, "PersistentTransport", build)
        return made

    return use


_STOPPED_CLEANLY = TransportTermination("exited", 0, None, "none", "not_negotiated")


@pytest.mark.parametrize(
    "stop_fails", [False, True], ids=["stop_succeeds", "stop_fails"]
)
@pytest.mark.asyncio
async def test_stdout_closing_during_init_leaves_no_unretrieved_settlement(
    tmp_path, watched_transports, stop_fails
):
    """#251: the reader's EOF fails the pending init request and the init
    watch together. The caller raises the request's typed failure unchanged,
    and closing the watch retires its settlement, so asyncio never reports
    "Future exception was never retrieved" (TransportReaderFailedError)."""
    transports = watched_transports(
        _FirstStopFailsTransport if stop_fails else _WatchedTransport
    )
    script = _gateway(tmp_path, "closes_stdout", """
        import os
        os.close(1)  # stdout closes while meta/init is in flight
        for raw in sys.stdin:  # hold stdin until the SDK closes it
            pass
    """)
    with _loop_exception_reports() as reports:
        runtime = _runtime(script)
        if stop_fails:
            with pytest.raises(GatewayStartupCleanupError) as raised_cleanup:
                await runtime.connect()
            failure = raised_cleanup.value
            error = failure.startup_error
            assert failure.__cause__ is error
            assert type(failure.cleanup_error) is RuntimeError
            assert str(failure.cleanup_error) == "the first stop failed for the test"
            assert failure.cleanup.last_termination == _STOPPED_CLEANLY
            await failure.cleanup.shutdown()
            del raised_cleanup, failure
        else:
            with pytest.raises(InitOutcomeUnknownError) as raised:
                await runtime.connect()
            error = raised.value
            del raised
        assert type(error) is InitOutcomeUnknownError
        assert error.init_id == _records(script)[0]["init"]["params"]["init_id"]
        assert error.last_phase is None
        assert "closed its stdout" in error.reason
        assert type(error.__cause__) is TransportReaderFailedError
        del error
        assert runtime.last_gateway_termination == _STOPPED_CLEANLY
        assert not runtime.is_running
        (transport,) = transports
        # stop() does not join the reader thread; a reader still running its
        # EOF handling would keep the watch alive past the collection below.
        await asyncio.to_thread(transport._reader_thread.join, 5)
        await _assert_settlements_retired(transport.settlements, reports)


@pytest.mark.asyncio
async def test_fail_closed_refusal_then_stdout_close_leaves_no_unretrieved_settlement(
    tmp_path, watched_transports
):
    """A fail-closed init refusal is written just before the gateway exits.
    When the reader's EOF fails the init watch before init closes it, the
    caller still raises the typed refusal unchanged, and closing the watch
    retires the failure the reader delivered."""
    transports = watched_transports(_ReaderFirstTransport)
    script = _gateway(tmp_path, "refuses_then_closes", """
        import os
        emit({"jsonrpc": "2.0", "id": init["id"], "error": {
            "code": -32014, "message": "storage refused for the test"}})
        os.close(1)  # the fail-closed exit closes stdout right after
        for raw in sys.stdin:  # hold stdin until the SDK closes it
            pass
    """)
    with _loop_exception_reports() as reports:
        runtime = _runtime(script)
        with pytest.raises(StorageResolutionError) as raised:
            await runtime.connect()
        error = raised.value
        del raised
        assert type(error) is StorageResolutionError
        assert error.code == -32014
        assert str(error) == "storage refused for the test"
        assert error.method == "meta/init"
        assert error.__cause__ is None
        del error
        assert runtime.last_gateway_termination == _STOPPED_CLEANLY
        (transport,) = transports
        assert transport.child_ended.reason == "the gateway closed its stdout"
        assert transport.settled_at_close == [True], (
            "EOF did not reach the watch before close"
        )
        await _assert_settlements_retired(transport.settlements, reports)


@pytest.mark.asyncio
async def test_init_deadline_after_acceptance_is_outcome_unknown_and_shuts_down(tmp_path):
    script = _gateway(tmp_path, "never_settles", """
        accepted()
        progress("prewarm")
        serve_shutdown()
    """)
    runtime = _runtime(script, init_deadline=0.5)
    with pytest.raises(InitOutcomeUnknownError) as raised:
        await runtime.connect()
    assert raised.value.last_phase == "prewarm"
    assert "deadline" in raised.value.reason
    # The accepted response negotiated the handshake, so cleanup asked the
    # gateway to shut down instead of closing stdin under it.
    methods = [entry["after_init"].get("method") for entry in _records(script) if "after_init" in entry]
    assert methods == ["meta/shutdown"]


@pytest.mark.asyncio
async def test_a_deadline_noticed_late_does_not_fail_an_init_that_settled_meanwhile():
    # The deadline is noticed on the host loop. Work of the host that holds
    # the loop while it passes lets the loop notice it late; the reader
    # thread delivered the settlement meanwhile, and that settlement is the
    # init's outcome.
    transport = PersistentTransport("unused")
    settled = {"init_id": "init-late", "outcome": "ready"}
    watch = transport.open_init_watch("init-late")
    waiting = asyncio.ensure_future(watch.settlement(0.2))
    await asyncio.sleep(0)  # the wait and its deadline are armed
    reader = threading.Timer(0.05, watch._deliver, ("meta/init_settled", settled))
    reader.start()
    time.sleep(0.6)  # the host holds the loop past the deadline
    reader.join()
    assert await waiting == settled
    transport.close_init_watch(watch)

    # Nothing settled: the deadline, noticed just as late, still ends the wait.
    silent = transport.open_init_watch("init-silent")
    waiting = asyncio.ensure_future(silent.settlement(0.2))
    await asyncio.sleep(0)
    time.sleep(0.6)
    with pytest.raises(asyncio.TimeoutError):
        await waiting
    transport.close_init_watch(silent)


@pytest.mark.asyncio
async def test_settlement_for_another_init_is_ignored(tmp_path):
    script = _gateway(tmp_path, "foreign_then_ready", """
        accepted()
        settled(for_init="init-someone-else", outcome="failed", code=-32603,
                message="not this init", durable_effects="possible")
        progress("restore", for_init="init-someone-else")
        settled(outcome="ready", http_base_url="http://127.0.0.1:7")
        serve_shutdown()
    """)
    runtime = _runtime(script)
    try:
        await runtime.connect()
        assert runtime.rust_http_base_url == "http://127.0.0.1:7"
    finally:
        await runtime.shutdown()


@pytest.mark.asyncio
async def test_acceptance_for_a_different_init_id_is_outcome_unknown(tmp_path):
    script = _gateway(tmp_path, "wrong_id", """
        emit({"jsonrpc": "2.0", "id": init["id"], "result": {
            "init_state": "accepted", "init_id": "init-not-yours"}})
        for raw in sys.stdin:  # hold the pipe open until the SDK closes it
            pass
    """)
    runtime = _runtime(script)
    with pytest.raises(InitOutcomeUnknownError, match="different init_id"):
        await runtime.connect()


@pytest.mark.asyncio
async def test_older_gateway_single_response_still_connects(tmp_path):
    script = _gateway(tmp_path, "legacy", """
        emit({"jsonrpc": "2.0", "id": init["id"], "result": {"http_base_url": "http://127.0.0.1:5"}})
        for raw in sys.stdin:
            pass
    """)
    runtime = _runtime(script)
    try:
        await runtime.connect()
        assert runtime.is_running
        assert runtime.rust_http_base_url == "http://127.0.0.1:5"
    finally:
        await runtime.shutdown()


def test_init_deadline_must_be_positive_and_finite():
    builder = Meta.builder()
    for bad in (0, -1, float("inf"), float("nan"), True, "5"):
        with pytest.raises(ValueError):
            builder.init_deadline(bad)
    assert builder.init_deadline(None)._config.init_deadline is None
    assert builder.init_deadline(2)._config.init_deadline == 2.0


@pytest.mark.asyncio
async def test_long_prewarm_past_the_callback_bound_settles_ready(tmp_path, monkeypatch):
    """No SDK timer ends an accepted init: prewarm on a large roster is
    legitimately unbounded. The loop clock is jumped well past 130 s while
    the stand-in sits in `prewarm`; any timer the SDK armed would fire then."""
    import asyncio

    release = tmp_path / "release-prewarm"
    script = _gateway(tmp_path, "long_prewarm", f"""
        accepted()
        progress("prewarm")
        release = pathlib.Path({json.dumps(str(release))})
        while not release.exists():
            time.sleep(0.02)
        settled(outcome="ready", http_base_url="http://127.0.0.1:3")
        serve_shutdown()
    """)
    runtime = _runtime(script)
    connect = asyncio.create_task(runtime.connect())
    try:
        while runtime._transport is None or runtime._transport._init_watch is None \
                or runtime._transport._init_watch.last_phase != "prewarm":
            assert not connect.done(), connect.exception()
            await asyncio.sleep(0.01)
        loop = asyncio.get_running_loop()
        real_time = loop.time
        monkeypatch.setattr(loop, "time", lambda: real_time() + 600.0)
        for _ in range(20):
            await asyncio.sleep(0)
        assert not connect.done(), "an SDK timer ended the init during prewarm"
        monkeypatch.setattr(loop, "time", real_time)
        release.write_text("go")
        await connect
        assert runtime.rust_http_base_url == "http://127.0.0.1:3"
    finally:
        if not connect.done():
            connect.cancel()
        await runtime.shutdown()


@pytest.mark.asyncio
async def test_init_in_progress_refusal_is_typed(tmp_path):
    from meerkat_meta import INIT_IN_PROGRESS_CODE, InitInProgressError

    script = _gateway(tmp_path, "refuses_during_init", """
        emit({"jsonrpc": "2.0", "id": init["id"], "result": {"http_base_url": "http://127.0.0.1:5"}})
        request = json.loads(sys.stdin.readline())
        emit({"jsonrpc": "2.0", "id": request["id"], "error": {
            "code": -32018, "message": "meta/status refused: meta/init has not settled yet",
            "data": {"kind": "init_in_progress", "method": "meta/status"}}})
        for raw in sys.stdin:
            pass
    """)
    runtime = _runtime(script)
    try:
        await runtime.connect()
        with pytest.raises(InitInProgressError) as raised:
            await runtime._rpc("meta/status")
        assert raised.value.code == INIT_IN_PROGRESS_CODE
        assert raised.value.data["kind"] == "init_in_progress"
    finally:
        await runtime.shutdown()


class _RecordingTransport(PersistentTransport):
    """A real transport that records the request timeout each call passes."""

    instances: list["_RecordingTransport"] = []

    def __init__(self, *args, **kwargs):
        super().__init__(*args, **kwargs)
        self.timeouts: list[tuple[str, float | None]] = []
        _RecordingTransport.instances.append(self)

    async def send_async(self, request, *, timeout=None):
        self.timeouts.append((request.get("method"), timeout))
        return await super().send_async(request, timeout=timeout)


@pytest.fixture
def recording_transport(monkeypatch):
    _RecordingTransport.instances = []
    monkeypatch.setattr(runtime_module, "PersistentTransport", _RecordingTransport)
    return _RecordingTransport.instances


def test_gateway_init_timeout_must_be_positive_and_finite():
    builder = Meta.builder()
    assert builder._config.gateway_init_timeout == 60.0, "the default keeps the 60 s request timeout"
    for bad in (0, -1, -0.5, float("inf"), float("-inf"), float("nan"), True, False, None, "5"):
        with pytest.raises(ValueError):
            builder.gateway_init_timeout(bad)
    assert builder._config.gateway_init_timeout == 60.0, "a rejected value changes nothing"
    assert builder.gateway_init_timeout(120)._config.gateway_init_timeout == 120.0
    assert builder.gateway_init_timeout(2.5)._config.gateway_init_timeout == 2.5


_LEGACY_SERVING = """
    emit({"jsonrpc": "2.0", "id": init["id"], "result": {"http_base_url": "http://127.0.0.1:5"}})
    for raw in sys.stdin:
        message = json.loads(raw)
        if "id" in message and message.get("method"):
            emit({"jsonrpc": "2.0", "id": message["id"], "result": {"ok": True}})
"""


@pytest.mark.asyncio
async def test_init_uses_the_default_gateway_init_timeout(tmp_path, recording_transport):
    script = _gateway(tmp_path, "legacy_default", _LEGACY_SERVING)
    runtime = _runtime(script)
    try:
        await runtime.connect()
        (transport,) = recording_transport
        assert ("meta/init", 60.0) in transport.timeouts
    finally:
        await runtime.shutdown()


@pytest.mark.asyncio
async def test_gateway_init_timeout_reaches_only_the_init_request(tmp_path, recording_transport):
    script = _gateway(tmp_path, "legacy_configured", _LEGACY_SERVING)
    runtime = MetaRuntime(Meta.builder().gateway(str(script)).gateway_init_timeout(7.5)._config)
    try:
        await runtime.connect()
        await runtime._rpc("meta/status")
        (transport,) = recording_transport
        assert ("meta/init", 7.5) in transport.timeouts
        # An ordinary call keeps the transport's own request timeout.
        assert ("meta/status", None) in transport.timeouts
    finally:
        await runtime.shutdown()


@pytest.mark.asyncio
async def test_a_short_gateway_init_timeout_ends_init_and_still_cleans_up(tmp_path, recording_transport):
    script = _gateway(tmp_path, "silent_short", """
        for raw in sys.stdin:  # hold the pipe open until the SDK closes it
            pass
    """)
    runtime = MetaRuntime(Meta.builder().gateway(str(script)).gateway_init_timeout(0.5)._config)
    started = time.monotonic()
    with pytest.raises(InitOutcomeUnknownError) as raised:
        await runtime.connect()
    assert time.monotonic() - started < 30, "the configured timeout ends the wait, not the 60 s default"
    assert "no answer" in raised.value.reason
    assert not runtime.is_running
    (transport,) = recording_transport
    assert ("meta/init", 0.5) in transport.timeouts
    # The existing failed-bootstrap cleanup still stopped the gateway.
    assert not transport.is_running()


@pytest.mark.asyncio
async def test_a_refused_start_says_which_convention_files_the_builder_applied(
    tmp_path, monkeypatch, caplog
):
    import logging

    # A program that named no access file is refused for the one the builder
    # found in the working directory: the SDK says once that it applied it.
    script = _gateway(tmp_path, "refuses_the_access_file", """
        emit({"jsonrpc": "2.0", "id": init["id"], "error": {
            "code": -32602,
            "message": "runtime_options.access_config_path is invalid: refused"}})
    """)
    (tmp_path / "config").mkdir()
    (tmp_path / "config" / "access.toml").write_text("enabled = true\n")
    monkeypatch.chdir(tmp_path)

    def said() -> list[str]:
        return [
            record.getMessage()
            for record in caplog.records
            if "by convention" in record.getMessage()
        ]

    with caplog.at_level(logging.WARNING, logger="meerkat_meta"):
        with pytest.raises(RpcError):
            await Meta.builder().gateway(str(script)).build()
    (line,) = said()
    assert "config/access.toml" in line

    # A file the program named is no convention file: nothing is said.
    caplog.clear()
    with caplog.at_level(logging.WARNING, logger="meerkat_meta"):
        with pytest.raises(RpcError):
            await (
                Meta.builder()
                .gateway(str(script))
                .access_control("config/access.toml")
                .build()
            )
    assert said() == []


# -- on_init_progress: the host observes the gateway's startup phases ---------


def _observing_runtime(
    script: Path, handler, *, init_deadline: float | None = None
) -> MetaRuntime:
    builder = Meta.builder().gateway(str(script)).on_init_progress(handler)
    if init_deadline is not None:
        builder.init_deadline(init_deadline)
    return MetaRuntime(builder._config)


@pytest.mark.asyncio
async def test_init_progress_reaches_the_handler_in_order_before_connect_returns(tmp_path):
    phases = ("storage", "owner_publication", "prepare", "restore", "serve")
    script = _gateway(tmp_path, "phases", f"""
        accepted()
        for phase in {phases!r}:
            progress(phase)
        settled(outcome="ready", http_base_url="http://127.0.0.1:9", stdio_shutdown_handshake=True)
        serve_shutdown()
    """)
    seen: list[InitProgress] = []
    threads: list[threading.Thread] = []

    def handler(progress: InitProgress) -> None:
        seen.append(progress)
        threads.append(threading.current_thread())

    runtime = _observing_runtime(script, handler)
    try:
        await runtime.connect()
        at_return = list(seen)
    finally:
        await runtime.shutdown()
    init_id = _records(script)[0]["init"]["params"]["init_id"]
    assert at_return == [InitProgress(init_id, phase) for phase in phases]
    assert seen == at_return, "nothing is handed over after connect() returned"
    # On the loop that ran connect(), never on the transport's reader thread.
    assert set(threads) == {threading.current_thread()}


@pytest.mark.asyncio
async def test_an_init_progress_handler_that_raises_fails_nothing(tmp_path, caplog):
    script = _gateway(tmp_path, "observer_raises", """
        accepted()
        progress("storage")
        progress("restore")
        progress("serve")
        settled(outcome="ready", http_base_url="http://127.0.0.1:9", stdio_shutdown_handshake=True)
        serve_shutdown()
    """)
    seen: list[str] = []

    def handler(progress: InitProgress) -> None:
        seen.append(progress.phase)
        if progress.phase == "storage":
            raise RuntimeError("the observer failed")

    runtime = _observing_runtime(script, handler)
    with caplog.at_level(logging.WARNING, logger="meerkat_meta"):
        try:
            await runtime.connect()
            assert runtime.is_running
            assert runtime.rust_http_base_url == "http://127.0.0.1:9"
        finally:
            await runtime.shutdown()
    assert seen == ["storage", "restore", "serve"], "later phases still arrive"
    said = [
        record.getMessage()
        for record in caplog.records
        if "init progress handler failed" in record.getMessage()
    ]
    assert len(said) == 1 and "'storage'" in said[0]


@pytest.mark.asyncio
async def test_a_slow_init_progress_handler_does_not_delay_the_gateway(tmp_path):
    # The gateway asks for no answer to a progress line: it names its phases
    # and settles in its own time, while a handler that blocks holds up the
    # host's event loop.
    script = _gateway(tmp_path, "slow_observer", """
        accepted()
        began = time.monotonic()
        progress("storage")
        progress("restore")
        progress("serve")
        settled(outcome="ready", http_base_url="http://127.0.0.1:9", stdio_shutdown_handshake=True)
        log({"settled_after": time.monotonic() - began})
        serve_shutdown()
    """)
    seen: list[str] = []

    def handler(progress: InitProgress) -> None:
        seen.append(progress.phase)
        time.sleep(1.0)

    runtime = _observing_runtime(script, handler)
    began = time.monotonic()
    try:
        await runtime.connect()
        connected_after = time.monotonic() - began
        assert runtime.rust_http_base_url == "http://127.0.0.1:9"
    finally:
        await runtime.shutdown()
    assert seen == ["storage", "restore", "serve"]
    settled_after = next(
        entry["settled_after"] for entry in _records(script) if "settled_after" in entry
    )
    # The gateway had settled before the first handler call returned ...
    assert settled_after < 1.0, settled_after
    # ... and connect() itself waited for the three calls on its loop.
    assert connected_after >= 3.0, connected_after


@pytest.mark.asyncio
async def test_a_handler_still_at_work_as_the_deadline_passes_does_not_fail_a_settled_init(tmp_path):
    # The gateway settles ready half a second after it accepted, far inside
    # the deadline of 2 s. The handler holds this loop for 3 s, so the
    # deadline passes while it is at work. The settlement reached the host
    # meanwhile: the init is settled, not of unknown outcome.
    script = _gateway(tmp_path, "settled_inside_the_deadline", """
        accepted()
        time.sleep(0.5)
        progress("storage")
        settled(outcome="ready", http_base_url="http://127.0.0.1:9", stdio_shutdown_handshake=True)
        serve_shutdown()
    """)
    seen: list[str] = []

    def handler(progress: InitProgress) -> None:
        seen.append(progress.phase)
        time.sleep(3.0)

    runtime = _observing_runtime(script, handler, init_deadline=2.0)
    began = time.monotonic()
    try:
        await runtime.connect()
        connected_after = time.monotonic() - began
        assert runtime.is_running
        assert runtime.rust_http_base_url == "http://127.0.0.1:9"
    finally:
        await runtime.shutdown()
    assert seen == ["storage"]
    assert connected_after >= 3.0, connected_after


@pytest.mark.asyncio
async def test_a_handler_that_returns_a_coroutine_is_told_so_and_the_init_goes_on(tmp_path, caplog):
    # A plain function that returns a coroutine cannot be told from one that
    # returns nothing until it is called. Nothing awaits what it returns: the
    # coroutine is closed, a warning says so, and the init goes on.
    script = _gateway(tmp_path, "observer_returns_a_coroutine", """
        accepted()
        progress("storage")
        progress("serve")
        settled(outcome="ready", http_base_url="http://127.0.0.1:9", stdio_shutdown_handshake=True)
        serve_shutdown()
    """)
    made: list = []
    ran: list[str] = []

    async def later(phase: str) -> None:
        ran.append(phase)

    def handler(progress: InitProgress):
        made.append(later(progress.phase))
        return made[-1]

    runtime = _observing_runtime(script, handler)
    with caplog.at_level(logging.WARNING, logger="meerkat_meta"):
        with warnings.catch_warnings(record=True) as raised:
            warnings.simplefilter("always")
            try:
                await runtime.connect()
                assert runtime.is_running
            finally:
                await runtime.shutdown()
            states = [inspect.getcoroutinestate(coroutine) for coroutine in made]
            made.clear()
            gc.collect()
    assert states == [inspect.CORO_CLOSED, inspect.CORO_CLOSED] and ran == []
    assert not [warning for warning in raised if "never awaited" in str(warning.message)]
    said = [
        record.getMessage()
        for record in caplog.records
        if "init progress handler returned a coroutine" in record.getMessage()
    ]
    assert len(said) == 2 and "'storage'" in said[0] and "'serve'" in said[1]


@pytest.mark.asyncio
async def test_an_older_gateway_never_calls_the_init_progress_handler(tmp_path):
    script = _gateway(tmp_path, "legacy_observed", """
        emit({"jsonrpc": "2.0", "id": init["id"], "result": {"http_base_url": "http://127.0.0.1:5"}})
        for raw in sys.stdin:
            pass
    """)
    seen: list[InitProgress] = []
    runtime = _observing_runtime(script, seen.append)
    try:
        await runtime.connect()
        assert runtime.is_running
    finally:
        await runtime.shutdown()
    assert seen == []


@pytest.mark.asyncio
async def test_a_failed_init_shows_the_handler_its_cleanup_phase_first(tmp_path):
    script = _gateway(tmp_path, "failed_observed", """
        accepted()
        progress("storage")
        progress("cleanup")
        settled(outcome="failed", code=-32602, message="refused for the test",
                durable_effects="none")
    """)
    seen: list[str] = []
    runtime = _observing_runtime(script, lambda progress: seen.append(progress.phase))
    error = await _refusal_of_a_failed_settlement(runtime, 0)
    assert error.code == -32602
    assert seen == ["storage", "cleanup"]


@pytest.mark.asyncio
async def test_the_deadline_error_names_the_last_phase_the_handler_saw(tmp_path):
    # The stand-in names one more phase after the SDK stopped waiting: that
    # one is neither the error's last phase nor handed to the handler.
    script = _gateway(tmp_path, "observed_never_settles", """
        accepted()
        progress("storage")
        progress("restore")
        time.sleep(1.2)
        progress("schedules")
        serve_shutdown()
    """)
    seen: list[str] = []
    runtime = _observing_runtime(
        script, lambda progress: seen.append(progress.phase), init_deadline=0.5
    )
    with pytest.raises(InitOutcomeUnknownError) as raised:
        await runtime.connect()
    assert raised.value.last_phase == "restore"
    assert seen == ["storage", "restore"]
    await asyncio.sleep(0.2)
    assert seen == ["storage", "restore"], "nothing is handed over after connect() raised"


@pytest.mark.asyncio
async def test_with_a_handler_the_last_phase_is_recorded_where_it_is_handed_over():
    # The reader thread delivers a phase while the host loop is at work. An
    # error composed on the loop at that moment must not name a phase the
    # handler never got, so the watch records it in the step that hands it
    # over.
    transport = PersistentTransport("unused")
    seen: list[InitProgress] = []
    watch = transport.open_init_watch("init-observed")
    watch.observe_progress(seen.append)
    watch._deliver("meta/init_progress", {"init_id": "init-observed", "phase": "restore"})
    assert (watch.last_phase, seen) == (None, []), "queued, not yet handed over"
    await asyncio.sleep(0)
    assert watch.last_phase == "restore"
    assert seen == [InitProgress("init-observed", "restore")]
    # A phase still queued when the watch is closed is neither handed over
    # nor recorded.
    watch._deliver("meta/init_progress", {"init_id": "init-observed", "phase": "serve"})
    transport.close_init_watch(watch)
    await asyncio.sleep(0)
    assert watch.last_phase == "restore"
    assert seen == [InitProgress("init-observed", "restore")]

    # Without a handler the reader records the phase at once, as before.
    plain = transport.open_init_watch("init-plain")
    plain._deliver("meta/init_progress", {"init_id": "init-plain", "phase": "storage"})
    assert plain.last_phase == "storage"
    transport.close_init_watch(plain)


@pytest.mark.asyncio
async def test_foreign_and_malformed_progress_lines_never_reach_the_handler(tmp_path):
    script = _gateway(tmp_path, "foreign_progress", """
        accepted()
        progress("restore", for_init="init-someone-else")
        emit({"jsonrpc": "2.0", "method": "meta/init_progress",
              "params": {"init_id": init_id, "phase": 7}})
        emit({"jsonrpc": "2.0", "method": "meta/init_progress", "params": {"init_id": init_id}})
        progress("serve")
        settled(outcome="ready", http_base_url="http://127.0.0.1:7")
        serve_shutdown()
    """)
    seen: list[str] = []
    runtime = _observing_runtime(script, lambda progress: seen.append(progress.phase))
    try:
        await runtime.connect()
    finally:
        await runtime.shutdown()
    assert seen == ["serve"]


def test_on_init_progress_takes_a_plain_function_or_none():
    builder = Meta.builder()
    assert builder._config.init_progress_handler is None, "no observer by default"

    def handler(progress: InitProgress) -> None:
        del progress

    assert builder.on_init_progress(handler)._config.init_progress_handler is handler
    for bad in ("storage", 5, True, object()):
        with pytest.raises(TypeError):
            builder.on_init_progress(bad)

    async def awaited_by_nobody(progress: InitProgress) -> None:
        del progress

    with pytest.raises(TypeError, match="coroutine"):
        builder.on_init_progress(awaited_by_nobody)

    class AwaitedByNobody:
        async def __call__(self, progress: InitProgress) -> None:
            del progress

    with pytest.raises(TypeError, match="coroutine"):
        builder.on_init_progress(AwaitedByNobody())
    assert builder._config.init_progress_handler is handler, "a refused value changes nothing"
    assert builder.on_init_progress(None)._config.init_progress_handler is None


@pytest.mark.asyncio
async def test_a_config_with_a_bad_init_progress_handler_is_refused_before_any_gateway_starts(
    tmp_path,
):
    # Were the config taken as it is, this stand-in would settle ready: the
    # row then fails at once and waits for nothing.
    script = _gateway(tmp_path, "never_started", """
        accepted()
        settled(outcome="ready", http_base_url="http://127.0.0.1:9", stdio_shutdown_handshake=True)
        serve_shutdown()
    """)
    config = Meta.builder().gateway(str(script))._config
    config.init_progress_handler = "not a function"
    runtime = MetaRuntime(config)
    try:
        with pytest.raises(TypeError, match="on_init_progress"):
            await runtime.connect()
    finally:
        await runtime.shutdown()
    assert _records(script) == [], "no gateway was started"
