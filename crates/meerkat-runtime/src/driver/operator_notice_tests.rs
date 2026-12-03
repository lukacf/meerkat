//! Driver-level rows for the urgent operator notice and the acknowledgement
//! of an input: the queue order after a deferral and after a staging
//! refusal, the front-of-backlog token, and what the acknowledgement answers
//! for an input a failed run returned to the queue.
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::EphemeralRuntimeDriver;
use crate::identifiers::LogicalRuntimeId;
use crate::input::{Input, OperatorNoticeMark, PromptInput};
use crate::input_acknowledgement::InputAcknowledgement;
use crate::input_state::InputLifecycleState;
use crate::meerkat_machine::dsl as mm_dsl;
use crate::traits::RuntimeDriver;
use chrono::Utc;
use meerkat_core::lifecycle::{InputId, RunId};

async fn accept_prompt(driver: &mut EphemeralRuntimeDriver, text: &str) -> InputId {
    let input = Input::Prompt(PromptInput::new(text, None));
    let input_id = input.id().clone();
    driver.accept_input(input).await.expect("admit the prompt");
    input_id
}

async fn accept_notice(driver: &mut EphemeralRuntimeDriver, text: &str) -> InputId {
    let input = Input::Prompt(PromptInput::new(text, None));
    let input_id = input.id().clone();
    driver
        .accept_input_as(input, Some(OperatorNoticeMark::Urgent))
        .expect("admit the notice");
    input_id
}

/// Begin a run and stage `input_id` for it. Rows stage directly; the
/// attribute marks the helper as test code where this file is read on
/// its own.
#[cfg(test)]
fn stage_for_a_run(driver: &mut EphemeralRuntimeDriver, input_id: &InputId) -> RunId {
    let run_id = RunId::new();
    driver
        .contract_begin_run_authority(run_id.clone())
        .expect("begin the run");
    driver
        .machine_realize_stage_batch(std::slice::from_ref(input_id), &run_id)
        .expect("stage the input");
    run_id
}

fn notice_phase(
    driver: &EphemeralRuntimeDriver,
    input_id: &InputId,
) -> Option<mm_dsl::OperatorNoticePhase> {
    let key = EphemeralRuntimeDriver::dsl_key(input_id);
    driver.with_dsl_state(|state| state.input_operator_notice.get(&key).copied())
}

/// The deferral of a failed batch behind the queued work leaves a notice
/// where it stands: ahead of every ordinary input and ahead of a notice
/// admitted after it.
#[tokio::test]
async fn a_deferred_notice_keeps_its_place_ahead_of_later_notices_and_ordinary_work() {
    let mut driver = EphemeralRuntimeDriver::new(LogicalRuntimeId::new("notice-defer"));
    let ordinary = accept_prompt(&mut driver, "ordinary work").await;
    let notice = accept_notice(&mut driver, "stop the rollout").await;
    let later_notice = accept_notice(&mut driver, "and tell the owner").await;
    let queue = vec![notice.clone(), later_notice.clone(), ordinary.clone()];
    assert_eq!(driver.dsl_queue_lane(), queue);

    stage_for_a_run(&mut driver, &notice);
    driver
        .rollback_staged(std::slice::from_ref(&notice))
        .expect("the failed run returns the notice to the queue");
    driver
        .defer_queued_inputs_behind_backlog(std::slice::from_ref(&notice), None)
        .expect("the deferral of a notice is answered");
    assert_eq!(
        driver.dsl_queue_lane(),
        queue,
        "a deferred notice keeps its place"
    );

    // Ordinary work is still deferred behind the queued work.
    let second_ordinary = accept_prompt(&mut driver, "more ordinary work").await;
    driver
        .defer_queued_inputs_behind_backlog(std::slice::from_ref(&ordinary), None)
        .expect("defer the ordinary input");
    assert_eq!(
        driver.dsl_queue_lane(),
        vec![notice, later_notice, second_ordinary, ordinary]
    );
}

/// A notice the staging authority refused once counts the attempt and keeps
/// its place.
#[tokio::test]
async fn a_notice_refused_at_staging_keeps_its_place_and_counts_the_attempt() {
    let mut driver = EphemeralRuntimeDriver::new(LogicalRuntimeId::new("notice-unstageable"));
    let ordinary = accept_prompt(&mut driver, "ordinary work").await;
    let notice = accept_notice(&mut driver, "stop the rollout").await;
    let later_notice = accept_notice(&mut driver, "and tell the owner").await;

    let ended = driver
        .resolve_unstageable_queued_inputs(std::slice::from_ref(&notice))
        .expect("the staging refusal is resolved");
    assert!(ended.is_empty(), "one refusal does not end the notice");
    assert_eq!(driver.input_attempt_count(&notice), 1);
    assert_eq!(
        driver.dsl_queue_lane(),
        vec![notice, later_notice, ordinary],
        "a notice refused at staging keeps its place"
    );
}

