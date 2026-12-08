//! Rows of the time bounds of a host tool call: which bound is the call's,
//! what a watch reports when its wait ends, and what the agent is given.

use std::sync::{Arc, Mutex};

use meerkat_core::{ToolDeadlineChain, ToolExecutionContract};

use super::*;

fn plan_of(contributors: Vec<ToolDeadlineContributor>) -> ResolvedToolExecutionPlan {
    ToolExecutionContract::default()
        .resolve_default(
            ToolDeadlineChain::new(contributors)
                .expect("deadline chain")
                .with_contributor(deadline_contributor())
                .expect("deadline chain"),
        )
        .expect("execution plan")
}

fn started_ago(ago: Duration) -> ToolDispatchContext {
    ToolDispatchContext::default().with_dispatch_started(
        Instant::now()
            .checked_sub(ago)
            .expect("an instant before now"),
    )
}

/// Records what a watch tells its bridge.
#[derive(Clone, Default)]
struct Recorded(Arc<Mutex<(Vec<HostToolCallCut>, usize)>>);

impl Recorded {
    fn cuts(&self) -> Vec<HostToolCallCut> {
        self.0.lock().unwrap().0.clone()
    }

    fn given_up(&self) -> usize {
        self.0.lock().unwrap().1
    }
}

impl HostToolCallChannel for Recorded {
    fn tell_cut(&self, _scope_id: &str, _tool: &str, cut: HostToolCallCut) -> bool {
        self.0.lock().unwrap().0.push(cut);
        true
    }

    fn give_up(&self) {
        self.0.lock().unwrap().1 += 1;
    }
}

/// The gateway contributes its limit and the settle bound to the chain,
/// and the default tool timeout does not narrow the call: the gateway's
/// own limit is the call's bound.
#[test]
fn the_gateways_limit_bounds_a_call_under_the_default_tool_timeout() {
    let plan = plan_of(vec![ToolDeadlineContributor::finite(
        ToolDeadlineOwner::CoreToolDispatch,
        Duration::from_mins(10),
    )]);
    assert_eq!(
        plan.effective_timeout(),
        Some(HOST_TOOL_CALL_TIME_LIMIT + HOST_TOOL_CALL_CUT_SETTLE_BOUND),
        "the loop's deadline stands behind the gateway's limit"
    );
    let bounds = HostToolCallBounds::of_plan(&started_ago(Duration::from_secs(1)), &plan);
    assert_eq!(bounds.outside, None);
    assert_eq!(
        bounds.own_cut(),
        HostToolCallCut {
            reason: HostToolCallCutReason::HostToolCallTimeLimit,
            limit: HOST_TOOL_CALL_TIME_LIMIT,
        }
    );
    let left = bounds.time_left_ms();
    assert!(
        (118_000..=119_000).contains(&left),
        "the limit less the second the call has used: {left}"
    );
    assert!(bounds.own_wait() <= Duration::from_secs(119));
    assert_eq!(bounds.passed(), None, "no bound has passed");
}

/// An operator's shorter tool timeout is the call's bound: the host is
/// told that bound with the call, and a wait given up once it passed is
/// a cut by the tool timeout.
#[test]
fn an_operators_shorter_tool_timeout_is_the_calls_bound() {
    let plan = plan_of(vec![ToolDeadlineContributor::per_tool_override(
        ToolDeadlineOwner::CoreToolDispatch,
        Duration::from_secs(2),
    )]);
    let fresh = HostToolCallBounds::of_plan(&started_ago(Duration::ZERO), &plan);
    assert!(fresh.time_left_ms() <= 2_000);
    assert_eq!(fresh.passed(), None);
    let passed = HostToolCallBounds::of_plan(&started_ago(Duration::from_secs(3)), &plan);
    assert_eq!(
        passed.passed(),
        Some(HostToolCallCut {
            reason: HostToolCallCutReason::ToolTimeout,
            limit: Duration::from_secs(2),
        })
    );
    assert_eq!(passed.time_left_ms(), 1, "never zero");
}

/// What a waiting caller has left is told apart from the tool timeout.
#[test]
fn a_callers_bound_is_its_own_reason() {
    let plan = plan_of(vec![
        ToolDeadlineContributor::finite(
            ToolDeadlineOwner::CoreToolDispatch,
            Duration::from_mins(10),
        ),
        ToolDeadlineContributor::finite(ToolDeadlineOwner::DirectCaller, Duration::from_secs(40)),
    ]);
    let bounds = HostToolCallBounds::of_plan(&started_ago(Duration::from_secs(41)), &plan);
    assert_eq!(
        bounds.passed(),
        Some(HostToolCallCut {
            reason: HostToolCallCutReason::CallerWait,
            limit: Duration::from_secs(40),
        })
    );
}

