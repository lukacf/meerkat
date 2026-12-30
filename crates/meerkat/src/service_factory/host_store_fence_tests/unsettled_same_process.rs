//! A round commit left unsettled, then an interrupted writer, end to end in
//! one process. A real native agent runs a queued prompt over the store
//! checkpointer of a host store realm. Its first round commits; the store
//! then answers the first commit of its second round `Indeterminate`, and
//! every retry of that batch and every head read `Unavailable`. The settle
//! ends at its retry budget, typed, the runtime's scope is poisoned, the
//! checkpoint answers the teardown class and the input's waiter is told it
//! stays queued. The process lives on. Its writer is then interrupted: its
//! renews fail, so its window closes and it stops. The store answers again
//! and the writer re-acquires its fence with a higher token: from then on
//! the unsettled batch's outcome is final. The same process opens the
//! session again from what the store holds. Its read of the committed
//! session recovers the runtime's scope. It reloads the session's
//! registration, which has waited for a reload since its own discard was
//! refused while the scope was poisoned. And it materializes the session,
//! as a restart does: the registration resumes the run from the last round
//! commit the store holds, and the run completes once. Before, the
//! runtime's scope refused every call until the process was restarted.
//!
//! The rows reload the registration themselves
//! ([`Process::reload_a_waiting_registration`]), as the host that owns a
//! registration does. A materialization takes an existing registration as
//! it is, so a session opened again through it alone is refused for as long
//! as its registration waits for a reload.

use super::unsettled_restart::{Durable, Process};
use super::*;

/// The call id of the run's second round, whose first commit the store
/// leaves unsettled.
const SECOND_ROUND: &str = "probe-round-2";

