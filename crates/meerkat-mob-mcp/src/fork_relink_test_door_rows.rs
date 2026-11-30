//! Re-link rows that drive a door only a test build of this library has: the
//! scripted child retirements of [`crate::fork_relink::RelinkDelivery`] and
//! the state's one failed store restore. An integration test links the
//! library without `cfg(test)` and cannot reach those doors, so their rows
//! are unit tests. The fixtures are the integration tests' own
//! (`tests/support`, `tests/fork_relink_support`).
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::disallowed_methods
)]

#[path = "../tests/fork_relink_support/mod.rs"]
mod fork_relink_support;

use std::sync::Arc;
use std::time::Duration;

use meerkat_mob::{AgentIdentity, ForkJobBinding};
use meerkat_mob_mcp::fork_relink::{ChildRetirement, ForkRelinkAction, InjectedChildRetirement};

use crate::test_support as support;
use fork_relink_support::{
    CHILD_REPLY, CHILD_TASK, a_default_mob_fork_result_never_delivered,
    a_finished_fork_child_never_delivered, assert_relinked_exactly_once, await_completion_record,
    child_spec, completion_record_outcome, completion_record_text, completion_records,
    declare_launch, end_old_process_supervisor, forker_session, fresh_launch_id, relink_delivery,
};
use support::{CouncilFixture, ScriptedTurn, TurnGate};

/// A required child retirement that fails once is retried by the re-link
/// (#1391): the child past its max_run is gone when the re-link returns.
#[tokio::test]
async fn relink_retries_a_failed_retirement_of_a_child_past_max_run() {
    let gate = TurnGate::new();
    let turn_gate = Arc::clone(&gate);
    let fixture = CouncilFixture::new(move |request| {
        if support::last_user_text(request).contains(CHILD_TASK) {
            ScriptedTurn::Gated(Arc::clone(&turn_gate), CHILD_REPLY.to_string())
        } else {
            ScriptedTurn::Text("noted".to_string())
        }
    });
    fixture.seed_source_mob(&["forker"]).await;
    let owner = forker_session(&fixture).await;
    let handle = fixture
        .state
        .handle_for(&fixture.source_mob_id())
        .await
        .unwrap();
    let job_id = "job-past-limit-retire-retry".to_string();
    let child = AgentIdentity::from("relink-overdue-child-retire-retry");

    let (_fork, run) = handle
        .fork_member_then_run_detached(
            &AgentIdentity::from("forker"),
            child_spec(child.as_str()),
            None,
            "fork_off_result",
            16 * 1024,
            meerkat_core::DurableForkSourceAdmission::Quiescent,
            None,
            Some(ForkJobBinding {
                job_id: job_id.clone(),
                owner_session_id: owner.clone(),
                retained_work: None,
            }),
        )
        .await
        .expect("fork");
    gate.wait_entered(1).await;
    end_old_process_supervisor(run).await;

    let mut job = handle
        .roster()
        .await
        .get_by_identity(&child)
        .and_then(|entry| entry.fork_job.clone())
        .expect("durable fork job record");
    job.started_at_ms = job.started_at_ms.saturating_sub(60_000);
    job.max_run_ms = Some(1);

    // The first retirement the re-link makes fails before it reaches the mob.
    let _ = meerkat_mob_mcp::fork_relink::relink_child(
        fixture.state.session_service(),
        &relink_delivery(&fixture).with_child_retirement_faults(1),
        &fixture.source_mob_id(),
        &handle,
        &child,
        &job,
    )
    .await
    .action;
    assert!(
        handle.get_member(&child).await.unwrap().is_none(),
        "the re-link retries a failed required retirement before it returns"
    );
    await_completion_record(&fixture, &owner, &job_id).await;
    let record = completion_record_text(&fixture, &owner, &job_id).await;
    assert!(record.contains("max_run_elapsed"), "{record}");
    gate.open();
    fixture.teardown().await;
}

