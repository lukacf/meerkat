//! Consumer contract for a wait for evidence on a work item.
//!
//! `workgraph_wait` with `until: "evidence"` asks to be told when an evidence
//! record is appended to an item, and names a deadline. The waiter is woken
//! once, at the first of three things:
//!
//! - an evidence record is appended to the item after the commit that
//!   recorded the wait (the wake's reason is `condition_met`);
//! - the item closes (the wake's reason is `item_closed_first`);
//! - the deadline passes (the waiter and the item's owner are each woken
//!   once, as for a wait for a close).
//!
//! The wait is judged by the item's evidence count against the count the
//! commit that recorded the wait read (`evidence_count_at_open`): every
//! appended record counts, whatever its kind, and evidence the item already
//! held, a replay that appends nothing and evidence on another item do not.
//! It is judged in the commit that writes the item and once more when a
//! host observes the deadline.
//!
//! Each row runs over the memory store and over the SQLite store.

#![allow(clippy::expect_used, clippy::panic)]

#[macro_use]
mod wait_condition_support;

use std::sync::Arc;

use chrono::{Duration, Utc};
use meerkat_workgraph::{
    AddEvidenceRequest, GoalConfirmRequest, GoalCreateRequest, WorkGraphService, WorkNamespace,
    WorkStatus, WorkWaitDeadlineOutcome, WorkWaitTimer, WorkWaitTimerArmed, WorkWaitTimerError,
    WorkWaitTimerRequest, WorkWaitWakeDelivery, WorkWaitWakeReason, WorkWaitWakeRecipientKind,
};
use serde_json::json;
use wait_condition_support::{Fixture, REALM};

over_both_stores!(
    evidence_added_after_the_wait_opened_satisfies_it_in_the_adding_commit,
    evidence_the_item_held_before_the_wait_opened_does_not_satisfy_it,
    a_replay_that_appends_nothing_does_not_satisfy_the_wait,
    evidence_on_another_item_does_not_satisfy_the_wait,
    a_goal_confirmation_counts_as_evidence,
    a_ref_that_withdraws_earlier_evidence_counts_as_evidence,
    a_close_without_evidence_ends_the_wait_and_the_wake_says_the_close_came_first,
    the_baseline_is_the_count_the_recording_commit_read,
    the_deadline_times_a_wait_for_evidence_out_and_wakes_the_waiter_and_the_owner_once_each,
    a_wait_for_evidence_is_refused_on_a_closed_item,
    evidence_added_after_the_close_changes_nothing_of_a_wait_the_close_ended,
);

/// Evidence appended after the wait was opened ends the wait in the commit
/// that appends it: the waiter is owed one wake, the item's owner none, and
/// the host's timer is told once. Later evidence and a later deadline owe
/// nothing more.
async fn evidence_added_after_the_wait_opened_satisfies_it_in_the_adding_commit(fx: Fixture) {
    let item = fx.claimed("report that needs a source").await;
    let deadline = Utc::now() + Duration::hours(1);
    let wait = fx.wait(&item, "evidence", None, deadline).await;
    assert_eq!(
        wait.evidence_count_at_open,
        Some(0),
        "the wait was opened on an item without evidence ({})",
        fx.store_kind
    );
    fx.assert_still_waiting(&wait, "it was opened").await;
    let told_before = fx.told();

    fx.add_evidence(&item, "source-1").await;

    fx.assert_ended_for_the_waiter(&wait, &item, WorkWaitWakeReason::ConditionMet)
        .await;
    assert_eq!(
        fx.told(),
        told_before + 1,
        "the commit that ended the wait told the timer once ({})",
        fx.store_kind
    );

    // Once: more evidence and the deadline find the wait ended.
    fx.add_evidence(&item, "source-2").await;
    fx.assert_ended_for_the_waiter(&wait, &item, WorkWaitWakeReason::ConditionMet)
        .await;
    let late = fx.observe(&wait, deadline + Duration::seconds(1)).await;
    assert_eq!(
        late.outcome,
        WorkWaitDeadlineOutcome::AlreadyEnded,
        "{}",
        fx.store_kind
    );
    assert!(late.wakes.is_empty(), "{:?}", late.wakes);
    assert_eq!(fx.owed_of(&wait).await.len(), 1, "{}", fx.store_kind);
}

