//! Consumer contract for a wait on a work item's checklist.
//!
//! `workgraph_wait` with `on: "checklist"` judges the wait's condition over
//! the item's direct entries (the items with a `parent` edge to it) instead
//! of the item:
//!
//! - `until: "closed"` is met when the item's own child join over its
//!   entries reads satisfied (the classification readiness uses, under the
//!   item's failed and cancelled child policies). An entry linked after the
//!   wait was opened is waited for.
//! - `until: "evidence"` is met by the first evidence record appended to any
//!   direct entry: the entries' evidence counts together, above the sum the
//!   commit that recorded the wait read. Evidence on the item itself does
//!   not meet it.
//!
//! The close of the item itself ends a wait on its checklist, whatever the
//! wait is for, and the wake says so (`item_closed_first`): it is told apart
//! from the checklist meeting the condition (`condition_met`).
//!
//! The wait is judged in the commit that writes the item or one of its
//! entries, in the commit that links an entry to the item, and once more
//! when a host observes the deadline.
//!
//! A deadline that passes first wakes the waiter and the owner of the item
//! the wait is on, once each, and no entry's owner. A checklist with
//! nothing to wait for is refused when the wait is opened.
//!
//! Each row runs over the memory store and over the SQLite store.

#![allow(clippy::expect_used, clippy::panic)]

#[macro_use]
mod wait_condition_support;

use chrono::{Duration, Utc};
use meerkat_workgraph::{
    WorkOwnerKey, WorkStatus, WorkWaitDeadlineOutcome, WorkWaitOn, WorkWaitWakeReason,
    WorkWaitWakeRecipient,
};
use serde_json::json;
use wait_condition_support::{Fixture, REALM};

const CHECKLIST: Option<&str> = Some("checklist");

over_both_stores!(
    the_completion_of_the_one_entry_still_open_satisfies_the_wait,
    a_failed_entry_keeps_a_checklist_that_requires_success_waiting_to_the_deadline,
    a_failed_entry_satisfies_a_checklist_that_accepts_failure,
    a_failed_entry_that_propagates_ends_the_wait_when_the_parent_closes,
    the_parents_own_close_ends_a_checklist_wait_for_a_close_as_closed_first,
    a_link_never_satisfies_a_checklist_wait_for_a_close,
    an_entry_linked_after_the_wait_opened_is_waited_for,
    a_checklist_with_nothing_to_wait_for_is_refused_at_open,
    the_timeout_wakes_the_waiter_and_the_parents_owner_and_no_entrys_owner,
    evidence_on_an_entry_satisfies_the_wait_and_the_parents_own_does_not,
    an_entry_linked_later_brings_its_evidence_and_counts,
    the_parents_close_ends_a_checklist_wait_for_evidence_as_closed_first,
    a_checklist_wait_for_evidence_goes_on_over_done_entries_and_evidence_on_one_meets_it,
    the_timeout_of_a_checklist_wait_for_evidence_says_the_deadline_passed,
);

/// A parent with `entries` open entries linked to it.
async fn checklist(
    fx: &Fixture,
    parent: serde_json::Value,
    entries: &[&str],
) -> (
    meerkat_workgraph::WorkItem,
    Vec<meerkat_workgraph::WorkItem>,
) {
    let parent = fx.item_with(parent).await;
    let mut linked = Vec::new();
    for title in entries {
        let entry = fx.item(title).await;
        fx.link_entry(&entry, &parent).await;
        linked.push(entry);
    }
    (parent, linked)
}

/// The wait is met by the completion of the last entry still open, in the
/// commit that completes it: the waiter is owed one wake, named for the item
/// the wait is on, and the timer is told once. An entry completed earlier
/// did not meet it.
async fn the_completion_of_the_one_entry_still_open_satisfies_the_wait(fx: Fixture) {
    let (parent, entries) = checklist(
        &fx,
        json!({ "title": "release checklist" }),
        &["write the notes", "tag the build", "tell the team"],
    )
    .await;
    fx.close(&entries[0], WorkStatus::Completed).await;
    let wait = fx
        .wait(
            &parent,
            "closed",
            CHECKLIST,
            Utc::now() + Duration::hours(1),
        )
        .await;
    assert_eq!(wait.on, WorkWaitOn::Checklist, "{}", fx.store_kind);
    assert_eq!(wait.evidence_count_at_open, None, "{}", fx.store_kind);

    fx.close(&entries[1], WorkStatus::Completed).await;
    fx.assert_still_waiting(&wait, "one entry is still open")
        .await;
    let told_before = fx.told();

    fx.close(&entries[2], WorkStatus::Completed).await;

    fx.assert_ended_for_the_waiter(&wait, &parent, WorkWaitWakeReason::ConditionMet)
        .await;
    assert_eq!(
        fx.told(),
        told_before + 1,
        "the commit that completed the checklist told the timer once ({})",
        fx.store_kind
    );
    // The parent itself is still open: the wait was on its entries.
    assert!(
        fx.current(&parent).await.terminal_at.is_none(),
        "{}",
        fx.store_kind
    );
}