/// A watch that is dropped while it waits reports a bound that has
/// passed, once, and tells the bridge to give the call up; one dropped
/// before any bound reports nothing and still gives the call up.
#[test]
fn a_dropped_watch_reports_only_a_bound_that_passed() {
    let plan = plan_of(vec![ToolDeadlineContributor::per_tool_override(
        ToolDeadlineOwner::CoreToolDispatch,
        Duration::from_secs(2),
    )]);
    let cut = Recorded::default();
    drop(HostToolCallWatch::new(
        cut.clone(),
        "build-1",
        "slow",
        HostToolCallBounds::of_plan(&started_ago(Duration::from_secs(3)), &plan),
    ));
    assert_eq!(
        cut.cuts(),
        [HostToolCallCut {
            reason: HostToolCallCutReason::ToolTimeout,
            limit: Duration::from_secs(2),
        }]
    );
    assert_eq!(cut.given_up(), 1);

    let abandoned = Recorded::default();
    drop(HostToolCallWatch::new(
        abandoned.clone(),
        "build-1",
        "slow",
        HostToolCallBounds::of_plan(&started_ago(Duration::ZERO), &plan),
    ));
    assert!(
        abandoned.cuts().is_empty(),
        "a wait given up early is no cut"
    );
    assert_eq!(abandoned.given_up(), 1);
}

/// The gateway's own cut is reported once and gives the call up once;
/// an answered call reports nothing and keeps nothing to give up.
#[test]
fn the_own_cut_is_reported_once_and_an_answer_is_not_a_cut() {
    let bounds = HostToolCallBounds::of_limit(None);
    let cut = Recorded::default();
    let made = HostToolCallWatch::new(cut.clone(), "build-1", "slow", bounds).cut_at_own_limit();
    assert_eq!(made, bounds.own_cut());
    assert_eq!(cut.cuts(), [bounds.own_cut()]);
    assert_eq!(cut.given_up(), 1);

    let answered = Recorded::default();
    HostToolCallWatch::new(answered.clone(), "build-1", "slow", bounds).settled();
    assert!(answered.cuts().is_empty());
    assert_eq!(answered.given_up(), 0);
}

/// The agent's result for the gateway's own cut is the loop's tool
/// timeout, classified as one, with the limit named in `data`.
#[test]
fn the_cut_outcome_is_a_tool_timeout_that_names_the_limit() {
    let args = serde_json::value::RawValue::from_string("{}".to_string()).expect("arguments");
    let call = ToolCallView {
        id: "call-1",
        name: "slow",
        args: &args,
    };
    let outcome = cut_outcome(call, HostToolCallBounds::of_limit(None).own_cut());
    assert!(outcome.is_runtime_tool_timeout());
    assert!(outcome.result.is_error);
    assert_eq!(outcome.result.tool_use_id, "call-1");
    let [ContentBlock::Text { text }] = outcome.result.content.as_slice() else {
        panic!("one text block: {:?}", outcome.result.content);
    };
    assert_eq!(
        serde_json::from_str::<Value>(text).expect("a JSON document"),
        json!({
            "error": "timeout",
            "message": "Tool 'slow' timed out after 120000ms",
            "data": { "kind": "host_tool_call_time_limit", "limit_ms": 120_000 },
        })
    );
}

/// Every other failure keeps the text it had.
#[test]
fn other_failures_keep_their_text() {
    let args = serde_json::value::RawValue::from_string("{}".to_string()).expect("arguments");
    let call = ToolCallView {
        id: "call-1",
        name: "slow",
        args: &args,
    };
    for (failure, text) in [
        (
            HostToolCallFailure::HostAnswered("no such tool".to_string()),
            "Tool execution failed: callback error: no such tool",
        ),
        (
            HostToolCallFailure::Bridge("callback transport closed".to_string()),
            "Tool execution failed: callback transport closed",
        ),
    ] {
        let outcome = failure_outcome(call, failure);
        assert!(!outcome.is_runtime_tool_timeout());
        assert!(outcome.result.is_error);
        assert_eq!(
            outcome.result.content,
            [ContentBlock::Text {
                text: text.to_string()
            }]
        );
    }
}

/// The notification names the call, its build, the tool, the reason and
/// the bound.
#[test]
fn the_notification_names_the_call_and_the_bound() {
    assert_eq!(
        cut_notification(
            "cb-7",
            "build-1",
            "slow",
            HostToolCallBounds::of_limit(None).own_cut()
        ),
        json!({
            "jsonrpc": "2.0",
            "method": "callback/call_tool/cut",
            "params": {
                "callback_id": "cb-7",
                "scope_id": "build-1",
                "tool": "slow",
                "reason": "host_tool_call_time_limit",
                "limit_ms": 120_000,
            },
        })
    );
}
