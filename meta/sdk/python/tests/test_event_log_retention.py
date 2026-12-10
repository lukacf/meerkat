"""The bounded event log, from the SDK's side.

- the event log declaration names how much the log keeps (``max_events``,
  ``max_bytes``, ``unbounded``) and sends exactly what was named;
- a launch that names one of them is refused, typed, by a gateway that does
  not list the ``event_log_retention`` feature capability: such a gateway
  ignores the key and keeps every event;
- ``query_events`` sends ``require_complete`` only when asked, and the
  gateway's refusal of a cursor (``-32063``) is raised typed, for both of
  its kinds, with the cursor to read on with.

The stand-in gateways are tiny scripts that speak the stdio protocol. The
last row runs against a built ``rpc_gateway`` and a local stand-in model,
and is skipped where there is no gateway.
"""
from __future__ import annotations

import asyncio
import json
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import pytest

import meerkat_meta
from meerkat_meta import (
    EVENT_LOG_CURSOR_AHEAD_KIND,
    EVENT_LOG_CURSOR_REFUSED_CODE,
    EVENT_LOG_HISTORY_TRIMMED_KIND,
    EVENT_LOG_RETENTION,
    CapabilityUnavailableError,
    EventLogCursorAheadError,
    EventLogCursorRefusedError,
    EventLogHistoryTrimmedError,
    Meta,
    RpcError,
    supports_event_log_retention,
)
from meerkat_meta.config import event_log
from meerkat_meta.runtime import MetaRuntime, _rpc_error_from_payload

from .gateway_lookup import find_gateway, report
from .test_init_protocol import _gateway, _records

_GATEWAY = report(find_gateway())


# ---------------------------------------------------------------------------
# The declaration
# ---------------------------------------------------------------------------


def test_the_declaration_sends_the_limits_that_were_named():
    assert event_log.memory().to_dict() == {"storage": "memory"}
    assert event_log.memory(max_events=20_000).to_dict() == {
        "storage": "memory",
        "max_events": 20_000,
    }
    assert event_log.memory(max_events=5, max_bytes=4096, batch_size=2).to_dict() == {
        "storage": "memory",
        "batch_size": 2,
        "max_events": 5,
        "max_bytes": 4096,
    }
    assert event_log.memory(unbounded=True).to_dict() == {
        "storage": "memory",
        "unbounded": True,
    }
    # `unbounded=False` says what leaving it out says: nothing is sent.
    assert event_log.memory(unbounded=False).to_dict() == {"storage": "memory"}


@pytest.mark.parametrize(
    "limits, said",
    [
        ({"max_events": 0}, "max_events"),
        ({"max_events": -3}, "max_events"),
        ({"max_events": 2.5}, "max_events"),
        ({"max_events": True}, "max_events"),
        ({"max_bytes": 0}, "max_bytes"),
        ({"max_bytes": "64MiB"}, "max_bytes"),
        ({"unbounded": "yes"}, "unbounded"),
        ({"unbounded": True, "max_events": 10}, "cannot be combined"),
        ({"unbounded": True, "max_bytes": 10}, "cannot be combined"),
    ],
)
def test_the_declaration_refuses_a_limit_the_gateway_would_refuse(limits, said):
    with pytest.raises(ValueError, match=said):
        event_log.memory(**limits)


def test_the_builder_carries_the_limits_in_both_of_its_forms():
    typed = Meta.builder().event_log(event_log.memory(max_events=7, max_bytes=9000))
    assert MetaRuntime(typed._config)._build_init_params()["runtime_options"]["event_log"] == {
        "storage": "memory",
        "max_events": 7,
        "max_bytes": 9000,
    }
    keyword = Meta.builder().event_log(storage="memory", unbounded=True)
    assert MetaRuntime(keyword._config)._build_init_params()["runtime_options"]["event_log"] == {
        "storage": "memory",
        "unbounded": True,
    }


def test_the_capability_name_and_its_check():
    assert EVENT_LOG_RETENTION == "event_log_retention"
    assert supports_event_log_retention(["mob_addressing", "event_log_retention"])
    assert not supports_event_log_retention(["mob_addressing"])


# ---------------------------------------------------------------------------
# A gateway that does not read the limits
# ---------------------------------------------------------------------------