/// A required child retirement that keeps failing is reported typed after
/// the re-link's bounded retries, the child stays seated with its job
/// record, and a later pass retires it (#1391).
#[tokio::test]
async fn relink_reports_a_child_retirement_that_keeps_failing() {
    let gate = TurnGate::new();
    let turn_gate = Arc::clone(&gate);
    let fixture = CouncilFixture::new(move |request| {
        if support::last_user_text(request).contains(CHILD_TASK) {
            ScriptedTurn::Gated(Arc::clone(&turn_gate), CHILD_REPLY.to_string())
        } else {
            ScriptedTurn::Text("noted".to_string())
        }
    });
    fixture.seed_source_mob(&["forker"]).await;
    let owner = forker_session(&fixture).await;
    let handle = fixture
        .state
        .handle_for(&fixture.source_mob_id())
        .await
        .unwrap();
    let job_id = "job-past-limit-retire-fails".to_string();
    let child = AgentIdentity::from("relink-overdue-child-retire-fails");

    let (_fork, run) = handle
        .fork_member_then_run_detached(
            &AgentIdentity::from("forker"),
            child_spec(child.as_str()),
            None,
            "fork_off_result",
            16 * 1024,
            meerkat_core::DurableForkSourceAdmission::Quiescent,
            None,
            Some(ForkJobBinding {
                job_id: job_id.clone(),
                owner_session_id: owner.clone(),
                retained_work: None,
            }),
        )
        .await
        .expect("fork");
    gate.wait_entered(1).await;
    end_old_process_supervisor(run).await;

    let mut job = handle
        .roster()
        .await
        .get_by_identity(&child)
        .and_then(|entry| entry.fork_job.clone())
        .expect("durable fork job record");
    job.started_at_ms = job.started_at_ms.saturating_sub(60_000);
    job.max_run_ms = Some(1);

    // Every attempt the re-link makes (the retirement and its two retries)
    // fails before it reaches the mob.
    let outcome = meerkat_mob_mcp::fork_relink::relink_child(
        fixture.state.session_service(),
        &relink_delivery(&fixture).with_child_retirement_faults(3),
        &fixture.source_mob_id(),
        &handle,
        &child,
        &job,
    )
    .await;
    assert_eq!(outcome.action, ForkRelinkAction::Delivered);
    assert!(
        matches!(
            &outcome.child_retirement,
            ChildRetirement::Failed { error }
                if error.contains("injected re-link child retirement failure")
        ),
        "a retirement that keeps failing is reported: {:?}",
        outcome.child_retirement
    );
    assert!(
        handle.get_member(&child).await.unwrap().is_some(),
        "the child stays seated with its job record for the next pass"
    );

    // The next pass finds the delivered outcome and retires the child.
    let outcome = meerkat_mob_mcp::fork_relink::relink_child(
        fixture.state.session_service(),
        &relink_delivery(&fixture),
        &fixture.source_mob_id(),
        &handle,
        &child,
        &job,
    )
    .await;
    assert_eq!(outcome.action, ForkRelinkAction::AlreadyDelivered);
    assert_eq!(outcome.child_retirement, ChildRetirement::Retired);
    assert!(handle.get_member(&child).await.unwrap().is_none());
    assert_eq!(completion_records(&fixture, &owner, &job_id).await, 1);
    gate.open();
    fixture.teardown().await;
}

