"""A host tool call that outlasts a time bound, against a real gateway.

``test_host_tool_call_cut.py`` pins on a scripted transport what the SDK does
when the gateway tells it that a host tool call was cut. These rows run the
shipping path, Python SDK -> rpc_gateway -> Meta: the SDK host gives the
agent it builds one tool, the agent is given a turn in which the model calls
the tool, and the tool's handler does not answer in time.

The bound the cut rows wait for is the operator's: the host configuration
gives the tool a timeout of two seconds (``tools.tool_timeouts``), so a row
takes seconds. The gateway's own limit of two minutes ends a call the same
way, with its own reason; Meta's ``gateway_host_tool_call_limit`` rows wait
for that one.

What the rows read is what a host reads through the SDK: the limit the
runtime reports, the time limit the handler was called with, the typed cut it
was ended with, and that the handler's task was cancelled. And what the agent
was given: the tool timeout, after which its turn goes on.

The tool is registered both ways a host can register one: by its session
builder (``build_agent``) and by its agent customizer (``customize_build``).

No provider key is used: the mob's profile runs on the self-hosted model
route with no credential, against a local chat-completions fake that answers
a turn whose text carries ``CALL-TOOL token=<t>`` with one call of the host's
tool, once for each token, and every other request with fixed text. The
gateway process gets an environment of its own (the
``keyless_gateway_transport`` fixture).

The rows are skipped without a built gateway. A gateway built from an older
tree advertises no limit and tells of no cut: build it again from this tree.

Run:
    scripts/repo-cargo build -p meerkat-meta --bin rpc_gateway
    PYTHONPATH=sdk/python python3 -m pytest \
        sdk/python/tests/test_host_tool_call_cut_real_gateway.py -q
"""

from __future__ import annotations

import asyncio
import hashlib
import json
import os
import re
from pathlib import Path
from typing import Any

import pytest

import meerkat_meta
from meerkat_meta import AgentSpec, HostToolCall, HostToolCallCut, IdentityDone, Meta
from meerkat_meta.identity_first_models import DurableAgentSpec

from .test_identity_family_real_gateway import _HOST_MAY_CHANGE_AGENTS
from .test_wire_cross_mob_real_gateways import (
    _GATEWAY_BIN,
    _MODEL,
    _NO_GATEWAY,
    _FakeModel,
    _config_toml,
)

pytestmark = [
    pytest.mark.skipif(
        not (_GATEWAY_BIN and os.path.isfile(_GATEWAY_BIN)),
        reason=_NO_GATEWAY,
    ),
    pytest.mark.asyncio,
    pytest.mark.timeout(240),
]

_MOB = "host-tool-call-cut"
_AGENT = "worker"
_TOOL = "slow_host_tool"
_CALL = re.compile(r"CALL-TOOL token=([a-z0-9-]+)")

# The gateway's host tool call time limit, as it advertises it.
_GATEWAY_LIMIT_MS = 120_000
# The operator's tool timeout of the cut rows.
_TOOL_TIMEOUT_MS = 2_000
# How long the handler of the cut rows would work if nothing stopped it.
_HANDLER_SECONDS = 90.0

_REGISTRATIONS = ("session_builder", "agent_customizer")


def _mob_toml() -> str:
    return f"""\
[mob]
id = "{_MOB}"

[profiles.writer]
model = "{_MODEL}"
provider = "self_hosted"
self_hosted_server_id = "local"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.writer.tools]
comms = true
"""


def _operator_tool_timeout() -> str:
    """The host configuration's bound for the host's tool."""
    return f'\n[tools.tool_timeouts]\n{_TOOL} = "{_TOOL_TIMEOUT_MS // 1000}s"\n'


def _text_of(content: Any) -> str:
    """The text of one chat-completions message content."""
    if isinstance(content, str):
        return content
    if isinstance(content, list):
        return "".join(
            part.get("text", "") for part in content if isinstance(part, dict)
        )
    return ""


class _ToolCallingModel(_FakeModel):
    """The cross-mob rows' fake, scripted to call the host's tool.

    A request whose messages carry ``CALL-TOOL token=<t>`` is answered with
    one call of ``_TOOL``, once for each token; every other request is
    answered with fixed text. ``tool_results`` keeps what the model was given
    as the answer of each tool call.
    """

    def __init__(self) -> None:
        self.tool_results: list[str] = []
        super().__init__()

    def answer(self, body: dict) -> list[dict]:
        messages = body.get("messages", [])
        text = json.dumps(messages)
        tokens = _CALL.findall(text)
        with self._lock:
            if tokens and tokens[-1] not in self._sent:
                token = tokens[-1]
                self._sent.add(token)
                delta = {
                    "role": "assistant",
                    "tool_calls": [
                        {
                            "index": 0,
                            "id": f"call-{token}",
                            "type": "function",
                            "function": {"name": _TOOL, "arguments": "{}"},
                        }
                    ],
                }
                finish = "tool_calls"
            else:
                self.requests.append(text)
                last = messages[-1] if messages else None
                if isinstance(last, dict) and last.get("role") == "tool":
                    self.tool_results.append(_text_of(last.get("content")))
                delta = {"role": "assistant", "content": "observed"}
                finish = "stop"
        base = {"id": "fake", "object": "chat.completion.chunk", "created": 1, "model": _MODEL}
        return [
            {**base, "choices": [{"index": 0, "delta": delta, "finish_reason": None}]},
            {**base, "choices": [{"index": 0, "delta": {}, "finish_reason": finish}]},
            {
                **base,
                "choices": [],
                "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2},
            },
        ]