def _serving(tmp_path: Path, name: str, *, features: list[str], answer: dict | None = None) -> Path:
    """A stand-in gateway that settles its init ready, lists ``features``
    and answers ``meta/query_events`` with ``answer`` (a ``result`` or an
    ``error`` member)."""
    return _gateway(
        tmp_path,
        name,
        f"""
        FEATURES = json.loads({json.dumps(json.dumps(features))})
        ANSWER = json.loads({json.dumps(json.dumps(answer if answer is not None else {"result": []}))})
        accepted()
        settled(outcome="ready", http_base_url="http://127.0.0.1:7")
        for raw in sys.stdin:
            message = json.loads(raw)
            log({{"after_init": message}})
            method = message.get("method")
            if method == "meta/shutdown":
                emit({{"jsonrpc": "2.0", "id": message["id"],
                      "result": {{"shutdown": True, "runtime_cleanup_completed": True}}}})
                break
            if method == "meta/capabilities":
                emit({{"jsonrpc": "2.0", "id": message["id"],
                      "result": {{"feature_capabilities": FEATURES}}}})
            elif method == "meta/query_events":
                emit({{"jsonrpc": "2.0", "id": message["id"], **ANSWER}})
        """,
    )


def _methods_after_init(script: Path) -> list[str]:
    return [
        entry["after_init"].get("method")
        for entry in _records(script)
        if "after_init" in entry
    ]


def _declared_event_log(script: Path) -> dict:
    return _records(script)[0]["init"]["params"]["runtime_options"]["event_log"]


@pytest.mark.asyncio
@pytest.mark.parametrize(
    "declared, named",
    [
        (event_log.memory(max_events=1000), "max_events"),
        (event_log.memory(max_bytes=1 << 20), "max_bytes"),
        (event_log.memory(unbounded=True), "unbounded"),
        ({"storage": "memory", "max_events": 1000, "max_bytes": 4096}, "max_events, max_bytes"),
    ],
)
async def test_a_declared_limit_is_refused_by_a_gateway_that_does_not_read_it(
    tmp_path, declared, named
):
    script = _serving(tmp_path, "keeps_everything", features=["mob_addressing"])
    runtime = MetaRuntime(Meta.builder().gateway(str(script)).event_log(declared)._config)

    with pytest.raises(CapabilityUnavailableError) as raised:
        await runtime.connect()

    refused = raised.value
    assert refused.data == {"capability": "event_log_retention"}
    assert refused.method == "meta/init"
    assert f"does not read {named} in the event log declaration" in str(refused)
    assert "would keep every event" in str(refused)
    # The gateway was asked what it serves, and then stopped.
    assert _methods_after_init(script) == ["meta/capabilities", "meta/shutdown"]
    assert not runtime.is_running


@pytest.mark.asyncio
async def test_the_keyword_form_of_the_declaration_is_judged_the_same_way(tmp_path):
    script = _serving(tmp_path, "keeps_everything_keyword", features=[])
    builder = Meta.builder().gateway(str(script)).event_log(storage="memory", max_events=10)
    runtime = MetaRuntime(builder._config)
    with pytest.raises(CapabilityUnavailableError) as raised:
        await runtime.connect()
    assert raised.value.data == {"capability": "event_log_retention"}


@pytest.mark.asyncio
async def test_a_declared_limit_starts_on_a_gateway_that_reads_it(tmp_path):
    script = _serving(tmp_path, "bounded", features=["mob_addressing", "event_log_retention"])
    builder = Meta.builder().gateway(str(script)).event_log(event_log.memory(max_events=1000))
    runtime = MetaRuntime(builder._config)
    try:
        await runtime.connect()
        assert runtime.is_running
        assert _declared_event_log(script) == {"storage": "memory", "max_events": 1000}
    finally:
        await runtime.shutdown()


@pytest.mark.asyncio
async def test_a_declaration_that_names_no_limit_asks_the_gateway_nothing(tmp_path):
    script = _serving(tmp_path, "names_no_limit", features=[])
    builder = Meta.builder().gateway(str(script)).event_log(event_log.memory(batch_size=8))
    runtime = MetaRuntime(builder._config)
    try:
        await runtime.connect()
        assert runtime.is_running
    finally:
        await runtime.shutdown()
    assert _methods_after_init(script) == ["meta/shutdown"]