/// Evidence the item held when the wait was recorded is the wait's
/// baseline: it does not meet the wait, and neither does a write of the
/// item that appends nothing. The next record does.
async fn evidence_the_item_held_before_the_wait_opened_does_not_satisfy_it(fx: Fixture) {
    let item = fx.claimed("report with two sources already").await;
    fx.add_evidence(&item, "held-1").await;
    fx.add_evidence(&item, "held-2").await;
    let wait = fx
        .wait(&item, "evidence", None, Utc::now() + Duration::hours(1))
        .await;
    assert_eq!(
        wait.evidence_count_at_open,
        Some(2),
        "the baseline is the evidence the item held ({})",
        fx.store_kind
    );

    fx.rename(&item, "report with two sources, renamed").await;
    fx.assert_still_waiting(&wait, "a write that appends no evidence")
        .await;

    fx.add_evidence(&item, "new-1").await;
    fx.assert_ended_for_the_waiter(&wait, &item, WorkWaitWakeReason::ConditionMet)
        .await;
}

/// An exact replay of an evidence record the item already holds appends
/// nothing, so it does not meet the wait.
async fn a_replay_that_appends_nothing_does_not_satisfy_the_wait(fx: Fixture) {
    let item = fx.claimed("report whose source is sent twice").await;
    let evidence = json!({ "kind": "note", "id": "sent-twice" });
    fx.add_evidence_ref(&item, evidence.clone()).await;
    let wait = fx
        .wait(&item, "evidence", None, Utc::now() + Duration::hours(1))
        .await;
    assert_eq!(wait.evidence_count_at_open, Some(1), "{}", fx.store_kind);

    let before = fx.current(&item).await;
    let replay = fx.evidence_request(&item, evidence).await;
    let replayed = fx
        .service
        .add_evidence_idempotent(replay)
        .await
        .expect("an exact replay answers the item as it is");
    assert_eq!(
        (replayed.revision, replayed.evidence_refs.len()),
        (before.revision, 1),
        "the replay appended nothing ({})",
        fx.store_kind
    );
    fx.assert_still_waiting(&wait, "a replay that appended nothing")
        .await;

    fx.add_evidence(&item, "sent-once").await;
    fx.assert_ended_for_the_waiter(&wait, &item, WorkWaitWakeReason::ConditionMet)
        .await;
}

/// Evidence appended to another item of the namespace does not meet the
/// wait.
async fn evidence_on_another_item_does_not_satisfy_the_wait(fx: Fixture) {
    let item = fx.claimed("report somebody waits on").await;
    let other = fx.claimed("another report").await;
    let wait = fx
        .wait(&item, "evidence", None, Utc::now() + Duration::hours(1))
        .await;

    fx.add_evidence(&other, "for-the-other").await;
    fx.assert_still_waiting(&wait, "evidence on another item")
        .await;

    fx.add_evidence(&item, "for-this-one").await;
    fx.assert_ended_for_the_waiter(&wait, &item, WorkWaitWakeReason::ConditionMet)
        .await;
}

/// The evidence a goal's confirmation appends is an appended record like
/// any other: it meets a wait for evidence on the goal's item.
async fn a_goal_confirmation_counts_as_evidence(fx: Fixture) {
    let request: GoalCreateRequest = serde_json::from_value(json!({
        "title": "goal whose confirmation somebody waits for",
        "target": { "kind": "owner", "owner_key": { "kind": "label", "id": "pursuing-worker" } },
    }))
    .expect("goal request");
    let goal = fx.service.create_goal(request).await.expect("the goal");
    let wait = fx
        .wait(
            &goal.item,
            "evidence",
            None,
            Utc::now() + Duration::hours(1),
        )
        .await;

    let current = fx.current(&goal.item).await;
    let confirm: GoalConfirmRequest = serde_json::from_value(json!({
        "binding_id": goal.attention.binding_id,
        "expected_revision": current.revision,
        "evidence": { "kind": "note", "id": "confirmation-1" },
    }))
    .expect("confirmation request");
    let confirmed = fx
        .service
        .goal_confirm(confirm)
        .await
        .expect("the goal's confirmation");
    assert_eq!(
        confirmed.item.evidence_refs.len(),
        current.evidence_refs.len() + 1,
        "the confirmation appended one record ({})",
        fx.store_kind
    );

    fx.assert_ended_for_the_waiter(&wait, &goal.item, WorkWaitWakeReason::ConditionMet)
        .await;
}