/// A retirement still in progress (a saga whose runtime teardown did not
/// converge keeps its teardown authority for a retry) is retried within the
/// budget like a failure: retrying resumes the saga, and the child is retired
/// when the re-link returns (#1391).
#[tokio::test]
async fn relink_retries_a_child_retirement_still_in_progress() {
    let gate = TurnGate::new();
    let turn_gate = Arc::clone(&gate);
    let fixture = CouncilFixture::new(move |request| {
        if support::last_user_text(request).contains(CHILD_TASK) {
            ScriptedTurn::Gated(Arc::clone(&turn_gate), CHILD_REPLY.to_string())
        } else {
            ScriptedTurn::Text("noted".to_string())
        }
    });
    fixture.seed_source_mob(&["forker"]).await;
    let owner = forker_session(&fixture).await;
    let handle = fixture
        .state
        .handle_for(&fixture.source_mob_id())
        .await
        .unwrap();
    let job_id = "job-past-limit-retire-in-progress".to_string();
    let child = AgentIdentity::from("relink-overdue-child-retire-in-progress");

    let (_fork, run) = handle
        .fork_member_then_run_detached(
            &AgentIdentity::from("forker"),
            child_spec(child.as_str()),
            None,
            "fork_off_result",
            16 * 1024,
            meerkat_core::DurableForkSourceAdmission::Quiescent,
            None,
            Some(ForkJobBinding {
                job_id: job_id.clone(),
                owner_session_id: owner.clone(),
                retained_work: None,
            }),
        )
        .await
        .expect("fork");
    gate.wait_entered(1).await;
    end_old_process_supervisor(run).await;

    let mut job = handle
        .roster()
        .await
        .get_by_identity(&child)
        .and_then(|entry| entry.fork_job.clone())
        .expect("durable fork job record");
    job.started_at_ms = job.started_at_ms.saturating_sub(60_000);
    job.max_run_ms = Some(1);

    // The first retirement answers that it is still in progress; the retry
    // reaches the mob.
    let outcome = meerkat_mob_mcp::fork_relink::relink_child(
        fixture.state.session_service(),
        &relink_delivery(&fixture)
            .with_child_retirement_script([InjectedChildRetirement::InProgress]),
        &fixture.source_mob_id(),
        &handle,
        &child,
        &job,
    )
    .await;
    assert_eq!(outcome.action, ForkRelinkAction::Delivered);
    assert_eq!(
        outcome.child_retirement,
        ChildRetirement::Retired,
        "a retirement still in progress is retried, and the retry finishes it"
    );
    assert!(handle.get_member(&child).await.unwrap().is_none());
    gate.open();
    fixture.teardown().await;
}

/// A retry that hangs is dropped when the re-link's retry budget runs out and
/// reported failed; the child stays seated, and the next pass retires it
/// without a second completion record (#1391).
#[tokio::test]
async fn relink_drops_a_hanging_retirement_retry_at_its_budget() {
    let gate = TurnGate::new();
    let turn_gate = Arc::clone(&gate);
    let fixture = CouncilFixture::new(move |request| {
        if support::last_user_text(request).contains(CHILD_TASK) {
            ScriptedTurn::Gated(Arc::clone(&turn_gate), CHILD_REPLY.to_string())
        } else {
            ScriptedTurn::Text("noted".to_string())
        }
    });
    fixture.seed_source_mob(&["forker"]).await;
    let owner = forker_session(&fixture).await;
    let handle = fixture
        .state
        .handle_for(&fixture.source_mob_id())
        .await
        .unwrap();
    let job_id = "job-past-limit-retire-hangs".to_string();
    let child = AgentIdentity::from("relink-overdue-child-retire-hangs");

    let (_fork, run) = handle
        .fork_member_then_run_detached(
            &AgentIdentity::from("forker"),
            child_spec(child.as_str()),
            None,
            "fork_off_result",
            16 * 1024,
            meerkat_core::DurableForkSourceAdmission::Quiescent,
            None,
            Some(ForkJobBinding {
                job_id: job_id.clone(),
                owner_session_id: owner.clone(),
                retained_work: None,
            }),
        )
        .await
        .expect("fork");
    gate.wait_entered(1).await;
    end_old_process_supervisor(run).await;

    let mut job = handle
        .roster()
        .await
        .get_by_identity(&child)
        .and_then(|entry| entry.fork_job.clone())
        .expect("durable fork job record");
    job.started_at_ms = job.started_at_ms.saturating_sub(60_000);
    job.max_run_ms = Some(1);

    // The retirement fails, and its retry never answers.
    let outcome = meerkat_mob_mcp::fork_relink::relink_child(
        fixture.state.session_service(),
        &relink_delivery(&fixture).with_child_retirement_script([
            InjectedChildRetirement::Fail,
            InjectedChildRetirement::Hang,
        ]),
        &fixture.source_mob_id(),
        &handle,
        &child,
        &job,
    )
    .await;
    assert_eq!(outcome.action, ForkRelinkAction::Delivered);
    assert!(
        matches!(
            &outcome.child_retirement,
            ChildRetirement::Failed { error } if error.contains("retry budget")
        ),
        "a hanging retry is dropped at the budget and reported: {:?}",
        outcome.child_retirement
    );
    assert!(handle.get_member(&child).await.unwrap().is_some());

    // The next pass retires the child, delivering nothing twice.
    let outcome = meerkat_mob_mcp::fork_relink::relink_child(
        fixture.state.session_service(),
        &relink_delivery(&fixture),
        &fixture.source_mob_id(),
        &handle,
        &child,
        &job,
    )
    .await;
    assert_eq!(outcome.action, ForkRelinkAction::AlreadyDelivered);
    assert_eq!(outcome.child_retirement, ChildRetirement::Retired);
    assert!(handle.get_member(&child).await.unwrap().is_none());
    assert_eq!(completion_records(&fixture, &owner, &job_id).await, 1);
    gate.open();
    fixture.teardown().await;
}