# ---------------------------------------------------------------------------
# The query
# ---------------------------------------------------------------------------


def _query_params(script: Path) -> list[dict]:
    return [
        entry["after_init"].get("params", {})
        for entry in _records(script)
        if entry.get("after_init", {}).get("method") == "meta/query_events"
    ]


@pytest.mark.asyncio
async def test_query_events_sends_require_complete_only_when_asked(tmp_path):
    script = _serving(tmp_path, "answers_no_row", features=["event_log_retention"])
    runtime = MetaRuntime(Meta.builder().gateway(str(script))._config)
    try:
        await runtime.connect()
        handle = runtime.mob_handle()
        assert await handle.query_events(after_seq=4, limit=2) == []
        assert await handle.query_events(require_complete=True, member_id="desk:0") == []
        assert await handle.query_events(require_complete=False) == []
        with pytest.raises(TypeError, match="require_complete"):
            await handle.query_events(require_complete="yes")
    finally:
        await runtime.shutdown()
    assert _query_params(script) == [
        {"after_seq": 4, "limit": 2},
        {"member_id": "desk:0", "require_complete": True},
        {},
    ]


def _refusal(kind: str, **data) -> dict:
    return {
        "error": {
            "code": EVENT_LOG_CURSOR_REFUSED_CODE,
            "message": f"refused: {kind}",
            "data": {"kind": kind, **data},
        }
    }


@pytest.mark.asyncio
async def test_a_reader_behind_the_rows_kept_is_told_where_to_read_on(tmp_path):
    script = _serving(
        tmp_path,
        "trimmed",
        features=["event_log_retention"],
        answer=_refusal(
            "event_log_history_trimmed", after_seq=2, earliest_retained_seq=7, latest_seq=10
        ),
    )
    runtime = MetaRuntime(Meta.builder().gateway(str(script))._config)
    try:
        await runtime.connect()
        with pytest.raises(EventLogHistoryTrimmedError) as raised:
            await runtime.mob_handle().query_events(after_seq=2)
    finally:
        await runtime.shutdown()
    refused = raised.value
    assert isinstance(refused, EventLogCursorRefusedError)
    assert isinstance(refused, RpcError)
    assert refused.code == EVENT_LOG_CURSOR_REFUSED_CODE == -32063
    assert (refused.after_seq, refused.earliest_retained_seq, refused.latest_seq) == (2, 7, 10)
    assert refused.resume_after_seq == 6
    assert refused.method == "meta/query_events"
    assert refused.data["kind"] == EVENT_LOG_HISTORY_TRIMMED_KIND


@pytest.mark.asyncio
async def test_a_cursor_that_is_not_of_this_log_is_told_to_start_over(tmp_path):
    script = _serving(
        tmp_path,
        "ahead",
        features=["event_log_retention"],
        answer=_refusal(
            "event_log_cursor_ahead", after_seq=5000, earliest_retained_seq=1, latest_seq=40
        ),
    )
    runtime = MetaRuntime(Meta.builder().gateway(str(script))._config)
    try:
        await runtime.connect()
        with pytest.raises(EventLogCursorAheadError) as raised:
            await runtime.mob_handle().query_events(after_seq=5000)
    finally:
        await runtime.shutdown()
    refused = raised.value
    assert isinstance(refused, EventLogCursorRefusedError)
    assert (refused.after_seq, refused.earliest_retained_seq, refused.latest_seq) == (5000, 1, 40)
    assert refused.resume_after_seq == 0
    assert refused.data["kind"] == EVENT_LOG_CURSOR_AHEAD_KIND