/// Under the default policy an entry must succeed: a failed entry keeps the
/// checklist waiting, also once every other entry is complete, and the
/// deadline ends the wait.
async fn a_failed_entry_keeps_a_checklist_that_requires_success_waiting_to_the_deadline(
    fx: Fixture,
) {
    let (parent, entries) = checklist(
        &fx,
        json!({ "title": "checklist whose entries must succeed" }),
        &["part that fails", "part that succeeds"],
    )
    .await;
    assert_eq!(
        serde_json::to_value(&parent).expect("item as JSON")["failed_child_join_policy"],
        "require_success",
        "the default policy for a failed entry"
    );
    let deadline = Utc::now() + Duration::hours(1);
    let wait = fx.wait(&parent, "closed", CHECKLIST, deadline).await;

    fx.close(&entries[0], WorkStatus::Failed).await;
    fx.assert_still_waiting(&wait, "an entry failed").await;
    fx.close(&entries[1], WorkStatus::Completed).await;
    fx.assert_still_waiting(&wait, "every other entry is complete")
        .await;

    let timed_out = fx.observe(&wait, deadline + Duration::seconds(1)).await;
    assert_eq!(
        timed_out.outcome,
        WorkWaitDeadlineOutcome::TimedOutNoOwner,
        "nobody holds the parent ({})",
        fx.store_kind
    );
    assert_eq!(timed_out.wakes.len(), 1, "{:?}", timed_out.wakes);
    fx.assert_status_reads(&wait, "timed_out", Some(WorkWaitWakeReason::DeadlinePassed))
        .await;
    assert_eq!(
        timed_out.wakes[0].reason,
        WorkWaitWakeReason::DeadlinePassed
    );
}

/// A parent that accepts a failed entry is joined once no entry is open:
/// the failure of its last open entry meets the wait.
async fn a_failed_entry_satisfies_a_checklist_that_accepts_failure(fx: Fixture) {
    let (parent, entries) = checklist(
        &fx,
        json!({
            "title": "checklist that accepts a failed entry",
            "failed_child_join_policy": "accept",
        }),
        &["part that succeeds", "part that fails"],
    )
    .await;
    let wait = fx
        .wait(
            &parent,
            "closed",
            CHECKLIST,
            Utc::now() + Duration::hours(1),
        )
        .await;

    fx.close(&entries[0], WorkStatus::Completed).await;
    fx.assert_still_waiting(&wait, "one entry is still open")
        .await;
    fx.close(&entries[1], WorkStatus::Failed).await;

    fx.assert_ended_for_the_waiter(&wait, &parent, WorkWaitWakeReason::ConditionMet)
        .await;
}

/// A parent that propagates a failed entry is not joined by it: the wait
/// goes on after the entry failed and ends when the parent itself closes,
/// which the child join's reconcile does. The wake says that the item
/// itself closed, not that its checklist is complete.
async fn a_failed_entry_that_propagates_ends_the_wait_when_the_parent_closes(fx: Fixture) {
    let (parent, entries) = checklist(
        &fx,
        json!({
            "title": "checklist that fails with its entry",
            "failed_child_join_policy": "propagate",
        }),
        &["part that fails"],
    )
    .await;
    let wait = fx
        .wait(
            &parent,
            "closed",
            CHECKLIST,
            Utc::now() + Duration::hours(1),
        )
        .await;

    fx.close(&entries[0], WorkStatus::Failed).await;
    fx.assert_still_waiting(&wait, "the entry failed and the parent is still open")
        .await;

    let current = fx.current(&parent).await;
    let closed = fx
        .store
        .reconcile_child_join_atomically(
            REALM,
            &current.namespace,
            &current.id,
            current.revision,
            Utc::now(),
        )
        .await
        .expect("the child join's reconcile")
        .expect("the reconcile closes the parent");
    assert_eq!(closed.status, WorkStatus::Failed, "{}", fx.store_kind);

    fx.assert_ended_for_the_waiter(&wait, &parent, WorkWaitWakeReason::ItemClosedFirst)
        .await;
}