/// A record that withdraws earlier evidence is itself an appended record:
/// it meets the wait, although the item then holds no more evidence that
/// stands than before.
async fn a_ref_that_withdraws_earlier_evidence_counts_as_evidence(fx: Fixture) {
    let item = fx.claimed("report whose source is taken back").await;
    fx.add_evidence(&item, "mistaken").await;
    let wait = fx
        .wait(&item, "evidence", None, Utc::now() + Duration::hours(1))
        .await;
    assert_eq!(wait.evidence_count_at_open, Some(1), "{}", fx.store_kind);

    let withdrawn = fx
        .add_evidence_ref(
            &item,
            json!({ "kind": "note", "id": "takes-it-back", "withdraws": ["mistaken"] }),
        )
        .await;
    assert!(
        withdrawn.is_evidence_withdrawn(0),
        "the earlier record is withdrawn ({})",
        fx.store_kind
    );

    fx.assert_ended_for_the_waiter(&wait, &item, WorkWaitWakeReason::ConditionMet)
        .await;
}

/// The close of the item ends a wait for evidence that no evidence met: the
/// waiter is owed one wake whose reason says the close came first, and the
/// owner none. The deadline passing afterwards owes nothing.
async fn a_close_without_evidence_ends_the_wait_and_the_wake_says_the_close_came_first(
    fx: Fixture,
) {
    let item = fx.claimed("report that is closed without a source").await;
    let deadline = Utc::now() + Duration::hours(1);
    let wait = fx.wait(&item, "evidence", None, deadline).await;
    let told_before = fx.told();

    fx.close(&item, WorkStatus::Completed).await;

    fx.assert_ended_for_the_waiter(&wait, &item, WorkWaitWakeReason::ItemClosedFirst)
        .await;
    assert_eq!(
        fx.told(),
        told_before + 1,
        "the close that ended the wait told the timer once ({})",
        fx.store_kind
    );
    let late = fx.observe(&wait, deadline + Duration::seconds(1)).await;
    assert_eq!(
        late.outcome,
        WorkWaitDeadlineOutcome::AlreadyEnded,
        "{}",
        fx.store_kind
    );
    assert!(late.wakes.is_empty(), "{:?}", late.wakes);
}

/// A host's timer that appends one evidence record to the wait's item while
/// it arms the deadline: a write between the opener's read of the item and
/// the commit that records the wait.
struct WritingTimer {
    service: WorkGraphService,
}

#[async_trait::async_trait]
impl WorkWaitTimer for WritingTimer {
    async fn arm(
        &self,
        request: &WorkWaitTimerRequest,
    ) -> Result<WorkWaitTimerArmed, WorkWaitTimerError> {
        let item = self
            .service
            .get(None, None, request.item_id.clone())
            .await
            .expect("the item the wait is opened on");
        let add: AddEvidenceRequest = serde_json::from_value(json!({
            "id": item.id,
            "expected_revision": item.revision,
            "evidence": { "kind": "note", "id": "written-while-the-deadline-was-armed" },
        }))
        .expect("evidence request");
        self.service
            .add_evidence(add)
            .await
            .expect("evidence written while the deadline is armed");
        Ok(WorkWaitTimerArmed::new(
            format!("deadline-of-{}", request.wait_id),
            WorkWaitWakeDelivery::OwedOnly,
            Vec::new(),
        ))
    }

    fn wakes_may_be_owed(&self) {}
}

