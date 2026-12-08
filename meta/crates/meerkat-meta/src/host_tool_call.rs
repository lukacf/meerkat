//! The time limit of a host tool call.
//!
//! A host tool is a tool the host application serves to its agents: when an
//! agent calls it, the gateway sends `callback/call_tool` to the host and
//! waits for the answer. That wait is bounded, and this module owns the
//! bound:
//!
//! - [`HOST_TOOL_CALL_TIME_LIMIT`] is the gateway's own limit. The gateway
//!   ends the wait there itself, so that it can say so in typed form.
//! - A call can also be ended earlier by another deadline of its dispatch:
//!   the tool timeout the operator configured for the agent
//!   (`tools.tool_timeouts.<tool>` or `tools.default_timeout`), or what a
//!   caller the session runs for has left. The agent loop ends such a call
//!   with its plain tool timeout; the gateway learns of it when its wait is
//!   given up.
//!
//! Either way the cut is told once, to three parties:
//!
//! - the operator: one WARN line ([`HOST_TOOL_CALL_CUT_LOG`]) with the tool,
//!   the bound and the reason;
//! - the host: the notification [`HOST_TOOL_CALL_CUT_METHOD`], when the
//!   bridge to the host can carry one, with the id of the call it no longer
//!   has to answer;
//! - the agent: the `timeout` tool result. At the gateway's own limit its
//!   `data` names that limit ([`cut_outcome`]).
//!
//! A wait that is given up before any bound passed (the run was interrupted,
//! the gateway is stopping) is not a cut: nothing is logged and the host is
//! told nothing.

use std::time::Duration;

use async_trait::async_trait;
use meerkat_core::error::ToolError;
use meerkat_core::ops::ToolDispatchOutcome;
use meerkat_core::time_compat::Instant;
use meerkat_core::types::{ToolCallView, ToolResult};
use meerkat_core::{
    ContentBlock, ResolvedToolExecutionPlan, ToolDeadlineContributor, ToolDeadlineOwner,
    ToolDispatchContext,
};
use serde_json::{Value, json};

/// How long the gateway waits for the host's answer to one host tool call,
/// counted from the start of the call's dispatch. The gateway advertises it
/// to the host in the `accepted` answer of `meta/init`
/// (`host_tool_call_time_limit_ms`) and names what a call has left of it on
/// every `callback/call_tool` (`time_limit_ms`).
pub(crate) const HOST_TOOL_CALL_TIME_LIMIT: Duration = Duration::from_mins(2);

/// What follows the gateway's own cut before the agent loop's deadline for
/// the same call: the gateway contributes its limit plus this bound to the
/// call's deadline chain, so the loop's timer stands behind the gateway's
/// cut and never beside it. The cut's report and the dispatch's settlement
/// run inside it.
pub(crate) const HOST_TOOL_CALL_CUT_SETTLE_BOUND: Duration = Duration::from_secs(5);

/// The notification that tells the host one of its tool calls was cut.
pub(crate) const HOST_TOOL_CALL_CUT_METHOD: &str = "callback/call_tool/cut";

/// What the gateway's log line about a cut starts with.
pub(crate) const HOST_TOOL_CALL_CUT_LOG: &str = "host tool call cut";

/// Whose time bound ended a host tool call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HostToolCallCutReason {
    /// The gateway's own limit, [`HOST_TOOL_CALL_TIME_LIMIT`].
    HostToolCallTimeLimit,
    /// The tool timeout the operator configured for the agent:
    /// `tools.tool_timeouts.<tool>`, or `tools.default_timeout`.
    ToolTimeout,
    /// The session runs for a caller that stops waiting, and this is what
    /// that caller had left for the call.
    CallerWait,
    /// Another deadline of the call's dispatch.
    DispatchDeadline,
}

