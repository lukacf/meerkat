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

/// A bridge that records what it is asked to send. It answers with
/// `answer`, and never answers when it has none: the host is still at work.
#[derive(Default)]
struct AskedBridge {
    asked: Mutex<Vec<(String, Value)>>,
    answer: Option<Value>,
}

impl AskedBridge {
    fn answering(answer: Value) -> Self {
        Self {
            asked: Mutex::default(),
            answer: Some(answer),
        }
    }

    fn asked(&self) -> Vec<(String, Value)> {
        self.asked.lock().unwrap().clone()
    }
}

#[async_trait]
impl crate::identity_first::gateway_bridges::CallbackBridge for AskedBridge {
    async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        self.asked
            .lock()
            .unwrap()
            .push((method.to_string(), params));
        match &self.answer {
            Some(answer) => Ok(answer.clone()),
            None => std::future::pending().await,
        }
    }
}

/// How long a row gives a call that has to end without waiting for the
/// host.
const WITHOUT_WAITING: Duration = Duration::from_secs(2);

/// A call can reach its bridge as its time ends: it waited for a dispatch
/// slot behind a call that ran into the same bound. With a millisecond left
/// of the gateway's limit it is not sent. The host is asked nothing, and
/// the call ends with the gateway's own cut.
#[tokio::test]
async fn a_call_with_a_millisecond_left_of_the_gateways_limit_is_not_sent() {
    let plan = plan_of(vec![ToolDeadlineContributor::finite(
        ToolDeadlineOwner::CoreToolDispatch,
        Duration::from_mins(10),
    )]);
    let bounds = HostToolCallBounds::of_plan(
        &started_ago(HOST_TOOL_CALL_TIME_LIMIT.saturating_sub(Duration::from_millis(1))),
        &plan,
    );
    let bridge = AskedBridge::default();
    let ended = tokio::time::timeout(
        WITHOUT_WAITING,
        call_over_request_only_bridge(&bridge, "build-1", "slow", json!({}), bounds),
    )
    .await;
    assert!(
        bridge.asked().is_empty(),
        "a call with a millisecond left of the gateway's limit was sent to the host: {:?}",
        bridge.asked()
    );
    assert!(
        matches!(&ended, Ok(Err(HostToolCallFailure::Cut(cut))) if *cut == bounds.own_cut()),
        "{ended:?}"
    );
}

/// The same under an operator's shorter tool timeout: with a millisecond
/// left of it the call is not sent, and it ends with the cut of that bound.
#[tokio::test]
async fn a_call_with_a_millisecond_left_of_an_operators_tool_timeout_is_not_sent() {
    let operator = Duration::from_secs(2);
    let plan = plan_of(vec![ToolDeadlineContributor::per_tool_override(
        ToolDeadlineOwner::CoreToolDispatch,
        operator,
    )]);
    let bounds = HostToolCallBounds::of_plan(
        &started_ago(operator.saturating_sub(Duration::from_millis(1))),
        &plan,
    );
    let bridge = AskedBridge::default();
    let ended = tokio::time::timeout(
        WITHOUT_WAITING,
        call_over_request_only_bridge(&bridge, "build-1", "slow", json!({}), bounds),
    )
    .await;
    assert!(
        bridge.asked().is_empty(),
        "a call with a millisecond left of the operator's tool timeout was sent to the host: {:?}",
        bridge.asked()
    );
    let tool_timeout = HostToolCallCut {
        reason: HostToolCallCutReason::ToolTimeout,
        limit: operator,
    };
    assert!(
        matches!(&ended, Ok(Err(HostToolCallFailure::Cut(cut))) if *cut == tool_timeout),
        "{ended:?}"
    );
}