def test_the_refusal_is_reified_by_its_kind():
    def reified(data):
        return _rpc_error_from_payload(
            {"code": -32063, "message": "refused", "data": data},
            request_id="r-1",
            method="meta/query_events",
        )

    trimmed = reified(
        {"kind": "event_log_history_trimmed", "after_seq": 0, "earliest_retained_seq": 1, "latest_seq": 9}
    )
    assert type(trimmed) is EventLogHistoryTrimmedError
    # The oldest row kept is the log's first: reading on starts at it.
    assert trimmed.resume_after_seq == 0
    ahead = reified({"kind": "event_log_cursor_ahead", "after_seq": 3, "earliest_retained_seq": 0, "latest_seq": 0})
    assert type(ahead) is EventLogCursorAheadError
    assert (ahead.earliest_retained_seq, ahead.latest_seq, ahead.resume_after_seq) == (0, 0, 0)
    # A kind this SDK does not list, and a refusal with no data, stay the
    # plain error with its code and data.
    for data in ({"kind": "event_log_some_later_kind", "after_seq": 3}, None):
        plain = reified(data)
        assert type(plain) is RpcError
        assert plain.code == -32063
        assert plain.data == data


def test_the_names_are_exported():
    for name in (
        "EVENT_LOG_CURSOR_REFUSED_CODE",
        "EVENT_LOG_HISTORY_TRIMMED_KIND",
        "EVENT_LOG_CURSOR_AHEAD_KIND",
        "EVENT_LOG_RETENTION",
        "EventLogCursorRefusedError",
        "EventLogHistoryTrimmedError",
        "EventLogCursorAheadError",
        "supports_event_log_retention",
    ):
        assert name in meerkat_meta.__all__, name
        assert hasattr(meerkat_meta, name), name


# ---------------------------------------------------------------------------
# A built gateway
# ---------------------------------------------------------------------------

_MODEL = "event-log-retention-fake"


def _mob_toml(mob_id: str) -> str:
    return f"""\
[mob]
id = "{mob_id}"

[profiles.worker]
model = "{_MODEL}"
provider = "self_hosted"
self_hosted_server_id = "local"
external_addressable = true

[profiles.worker.tools]
comms = true
"""


def _config_toml(base_url: str) -> str:
    return f"""\
[self_hosted]
default_model = "{_MODEL}"

[self_hosted.servers.local]
transport = "openai_compatible"
base_url = "{base_url}"
api_style = "chat_completions"

[self_hosted.models.{_MODEL}]
server = "local"
remote_model = "{_MODEL}"

[realm.global]
default_binding = "local"

[realm.global.backend.local]
provider = "self_hosted"
backend_kind = "self_hosted"
server = "local"

[realm.global.auth.local_auth]
provider = "self_hosted"
auth_method = "none"
source = {{ kind = "platform_default" }}

[realm.global.binding.local]
backend_profile = "local"
auth_profile = "local_auth"
"""


