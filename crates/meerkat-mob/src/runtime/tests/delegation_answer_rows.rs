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
const STEP: Duration = Duration::from_secs(60);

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
