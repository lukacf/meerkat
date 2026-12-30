"""One call of a host tool, as its handler sees it: the call's time limit,
what the handler is told when the gateway cuts the call, and the call's
dedupe key.

A host tool is a tool the host application serves to its agents. When an
agent calls one, the gateway sends ``callback/call_tool`` and waits for the
handler's answer for at most its host tool call time limit: 120 seconds with
the stock gateway, which advertises the value
(``MetaRuntime.host_tool_call_time_limit_ms``). Another bound of the same
call can end it sooner, for one a shorter ``tools.tool_timeouts`` entry of the
operator, so every call names what it has left
(:attr:`HostToolCall.time_limit_ms`).

A tool handler that declares a ``call`` parameter receives the call::

    async def verify(args, call=None):
        budget = (call.time_limit_ms or 120_000) / 1000 - 5
        try:
            return await asyncio.wait_for(run_verifier(args), timeout=budget)
        except asyncio.TimeoutError:
            return "the verifier did not finish in time"  # the host's own bound
        except asyncio.CancelledError:
            if call.cut is not None:
                # The gateway stopped waiting: call.cut.reason says whose
                # bound ended the call and call.cut.limit_ms the bound.
                ...
            raise

When the gateway stops waiting at a time bound, it tells the host. The SDK
then sets :attr:`HostToolCall.cut`, cancels the handler's task and sends no
answer: the agent has already been told that the call timed out. A handler
that does not declare ``call`` is cancelled the same way. A work that must
outlast the limit is a detached tool (``DetachedJobExecution``).

A call an agent's run makes in a tool round carries its dedupe key
(:attr:`HostToolCall.dedupe_key`). Delivery is at least once: a run that is
resumed after a restart sends the calls of a round whose results were not
committed again, as new requests under the same key. A tool whose effect must
not happen twice deduplicates on the key::

    async def charge(args, call=None):
        key = call.dedupe_key if call is not None else None
        if key is not None:
            receipt = await receipts.find(key)  # the host's own record
            if receipt is not None:
                return receipt  # this call, sent again
        return await charge_and_record(args, key)
"""
from __future__ import annotations

import inspect
from contextvars import ContextVar
from dataclasses import dataclass
from typing import Any, Callable, ClassVar

__all__ = [
    "HostToolCall",
    "HostToolCallCut",
    "ToolCallDedupeKey",
]


@dataclass(frozen=True)
class ToolCallDedupeKey:
    """The dedupe key of one host tool call.

    The gateway sends it with a call that an agent's run made in a tool
    round: ``run_id`` is the run, ``round`` the zero-based index of the round
    in the run, ``call_id`` the call's id as the model gave it, and
    ``call_digest`` a digest of the tool's name and the call's arguments (64
    lowercase hex characters). A run that is resumed after a restart sends
    the call again under the same key, so a tool whose effect must not happen
    twice deduplicates on all four fields. Two keys of the same call are
    equal and hash alike.
    """

    run_id: str
    round: int
    call_id: str
    call_digest: str

    @classmethod
    def from_wire(cls, value: Any) -> ToolCallDedupeKey | None:
        """Parse the ``dedupe_key`` of a ``callback/call_tool`` request.

        Unknown fields are ignored. An absent value, or one that is not a
        complete key, is ``None``: the key is advisory and never fails the
        call.
        """
        if not isinstance(value, dict):
            return None
        run_id = value.get("run_id")
        round_index = value.get("round")
        call_id = value.get("call_id")
        call_digest = value.get("call_digest")
        if (
            not isinstance(run_id, str)
            or isinstance(round_index, bool)
            or not isinstance(round_index, int)
            or round_index < 0
            or not isinstance(call_id, str)
            or not isinstance(call_digest, str)
        ):
            return None
        return cls(
            run_id=run_id,
            round=round_index,
            call_id=call_id,
            call_digest=call_digest,
        )