/// A notice already stands ahead of every front-of-backlog token: it takes
/// none, and the queue is unchanged.
#[tokio::test]
async fn a_notice_takes_no_front_of_backlog_token() {
    let mut driver = EphemeralRuntimeDriver::new(LogicalRuntimeId::new("notice-prioritize"));
    let ordinary = accept_prompt(&mut driver, "ordinary work").await;
    let notice = accept_notice(&mut driver, "stop the rollout").await;
    let later_notice = accept_notice(&mut driver, "and tell the owner").await;

    let refused = driver.dsl_apply(
        mm_dsl::MeerkatMachineInput::PrioritizeInput {
            input_id: EphemeralRuntimeDriver::dsl_key(&notice),
        },
        "PrioritizeInput",
    );
    assert!(refused.is_err(), "a notice takes no front token");
    assert_eq!(
        driver.dsl_queue_lane(),
        vec![notice, later_notice, ordinary]
    );
}

/// A notice waits in the Queue lane for its member's next run: the machine
/// refuses to change its lane, and the queue is unchanged. An ordinary
/// queued input changes its lane.
#[tokio::test]
async fn a_notice_keeps_the_queue_lane() {
    let mut driver = EphemeralRuntimeDriver::new(LogicalRuntimeId::new("notice-lane"));
    let ordinary = accept_prompt(&mut driver, "ordinary work").await;
    let notice = accept_notice(&mut driver, "stop the rollout").await;

    let refused = driver.dsl_apply(
        mm_dsl::MeerkatMachineInput::ChangeLane {
            input_id: EphemeralRuntimeDriver::dsl_key(&notice),
            new_lane: mm_dsl::InputLane::Steer,
        },
        "ChangeLane",
    );
    assert!(refused.is_err(), "a notice's lane does not change");
    assert_eq!(
        driver.dsl_queue_lane(),
        vec![notice.clone(), ordinary.clone()]
    );

    driver
        .dsl_apply(
            mm_dsl::MeerkatMachineInput::ChangeLane {
                input_id: EphemeralRuntimeDriver::dsl_key(&ordinary),
                new_lane: mm_dsl::InputLane::Steer,
            },
            "ChangeLane",
        )
        .expect("an ordinary queued input changes its lane");
    assert_eq!(driver.dsl_queue_lane(), vec![notice]);
}

/// A notice a run applied and a failure then returned to the queue stays
/// told: the member's acknowledgement of it is taken while it waits again,
/// and "not told" is never the answer for it.
#[tokio::test]
async fn a_told_notice_returned_to_the_queue_is_acknowledged_not_refused() {
    let mut driver = EphemeralRuntimeDriver::new(LogicalRuntimeId::new("notice-told-requeued"));
    let notice = accept_notice(&mut driver, "stop the rollout").await;
    let key = EphemeralRuntimeDriver::dsl_key(&notice);
    let run_id = stage_for_a_run(&mut driver, &notice);
    driver
        .dsl_apply(
            mm_dsl::MeerkatMachineInput::MarkApplied {
                input_id: key.clone(),
            },
            "MarkApplied",
        )
        .expect("the run applies the notice");
    assert_eq!(
        notice_phase(&driver, &notice),
        Some(mm_dsl::OperatorNoticePhase::Told)
    );
    driver
        .dsl_apply(
            mm_dsl::MeerkatMachineInput::ReplayAppliedRunContributor {
                input_id: key,
                run_id: mm_dsl::RunId::from_domain(&run_id),
                lane: mm_dsl::InputLane::Queue,
            },
            "ReplayAppliedRunContributor",
        )
        .expect("the failed run returns the applied notice to the queue");
    assert_eq!(
        driver.input_phase(&notice),
        Some(InputLifecycleState::Queued)
    );
    assert_eq!(
        notice_phase(&driver, &notice),
        Some(mm_dsl::OperatorNoticePhase::Told),
        "told never goes back"
    );

    let now = Utc::now();
    assert_eq!(
        driver
            .acknowledge_input(&notice, now)
            .expect("the acknowledgement answers"),
        Some(InputAcknowledgement::Acknowledged {
            input_id: notice.clone(),
            acknowledged_at: now,
        }),
        "a notice a turn showed can be acknowledged while it waits again"
    );
}

/// The acknowledgement of a notice inside its turn, before the run's
/// boundary is applied, makes the notice told in the machine in the same
/// step, and it stays told when the run is then rolled back.
#[tokio::test]
async fn acknowledging_a_staged_notice_makes_it_told_in_the_machine() {
    let mut driver = EphemeralRuntimeDriver::new(LogicalRuntimeId::new("notice-ack-staged"));
    let notice = accept_notice(&mut driver, "stop the rollout").await;
    stage_for_a_run(&mut driver, &notice);
    assert_eq!(
        notice_phase(&driver, &notice),
        Some(mm_dsl::OperatorNoticePhase::Pending)
    );

    let now = Utc::now();
    assert!(matches!(
        driver.acknowledge_input(&notice, now),
        Ok(Some(InputAcknowledgement::Acknowledged { .. }))
    ));
    assert_eq!(
        notice_phase(&driver, &notice),
        Some(mm_dsl::OperatorNoticePhase::Told),
        "the machine holds the notice as told once its member acknowledged it"
    );

    driver
        .rollback_staged(std::slice::from_ref(&notice))
        .expect("the failed run returns the notice to the queue");
    assert_eq!(
        notice_phase(&driver, &notice),
        Some(mm_dsl::OperatorNoticePhase::Told)
    );
    assert!(matches!(
        driver.acknowledge_input(&notice, Utc::now()),
        Ok(Some(InputAcknowledgement::AlreadyAcknowledged { acknowledged_at, .. }))
            if acknowledged_at == now
    ));
}