/// The baseline is the count the commit that recorded the wait read, not
/// the count the opener read before it: evidence written between the two is
/// in the baseline and does not meet the wait.
async fn the_baseline_is_the_count_the_recording_commit_read(fx: Fixture) {
    let writing =
        WorkGraphService::with_scope(Arc::clone(&fx.store), REALM, WorkNamespace::default());
    fx.store
        .wait_timer_slot()
        .expect("the store keeps a timer slot")
        .install(Arc::new(WritingTimer { service: writing }));
    let item = fx
        .claimed("report that gains a source while a wait is opened")
        .await;
    fx.add_evidence(&item, "held-before").await;

    let wait = fx
        .wait(&item, "evidence", None, Utc::now() + Duration::hours(1))
        .await;
    assert_eq!(
        fx.current(&item).await.evidence_refs.len(),
        2,
        "the timer wrote one record while it armed the deadline ({})",
        fx.store_kind
    );
    assert_eq!(
        wait.evidence_count_at_open,
        Some(2),
        "the opener read one record, the recording commit two ({})",
        fx.store_kind
    );

    fx.rename(&item, "report that gained a source").await;
    fx.assert_still_waiting(&wait, "a write that appends no evidence")
        .await;

    fx.add_evidence(&item, "after-the-wait-was-recorded").await;
    fx.assert_ended_for_the_waiter(&wait, &item, WorkWaitWakeReason::ConditionMet)
        .await;
}

/// The deadline passing with no new evidence times the wait out: the waiter
/// and the owner who holds the item are each owed one wake, once. Evidence
/// appended afterwards owes nothing more.
async fn the_deadline_times_a_wait_for_evidence_out_and_wakes_the_waiter_and_the_owner_once_each(
    fx: Fixture,
) {
    let item = fx.claimed("report whose source never came").await;
    let deadline = Utc::now() + Duration::hours(1);
    let wait = fx.wait(&item, "evidence", None, deadline).await;

    let early = fx.observe(&wait, deadline - Duration::seconds(1)).await;
    assert_eq!(
        early.outcome,
        WorkWaitDeadlineOutcome::NotDue,
        "{}",
        fx.store_kind
    );
    assert!(early.wakes.is_empty(), "{:?}", early.wakes);

    let after = deadline + Duration::seconds(1);
    let first = fx.observe(&wait, after).await;
    assert_eq!(
        first.outcome,
        WorkWaitDeadlineOutcome::TimedOut,
        "{}",
        fx.store_kind
    );
    fx.assert_status_reads(&wait, "timed_out", Some(WorkWaitWakeReason::DeadlinePassed))
        .await;
    let recipients: Vec<WorkWaitWakeRecipientKind> = first
        .wakes
        .iter()
        .map(|wake| wake.recipient.kind())
        .collect();
    assert_eq!(
        recipients,
        [
            WorkWaitWakeRecipientKind::Waiter,
            WorkWaitWakeRecipientKind::Owner
        ],
        "one wake for the waiter and one for the owner ({}): {:?}",
        fx.store_kind,
        first.wakes
    );
    for wake in &first.wakes {
        assert_eq!(wake.reason, WorkWaitWakeReason::DeadlinePassed, "{wake:?}");
        assert_eq!(wake.item_id, item.id, "{wake:?}");
    }

    let again = fx.observe(&wait, after).await;
    assert_eq!(
        again.outcome,
        WorkWaitDeadlineOutcome::AlreadyEnded,
        "{}",
        fx.store_kind
    );
    assert!(again.wakes.is_empty(), "{:?}", again.wakes);

    fx.add_evidence(&item, "too-late").await;
    assert_eq!(fx.state_of(&wait).await, "timed_out", "{}", fx.store_kind);
    assert_eq!(
        fx.owed_of(&wait).await,
        first.wakes,
        "evidence after the timeout owes nothing more ({})",
        fx.store_kind
    );
}