/// A call with half its bound left is sent, under either kind of bound, and
/// names what it has left.
#[tokio::test]
async fn a_call_with_half_its_bound_left_is_sent() {
    for (contributor, bound) in [
        (
            ToolDeadlineContributor::finite(
                ToolDeadlineOwner::CoreToolDispatch,
                Duration::from_mins(10),
            ),
            HOST_TOOL_CALL_TIME_LIMIT,
        ),
        (
            ToolDeadlineContributor::per_tool_override(
                ToolDeadlineOwner::CoreToolDispatch,
                Duration::from_secs(2),
            ),
            Duration::from_secs(2),
        ),
    ] {
        let plan = plan_of(vec![contributor]);
        let bounds = HostToolCallBounds::of_plan(&started_ago(bound / 2), &plan);
        let bridge = AskedBridge::answering(json!({"content": "done"}));
        let answer =
            call_over_request_only_bridge(&bridge, "build-1", "slow", json!({}), bounds).await;
        assert!(
            matches!(&answer, Ok(value) if *value == json!({"content": "done"})),
            "{answer:?}"
        );
        let asked = bridge.asked();
        let [(method, params)] = asked.as_slice() else {
            panic!("one request to the host: {asked:?}");
        };
        assert_eq!(method, "callback/call_tool");
        let half = duration_ms(bound / 2);
        let left = params["time_limit_ms"].as_u64().expect("time_limit_ms");
        assert!(
            (half - half / 4..=half).contains(&left),
            "the call names about half of its {bound:?} bound: {left} ms"
        );
    }
}

/// What a call must have left of a bound to be sent: one second, and a
/// tenth of a bound shorter than ten seconds, so that a short operator
/// timeout stays usable.
#[test]
fn the_floor_is_a_second_or_a_tenth_of_a_shorter_bound() {
    for (bound, floor) in [
        (HOST_TOOL_CALL_TIME_LIMIT, Duration::from_secs(1)),
        (Duration::from_secs(10), Duration::from_secs(1)),
        (Duration::from_secs(2), Duration::from_millis(200)),
        (Duration::from_millis(500), Duration::from_millis(50)),
    ] {
        assert_eq!(send_floor(bound), floor, "{bound:?}");
    }
}

/// A fresh call under a 500 ms operator timeout is sent: the floor does not
/// close a short timeout.
#[tokio::test]
async fn a_fresh_call_under_a_short_operator_timeout_is_sent() {
    let plan = plan_of(vec![ToolDeadlineContributor::per_tool_override(
        ToolDeadlineOwner::CoreToolDispatch,
        Duration::from_millis(500),
    )]);
    let bounds = HostToolCallBounds::of_plan(&started_ago(Duration::ZERO), &plan);
    let bridge = AskedBridge::answering(json!({"content": "done"}));
    let answer = call_over_request_only_bridge(&bridge, "build-1", "slow", json!({}), bounds).await;
    assert!(answer.is_ok(), "{answer:?}");
    assert_eq!(bridge.asked().len(), 1);
}

/// The agent's result for a call that another bound than the gateway's limit
/// ended here is the plain tool timeout the agent loop gives for that bound:
/// classified as a timeout, with no `data`.
#[test]
fn the_cut_outcome_of_another_bound_is_the_plain_tool_timeout() {
    let args = serde_json::value::RawValue::from_string("{}".to_string()).expect("arguments");
    let call = ToolCallView {
        id: "call-1",
        name: "slow",
        args: &args,
    };
    let outcome = cut_outcome(
        call,
        HostToolCallCut {
            reason: HostToolCallCutReason::ToolTimeout,
            limit: Duration::from_secs(2),
        },
    );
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
            "message": "Tool 'slow' timed out after 2000ms",
        })
    );
}

/// A wait that ends with a failure of the bridge is no cut, whatever bound
/// has passed meanwhile: the watch reports nothing and gives the call up.
#[test]
fn a_bridge_failure_is_no_cut_even_after_a_bound_passed() {
    let plan = plan_of(vec![ToolDeadlineContributor::per_tool_override(
        ToolDeadlineOwner::CoreToolDispatch,
        Duration::from_secs(2),
    )]);
    let failed = Recorded::default();
    HostToolCallWatch::new(
        failed.clone(),
        "build-1",
        "slow",
        HostToolCallBounds::of_plan(&started_ago(Duration::from_secs(3)), &plan),
    )
    .failed();
    assert!(failed.cuts().is_empty(), "a bridge failure is no cut");
    assert_eq!(failed.given_up(), 1);
}