/// The close of the item itself, with an entry still open, ends a wait for
/// the close of its checklist: the waiter is owed one wake whose reason says
/// the item closed first, and the deadline passing afterwards owes nothing.
async fn the_parents_own_close_ends_a_checklist_wait_for_a_close_as_closed_first(fx: Fixture) {
    let (parent, entries) = checklist(
        &fx,
        json!({ "title": "checklist that is cancelled as a whole" }),
        &["an entry that stays open"],
    )
    .await;
    let deadline = Utc::now() + Duration::hours(1);
    let wait = fx.wait(&parent, "closed", CHECKLIST, deadline).await;
    let told_before = fx.told();

    fx.close(&parent, WorkStatus::Cancelled).await;

    fx.assert_ended_for_the_waiter(&wait, &parent, WorkWaitWakeReason::ItemClosedFirst)
        .await;
    assert_eq!(
        fx.told(),
        told_before + 1,
        "the close that ended the wait told the timer once ({})",
        fx.store_kind
    );
    // The entry's later completion and the deadline find the wait ended.
    fx.close(&entries[0], WorkStatus::Completed).await;
    fx.assert_ended_for_the_waiter(&wait, &parent, WorkWaitWakeReason::ItemClosedFirst)
        .await;
    let late = fx.observe(&wait, deadline + Duration::seconds(1)).await;
    assert_eq!(
        late.outcome,
        WorkWaitDeadlineOutcome::AlreadyEnded,
        "{}",
        fx.store_kind
    );
    assert!(late.wakes.is_empty(), "{:?}", late.wakes);
}

/// Linking an entry judges the checklist's waits in the link's own commit,
/// and it never meets a wait for a close wrongly: an entry that is open
/// keeps the checklist incomplete, and one that is already complete changes
/// nothing while another entry is open. The completion of the entries that
/// were open then meets the wait.
async fn a_link_never_satisfies_a_checklist_wait_for_a_close(fx: Fixture) {
    let (parent, entries) = checklist(
        &fx,
        json!({ "title": "checklist that gains entries" }),
        &["the entry that is open"],
    )
    .await;
    let wait = fx
        .wait(
            &parent,
            "closed",
            CHECKLIST,
            Utc::now() + Duration::hours(1),
        )
        .await;
    let told_before = fx.told();

    let done = fx
        .item("an entry that was complete before it was linked")
        .await;
    fx.close(&done, WorkStatus::Completed).await;
    fx.link_entry(&done, &parent).await;
    fx.assert_still_waiting(&wait, "a complete entry was linked")
        .await;

    let open = fx.item("an entry that is open when it is linked").await;
    fx.link_entry(&open, &parent).await;
    fx.assert_still_waiting(&wait, "an open entry was linked")
        .await;
    assert_eq!(
        fx.told(),
        told_before,
        "a link that ended no wait told the timer nothing ({})",
        fx.store_kind
    );

    fx.close(&entries[0], WorkStatus::Completed).await;
    fx.assert_still_waiting(&wait, "the entry linked later is still open")
        .await;
    fx.close(&open, WorkStatus::Completed).await;
    fx.assert_ended_for_the_waiter(&wait, &parent, WorkWaitWakeReason::ConditionMet)
        .await;
}

/// An entry linked after the wait was opened is one of the entries the wait
/// is judged over: the checklist is not complete while it is open.
async fn an_entry_linked_after_the_wait_opened_is_waited_for(fx: Fixture) {
    let (parent, entries) = checklist(
        &fx,
        json!({ "title": "checklist that grows" }),
        &["the first entry"],
    )
    .await;
    let wait = fx
        .wait(
            &parent,
            "closed",
            CHECKLIST,
            Utc::now() + Duration::hours(1),
        )
        .await;

    let late = fx.item("an entry added later").await;
    fx.link_entry(&late, &parent).await;
    fx.close(&entries[0], WorkStatus::Completed).await;
    fx.assert_still_waiting(&wait, "the entry linked later is still open")
        .await;

    fx.close(&late, WorkStatus::Completed).await;
    fx.assert_ended_for_the_waiter(&wait, &parent, WorkWaitWakeReason::ConditionMet)
        .await;
}