/// A wait for evidence on a closed item is refused as a wait for its close
/// is: there is nothing to wait for.
async fn a_wait_for_evidence_is_refused_on_a_closed_item(fx: Fixture) {
    let item = fx.claimed("report already done").await;
    fx.close(&item, WorkStatus::Completed).await;
    let refused = fx
        .try_wait(&item, "evidence", None, Utc::now() + Duration::hours(1))
        .await
        .expect_err("a wait for evidence on a closed item");
    assert!(
        refused.to_string().contains("already closed"),
        "{refused} ({})",
        fx.store_kind
    );
    assert!(fx.owed().await.is_empty(), "{}", fx.store_kind);
}

/// A wait for evidence that the close of its item ended stays ended so: an
/// evidence record added to the closed item afterwards neither reopens the
/// wait nor makes it satisfied, owes no second wake and tells the timer
/// nothing.
async fn evidence_added_after_the_close_changes_nothing_of_a_wait_the_close_ended(fx: Fixture) {
    let item = fx
        .claimed("report that gets its source after it was closed")
        .await;
    let wait = fx
        .wait(&item, "evidence", None, Utc::now() + Duration::hours(1))
        .await;
    fx.close(&item, WorkStatus::Completed).await;
    fx.assert_ended_for_the_waiter(&wait, &item, WorkWaitWakeReason::ItemClosedFirst)
        .await;
    let ended = fx.stored(&wait).await;
    let told_before = fx.told();

    let evidenced = fx.add_evidence(&item, "added-after-the-close").await;
    assert_eq!(
        evidenced.evidence_refs.len(),
        1,
        "a closed item takes the record ({})",
        fx.store_kind
    );

    assert_eq!(
        fx.stored(&wait).await,
        ended,
        "the wait is as the close left it ({})",
        fx.store_kind
    );
    fx.assert_ended_for_the_waiter(&wait, &item, WorkWaitWakeReason::ItemClosedFirst)
        .await;
    assert_eq!(fx.told(), told_before, "{}", fx.store_kind);
}

/// A write that passed no judging commit is caught when a host observes the
/// wait. A host of an earlier release does not know the waits' domain, so
/// the evidence it appends ends no wait; the next observation of the wait,
/// before its deadline, counts the item's evidence and ends it.
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn evidence_written_past_the_judging_commit_is_caught_at_the_next_observation() {
    let fx = wait_condition_support::sqlite();
    let path = fx.path.clone().expect("the SQLite store's file");
    let item = fx.claimed("report an earlier host adds a source to").await;
    let deadline = Utc::now() + Duration::hours(1);
    let wait = fx.wait(&item, "evidence", None, deadline).await;

    // The earlier host: the file's ledger names no wait domain to it.
    let version = wait_condition_support::hide_wait_domain(&path);
    let earlier = wait_condition_support::sqlite_service(&path);
    let current = earlier
        .get(None, None, item.id.clone())
        .await
        .expect("the item");
    let add: AddEvidenceRequest = serde_json::from_value(json!({
        "id": current.id,
        "expected_revision": current.revision,
        "evidence": { "kind": "note", "id": "added-by-the-earlier-host" },
    }))
    .expect("evidence request");
    earlier
        .add_evidence(add)
        .await
        .expect("the earlier host's evidence");
    drop(earlier);
    wait_condition_support::show_wait_domain(&path, version);

    // Its write ended no wait.
    fx.assert_still_waiting(&wait, "an earlier host's evidence")
        .await;

    // The observation counts the evidence, before the deadline.
    let observed = fx.observe(&wait, Utc::now()).await;
    assert_eq!(observed.outcome, WorkWaitDeadlineOutcome::Satisfied);
    assert_eq!(observed.wakes.len(), 1, "{:?}", observed.wakes);
    assert_eq!(
        observed.wakes[0].recipient.kind(),
        WorkWaitWakeRecipientKind::Waiter
    );
    assert_eq!(observed.wakes[0].reason, WorkWaitWakeReason::ConditionMet);
    fx.assert_ended_for_the_waiter(&wait, &item, WorkWaitWakeReason::ConditionMet)
        .await;

    // Once.
    let again = fx.observe(&wait, deadline + Duration::seconds(1)).await;
    assert_eq!(again.outcome, WorkWaitDeadlineOutcome::AlreadyEnded);
    assert!(again.wakes.is_empty(), "{:?}", again.wakes);
}