impl HostToolCallCutReason {
    /// The reason as the log line, the notification and the tool result
    /// name it.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::HostToolCallTimeLimit => "host_tool_call_time_limit",
            Self::ToolTimeout => "tool_timeout",
            Self::CallerWait => "caller_wait",
            Self::DispatchDeadline => "dispatch_deadline",
        }
    }

    /// The reason of a cut at the deadline `owner` contributed to the
    /// call's dispatch.
    const fn of_deadline_owner(owner: ToolDeadlineOwner) -> Self {
        match owner {
            ToolDeadlineOwner::CoreToolDispatch => Self::ToolTimeout,
            ToolDeadlineOwner::DirectCaller => Self::CallerWait,
            _ => Self::DispatchDeadline,
        }
    }
}

/// One cut: whose bound ended the call, and the bound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HostToolCallCut {
    pub(crate) reason: HostToolCallCutReason,
    pub(crate) limit: Duration,
}

impl HostToolCallCut {
    /// The bound in milliseconds, as every party is told it.
    pub(crate) fn limit_ms(&self) -> u64 {
        duration_ms(self.limit)
    }
}

fn duration_ms(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

/// The deadline the gateway contributes to the chain of a host tool call:
/// its limit and the settle bound after it.
pub(crate) fn deadline_contributor() -> ToolDeadlineContributor {
    ToolDeadlineContributor::finite(
        ToolDeadlineOwner::ToolInternal,
        HOST_TOOL_CALL_TIME_LIMIT.saturating_add(HOST_TOOL_CALL_CUT_SETTLE_BOUND),
    )
}

/// The time bounds of one host tool call: when its dispatch started, the
/// gateway's own limit, and the deadline of its dispatch that ends it
/// before the gateway's contribution would, when it has one.
#[derive(Debug, Clone, Copy)]
pub(crate) struct HostToolCallBounds {
    started: Instant,
    limit: Duration,
    outside: Option<HostToolCallCut>,
}

impl HostToolCallBounds {
    /// The bounds of a call dispatched under its resolved `plan`: the
    /// gateway's limit, and the deadline the agent loop enforces for the
    /// call when that is not the gateway's own contribution.
    pub(crate) fn of_plan(context: &ToolDispatchContext, plan: &ResolvedToolExecutionPlan) -> Self {
        let own = deadline_contributor().timeout();
        let outside = plan
            .effective_timeout()
            .filter(|enforced| own.is_none_or(|own| *enforced < own))
            .map(|enforced| HostToolCallCut {
                reason: plan
                    .deadlines()
                    .contributors()
                    .iter()
                    .find(|contributor| contributor.timeout() == Some(enforced))
                    .map_or(HostToolCallCutReason::DispatchDeadline, |contributor| {
                        HostToolCallCutReason::of_deadline_owner(contributor.owner())
                    }),
                limit: enforced,
            });
        Self {
            started: context.dispatch_started().unwrap_or_else(Instant::now),
            limit: HOST_TOOL_CALL_TIME_LIMIT,
            outside,
        }
    }

    /// The bounds of a call dispatched without a resolved plan: the
    /// gateway's limit alone, from the start of the dispatch when `context`
    /// says it and from now otherwise.
    pub(crate) fn of_limit(context: Option<&ToolDispatchContext>) -> Self {
        Self {
            started: context
                .and_then(ToolDispatchContext::dispatch_started)
                .unwrap_or_else(Instant::now),
            limit: HOST_TOOL_CALL_TIME_LIMIT,
            outside: None,
        }
    }

    /// How long the gateway itself still waits: what its limit leaves of
    /// the call.
    pub(crate) fn own_wait(&self) -> Duration {
        self.limit.saturating_sub(self.started.elapsed())
    }

    /// The cut the gateway makes at its own limit.
    pub(crate) fn own_cut(&self) -> HostToolCallCut {
        HostToolCallCut {
            reason: HostToolCallCutReason::HostToolCallTimeLimit,
            limit: self.limit,
        }
    }

    /// What the call has left at this moment, in milliseconds, as the host
    /// is told with the call: the narrowest of its bounds less what the
    /// call has used, and at least one.
    pub(crate) fn time_left_ms(&self) -> u64 {
        let bound = self
            .outside
            .map_or(self.limit, |outside| outside.limit.min(self.limit));
        duration_ms(bound.saturating_sub(self.started.elapsed())).max(1)
    }

    /// The bound that has ended the call when its wait is given up at this
    /// moment without an answer and without the gateway's own cut: the
    /// deadline of its dispatch, once that has passed, or the gateway's
    /// limit once its contribution to the chain has. `None` while no bound
    /// has passed: the wait was given up for another cause.
    fn passed(&self) -> Option<HostToolCallCut> {
        let waited = self.started.elapsed();
        match self.outside {
            Some(outside) if waited >= outside.limit => Some(outside),
            _ if waited >= self.limit.saturating_add(HOST_TOOL_CALL_CUT_SETTLE_BOUND) => {
                Some(self.own_cut())
            }
            _ => None,
        }
    }
}

/// How one host tool call failed.
#[derive(Debug)]
pub(crate) enum HostToolCallFailure {
    /// The gateway ended the wait at its own limit.
    Cut(HostToolCallCut),
    /// The host answered the call with an error: its message.
    HostAnswered(String),
    /// The call did not complete: what its bridge says of it.
    Bridge(String),
}

impl std::fmt::Display for HostToolCallFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cut(cut) => write!(
                formatter,
                "the host did not answer within the {} ms the call had ({})",
                cut.limit_ms(),
                cut.reason.as_str()
            ),
            Self::HostAnswered(message) => write!(formatter, "callback error: {message}"),
            Self::Bridge(detail) => formatter.write_str(detail),
        }
    }
}

