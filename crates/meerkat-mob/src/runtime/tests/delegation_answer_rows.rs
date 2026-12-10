//! What a bounded delegation answers once its helper's turn has completed.
//!
//! The helper's result is the delegation's answer, whatever the helper's
//! retirement does afterwards. A retirement that ends while the caller still
//! waits is part of the answer, as it always was. A retirement that does not
//! end in that time must not cost the caller a result that exists: the call
//! is answered the result when its own wait ends, and the retirement goes on
//! without it.
//!
//! Every row runs a real helper of a session's delegation mob over the
//! runtime-backed mock session service.
//!
//! The row that holds a retirement holds one named stage of it. The caller's
//! wait is read from the Tokio clock, so the row lets the helper start and
//! finish on the real clock, under a wait no start outlasts, and then moves
//! the Tokio clock past the caller's deadline: nothing but that deadline can
//! end the call, whatever the host's load. A clock that is paused from the
//! start does not work here: a retire hands its command to the mob's actor
//! through the process's own cleanup tasks, on other threads, and a paused
//! runtime that is idle meanwhile moves its clock on by itself.
//!
//! The same holds at the run's limit. A turn that completed before the limit
//! is the delegation's answer whenever its terminal reaches the run: the run
//! ends its helper once the limit has elapsed, and goes on waiting for the
//! terminal for as long as its caller waits. The rows of the limit hold the
//! terminal on its way to the run, move the Tokio clock past the limit and
//! let it run again, so that the helper's end happens in real time.

use super::*;
use crate::runtime::actor::retirement_stage_hold;

const MODEL: &str = "claude-sonnet-4-5";

/// The task every helper here is given. The mock session service answers a
/// turn with its prompt, so this is also the result of a completed turn.
const TASK: &str = "report back";

/// The stage a held retirement stops at: the archive of the helper's
/// session, a durable write.
const HELD_STAGE: &str = "retire-session-archive";

/// How long the caller of the held row waits for the helper's result: far
/// longer than a helper's start and turn take on any host, so the limit
/// never elapses before the turn has completed.
const HELD_MAX_RUN: Duration = Duration::from_mins(2);

/// How long the caller of the held row waits, after that, for the helper's
/// end.
const HELD_END_WITHIN: Duration = Duration::from_secs(5);

/// A hang guard for a step that must happen: it only turns a hang into a
/// failure.
const STEP: Duration = Duration::from_mins(1);

/// How long the caller of a row whose run reaches its limit waits for the
/// helper's result: far longer than a helper's start and turn take on any
/// host. The row moves the Tokio clock past it.
const LIMIT_MAX_RUN: Duration = Duration::from_mins(2);

/// How long that caller waits, after the limit, for the helper's end: the
/// helper is ended in real time, so this is longer than a cancel and a
/// retirement take on any host.
const LIMIT_END_WITHIN: Duration = Duration::from_secs(45);

/// Move the Tokio clock on by `by` and let it run again: what waits on it
/// (a run's limit, a caller's deadline) sees the time pass, and everything
/// after it happens in real time.
async fn pass(by: Duration) {
    tokio::time::pause();
    tokio::time::advance(by).await;
    tokio::time::resume();
}

/// A session's implicit delegation mob, as the `delegate` tool creates it.
async fn delegation_mob(label: &str) -> (MobHandle, Arc<MockSessionService>) {
    let service = Arc::new(MockSessionService::new());
    let _ = service.enable_runtime_adapter();
    service.set_return_exact_run_result(true);
    let handle = MobBuilder::new(
        MobDefinition::implicit(label, MODEL),
        MobStorage::in_memory(),
    )
    .with_session_service(service.clone())
    .with_owner_bridge_session_create_authority(SessionId::new(), true, true)
    .create()
    .await
    .expect("create the delegation mob");
    (handle, service)
}

fn delegation(helper: &AgentIdentity) -> DelegationExecutionRequest {
    DelegationExecutionRequest::new(
        helper.clone(),
        TASK,
        BoundedResultSpec::new("delegate_result", 256).expect("valid delegate result spec"),
    )
}

async fn is_member(handle: &MobHandle, helper: &AgentIdentity) -> bool {
    handle.roster.read().await.get(helper).is_some()
}