/// A required child retirement that fails once is retried by the re-link
/// (#1391): the child whose own turn failed is gone when the re-link returns.
#[tokio::test(flavor = "multi_thread")]
async fn relink_retries_a_failed_retirement_of_a_child_whose_turn_failed() {
    let gate = TurnGate::new();
    let turn_gate = Arc::clone(&gate);
    let fixture = CouncilFixture::new(move |request| {
        if support::last_user_text(request).contains(CHILD_TASK) {
            ScriptedTurn::GatedFail(Arc::clone(&turn_gate), "provider rejected the turn".into())
        } else {
            ScriptedTurn::Text("noted".to_string())
        }
    });
    fixture.seed_source_mob(&["forker"]).await;
    let owner = forker_session(&fixture).await;
    let handle = fixture
        .state
        .handle_for(&fixture.source_mob_id())
        .await
        .unwrap();
    let job_id = "job-failing-turn-retire-retry".to_string();
    let child = AgentIdentity::from("failing-child-retire-retry");
    let (_fork, run) = handle
        .fork_member_then_run_detached(
            &AgentIdentity::from("forker"),
            child_spec(child.as_str()),
            None,
            "fork_off_result",
            16 * 1024,
            meerkat_core::DurableForkSourceAdmission::Quiescent,
            None,
            Some(ForkJobBinding {
                job_id: job_id.clone(),
                owner_session_id: owner.clone(),
                retained_work: None,
            }),
        )
        .await
        .expect("fork");
    end_old_process_supervisor(run).await;
    gate.wait_entered(1).await;
    let job = handle
        .roster()
        .await
        .get_by_identity(&child)
        .and_then(|entry| entry.fork_job.clone())
        .expect("durable fork job record");

    // The first retirement the re-link makes fails before it reaches the
    // mob; the turn fails once the re-link watches it.
    let delivery = relink_delivery(&fixture).with_child_retirement_faults(1);
    let mob_id = fixture.source_mob_id();
    let relink = meerkat_mob_mcp::fork_relink::relink_child(
        fixture.state.session_service(),
        &delivery,
        &mob_id,
        &handle,
        &child,
        &job,
    );
    let (_relinked, ()) = tokio::join!(relink, async { gate.open() });
    assert!(
        handle.get_member(&child).await.unwrap().is_none(),
        "the re-link retries a failed required retirement before it returns"
    );
    await_completion_record(&fixture, &owner, &job_id).await;
    let outcome = completion_record_outcome(&fixture, &owner, &job_id).await;
    assert_eq!(outcome["status"], "failed", "{outcome}");
    fixture.teardown().await;
}