/// The bridge to an SDK host that can tell the host of a cut.
#[async_trait]
pub(crate) trait HostToolCalls: Send + Sync {
    /// Send one `callback/call_tool` for `tool` of the build `scope_id` and
    /// wait for the host's answer within `bounds`. The request names what
    /// the call has left; a cut is logged and the host is told of it.
    async fn call_host_tool(
        &self,
        scope_id: &str,
        tool: &str,
        params: Value,
        bounds: HostToolCallBounds,
    ) -> Result<Value, HostToolCallFailure>;
}

/// What a watch needs of the bridge that carries the call.
pub(crate) trait HostToolCallChannel: Send {
    /// Tell the host the call was cut, without waiting. Whether the
    /// notification was handed to the host's channel, or follows as soon as
    /// that channel has room.
    fn tell_cut(&self, scope_id: &str, tool: &str, cut: HostToolCallCut) -> bool;

    /// Give up what the bridge keeps for the call's answer, without
    /// waiting.
    fn give_up(&self);
}

/// A bridge that carries requests only: the host cannot be told of a cut.
pub(crate) struct RequestOnlyChannel;

impl HostToolCallChannel for RequestOnlyChannel {
    fn tell_cut(&self, _scope_id: &str, _tool: &str, _cut: HostToolCallCut) -> bool {
        false
    }

    fn give_up(&self) {}
}

/// Watches the wait for one host tool call's answer.
///
/// The wait ends in one of four ways, and the watch covers each exactly
/// once: the host answered or the bridge failed ([`Self::settled`]); the
/// gateway's own limit passed ([`Self::cut_at_own_limit`]); the wait was
/// given up after another bound of the call passed, which the watch reports
/// when it is dropped; or the wait was given up before any bound, which is
/// no cut. Whenever the wait ends without the host's answer, the bridge
/// gives up what it kept for it.
pub(crate) struct HostToolCallWatch<C: HostToolCallChannel> {
    channel: C,
    scope_id: String,
    tool: String,
    bounds: HostToolCallBounds,
    state: WatchState,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WatchState {
    /// No answer yet, and nothing reported.
    Waiting,
    /// A cut was reported; the bridge still keeps the call's answer slot.
    Reported,
    /// The wait ended and the bridge keeps nothing for the call.
    Settled,
}

impl<C: HostToolCallChannel> HostToolCallWatch<C> {
    pub(crate) fn new(channel: C, scope_id: &str, tool: &str, bounds: HostToolCallBounds) -> Self {
        Self {
            channel,
            scope_id: scope_id.to_string(),
            tool: tool.to_string(),
            bounds,
            state: WatchState::Waiting,
        }
    }

    /// The wait ended with the host's answer, or with a failure whose
    /// answer slot the bridge has already given up: nothing is reported.
    pub(crate) fn settled(mut self) {
        self.state = WatchState::Settled;
    }