class _StreamingModel:
    """A chat-completions endpoint that answers every request with
    ``deltas`` text deltas, a few milliseconds apart."""

    def __init__(self, deltas: int) -> None:
        self.completed = 0
        fake = self

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *args) -> None:  # quiet
                return

            def do_POST(self) -> None:
                length = int(self.headers.get("Content-Length", "0"))
                body = json.loads(self.rfile.read(length) or b"{}")
                base = {"id": "fake", "object": "chat.completion.chunk", "created": 1, "model": _MODEL}
                words = [f"word-{index} " for index in range(deltas)]
                usage = {"prompt_tokens": 3, "completion_tokens": deltas, "total_tokens": 3 + deltas}
                if not body.get("stream"):
                    payload = json.dumps(
                        {
                            "id": "fake",
                            "object": "chat.completion",
                            "created": 1,
                            "model": _MODEL,
                            "choices": [
                                {
                                    "index": 0,
                                    "message": {"role": "assistant", "content": "".join(words)},
                                    "finish_reason": "stop",
                                }
                            ],
                            "usage": usage,
                        }
                    ).encode()
                    self.send_response(200)
                    self.send_header("Content-Type", "application/json")
                    self.send_header("Content-Length", str(len(payload)))
                    self.end_headers()
                    self.wfile.write(payload)
                    fake.completed += 1
                    return
                self.send_response(200)
                self.send_header("Content-Type", "text/event-stream")
                self.end_headers()
                for index, word in enumerate(words):
                    delta = {"content": word}
                    if index == 0:
                        delta["role"] = "assistant"
                    chunk = {**base, "choices": [{"index": 0, "delta": delta, "finish_reason": None}]}
                    self.wfile.write(f"data: {json.dumps(chunk)}\n\n".encode())
                    self.wfile.flush()
                    time.sleep(0.005)
                done = {**base, "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]}
                self.wfile.write(f"data: {json.dumps(done)}\n\n".encode())
                self.wfile.write(f"data: {json.dumps({**base, 'choices': [], 'usage': usage})}\n\n".encode())
                self.wfile.write(b"data: [DONE]\n\n")
                self.wfile.flush()
                fake.completed += 1

        self._server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        try:
            self.base_url = f"http://127.0.0.1:{self._server.server_address[1]}"
            self._thread = threading.Thread(target=self._server.serve_forever, daemon=True)
            self._thread.start()
        except Exception:
            self._server.server_close()
            raise

    def close(self) -> None:
        try:
            self._server.shutdown()
        finally:
            self._server.server_close()


def _event_type(row) -> str | None:
    return getattr(row.event, "event_type", None)


async def _settled_rows(handle, fake: _StreamingModel, seconds: float = 90.0):
    """The rows the log holds once the model has been asked nothing for a
    while and the log has stopped moving."""
    deadline = time.monotonic() + seconds
    previous = None
    while time.monotonic() < deadline:
        completed = fake.completed
        rows = await handle.query_events()
        newest = rows[-1].seq if rows else 0
        if (
            rows
            and _event_type(rows[-1]) == "run_completed"
            and previous == (completed, newest)
        ):
            return rows
        previous = (completed, newest)
        await asyncio.sleep(0.5)
    raise AssertionError("the member's run did not settle in the event log")


@pytest.mark.asyncio
@pytest.mark.skipif(not _GATEWAY.found, reason=_GATEWAY.missing_reason())
async def test_a_reader_of_a_bounded_event_log_on_a_built_gateway(tmp_path):
    """One run of sixty text deltas into a log that keeps eight events: the
    log holds its eight newest rows, a reader behind them is refused and
    reads on from the oldest row kept, a query that needs the whole
    selection is refused, a cursor past the log is refused, and a reader
    that kept up is answered no row."""
    fake = _StreamingModel(deltas=60)
    runtime = None
    try:
        (tmp_path / "mob.toml").write_text(_mob_toml("event-log-retention"))
        (tmp_path / "config.toml").write_text(_config_toml(fake.base_url))
        runtime = await (
            Meta.builder()
            .gateway(_GATEWAY.path)
            .mob(str(tmp_path / "mob.toml"))
            .meerkat_config(tmp_path / "config.toml")
            .event_log(event_log.memory(max_events=8, flush_interval_ms=20))
            .build()
        )
        handle = runtime.mob_handle()
        assert supports_event_log_retention(await handle.capabilities())
        await handle.ensure_member("alice", "worker")
        await handle.send("alice", "say sixty words")

        rows = await _settled_rows(handle, fake)
        seqs = [row.seq for row in rows]
        assert len(seqs) == 8, seqs
        assert seqs == sorted(seqs)
        earliest, latest = seqs[0], seqs[-1]
        assert earliest > 1, "sixty deltas left the first rows of an eight-row log in place"

        with pytest.raises(EventLogHistoryTrimmedError) as behind:
            await handle.query_events(after_seq=1)
        refused = behind.value
        assert (refused.after_seq, refused.earliest_retained_seq, refused.latest_seq) == (
            1,
            earliest,
            latest,
        )
        read_on = await handle.query_events(after_seq=refused.resume_after_seq)
        assert [row.seq for row in read_on] == seqs

        with pytest.raises(EventLogHistoryTrimmedError) as incomplete:
            await handle.query_events(require_complete=True)
        assert incomplete.value.after_seq == 0
        assert incomplete.value.earliest_retained_seq == earliest

        with pytest.raises(EventLogCursorAheadError) as ahead:
            await handle.query_events(after_seq=latest + 1)
        assert (ahead.value.after_seq, ahead.value.latest_seq) == (latest + 1, latest)
        assert ahead.value.resume_after_seq == 0

        assert await handle.query_events(after_seq=latest) == []
        # A member that logged nothing lost nothing: its reader is answered.
        assert await handle.query_events(after_seq=1, member_id="nobody:0") == []
    finally:
        if runtime is not None:
            await runtime.shutdown()
        fake.close()