@dataclass(frozen=True)
class HostToolCallCut:
    """Why a host tool call's handler was stopped before it answered.

    ``reason`` says whose time bound ended the call and ``limit_ms`` is that
    bound in milliseconds. The reasons are the class attributes below; a
    reason a newer gateway sends is kept as it came.
    """

    reason: str
    limit_ms: int | None = None

    #: The gateway's own host tool call time limit.
    HOST_TOOL_CALL_TIME_LIMIT: ClassVar[str] = "host_tool_call_time_limit"
    #: The tool timeout the operator configured for the agent
    #: (``tools.tool_timeouts.<tool>`` or ``tools.default_timeout``).
    TOOL_TIMEOUT: ClassVar[str] = "tool_timeout"
    #: The agent's session runs for a caller that stopped waiting.
    CALLER_WAIT: ClassVar[str] = "caller_wait"
    #: Another deadline of the call's dispatch.
    DISPATCH_DEADLINE: ClassVar[str] = "dispatch_deadline"
    #: This SDK's own wait for the handler ran out: the backstop under a
    #: gateway that tells the host of no cut.
    HOST_COMPLETION_DEADLINE: ClassVar[str] = "host_completion_deadline"

    @classmethod
    def from_wire(cls, params: Any) -> HostToolCallCut | None:
        """Parse the params of a ``callback/call_tool/cut`` notification.

        ``None`` when they name no reason: such a notification says nothing
        this SDK can pass on.
        """
        if not isinstance(params, dict):
            return None
        reason = params.get("reason")
        if not isinstance(reason, str) or not reason:
            return None
        return cls(reason=reason, limit_ms=_milliseconds(params.get("limit_ms")))


class HostToolCall:
    """One call of a host tool, for a handler that declares a ``call``
    parameter.

    ``tool`` is the tool's name. ``time_limit_ms`` is what the call had left
    when the gateway sent it, in milliseconds: the handler's answer is waited
    for that long. It is ``None`` when the gateway did not say (an older
    gateway, or a handler called without one).

    ``dedupe_key`` is the call's :class:`ToolCallDedupeKey`: the same for a
    call that a resumed run sends again. It is ``None`` for a call made
    outside a run's tool round and when the gateway sent none (an older
    gateway).

    :attr:`cut` is ``None`` while the call stands, and the
    :class:`HostToolCallCut` once the gateway (or this SDK's own backstop)
    stopped waiting; it is set before the handler's task is cancelled.
    """

    __slots__ = ("tool", "time_limit_ms", "dedupe_key", "_cut")

    def __init__(
        self,
        tool: str,
        time_limit_ms: int | None = None,
        dedupe_key: ToolCallDedupeKey | None = None,
    ) -> None:
        self.tool = tool
        self.time_limit_ms = time_limit_ms
        self.dedupe_key = dedupe_key
        self._cut: HostToolCallCut | None = None

    @property
    def cut(self) -> HostToolCallCut | None:
        """The cut that ended this call, or ``None`` while it stands."""
        return self._cut

    def _set_cut(self, cut: HostToolCallCut) -> None:
        """Record the cut that ended the call. The first one stands."""
        if self._cut is None:
            self._cut = cut

    @classmethod
    def _from_call_params(cls, params: Any) -> HostToolCall:
        """The call a ``callback/call_tool`` request describes."""
        if not isinstance(params, dict):
            return cls("")
        tool = params.get("tool")
        return cls(
            tool if isinstance(tool, str) else "",
            _milliseconds(params.get("time_limit_ms")),
            ToolCallDedupeKey.from_wire(params.get("dedupe_key")),
        )

    def __repr__(self) -> str:
        return (
            f"HostToolCall(tool={self.tool!r}, time_limit_ms={self.time_limit_ms!r}, "
            f"dedupe_key={self.dedupe_key!r}, cut={self._cut!r})"
        )


def _milliseconds(value: Any) -> int | None:
    """A positive whole number of milliseconds, or ``None``."""
    if isinstance(value, bool) or not isinstance(value, int) or value <= 0:
        return None
    return value


# The call the current task serves, set by the transport before the handler
# of a ``callback/call_tool`` runs. A task the handler starts sees the same
# object.
_CURRENT_HOST_TOOL_CALL: ContextVar[HostToolCall | None] = ContextVar(
    "meerkat_meta_current_host_tool_call", default=None
)


def _accepts_call(handler: Callable[..., Any]) -> bool:
    """Whether ``handler`` declares a ``call`` parameter it can take by
    keyword."""
    try:
        parameter = inspect.signature(handler).parameters.get("call")
    except (TypeError, ValueError):
        return False
    return parameter is not None and parameter.kind in (
        inspect.Parameter.POSITIONAL_OR_KEYWORD,
        inspect.Parameter.KEYWORD_ONLY,
    )