class _HostTool:
    """The host's tool. Its handler declares ``call``, keeps the call it was
    given and how it ended, and works for ``seconds`` before it answers."""

    def __init__(self, seconds: float) -> None:
        self.seconds = seconds
        self.calls: list[Any] = []
        self.ended: list[str] = []

    async def serve(self, args, call=None):
        del args
        self.calls.append(call)
        try:
            await asyncio.sleep(self.seconds)
        except asyncio.CancelledError:
            self.ended.append("cancelled")
            raise
        self.ended.append("answered")
        return "the slow work is done"

    def register(self, target) -> None:
        target.register_tool(
            _TOOL,
            self.serve,
            description="Do slow work on the host.",
            input_schema={"type": "object", "properties": {}},
        )


class _SessionBuilder:
    """The host's session builder: it gives every agent the host's tool."""

    def __init__(self, tool: _HostTool) -> None:
        self._tool = tool

    async def build_agent(self, options) -> None:
        self._tool.register(options)


class _Customizer:
    """The host's agent customizer: it gives every agent the host's tool."""

    def __init__(self, tool: _HostTool) -> None:
        self._tool = tool

    async def customize_build(self, context, spec, draft) -> None:
        del context, spec
        self._tool.register(draft)


class _NoDeclaredAgents:
    """The host's configuration declares no agent: the row creates it."""

    async def roster(self, context: dict) -> list[DurableAgentSpec]:
        del context
        return []


async def _gateway(
    tmp_path: Path,
    fake: _ToolCallingModel,
    transport_for,
    *,
    registration: str,
    tool: _HostTool,
    operator_config: str = "",
):
    (tmp_path / "mob.toml").write_text(_mob_toml())
    (tmp_path / "config.toml").write_text(_config_toml(fake.base_url) + operator_config)
    builder = (
        Meta.builder()
        .gateway(_GATEWAY_BIN)
        .gateway_transport(transport_for(_GATEWAY_BIN))
        .mob(str(tmp_path / "mob.toml"))
        .meerkat_config(tmp_path / "config.toml")
        .persistent_state(str(tmp_path / "state"))
        .roster(_NoDeclaredAgents())
        .identity_creation(_HOST_MAY_CHANGE_AGENTS)
    )
    if registration == "session_builder":
        builder = builder.session_service(_SessionBuilder(tool))
    else:
        builder = builder.agent_customizer(_Customizer(tool))
    return await builder.build()


async def _create_the_agent(handle) -> None:
    outcome = await handle.identities.create(
        [
            AgentSpec(
                name=_AGENT,
                profile="writer",
                instructions=["You do the slow work of the host."],
            )
        ],
        request_id="create-worker",
    )
    assert isinstance(outcome, IdentityDone), outcome


async def _within(seconds: float, holds) -> bool:
    """Whether ``holds()`` became true within ``seconds``."""
    deadline = asyncio.get_running_loop().time() + seconds
    while not holds():
        if asyncio.get_running_loop().time() >= deadline:
            return False
        await asyncio.sleep(0.05)
    return True


def _assert_the_limit_is_advertised(runtime) -> None:
    """The gateway's own limit is readable before any call."""
    advertised = runtime.host_tool_call_time_limit_ms
    assert advertised == _GATEWAY_LIMIT_MS, (
        f"the gateway advertised {advertised!r} as its host tool call time limit, "
        f"not {_GATEWAY_LIMIT_MS} (a gateway built from an older tree advertises none)"
    )