/// An ordinary input a failed run returned to the queue was shown by no
/// turn that stands: it answers "not told" while it waits again.
#[tokio::test]
async fn an_ordinary_input_returned_to_the_queue_answers_not_told() {
    let mut driver = EphemeralRuntimeDriver::new(LogicalRuntimeId::new("ordinary-requeued"));
    let ordinary = accept_prompt(&mut driver, "ordinary work").await;
    stage_for_a_run(&mut driver, &ordinary);
    driver
        .rollback_staged(std::slice::from_ref(&ordinary))
        .expect("the failed run returns the input to the queue");
    assert_eq!(
        driver
            .acknowledge_input(&ordinary, Utc::now())
            .expect("the acknowledgement answers"),
        Some(InputAcknowledgement::NotTold {
            input_id: ordinary.clone(),
        })
    );
}

/// The mark is part of an exact replay although no input carries it: a
/// retry of a notice's key under the exact contract is its replay only when
/// it is sent as a notice again, and a retry that sends an ordinary prompt's
/// key as a notice is a conflict. The key-only contract is as for any input.
#[tokio::test]
async fn an_exact_retry_is_a_notices_replay_only_when_sent_as_a_notice_again() {
    use crate::RuntimeDriverError;
    use crate::accept::{AcceptOutcome, InputReplayPolicy};

    let mut driver = EphemeralRuntimeDriver::new(LogicalRuntimeId::new("notice-replay"));
    let keyed = |key: &str, text: &str| {
        let mut prompt = PromptInput::new(text, None);
        prompt.header.idempotency_key = Some(crate::identifiers::IdempotencyKey::new(key));
        Input::Prompt(prompt)
    };
    let exact_retry =
        |driver: &mut EphemeralRuntimeDriver, input: Input, notice: Option<OperatorNoticeMark>| {
            let resolved = driver
                .resolve_admission(&input)?
                .with_replay_policy(InputReplayPolicy::ExactPrompt);
            let resolved = match notice {
                Some(mark) => resolved.with_operator_notice(&input, mark)?,
                None => resolved,
            };
            driver.accept_authenticated_resolved_input(input, resolved)
        };

    let first = keyed("notice-key", "stop the rollout");
    let notice = first.id().clone();
    driver
        .accept_input_as(first, Some(OperatorNoticeMark::Urgent))
        .expect("admit the notice");
    let first = keyed("ordinary-key", "ordinary work");
    let ordinary = first.id().clone();
    driver
        .accept_input_as(first, None)
        .expect("admit the prompt");

    let again = exact_retry(
        &mut driver,
        keyed("notice-key", "stop the rollout"),
        Some(OperatorNoticeMark::Urgent),
    );
    assert!(
        matches!(&again, Ok(AcceptOutcome::Deduplicated { existing_id, .. }) if existing_id == &notice),
        "the same prompt sent as a notice again is the notice's replay: {again:?}"
    );
    let as_ordinary = exact_retry(&mut driver, keyed("notice-key", "stop the rollout"), None);
    assert!(
        matches!(
            &as_ordinary,
            Err(RuntimeDriverError::InputIdempotencyConflict { existing_id }) if existing_id == &notice
        ),
        "the same prompt sent without the mark is not the notice's replay: {as_ordinary:?}"
    );
    let as_notice = exact_retry(
        &mut driver,
        keyed("ordinary-key", "ordinary work"),
        Some(OperatorNoticeMark::Urgent),
    );
    assert!(
        matches!(
            &as_notice,
            Err(RuntimeDriverError::InputIdempotencyConflict { existing_id }) if existing_id == &ordinary
        ),
        "an ordinary prompt's key sent as a notice is not its replay: {as_notice:?}"
    );
    assert_eq!(notice_phase(&driver, &ordinary), None);

    let key_only = driver.accept_input_as(keyed("notice-key", "stop the rollout"), None);
    assert!(
        matches!(&key_only, Ok(AcceptOutcome::Deduplicated { existing_id, .. }) if existing_id == &notice),
        "the key-only contract dedupes by key, as for any input: {key_only:?}"
    );
    assert_eq!(
        driver.dsl_queue_lane(),
        vec![notice, ordinary],
        "no retry admitted anything"
    );
}
