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
//!
//! A call is sent only while it has time. One that reaches its bridge with
//! less than [`send_floor`] left of its narrowest bound is not sent
//! ([`cut_unsent`]): the agent is given the timeout of that bound and the
//! operator's line is written, and the host, which never saw the call, is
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

/// What a host tool call must have left of a time bound of ten seconds or
/// more to be sent to the host; a shorter bound asks for less
/// ([`send_floor`]).
pub(crate) const HOST_TOOL_CALL_SEND_FLOOR: Duration = Duration::from_secs(1);

/// The share of a time bound that [`send_floor`] never exceeds: a tenth.
const HOST_TOOL_CALL_SEND_FLOOR_SHARE: u32 = 10;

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

/// What a host tool call must have left of the time bound `bound` to be
/// sent to the host: one second, or a tenth of the bound where that is
/// less.
///
/// A call's time counts from the dispatch of the agent's call, the wait for
/// a dispatch slot included. A call that waits for its slot behind calls
/// that run into the same bound gets the slot as its own time ends, and
/// reaches its bridge with a moment left. Sent then, the host would start a
/// handler for a call whose timeout the agent is given in the same moment.
/// One second is far longer than that moment and shorter than any handler
/// is worth starting for. The tenth keeps a short operator timeout usable:
/// a tool with a 500 ms timeout is still sent with 50 ms left.
pub(crate) fn send_floor(bound: Duration) -> Duration {
    HOST_TOOL_CALL_SEND_FLOOR.min(bound / HOST_TOOL_CALL_SEND_FLOOR_SHARE)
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

    /// The narrowest bound of the call: the deadline of its dispatch where
    /// that ends the call before the gateway's limit does, and the
    /// gateway's limit otherwise.
    fn narrowest(&self) -> HostToolCallCut {
        match self.outside {
            Some(outside) if outside.limit < self.limit => outside,
            _ => self.own_cut(),
        }
    }

    /// What the call has left at this moment, in milliseconds, as the host
    /// is told with the call: the narrowest of its bounds less what the
    /// call has used, and at least one.
    pub(crate) fn time_left_ms(&self) -> u64 {
        duration_ms(
            self.narrowest()
                .limit
                .saturating_sub(self.started.elapsed()),
        )
        .max(1)
    }

    /// The cut of a call that has less than [`send_floor`] left of its
    /// narrowest bound at this moment: such a call is not sent. `None`
    /// while the call has the time to be sent.
    pub(crate) fn unsendable(&self) -> Option<HostToolCallCut> {
        let narrowest = self.narrowest();
        let left = narrowest.limit.saturating_sub(self.started.elapsed());
        (left < send_floor(narrowest.limit)).then_some(narrowest)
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
    /// A time bound of the call ended it at the gateway: the gateway's own
    /// limit ended the wait, or the call had too little left of its
    /// narrowest bound to be sent.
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
    /// wait for the host's answer within `bounds`. A call that has too
    /// little time left is not sent: [`cut_unsent`] is the first thing an
    /// implementation asks. The request names what the call has left; a cut
    /// is logged and the host is told of it.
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
    /// that channel has room. A notification that finds no room within the
    /// bridge's own bound is dropped, and the bridge logs that.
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
/// The wait ends in one of five ways, and the watch covers each exactly
/// once: the host answered ([`Self::settled`]); the bridge failed, which is
/// no cut ([`Self::failed`]); the gateway's own limit passed
/// ([`Self::cut_at_own_limit`]); the wait was given up after another bound
/// of the call passed, which the watch reports when it is dropped; or the
/// wait was given up before any bound, which is no cut. Whenever the wait
/// ends without the host's answer, the bridge gives up what it kept for it.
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
    /// The wait's end is accounted for, as a cut that was reported or as a
    /// failure that is none; the bridge still keeps the call's answer slot.
    Ended,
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

    /// The wait ended with a failure of the bridge, which is no cut, while
    /// the bridge may still keep the call's answer slot: nothing is
    /// reported, whatever bound has passed meanwhile, and the slot is given
    /// up.
    pub(crate) fn failed(mut self) {
        self.state = WatchState::Ended;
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
        self.state = WatchState::Ended;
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

/// What a bridge asks first of a call: the cut of a call that is not sent,
/// because it reached the bridge with less than [`send_floor`] left of its
/// narrowest bound. The operator's line is written here. The host never
/// sees such a call, so it is told nothing and the bridge keeps nothing for
/// it. `None` for a call the bridge goes on to send.
pub(crate) fn cut_unsent(
    scope_id: &str,
    tool: &str,
    bounds: &HostToolCallBounds,
) -> Option<HostToolCallCut> {
    let cut = bounds.unsendable()?;
    tracing::warn!(
        tool = %tool,
        limit_ms = cut.limit_ms(),
        reason = %cut.reason.as_str(),
        scope_id = %scope_id,
        host_told = false,
        floor_ms = duration_ms(send_floor(cut.limit)),
        "{HOST_TOOL_CALL_CUT_LOG}: the call was not sent to the host, because it reached the \
         host's bridge with less than the floor left of its time bound"
    );
    Some(cut)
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
/// only: the same bounds, the same floor, the same log line and the same
/// result for the agent, and a host that is not told.
pub(crate) async fn call_over_request_only_bridge(
    bridge: &dyn crate::identity_first::gateway_bridges::CallbackBridge,
    scope_id: &str,
    tool: &str,
    mut params: Value,
    bounds: HostToolCallBounds,
) -> Result<Value, HostToolCallFailure> {
    if let Some(cut) = cut_unsent(scope_id, tool, &bounds) {
        return Err(HostToolCallFailure::Cut(cut));
    }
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

/// The agent's tool result for a call a time bound ended at the gateway.
///
/// It is the tool timeout the agent loop itself reports for that bound,
/// with the same code and message and the same `tool_execution_timed_out`
/// event. At the gateway's own limit it adds what the loop's timeout cannot
/// carry: `data` with the kind of the bound and the bound, so the agent is
/// told the gateway's limit ended the call and not the tool. A call that
/// another bound ended here, one not sent for want of time under an
/// operator's tool timeout, is given the plain timeout the loop gives for
/// that bound.
pub(crate) fn cut_outcome(call: ToolCallView<'_>, cut: HostToolCallCut) -> ToolDispatchOutcome {
    let timeout = ToolError::timeout(call.name, cut.limit_ms());
    if cut.reason != HostToolCallCutReason::HostToolCallTimeLimit {
        return meerkat_core::ops::terminal_tool_outcome_for_error(call.id, timeout);
    }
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