/// A wait on a checklist is refused when it is opened if there is nothing
/// to wait for: the item has no entries, or, for a wait for the close of
/// the checklist, every entry is already complete. Nothing is recorded and
/// nothing is owed.
async fn a_checklist_with_nothing_to_wait_for_is_refused_at_open(fx: Fixture) {
    let deadline = Utc::now() + Duration::hours(1);
    let bare = fx.item("item without entries").await;
    for until in ["closed", "evidence"] {
        let refused = fx
            .try_wait(&bare, until, CHECKLIST, deadline)
            .await
            .expect_err("a wait on the checklist of an item without entries");
        assert!(
            refused.to_string().contains("has no entries"),
            "until {until}: {refused} ({})",
            fx.store_kind
        );
    }
    // The same item takes a wait on itself.
    fx.wait(&bare, "closed", None, deadline).await;

    let (parent, entries) = checklist(
        &fx,
        json!({ "title": "checklist that is already complete" }),
        &["the only entry"],
    )
    .await;
    fx.close(&entries[0], WorkStatus::Completed).await;
    let refused = fx
        .try_wait(&parent, "closed", CHECKLIST, deadline)
        .await
        .expect_err("a wait for the close of a checklist that is complete");
    assert!(
        refused.to_string().contains("already complete"),
        "{refused} ({})",
        fx.store_kind
    );
    // New evidence on a completed entry can still come: that wait opens.
    fx.wait(&parent, "evidence", CHECKLIST, deadline).await;

    assert!(fx.owed().await.is_empty(), "{}", fx.store_kind);
}

fn owner_of(recipient: &WorkWaitWakeRecipient) -> Option<&WorkOwnerKey> {
    match recipient {
        WorkWaitWakeRecipient::Owner { owner_key } => Some(owner_key),
        _ => None,
    }
}

/// The deadline of a wait on a checklist wakes the waiter and the owner of
/// the item the wait is on, once each. The owners of its entries are not
/// woken.
async fn the_timeout_wakes_the_waiter_and_the_parents_owner_and_no_entrys_owner(fx: Fixture) {
    let parent = fx.item("checklist somebody holds").await;
    let parent = fx.claim_as(&parent, "parent-owner").await;
    for title in ["an entry somebody else holds", "another such entry"] {
        let entry = fx.item(title).await;
        let entry = fx.claim_as(&entry, "entry-owner").await;
        fx.link_entry(&entry, &parent).await;
    }
    let deadline = Utc::now() + Duration::hours(1);
    let wait = fx.wait(&parent, "closed", CHECKLIST, deadline).await;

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
    assert_eq!(
        first.wakes.len(),
        2,
        "the waiter's wake and one owner's ({}): {:?}",
        fx.store_kind,
        first.wakes
    );
    let owners: Vec<&WorkOwnerKey> = first
        .wakes
        .iter()
        .filter_map(|wake| owner_of(&wake.recipient))
        .collect();
    let parent_owner = parent
        .owner
        .as_ref()
        .map(|owner| &owner.key)
        .expect("the parent is held");
    assert_eq!(
        owners,
        [parent_owner],
        "the one owner woken is the parent's ({}): {:?}",
        fx.store_kind,
        first.wakes
    );
    for wake in &first.wakes {
        assert_eq!(wake.reason, WorkWaitWakeReason::DeadlinePassed, "{wake:?}");
        assert_eq!(wake.item_id, parent.id, "{wake:?}");
    }

    // Once.
    let again = fx.observe(&wait, after).await;
    assert_eq!(
        again.outcome,
        WorkWaitDeadlineOutcome::AlreadyEnded,
        "{}",
        fx.store_kind
    );
    assert!(again.wakes.is_empty(), "{:?}", again.wakes);
    assert_eq!(fx.owed_of(&wait).await, first.wakes, "{}", fx.store_kind);
}