@pytest.mark.parametrize("registration", _REGISTRATIONS)
async def test_a_host_tool_cut_at_the_operators_tool_timeout_ends_its_handler_with_a_typed_cut(
    tmp_path: Path, keyless_gateway_transport, registration: str,
) -> None:
    """The handler outlasts the two seconds the operator gave the tool. The
    gateway stops waiting, tells the SDK, and the SDK ends the handler: its
    call names the bound it had, and its cut names whose bound ended it. The
    agent is given the tool timeout and its turn goes on."""
    fake = _ToolCallingModel()
    tool = _HostTool(_HANDLER_SECONDS)
    runtime = None
    try:
        runtime = await _gateway(
            tmp_path,
            fake,
            keyless_gateway_transport,
            registration=registration,
            tool=tool,
            operator_config=_operator_tool_timeout(),
        )
        # The gateway's own limit is readable before any call.
        _assert_the_limit_is_advertised(runtime)
        handle = runtime.mob_handle()
        await _create_the_agent(handle)

        text = await handle.agent(_AGENT).send_and_wait("CALL-TOOL token=one", timeout=90)
        # The turn went on after the cut and ended with the model's answer.
        assert text == "observed", text
        # The SDK ends the handler when it is told of the cut; that word and
        # the agent's answer travel apart, so give it a moment.
        assert await _within(10.0, lambda: bool(tool.ended)), "the handler was left running"
    finally:
        if runtime is not None:
            await runtime.shutdown()
        fake.close()

    # The handler was called once, with the call: its tool, and what the
    # call had left, which is the operator's bound less what the dispatch
    # had used.
    assert len(tool.calls) == 1, tool.calls
    call = tool.calls[0]
    assert isinstance(call, HostToolCall), call
    assert call.tool == _TOOL
    assert call.time_limit_ms is not None and 0 < call.time_limit_ms <= _TOOL_TIMEOUT_MS, call
    # It was ended, not answered, and the cut says whose bound ended it.
    assert tool.ended == ["cancelled"]
    assert call.cut == HostToolCallCut(
        reason=HostToolCallCut.TOOL_TIMEOUT, limit_ms=_TOOL_TIMEOUT_MS
    ), call
    # The agent was given the tool timeout of that bound.
    assert len(fake.tool_results) == 1, fake.tool_results
    assert json.loads(fake.tool_results[0]) == {
        "error": "timeout",
        "message": f"Tool '{_TOOL}' timed out after {_TOOL_TIMEOUT_MS}ms",
    }


@pytest.mark.parametrize("registration", _REGISTRATIONS)
async def test_an_answered_host_tool_call_names_its_time_limit_and_is_not_cut(
    tmp_path: Path, keyless_gateway_transport, registration: str,
) -> None:
    """With no bound of the operator's, a call has the gateway's limit: the
    handler is told nearly all of it, answers, and no cut is set."""
    fake = _ToolCallingModel()
    tool = _HostTool(0.0)
    runtime = None
    try:
        runtime = await _gateway(
            tmp_path, fake, keyless_gateway_transport, registration=registration, tool=tool,
        )
        _assert_the_limit_is_advertised(runtime)
        handle = runtime.mob_handle()
        await _create_the_agent(handle)
        text = await handle.agent(_AGENT).send_and_wait("CALL-TOOL token=one", timeout=90)
        assert text == "observed", text
    finally:
        if runtime is not None:
            await runtime.shutdown()
        fake.close()

    assert len(tool.calls) == 1, tool.calls
    call = tool.calls[0]
    assert isinstance(call, HostToolCall), call
    assert call.tool == _TOOL
    # What the dispatch used before the call reached the host is little.
    assert call.time_limit_ms is not None, call
    assert _GATEWAY_LIMIT_MS - 5_000 <= call.time_limit_ms <= _GATEWAY_LIMIT_MS, call
    assert tool.ended == ["answered"]
    assert call.cut is None, call
    assert fake.tool_results == ["the slow work is done"]


def _core_call_digest(tool: str, canonical_arguments: str) -> str:
    """Core's digest of one tool call: the lowercase hex SHA-256 of its
    domain prefix, the tool's name and the call's canonical arguments, each
    followed by a zero byte but the last."""
    return hashlib.sha256(
        b"meerkat.tool_call_digest.v1\x00"
        + tool.encode("utf-8")
        + b"\x00"
        + canonical_arguments.encode("utf-8")
    ).hexdigest()


@pytest.mark.parametrize("registration", _REGISTRATIONS)
async def test_a_host_tool_call_of_a_run_carries_its_dedupe_key(
    tmp_path: Path, keyless_gateway_transport, registration: str,
) -> None:
    """A call an agent's run makes carries the call's dedupe key, and the
    handler reads it typed on its call: the run, the round, the call's id as
    the model gave it, and Core's digest of the tool and its arguments. A run
    that is resumed after a restart sends the call again under the same key,
    so a tool whose effect must not happen twice deduplicates on it."""
    fake = _ToolCallingModel()
    tool = _HostTool(0.0)
    runtime = None
    try:
        runtime = await _gateway(
            tmp_path, fake, keyless_gateway_transport, registration=registration, tool=tool,
        )
        handle = runtime.mob_handle()
        await _create_the_agent(handle)
        text = await handle.agent(_AGENT).send_and_wait("CALL-TOOL token=one", timeout=90)
        assert text == "observed", text
    finally:
        if runtime is not None:
            await runtime.shutdown()
        fake.close()

    assert len(tool.calls) == 1, tool.calls
    call = tool.calls[0]
    key = call.dedupe_key
    assert isinstance(key, meerkat_meta.ToolCallDedupeKey), (
        f"the call carries no dedupe key: {call!r} "
        "(a gateway built from an older tree sends none)"
    )
    assert key.run_id, key
    assert key.round >= 0, key
    assert key.call_id == "call-one", key
    assert key.call_digest == _core_call_digest(_TOOL, "{}"), key
