"""The time limit of a host tool call, and what a handler is told when the
gateway cuts the call.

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
"""
from __future__ import annotations

import inspect
from contextvars import ContextVar
from dataclasses import dataclass
from typing import Any, Callable, ClassVar

__all__ = [
    "HostToolCall",
    "HostToolCallCut",
]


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

    :attr:`cut` is ``None`` while the call stands, and the
    :class:`HostToolCallCut` once the gateway (or this SDK's own backstop)
    stopped waiting; it is set before the handler's task is cancelled.
    """

    __slots__ = ("tool", "time_limit_ms", "_cut")

    def __init__(self, tool: str, time_limit_ms: int | None = None) -> None:
        self.tool = tool
        self.time_limit_ms = time_limit_ms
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
        )

    def __repr__(self) -> str:
        return (
            f"HostToolCall(tool={self.tool!r}, time_limit_ms={self.time_limit_ms!r}, "
            f"cut={self._cut!r})"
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