/// A wait for evidence on a checklist is met by the first record appended
/// to a direct entry. Evidence an entry held when the wait was recorded is
/// in the baseline, and evidence appended to the parent itself is not
/// counted at all.
async fn evidence_on_an_entry_satisfies_the_wait_and_the_parents_own_does_not(fx: Fixture) {
    let (parent, entries) = checklist(
        &fx,
        json!({ "title": "checklist whose entries gather sources" }),
        &["entry with a source already", "entry without one"],
    )
    .await;
    fx.add_evidence(&entries[0], "held-by-an-entry").await;
    fx.add_evidence(&parent, "held-by-the-parent").await;
    let wait = fx
        .wait(
            &parent,
            "evidence",
            CHECKLIST,
            Utc::now() + Duration::hours(1),
        )
        .await;
    assert_eq!(wait.on, WorkWaitOn::Checklist, "{}", fx.store_kind);
    assert_eq!(
        wait.evidence_count_at_open,
        Some(1),
        "the entries' evidence together, without the parent's ({})",
        fx.store_kind
    );

    fx.add_evidence(&parent, "added-to-the-parent").await;
    fx.assert_still_waiting(&wait, "evidence on the parent itself")
        .await;
    fx.rename(&entries[1], "entry without one, renamed").await;
    fx.assert_still_waiting(&wait, "a write of an entry that appends no evidence")
        .await;
    let told_before = fx.told();

    fx.add_evidence(&entries[1], "added-to-an-entry").await;

    fx.assert_ended_for_the_waiter(&wait, &parent, WorkWaitWakeReason::ConditionMet)
        .await;
    assert_eq!(
        fx.told(),
        told_before + 1,
        "the commit that appended the entry's evidence told the timer once ({})",
        fx.store_kind
    );
}

/// An entry linked after the wait was opened brings the evidence it holds
/// into the sum, so the sum is then above the baseline: the link's own
/// commit meets the wait, owes the waiter one wake and tells the timer once.
/// Evidence on an item that is not an entry yet does not.
async fn an_entry_linked_later_brings_its_evidence_and_counts(fx: Fixture) {
    let (parent, _entries) = checklist(
        &fx,
        json!({ "title": "checklist that gains an entry with a source" }),
        &["the first entry"],
    )
    .await;
    let wait = fx
        .wait(
            &parent,
            "evidence",
            CHECKLIST,
            Utc::now() + Duration::hours(1),
        )
        .await;
    assert_eq!(wait.evidence_count_at_open, Some(0), "{}", fx.store_kind);

    let late = fx.item("an entry that already has a source").await;
    fx.add_evidence(&late, "held-before-it-was-linked").await;
    fx.assert_still_waiting(&wait, "evidence on an item that is not an entry")
        .await;
    let told_before = fx.told();

    fx.link_entry(&late, &parent).await;

    fx.assert_ended_for_the_waiter(&wait, &parent, WorkWaitWakeReason::ConditionMet)
        .await;
    assert_eq!(
        fx.told(),
        told_before + 1,
        "the link that met the wait told the timer once ({})",
        fx.store_kind
    );
}

/// The close of the item a checklist wait for evidence is on ends the wait:
/// the waiter is owed one wake whose reason says the close came first.
async fn the_parents_close_ends_a_checklist_wait_for_evidence_as_closed_first(fx: Fixture) {
    let (parent, _entries) = checklist(
        &fx,
        json!({ "title": "checklist that is closed before a source comes" }),
        &["an entry"],
    )
    .await;
    let wait = fx
        .wait(
            &parent,
            "evidence",
            CHECKLIST,
            Utc::now() + Duration::hours(1),
        )
        .await;

    fx.close(&parent, WorkStatus::Cancelled).await;

    fx.assert_ended_for_the_waiter(&wait, &parent, WorkWaitWakeReason::ItemClosedFirst)
        .await;
}

/// A wait for evidence on a checklist does not end when its entries are
/// done: it goes on, because a done entry still takes evidence and a new
/// entry can be linked. Such a wait can also be opened over entries that are
/// all done. Evidence added to a completed entry then meets both.
async fn a_checklist_wait_for_evidence_goes_on_over_done_entries_and_evidence_on_one_meets_it(
    fx: Fixture,
) {
    let (parent, entries) = checklist(
        &fx,
        json!({ "title": "checklist whose entries are done before a source comes" }),
        &["the first entry", "the second entry"],
    )
    .await;
    let deadline = Utc::now() + Duration::hours(1);
    let opened_before = fx.wait(&parent, "evidence", CHECKLIST, deadline).await;

    fx.close(&entries[0], WorkStatus::Completed).await;
    fx.close(&entries[1], WorkStatus::Completed).await;
    fx.assert_still_waiting(&opened_before, "every entry closed")
        .await;

    // Opened when every entry is already done: admitted, and it waits.
    let opened_over_done = fx.wait(&parent, "evidence", CHECKLIST, deadline).await;
    assert_eq!(
        opened_over_done.evidence_count_at_open,
        Some(0),
        "{}",
        fx.store_kind
    );
    fx.assert_still_waiting(&opened_over_done, "it was opened over done entries")
        .await;

    let evidenced = fx
        .add_evidence(&entries[0], "added-to-a-completed-entry")
        .await;
    assert_eq!(
        (evidenced.status, evidenced.evidence_refs.len()),
        (WorkStatus::Completed, 1),
        "a completed entry takes the record and stays completed ({})",
        fx.store_kind
    );

    for wait in [&opened_before, &opened_over_done] {
        fx.assert_ended_for_the_waiter(wait, &parent, WorkWaitWakeReason::ConditionMet)
            .await;
    }
}