/// Run a queued prompt until its second round's first commit is unsettled
/// past its budget (the store applied it when `applied`), interrupt the
/// writer until it stops, let the store answer again, wait for the writer's
/// re-acquire, and open the session again in the same process. `resumed` is
/// what the model answers the resumed run before its closing text. Returns
/// the process and the session.
async fn unsettled_then_interrupted(
    applied: bool,
    resumed: &[ModelStep],
) -> (Process, meerkat_core::SessionId, Arc<Durable>) {
    let durable = Durable::new();
    let mut script = vec![
        ModelStep::Tools,
        ModelStep::NamedTools(SECOND_ROUND, Some(applied)),
    ];
    script.extend_from_slice(resumed);
    let process = Process::open(&durable, AcquireMode::Exclusive, script).await;
    let session_id = process.materialize(meerkat_core::Session::new()).await;
    let (_, completion) = process
        .machine
        .accept_input_with_completion(
            &session_id,
            Input::Prompt(PromptInput::new("probe once", None)),
        )
        .await
        .expect("the runtime accepts the prompt");
    let completion = completion.expect("a completion waiter");
    let answer = tokio::time::timeout(ANSWER_DEADLINE, completion.wait())
        .await
        .ok()
        .map(|answer| format!("{answer:?}"));
    assert!(
        answer
            .as_deref()
            .is_some_and(|answer| answer.starts_with("Err(RequeuedAcrossStop")),
        "the waiter is told its input stays queued: {answer:?}"
    );
    let poisoned_by = tokio::time::Instant::now() + ANSWER_DEADLINE;
    while process.realm.poisoned_scopes().is_empty() && tokio::time::Instant::now() < poisoned_by {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let poisoned = process.realm.poisoned_scopes();
    assert!(
        matches!(poisoned.as_slice(), [scope] if scope.id.to_string().starts_with("rt:")),
        "the runtime's scope alone is poisoned, by the unsettled batch: {poisoned:?}"
    );
    assert!(
        process.realm.realm_poisoned().is_none(),
        "the realm keeps its fence: {:?}",
        process.realm.realm_poisoned()
    );
    // The writer is interrupted: its renews fail until its window closes.
    durable.control.fail_renews.store(true, Ordering::SeqCst);
    let stopped_by = tokio::time::Instant::now() + STOP_DEADLINE;
    while process.realm.lease_is_live() && tokio::time::Instant::now() < stopped_by {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        !process.realm.lease_is_live(),
        "the interrupted writer stopped"
    );
    // The store answers again, and the writer re-acquires.
    durable.control.settle_nothing();
    durable.control.fail_renews.store(false, Ordering::SeqCst);
    let resumed_by = tokio::time::Instant::now() + STOP_DEADLINE;
    while !process.realm.lease_is_live() && tokio::time::Instant::now() < resumed_by {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        process.realm.lease_is_live(),
        "the writer re-acquired its fence"
    );
    assert!(
        process.realm.realm_poisoned().is_none(),
        "no other writer was met: {:?}",
        process.realm.realm_poisoned()
    );
    (process, session_id, durable)
}

/// The same process opens the session again from what the store holds: it
/// reads the committed session, which recovers the runtime's scope, reloads
/// the registration that waits for a reload, and materializes the session.
async fn open_again(process: &Process, session_id: &meerkat_core::SessionId) {
    let session = process
        .service
        .load_authoritative_session(session_id)
        .await
        .expect("the same process reads the committed session once its writer re-acquired")
        .expect("the session is committed");
    process.reload_a_waiting_registration(session_id).await;
    process.materialize(session).await;
}

/// What the first process of the restart twin did before it ended.
#[derive(Debug)]
struct RelayedOnce {
    session_id: meerkat_core::SessionId,
    /// The input's waiter's answer, in `Debug` form, when one came.
    answer: Option<String>,
    /// Each poisoned scope.
    poisoned: Vec<String>,
}

/// The first process of the restart twin, on a runtime of its own: the run's
/// round commits, its call of `relay` runs, and the store leaves the round's
/// second commit unsettled and applies nothing of it. It reports once the
/// input's waiter is answered and the poison is in place, then lives on until
/// its runtime is shut down.
async fn relay_then_unsettled(
    durable: Arc<Durable>,
    report: tokio::sync::oneshot::Sender<RelayedOnce>,
) {
    let process = Process::open(
        &durable,
        AcquireMode::Exclusive,
        vec![ModelStep::Relay(RELAY_ROUND)],
    )
    .await;
    let session_id = process.materialize(meerkat_core::Session::new()).await;
    let (_, completion) = process
        .machine
        .accept_input_with_completion(
            &session_id,
            Input::Prompt(PromptInput::new("relay once", None)),
        )
        .await
        .expect("the runtime accepts the prompt");
    let completion = completion.expect("a completion waiter");
    let running_by = tokio::time::Instant::now() + ANSWER_DEADLINE;
    while durable.control.relayed.load(Ordering::SeqCst) == 0
        && tokio::time::Instant::now() < running_by
    {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    durable.control.unsettle_next_commit(false);
    durable.control.tool_release.notify_one();
    let answer = tokio::time::timeout(ANSWER_DEADLINE, completion.wait())
        .await
        .ok()
        .map(|answer| format!("{answer:?}"));
    let poisoned_by = tokio::time::Instant::now() + ANSWER_DEADLINE;
    while process.realm.poisoned_scopes().is_empty() && tokio::time::Instant::now() < poisoned_by {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let _ = report.send(RelayedOnce {
        session_id,
        answer,
        poisoned: process
            .realm
            .poisoned_scopes()
            .into_iter()
            .map(|scope| scope.id.to_string())
            .collect(),
    });
    std::future::pending::<()>().await;
}

/// The restart twin of the same-process row for a call that may have run:
/// the same first process, ended as a crash ends it, and a restart over the
/// same store. The restart resumes the run from the round's first commit
/// under the same run id: the call is answered as one whose outcome is
/// unknown and is not run again, the model is told so and answers, and the
/// input is consumed once, by that run. What the restart gives here is what
/// the same process is expected to give once its writer re-acquired.
#[tokio::test]
async fn a_call_that_may_have_run_is_answered_uncertain_and_not_run_again_at_the_restart() {
    let durable = Durable::new();
    durable.control.relay_tool.store(true, Ordering::SeqCst);
    durable.control.tool_hold.store(true, Ordering::SeqCst);
    let first_runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("the first process's runtime");
    let (report, reported) = tokio::sync::oneshot::channel();
    drop(first_runtime.spawn(relay_then_unsettled(Arc::clone(&durable), report)));
    let first = tokio::time::timeout(TURN_DEADLINE, reported)
        .await
        .expect("the first process reports")
        .expect("the first process sends its report");
    // The crash: every task of the first process ends where it is.
    first_runtime.shutdown_background();
    assert_eq!(
        durable.control.relayed.load(Ordering::SeqCst),
        1,
        "the round's call ran in the first process: {first:?}"
    );
    assert!(
        first
            .answer
            .as_deref()
            .is_some_and(|answer| answer.starts_with("Err(RequeuedAcrossStop")),
        "the waiter is told its input stays queued: {first:?}"
    );
    assert!(
        matches!(first.poisoned.as_slice(), [scope] if scope.starts_with("rt:")),
        "the runtime's scope alone is poisoned, by the unsettled batch: {first:?}"
    );
    // The store answers again, and a restart opens the session.
    durable.control.settle_nothing();
    let second = Process::open(&durable, AcquireMode::Takeover, Vec::new()).await;
    let runtime_id = LogicalRuntimeId::for_session(&first.session_id);
    let tail_run = second
        .runtime_store
        .load_whole_blob_provisional_tail(&runtime_id)
        .await
        .expect("the restart reads the run's tail")
        .map(|tail| tail.authority().run_id().clone())
        .expect("the store holds the run's tail from its round's first commit");
    let session = second
        .service
        .load_authoritative_session(&first.session_id)
        .await
        .expect("read the committed session")
        .expect("the session is committed");
    second.materialize(session).await;
    let phases = wait_until_consumed(&second, &first.session_id).await;
    assert_eq!(
        phases,
        Some(vec![Some(InputLifecycleState::Consumed)]),
        "the resumed run completes, and its input is consumed once"
    );
    assert_eq!(
        durable.control.relayed.load(Ordering::SeqCst),
        1,
        "the call that may have run is not run again"
    );
    let requests = durable.control.model_requests();
    let last = requests.last().map(ToString::to_string).unwrap_or_default();
    assert!(
        last.contains(RELAY_ROUND) && last.contains("whether it was delivered is unknown"),
        "the model is told the call's outcome is unknown ({} requests): {last}",
        requests.len()
    );
    let rows = second
        .runtime_store
        .load_input_states(&runtime_id)
        .await
        .expect("the store serves the runtime");
    let applied_by: Vec<_> = rows
        .iter()
        .filter_map(|row| match row {
            InputStateRow::Decoded(stored) => stored.seed.last_run_id.clone(),
            _ => None,
        })
        .collect();
    assert_eq!(
        applied_by,
        vec![tail_run],
        "the one input was applied by the run that was resumed, under its own id"
    );
}

/// Wait, at most [`TURN_DEADLINE`], until the session's one input reads
/// consumed in the process's store; the last reading either way.
async fn wait_until_consumed(
    process: &Process,
    session_id: &meerkat_core::SessionId,
) -> Option<Vec<Option<InputLifecycleState>>> {
    let started = tokio::time::Instant::now();
    loop {
        let phases = input_phases_in(process.runtime_store.as_ref(), session_id).await;
        if phases.as_deref() == Some([Some(InputLifecycleState::Consumed)].as_slice())
            || started.elapsed() >= TURN_DEADLINE
        {
            return phases;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// The transcript of the completed run: the prompt and each round once.
fn each_round_once() -> Vec<String> {
    vec![
        "user probe once".to_string(),
        "assistant tool use".to_string(),
        "tool results".to_string(),
        "assistant tool use".to_string(),
        "tool results".to_string(),
        "assistant probed".to_string(),
    ]
}

/// The batch never landed: the store holds the run's tail from its first
/// round, and the same process resumes the run there once its writer
/// re-acquired. The resumed run asks for its second round again, runs that
/// round's call once, and completes; the input is consumed once and the
/// transcript holds each round once.
#[tokio::test]
async fn a_run_whose_round_commit_never_landed_resumes_in_the_same_process() {
    let (process, session_id, _durable) =
        unsettled_then_interrupted(false, &[ModelStep::NamedTools(SECOND_ROUND, None)]).await;
    open_again(&process, &session_id).await;
    let phases = wait_until_consumed(&process, &session_id).await;
    assert_eq!(
        phases,
        Some(vec![Some(InputLifecycleState::Consumed)]),
        "the resumed run completes, and its input is consumed once"
    );
    assert_eq!(
        process.client.requests.load(Ordering::SeqCst),
        4,
        "two rounds were asked before the interruption; the resumed run asks for its second \
         round again, then for the answer"
    );
    assert_eq!(
        process.tools.dispatched.load(Ordering::SeqCst),
        2,
        "the first round's call and the second round's call run once each"
    );
    assert_eq!(
        committed_rows_of(&process.service, &session_id).await,
        each_round_once(),
        "the prompt and each round are in the transcript once"
    );
}

/// The call id of the round whose call the row lets run before its result
/// is lost.
const RELAY_ROUND: &str = "relay-round-1";

/// A call that may have run is not run again. The run's one round asks for a
/// call of `relay`, a tool Core takes for one that sends to another agent.
/// The round's first commit lands and the call runs. The store leaves the
/// round's second commit, which carries the call's result, unsettled, and
/// applies nothing of it; the session is torn down and the waiter is told its
/// input stays queued. Once the interrupted writer re-acquired, the same
/// process resumes the run from the round's first commit, under the same run
/// id: the call is answered as one whose outcome is unknown and is not run
/// again, the model is told so and answers, and the input is consumed once,
/// by that run.
#[tokio::test]
async fn a_call_that_may_have_run_is_answered_uncertain_and_not_run_again_in_the_same_process() {
    let durable = Durable::new();
    durable.control.relay_tool.store(true, Ordering::SeqCst);
    durable.control.tool_hold.store(true, Ordering::SeqCst);
    let process = Process::open(
        &durable,
        AcquireMode::Exclusive,
        vec![ModelStep::Relay(RELAY_ROUND)],
    )
    .await;
    let session_id = process.materialize(meerkat_core::Session::new()).await;
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let (_, completion) = process
        .machine
        .accept_input_with_completion(
            &session_id,
            Input::Prompt(PromptInput::new("relay once", None)),
        )
        .await
        .expect("the runtime accepts the prompt");
    let completion = completion.expect("a completion waiter");
    // The round's first commit landed and its call runs.
    let running_by = tokio::time::Instant::now() + ANSWER_DEADLINE;
    while durable.control.relayed.load(Ordering::SeqCst) == 0
        && tokio::time::Instant::now() < running_by
    {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        durable.control.relayed.load(Ordering::SeqCst),
        1,
        "the round's call runs"
    );
    // The store leaves the round's second commit, the call's result,
    // unsettled, and applies nothing of it.
    durable.control.unsettle_next_commit(false);
    durable.control.tool_release.notify_one();
    let answer = tokio::time::timeout(ANSWER_DEADLINE, completion.wait())
        .await
        .ok()
        .map(|answer| format!("{answer:?}"));
    assert!(
        answer
            .as_deref()
            .is_some_and(|answer| answer.starts_with("Err(RequeuedAcrossStop")),
        "the waiter is told its input stays queued: {answer:?}"
    );
    let poisoned_by = tokio::time::Instant::now() + ANSWER_DEADLINE;
    while process.realm.poisoned_scopes().is_empty() && tokio::time::Instant::now() < poisoned_by {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let poisoned = process.realm.poisoned_scopes();
    assert!(
        matches!(poisoned.as_slice(), [scope] if scope.id.to_string().starts_with("rt:")),
        "the runtime's scope alone is poisoned, by the unsettled batch: {poisoned:?}"
    );
    // The writer is interrupted until it stops; the store answers again, and
    // the writer re-acquires.
    durable.control.fail_renews.store(true, Ordering::SeqCst);
    let stopped_by = tokio::time::Instant::now() + STOP_DEADLINE;
    while process.realm.lease_is_live() && tokio::time::Instant::now() < stopped_by {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        !process.realm.lease_is_live(),
        "the interrupted writer stopped"
    );
    durable.control.settle_nothing();
    durable.control.fail_renews.store(false, Ordering::SeqCst);
    let resumed_by = tokio::time::Instant::now() + STOP_DEADLINE;
    while !process.realm.lease_is_live() && tokio::time::Instant::now() < resumed_by {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        process.realm.lease_is_live() && process.realm.realm_poisoned().is_none(),
        "the writer re-acquired its fence and met no other writer: {:?}",
        process.realm.realm_poisoned()
    );
    // The same process opens the session again from what the store holds.
    let tail_run = process
        .runtime_store
        .load_whole_blob_provisional_tail(&runtime_id)
        .await
        .expect("the same process reads the run's tail once its writer re-acquired")
        .map(|tail| tail.authority().run_id().clone())
        .expect("the store holds the run's tail from its round's first commit");
    let session = process
        .service
        .load_authoritative_session(&session_id)
        .await
        .expect("the same process reads the committed session once its writer re-acquired")
        .expect("the session is committed");
    process.reload_a_waiting_registration(&session_id).await;
    process.materialize(session).await;
    let phases = wait_until_consumed(&process, &session_id).await;
    assert_eq!(
        phases,
        Some(vec![Some(InputLifecycleState::Consumed)]),
        "the resumed run completes, and its input is consumed once"
    );
    assert_eq!(
        durable.control.relayed.load(Ordering::SeqCst),
        1,
        "the call that may have run is not run again"
    );
    let requests = durable.control.model_requests();
    let last = requests.last().map(ToString::to_string).unwrap_or_default();
    assert!(
        last.contains(RELAY_ROUND) && last.contains("whether it was delivered is unknown"),
        "the model is told the call's outcome is unknown ({} requests): {last}",
        requests.len()
    );
    let rows = process
        .runtime_store
        .load_input_states(&runtime_id)
        .await
        .expect("the store serves the runtime");
    let applied_by: Vec<_> = rows
        .iter()
        .filter_map(|row| match row {
            InputStateRow::Decoded(stored) => stored.seed.last_run_id.clone(),
            _ => None,
        })
        .collect();
    assert_eq!(
        applied_by,
        vec![tail_run],
        "the one input was applied by the run that was resumed, under its own id"
    );
}

/// The batch landed: the store holds the run's tail from the second round's
/// first commit, and the same process resumes the run there once its writer
/// re-acquired, its second round's call not yet run. The resumed run runs
/// that call once and completes; the input is consumed once and the
/// transcript holds each round once.
#[tokio::test]
async fn a_run_whose_round_commit_landed_unknown_resumes_in_the_same_process() {
    let (process, session_id, _durable) = unsettled_then_interrupted(true, &[]).await;
    open_again(&process, &session_id).await;
    let phases = wait_until_consumed(&process, &session_id).await;
    assert_eq!(
        phases,
        Some(vec![Some(InputLifecycleState::Consumed)]),
        "the resumed run completes, and its input is consumed once"
    );
    assert_eq!(
        process.tools.dispatched.load(Ordering::SeqCst),
        2,
        "the first round's call and the second round's call run once each"
    );
    assert_eq!(
        committed_rows_of(&process.service, &session_id).await,
        each_round_once(),
        "the prompt and each round are in the transcript once"
    );
}