/// A mob whose restore failed because its store could not serve then, and
/// that a re-attempt restores later, gets the fork_off re-link at that
/// re-attempt: it is the mob's restore in this process. The first restore
/// is failed once through the state's test door, which quarantines the
/// store as one that cannot serve now and re-links nothing; the door fails
/// one restore only, so the explicit re-attempt restores the mob, and the
/// outcome of a child that finished in the earlier process reaches its
/// forker, once.
#[tokio::test(flavor = "multi_thread")]
async fn a_re_attempt_relinks_the_fork_children_of_the_mob_it_restores() {
    let fixture =
        CouncilFixture::new_runtime_backed(|_| ScriptedTurn::Text(CHILD_REPLY.to_string()));
    fixture.seed_source_mob(&["forker"]).await;
    let owner = forker_session(&fixture).await;
    let source = fixture.source_mob_id();
    let job_id = "job-finished-before-a-failed-restore";
    a_finished_fork_child_never_delivered(&fixture, &owner, "re-attempt-child", job_id).await;

    // The process dies; the restarted host's first restore of the mob's
    // store meets a store that cannot serve now.
    fixture.shut_down_predecessor().await;
    tokio::time::sleep(Duration::from_millis(5)).await;
    let restarted = fixture.restart_state();
    restarted.fail_next_store_restore_for_tests();
    let quarantined = restarted
        .quarantined_mobs()
        .await
        .expect("the restore goes on past the store that could not serve");
    assert_eq!(
        quarantined
            .iter()
            .map(|row| (row.mob_id.clone(), row.class))
            .collect::<Vec<_>>(),
        vec![(
            source.clone(),
            meerkat_mob::MobQuarantineClass::StoreUnavailable
        )],
        "the mob whose restore was failed is quarantined as one whose store could not serve"
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        completion_records(&fixture, &owner, job_id).await,
        0,
        "a mob that is not restored is not re-linked"
    );

    // The re-attempt is not failed: the door failed one restore only.
    assert_eq!(
        restarted
            .mob_restore_retry(&source)
            .await
            .expect("the re-attempt restores the mob"),
        meerkat_mob_mcp::MobRestoreRetryOutcome::Restored
    );
    assert_relinked_exactly_once(&fixture, &restarted, &owner, job_id).await;
    fixture.teardown().await;
}

/// A default store that the launch's first serve could not restore (the
/// store could not serve then, failed once through the state's test door)
/// is quarantined and re-links nothing. The launch's next serve re-attempts
/// it, and that re-attempt is the default mob's restore in this process: it
/// gets the fork_off re-link, and the result of a child that finished in
/// the earlier process reaches its forker, once.
#[tokio::test(flavor = "multi_thread")]
async fn the_serves_re_attempt_relinks_the_default_mobs_fork_children() {
    let launch = fresh_launch_id();
    let job_id = "job-of-a-default-mob-member-re-attempted";
    let (fixture, owner) = a_default_mob_fork_result_never_delivered(&launch, job_id).await;
    fixture.shut_down_predecessor().await;
    tokio::time::sleep(Duration::from_millis(5)).await;

    let restarted =
        fixture.restart_state_with(|state, state_root| declare_launch(state, state_root, &launch));
    restarted
        .mob_inventory()
        .await
        .expect("the first verb of the restarted set");
    // The first serve's restore of the default store meets a store that
    // cannot serve now.
    restarted.fail_next_store_restore_for_tests();
    assert!(
        restarted
            .serve_default_mob(support::council_definition(launch.as_str()))
            .await
            .is_err(),
        "the first serve does not restore the default mob"
    );
    assert_eq!(
        restarted
            .quarantined_mobs()
            .await
            .expect("the quarantined mobs")
            .iter()
            .map(|row| (row.mob_id.clone(), row.class))
            .collect::<Vec<_>>(),
        vec![(
            launch.clone(),
            meerkat_mob::MobQuarantineClass::StoreUnavailable
        )],
        "the default store is quarantined under the default mob's id as one that could not serve"
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        completion_records(&fixture, &owner, job_id).await,
        0,
        "a default mob that is not restored is not re-linked"
    );

    // The door failed one restore only: the next serve re-attempts the
    // store and restores the mob.
    restarted
        .serve_default_mob(support::council_definition(launch.as_str()))
        .await
        .expect("the next serve re-attempts the default store");
    assert_relinked_exactly_once(&fixture, &restarted, &owner, job_id).await;
    for (_, handle) in restarted.mob_handles_snapshot().await.unwrap_or_default() {
        let _ = handle.shutdown().await;
    }
    fixture.teardown().await;
}