/// Wait until `helper` is no member of its mob.
async fn wait_until_no_member(handle: &MobHandle, helper: &AgentIdentity) {
    tokio::time::timeout(STEP, async {
        while is_member(handle, helper).await {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the helper leaves its roster");
}

/// Wait until the run of a bounded delegation is over: it holds no work
/// guard of its mob and no owner lease of it.
async fn wait_until_the_run_is_over(handle: &MobHandle) {
    tokio::time::timeout(STEP, async {
        loop {
            let guarded = handle.work_guards.open_labels().contains(&"delegation_run");
            let owners = handle
                .observe_idle()
                .await
                .expect("an idle observation")
                .busy
                .foreground_owners;
            if !guarded && owners == 0 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the run lets go of its mob once it has ended its helper");
}

/// The members the serialized outcome of a completed delegation names.
fn outcome_keys(outcome: &DelegationExecutionOutcome) -> Vec<String> {
    let value = serde_json::to_value(outcome).expect("the outcome serializes");
    let mut keys: Vec<String> = value
        .as_object()
        .expect("the outcome is an object")
        .keys()
        .cloned()
        .collect();
    keys.sort();
    keys
}

/// THE DEFECT. The helper's turn has completed and the run has its
/// terminal; the helper's retirement is held at a durable write and does not
/// end while the caller waits. The caller's wait ends: it is answered the
/// helper's result. It used to be answered that the helper's end was still
/// under way, with no result, and the completed turn was only logged.
///
/// The retirement goes on without the caller: once it is let go, the helper
/// leaves its roster and the run lets go of its mob.
#[tokio::test]
async fn a_completed_turn_is_answered_when_its_helpers_retirement_outlasts_the_callers_wait() {
    let (handle, _service) = delegation_mob("answer-held-retirement").await;
    let helper = AgentIdentity::from("helper-held-retirement");
    let hold = retirement_stage_hold::install(&helper, HELD_STAGE);

    let service = DelegationExecutionService::new(handle.clone());
    let call = service.execute_within(
        delegation(&helper),
        DelegationRunBounds::new(HELD_MAX_RUN, HELD_END_WITHIN),
    );
    tokio::pin!(call);
    // The retirement starts only once the run has the turn's terminal, so a
    // retirement that has reached its held stage says that the turn
    // completed and that its result is with the run.
    tokio::time::timeout(STEP, async {
        tokio::select! {
            biased;
            () = hold.entered() => {}
            answer = &mut call => panic!(
                "the call was answered before its helper's retirement reached `{HELD_STAGE}`: \
                 ok={}",
                answer.is_ok()
            ),
        }
    })
    .await
    .expect("the helper's retirement reaches its held stage");
    assert!(
        is_member(&handle, &helper).await,
        "the helper is still a member while its retirement is held"
    );

    // The caller's wait ends with the retirement still held. The caller's
    // deadline is read from the Tokio clock, which is moved past it; a
    // retire's own budget is read from the real clock and has not ended, so
    // the retire the run waits on has given it no answer.
    tokio::time::pause();
    tokio::time::advance(HELD_MAX_RUN + HELD_END_WITHIN + Duration::from_secs(1)).await;
    let answer = tokio::time::timeout(STEP, &mut call)
        .await
        .expect("the call is answered when its own wait ends");
    tokio::time::resume();
    let outcome = match answer {
        Ok(outcome) => outcome,
        Err(failure) => panic!(
            "a helper whose turn completed is answered its result, whatever its retirement \
             does; the call was answered: {}",
            failure.error
        ),
    };
    assert_eq!(
        outcome.turn().result().result().text(),
        TASK,
        "the answer is the completed turn's result"
    );
    assert_eq!(
        outcome.retirement_error(),
        None,
        "a retirement that has not ended has not failed"
    );
    assert_eq!(
        outcome.helper_retirement(),
        DelegationHelperRetirement::Pending,
        "the answer says that the helper's retirement was still under way"
    );
    assert_eq!(
        outcome.helper_hidden_from_caller(),
        Some(false),
        "the outcome carries what the member tool audience said of the helper when it was \
         seated (no audience is installed: not hidden), so that a surface need not ask again \
         about a helper that is leaving"
    );
    assert_eq!(
        outcome_keys(&outcome),
        ["retirement_pending", "spawn", "turn", "wired"],
        "the serialized outcome says so too, and only then"
    );
    assert!(
        is_member(&handle, &helper).await,
        "the helper's retirement is still held when the call is answered"
    );

    // The retirement goes on without the caller.
    hold.release();
    wait_until_no_member(&handle, &helper).await;
    wait_until_the_run_is_over(&handle).await;
}

/// CONTROL: what the last release answers. A helper whose retirement ends
/// while the caller waits is retired when the call answers, nothing is
/// owed, and the outcome serializes to the same members as before.
#[tokio::test]
async fn a_completed_turn_whose_helper_is_retired_in_time_is_answered_as_before() {
    let (handle, _service) = delegation_mob("answer-retired-in-time").await;
    let helper = AgentIdentity::from("helper-retired-in-time");

    let outcome = tokio::time::timeout(
        STEP,
        DelegationExecutionService::new(handle.clone()).execute_within(
            delegation(&helper),
            DelegationRunBounds::new(Duration::from_secs(30), Duration::from_secs(10)),
        ),
    )
    .await
    .expect("the call answers")
    .unwrap_or_else(|failure| panic!("the delegation succeeds: {}", failure.error));

    assert_eq!(outcome.turn().result().result().text(), TASK);
    assert_eq!(outcome.retirement_error(), None);
    assert_eq!(
        outcome.helper_retirement(),
        DelegationHelperRetirement::Retired
    );
    assert!(
        !is_member(&handle, &helper).await,
        "the helper is retired when the call answers"
    );
    assert_eq!(
        outcome_keys(&outcome),
        ["spawn", "turn", "wired"],
        "the outcome of a delegation whose helper was retired names nothing new"
    );
    wait_until_the_run_is_over(&handle).await;
}

/// What the outcome carries of the member tool audience, under a host whose
/// audience hides a helper while it is seated. The helper's turn completes
/// and the helper is retired in time: the outcome says that the audience hid
/// the helper from the caller, asked when the helper had its roster row.
/// Asked again when the call answers, the same audience is handed a name
/// with no row and hides nothing: a surface that asked then would tell the
/// caller it can reach a helper it never could.
#[tokio::test]
async fn a_completed_turn_carries_that_the_audience_hid_its_helper_while_it_was_seated() {
    let service = Arc::new(MockSessionService::new());
    let _ = service.enable_runtime_adapter();
    service.set_return_exact_run_result(true);
    let handle = MobBuilder::new(
        MobDefinition::implicit("answer-hidden-helper", MODEL),
        MobStorage::in_memory(),
    )
    .with_session_service(service.clone())
    .with_owner_bridge_session_create_authority(SessionId::new(), true, true)
    .with_member_tool_audience(Arc::new(HideSeatedMembers))
    .create()
    .await
    .expect("create the delegation mob");
    let helper = AgentIdentity::from("helper-hidden-while-seated");

    let outcome = tokio::time::timeout(
        STEP,
        DelegationExecutionService::new(handle.clone()).execute_within(
            delegation(&helper),
            DelegationRunBounds::new(Duration::from_secs(30), Duration::from_secs(10)),
        ),
    )
    .await
    .expect("the call answers")
    .unwrap_or_else(|failure| panic!("the delegation succeeds: {}", failure.error));

    assert_eq!(outcome.turn().result().result().text(), TASK);
    assert_eq!(
        outcome.helper_hidden_from_caller(),
        Some(true),
        "the outcome carries what the audience said of the helper while the helper had its \
         roster row: hidden"
    );
    assert!(
        !is_member(&handle, &helper).await,
        "the helper is retired when the call answers"
    );
    assert!(
        handle
            .members_hidden_from(None, std::slice::from_ref(&helper))
            .await
            .is_empty(),
        "asked now, the audience is handed a name with no row and hides nothing"
    );
    wait_until_the_run_is_over(&handle).await;
}

/// CONTROL: a retirement that ends while the caller waits, and fails, is
/// the answer's debt, as before: the result comes with the failure's text.
#[tokio::test]
async fn a_completed_turn_whose_helpers_retirement_failed_in_time_carries_the_debt_as_before() {
    let (handle, service) = delegation_mob("answer-retirement-failed").await;
    let helper = AgentIdentity::from("helper-retirement-failed");
    service
        .set_archive_failure_for_comms_name(&test_comms_name_for(
            &handle.definition().id,
            "delegate",
            helper.as_str(),
        ))
        .await;

    let outcome = tokio::time::timeout(
        STEP,
        DelegationExecutionService::new(handle.clone()).execute_within(
            delegation(&helper),
            DelegationRunBounds::new(Duration::from_secs(30), Duration::from_secs(30)),
        ),
    )
    .await
    .expect("the call answers")
    .unwrap_or_else(|failure| panic!("the delegation succeeds: {}", failure.error));

    assert_eq!(outcome.turn().result().result().text(), TASK);
    assert!(
        outcome.retirement_error().is_some(),
        "a retirement that did not complete is the answer's debt"
    );
    assert_eq!(
        outcome.helper_retirement(),
        DelegationHelperRetirement::Failed
    );
    assert_eq!(
        outcome_keys(&outcome),
        ["retirement_error", "spawn", "turn", "wired"],
        "the outcome of a delegation whose helper's retirement failed names its debt and \
         nothing new"
    );
}

/// One bounded delegation, as a row holds it across its steps.
type Call = std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<DelegationExecutionOutcome, DelegationRunFailure>>>,
>;

/// Start a bounded delegation of `helper` under the limit rows' bounds whose
/// turn's terminal is held on its way to the run, and wait until the turn
/// has reached that terminal: the turn has completed, and its run does not
/// know it. Returns the call and the end that lets the terminal through.
async fn call_with_a_held_terminal(
    handle: &MobHandle,
    helper: &AgentIdentity,
) -> (Call, tokio::sync::oneshot::Sender<()>) {
    let (mut reached, release) =
        crate::runtime::delegation::hold_delegation_terminal_for_test(helper.clone());
    let service = DelegationExecutionService::new(handle.clone());
    let request = delegation(helper);
    let mut call: Call = Box::pin(async move {
        service
            .execute_within(
                request,
                DelegationRunBounds::new(LIMIT_MAX_RUN, LIMIT_END_WITHIN),
            )
            .await
    });
    tokio::time::timeout(STEP, async {
        tokio::select! {
            biased;
            held = &mut reached => {
                held.expect("the turn's terminal is held on its way to the run");
            }
            answer = &mut call => panic!(
                "the call was answered before its helper's turn reached its terminal: ok={}",
                answer.is_ok()
            ),
        }
    })
    .await
    .expect("the helper's turn reaches its terminal");
    (call, release)
}

/// The end a run that reached its limit says its helper came to.
fn end_at_the_limit(failure: &DelegationRunFailure) -> &DelegationHelperEnded {
    match &failure.error {
        DelegationExecutionError::MaxRunElapsed { max_run, ended } => {
            assert_eq!(
                *max_run, LIMIT_MAX_RUN,
                "the answer names the wait that applied"
            );
            ended
        }
        other => panic!("the delegation ended at its limit: {other}"),
    }
}

/// THE DEFECT AT THE LIMIT. The helper's turn completed before the run's
/// limit, and its terminal is still on its way to the run when the limit
/// elapses. The run ends its helper; the terminal reaches the run after
/// that. The call is answered the helper's result. It used to be answered
/// its limit, with no result: the run read the terminal for a quarter of a
/// second after its cancel and never again.
#[tokio::test]
async fn a_completed_turn_whose_terminal_reaches_the_run_after_its_limit_is_answered_its_result() {
    let (handle, _service) = delegation_mob("answer-late-terminal").await;
    let helper = AgentIdentity::from("helper-late-terminal");
    let (mut call, release) = call_with_a_held_terminal(&handle, &helper).await;
    let (mut told, go_on) =
        crate::runtime::delegation::hold_delegation_end_told_for_test(helper.clone());

    // The run's limit elapses with the terminal still on its way: the run
    // ends its helper, in real time, and tells its caller the end the helper
    // came to. The call does not answer: the turn's terminal is still owed.
    pass(LIMIT_MAX_RUN + Duration::from_secs(1)).await;
    tokio::time::timeout(STEP, async {
        tokio::select! {
            biased;
            answer = &mut call => match answer {
                Ok(_) => panic!("the call was answered a result its run did not have"),
                Err(failure) => panic!(
                    "a turn that completed before its run's limit is answered its result once \
                     its terminal reaches the run; the call was answered before that: {}",
                    failure.error
                ),
            },
            held = &mut told => {
                held.expect("the run tells its caller the end its helper came to");
            }
        }
    })
    .await
    .expect("the run ends its helper, and tells its caller, once its limit has elapsed");
    assert!(
        !is_member(&handle, &helper).await,
        "the helper is retired while the call still waits for its turn's terminal"
    );
    drop(go_on);

    // The terminal reaches the run only now.
    let _ = release.send(());
    let answer = tokio::time::timeout(STEP, &mut call)
        .await
        .expect("the call is answered once the terminal has reached its run");
    let outcome = match answer {
        Ok(outcome) => outcome,
        Err(failure) => panic!(
            "a turn that completed before its run's limit is answered its result once its \
             terminal reaches the run; the call was answered: {}",
            failure.error
        ),
    };
    assert_eq!(
        outcome.turn().result().result().text(),
        TASK,
        "the answer is the completed turn's result"
    );
    assert_eq!(
        outcome.helper_retirement(),
        DelegationHelperRetirement::Retired,
        "the helper was retired before the call answered"
    );
    assert_eq!(outcome.retirement_error(), None);
    assert_eq!(
        outcome_keys(&outcome),
        ["spawn", "turn", "wired"],
        "the outcome names nothing new"
    );
    assert!(
        !is_member(&handle, &helper).await,
        "the helper is retired when the call answers"
    );
    wait_until_the_run_is_over(&handle).await;
}

/// The same turn, and a terminal that reaches the run while the helper is
/// being retired. The run's limit has elapsed, its cancel has returned and
/// the helper's retirement is held at a durable write when the terminal
/// reaches the run. The caller is told the result and goes on waiting for
/// the retirement, as for a turn that completed within the limit; the
/// retirement is let go, and the call answers the result with the helper
/// retired. It used to be answered its limit.
#[tokio::test]
async fn a_terminal_that_reaches_the_run_during_the_retirement_is_answered_as_the_result() {
    let (handle, _service) = delegation_mob("answer-terminal-mid-end").await;
    let helper = AgentIdentity::from("helper-terminal-mid-end");
    let retirement = retirement_stage_hold::install(&helper, HELD_STAGE);
    let (mut call, release) = call_with_a_held_terminal(&handle, &helper).await;

    // The run's limit elapses with the terminal still on its way: the run
    // cancels its helper and starts the helper's retirement, which is held.
    pass(LIMIT_MAX_RUN + Duration::from_secs(1)).await;
    tokio::time::timeout(STEP, async {
        tokio::select! {
            biased;
            () = retirement.entered() => {}
            answer = &mut call => panic!(
                "the call was answered before its helper's retirement reached `{HELD_STAGE}`: \
                 ok={}",
                answer.is_ok()
            ),
        }
    })
    .await
    .expect("the helper's retirement reaches its held stage");

    // The terminal reaches the run while the retirement is held. The call
    // does not answer yet: it waits for its helper's retirement, as every
    // completed call does.
    let _ = release.send(());
    assert!(
        tokio::time::timeout(Duration::from_millis(300), &mut call)
            .await
            .is_err(),
        "the call waits for its helper's retirement"
    );

    // The retirement is let go.
    retirement.release();
    let answer = tokio::time::timeout(STEP, &mut call)
        .await
        .expect("the call is answered once its helper's retirement has returned");
    let outcome = match answer {
        Ok(outcome) => outcome,
        Err(failure) => panic!(
            "a turn that completed before its run's limit is answered its result once its \
             terminal reaches the run; the call was answered: {}",
            failure.error
        ),
    };
    assert_eq!(
        outcome.turn().result().result().text(),
        TASK,
        "the answer is the completed turn's result"
    );
    assert_eq!(
        outcome.helper_retirement(),
        DelegationHelperRetirement::Retired,
        "the helper was retired before the call answered"
    );
    assert_eq!(outcome.retirement_error(), None);
    assert_eq!(
        outcome_keys(&outcome),
        ["spawn", "turn", "wired"],
        "the outcome names nothing new"
    );
    assert!(
        !is_member(&handle, &helper).await,
        "the helper is retired when the call answers"
    );
    wait_until_the_run_is_over(&handle).await;
}

/// CONTROL: what the last release answers at the limit. A helper whose turn
/// has not completed when the run's limit elapses is cancelled and retired,
/// and the call is answered that, with no result.
#[tokio::test]
async fn a_turn_that_has_not_completed_at_the_limit_is_answered_the_limit_as_before() {
    let (handle, service) = delegation_mob("answer-limit").await;
    let helper = AgentIdentity::from("helper-limit-answer");
    // The helper's turn does not end by itself.
    service.hold_start_turns();
    let mut held = service.held_start_turn_entries();
    let entered_before = *held.borrow_and_update();

    let delegation_service = DelegationExecutionService::new(handle.clone());
    let call = delegation_service.execute_within(
        delegation(&helper),
        DelegationRunBounds::new(LIMIT_MAX_RUN, LIMIT_END_WITHIN),
    );
    tokio::pin!(call);
    tokio::time::timeout(STEP, async {
        tokio::select! {
            biased;
            entered = held.wait_for(|entries| *entries > entered_before) => {
                entered.expect("the helper's turn enters the hold");
            }
            answer = &mut call => panic!(
                "the helper's turn is held and the limit is far, so the call cannot end: ok={}",
                answer.is_ok()
            ),
        }
    })
    .await
    .expect("the delegation reaches its helper's turn");

    pass(LIMIT_MAX_RUN + Duration::from_secs(1)).await;
    let failure = match tokio::time::timeout(STEP, &mut call)
        .await
        .expect("the call is answered once its helper was ended")
    {
        Ok(_) => panic!("a turn that did not complete has no result"),
        Err(failure) => failure,
    };
    let ended = end_at_the_limit(&failure);
    assert_eq!(
        ended.end,
        DelegationHelperEnd::CancelledAndRetired,
        "the helper was cancelled and retired: {}",
        failure.error
    );
    assert_eq!(ended.cancel_error, None, "{}", failure.error);
    assert_eq!(ended.retirement_error, None, "{}", failure.error);
    assert!(
        !is_member(&handle, &helper).await,
        "the helper is retired when the call answers"
    );
    service.release_held_start_turns();
    wait_until_the_run_is_over(&handle).await;
}

/// A helper that was ended at the limit, and a terminal that does not reach
/// the run while the caller waits. The run has told its caller the end the
/// helper came to; the caller's own wait ends: it is answered the limit with
/// that end. The helper was retired, and the answer says so; it does not say
/// that the helper's end is pending.
///
/// The row waits until the run has told that end before it lets the
/// caller's wait end. A caller whose wait ends while its helper is still
/// being ended is answered that the end is pending, as it always was: the
/// roster loses the helper's row before its retirement has returned to the
/// run, so the roster does not say when the run knows.
#[tokio::test]
async fn a_caller_whose_wait_ends_before_the_terminal_is_answered_the_end_its_helper_came_to() {
    let (handle, _service) = delegation_mob("answer-no-terminal").await;
    let helper = AgentIdentity::from("helper-no-terminal");
    let (mut call, release) = call_with_a_held_terminal(&handle, &helper).await;
    let (told, go_on) =
        crate::runtime::delegation::hold_delegation_end_told_for_test(helper.clone());

    // The run's limit elapses with the terminal still on its way: the run
    // ends its helper, in real time, and tells its caller the end the helper
    // came to.
    pass(LIMIT_MAX_RUN + Duration::from_secs(1)).await;
    tokio::time::timeout(STEP, told)
        .await
        .expect("the run ends its helper, and tells its caller, once its limit has elapsed")
        .expect("the run tells its caller the end its helper came to");
    assert!(
        !is_member(&handle, &helper).await,
        "the helper is retired while the call still waits for its turn's terminal"
    );
    drop(go_on);

    // The caller's own wait ends, and the terminal has not reached the run.
    pass(LIMIT_END_WITHIN).await;
    let failure = match tokio::time::timeout(STEP, &mut call)
        .await
        .expect("the call is answered when its own wait ends")
    {
        Ok(_) => panic!("the call was answered a result its run did not have"),
        Err(failure) => failure,
    };
    assert_eq!(
        end_at_the_limit(&failure).end,
        DelegationHelperEnd::CancelledAndRetired,
        "the caller is told the end its helper came to: {}",
        failure.error
    );

    // The terminal reaches nobody.
    drop(release);
    wait_until_the_run_is_over(&handle).await;
}