/// The deadline of a wait for evidence on a checklist times it out: the
/// status read says the deadline passed, as the wakes do.
async fn the_timeout_of_a_checklist_wait_for_evidence_says_the_deadline_passed(fx: Fixture) {
    let (parent, _entries) = checklist(
        &fx,
        json!({ "title": "checklist whose source never comes" }),
        &["an entry"],
    )
    .await;
    let deadline = Utc::now() + Duration::hours(1);
    let wait = fx.wait(&parent, "evidence", CHECKLIST, deadline).await;

    let timed_out = fx.observe(&wait, deadline + Duration::seconds(1)).await;
    assert_eq!(
        timed_out.outcome,
        WorkWaitDeadlineOutcome::TimedOutNoOwner,
        "{}",
        fx.store_kind
    );
    for wake in &timed_out.wakes {
        assert_eq!(wake.reason, WorkWaitWakeReason::DeadlinePassed, "{wake:?}");
    }
    fx.assert_status_reads(&wait, "timed_out", Some(WorkWaitWakeReason::DeadlinePassed))
        .await;
}

/// A write that passed no judging commit is caught when a host observes the
/// wait. A host of an earlier release does not know the waits' domain, so
/// the evidence it appends to an entry ends no wait; the next observation of
/// the wait, before its deadline, counts the entries' evidence and ends it.
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn an_entrys_evidence_written_past_the_judging_commit_is_caught_at_the_next_observation() {
    let fx = wait_condition_support::sqlite();
    let path = fx.path.clone().expect("the SQLite store's file");
    let (parent, entries) = checklist(
        &fx,
        json!({ "title": "checklist an earlier host adds a source to" }),
        &["the entry the earlier host writes"],
    )
    .await;
    let deadline = Utc::now() + Duration::hours(1);
    let wait = fx.wait(&parent, "evidence", CHECKLIST, deadline).await;

    let version = wait_condition_support::hide_wait_domain(&path);
    let earlier = wait_condition_support::sqlite_service(&path);
    let current = earlier
        .get(None, None, entries[0].id.clone())
        .await
        .expect("the entry");
    let add: meerkat_workgraph::AddEvidenceRequest = serde_json::from_value(json!({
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
    fx.assert_still_waiting(&wait, "an earlier host's evidence on an entry")
        .await;

    let observed = fx.observe(&wait, Utc::now()).await;
    assert_eq!(observed.outcome, WorkWaitDeadlineOutcome::Satisfied);
    fx.assert_ended_for_the_waiter(&wait, &parent, WorkWaitWakeReason::ConditionMet)
        .await;
    let again = fx.observe(&wait, deadline + Duration::seconds(1)).await;
    assert_eq!(again.outcome, WorkWaitDeadlineOutcome::AlreadyEnded);
    assert!(again.wakes.is_empty(), "{:?}", again.wakes);
}

/// A refused wait on a checklist provisions nothing: the SQLite file of a
/// store where no wait was recorded keeps its schema without the waits'
/// domain.
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn a_refused_checklist_wait_does_not_add_the_waits_domain_to_the_file() {
    let fx = wait_condition_support::sqlite();
    let path = fx.path.clone().expect("the SQLite store's file");
    let bare = fx.item("item without entries").await;
    fx.try_wait(&bare, "closed", CHECKLIST, Utc::now() + Duration::hours(1))
        .await
        .expect_err("a wait on the checklist of an item without entries");

    let conn =
        rusqlite::Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .expect("open the file to inspect it");
    let domains: Vec<String> = conn
        .prepare("SELECT domain FROM meerkat_schema ORDER BY domain")
        .expect("ledger query")
        .query_map([], |row| row.get(0))
        .expect("ledger rows")
        .collect::<Result<_, _>>()
        .expect("ledger row");
    assert_eq!(domains, ["workgraph"], "the refusal stamped no domain");
}