    /// The gateway's own limit passed without an answer: report the cut and
    /// return it. Nothing here waits, so the report cannot be interrupted.
    pub(crate) fn cut_at_own_limit(mut self) -> HostToolCallCut {
        let cut = self.bounds.own_cut();
        self.report(cut);
        cut
    }

    fn report(&mut self, cut: HostToolCallCut) {
        let host_told = self.channel.tell_cut(&self.scope_id, &self.tool, cut);
        tracing::warn!(
            tool = %self.tool,
            limit_ms = cut.limit_ms(),
            reason = %cut.reason.as_str(),
            scope_id = %self.scope_id,
            host_told,
            "{HOST_TOOL_CALL_CUT_LOG}: the gateway stopped waiting for the host's answer at a \
             time bound of the call"
        );
        self.state = WatchState::Reported;
    }
}

impl<C: HostToolCallChannel> Drop for HostToolCallWatch<C> {
    fn drop(&mut self) {
        if self.state == WatchState::Waiting
            && let Some(cut) = self.bounds.passed()
        {
            self.report(cut);
        }
        if self.state != WatchState::Settled {
            self.channel.give_up();
        }
    }
}

/// The notification that tells the host the call `callback_id` was cut.
pub(crate) fn cut_notification(
    callback_id: &str,
    scope_id: &str,
    tool: &str,
    cut: HostToolCallCut,
) -> Value {
    json!({
        "jsonrpc": "2.0",
        "method": HOST_TOOL_CALL_CUT_METHOD,
        "params": {
            "callback_id": callback_id,
            "scope_id": scope_id,
            "tool": tool,
            "reason": cut.reason.as_str(),
            "limit_ms": cut.limit_ms(),
        },
    })
}

/// [`HostToolCalls::call_host_tool`] over a bridge that carries requests
/// only: the same bounds, the same log line and the same result for the
/// agent, and a host that is not told.
pub(crate) async fn call_over_request_only_bridge(
    bridge: &dyn crate::identity_first::gateway_bridges::CallbackBridge,
    scope_id: &str,
    tool: &str,
    mut params: Value,
    bounds: HostToolCallBounds,
) -> Result<Value, HostToolCallFailure> {
    params["time_limit_ms"] = json!(bounds.time_left_ms());
    let watch = HostToolCallWatch::new(RequestOnlyChannel, scope_id, tool, bounds);
    match tokio::time::timeout(bounds.own_wait(), bridge.call("callback/call_tool", params)).await {
        Ok(answer) => {
            watch.settled();
            answer.map_err(HostToolCallFailure::Bridge)
        }
        Err(_) => Err(HostToolCallFailure::Cut(watch.cut_at_own_limit())),
    }
}

/// The agent's tool result for a call the gateway cut at its own limit.
///
/// It is the tool timeout the agent loop itself reports, with the same code
/// and message and the same `tool_execution_timed_out` event, and it adds
/// what the loop's timeout cannot carry: `data` with the kind of the bound
/// and the bound, so the agent is told the gateway's limit ended the call
/// and not the tool.
pub(crate) fn cut_outcome(call: ToolCallView<'_>, cut: HostToolCallCut) -> ToolDispatchOutcome {
    let timeout = ToolError::timeout(call.name, cut.limit_ms());
    let mut payload = timeout.to_error_payload();
    payload["data"] = json!({
        "kind": cut.reason.as_str(),
        "limit_ms": cut.limit_ms(),
    });
    let mut outcome = meerkat_core::ops::terminal_tool_outcome_for_error(call.id, timeout);
    outcome.result.content = vec![ContentBlock::Text {
        text: payload.to_string(),
    }];
    outcome
}

/// The agent's tool result for a host tool call that failed.
pub(crate) fn failure_outcome(
    call: ToolCallView<'_>,
    failure: HostToolCallFailure,
) -> ToolDispatchOutcome {
    match failure {
        HostToolCallFailure::Cut(cut) => cut_outcome(call, cut),
        failure => ToolResult::new(
            call.id.to_string(),
            format!("Tool execution failed: {failure}"),
            true,
        )
        .into(),
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod tests;
