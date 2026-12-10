//! What a wait's wake says when one judging finds two facts at once.
//!
//! A wait for evidence, and a wait on a checklist, can end in two ways
//! before the deadline: the condition is met (`condition_met`), or the item
//! the wait is on closes first (`item_closed_first`). One judging can find
//! both: evidence above the count the wait was opened at on an item that is
//! also closed, a checklist that is complete under an item that is also
//! closed. Then THE CONDITION COMES FIRST: the wake says the condition was
//! met. The close-first reason says the condition was not met, so it is
//! given only when the condition is not met and the item itself is closed.
//!
//! Both facts reach one judging only when a write passed no judging commit.
//! A host of an earlier release does not know the waits' domain, so what it
//! writes ends no wait. Each pair is shown twice over the SQLite store: in
//! the commit of this release that writes the second fact, and in a host's
//! observation of the wait after an earlier host wrote both.
//!
//! The same earlier host shows that a claim and a readiness observation are
//! judging commits like every other write of an item: each ends the wait
//! that the earlier host's write met, in its own commit, and tells the
//! host's timer.

#![allow(clippy::expect_used, clippy::panic)]
#![cfg(not(target_arch = "wasm32"))]

mod wait_condition_support;

use chrono::{Duration, Utc};
use meerkat_workgraph::{
    AddEvidenceRequest, CloseWorkItemRequest, ObserveReadinessRequest, WorkGraphService, WorkItem,
    WorkStatus, WorkWait, WorkWaitCondition, WorkWaitDeadlineOutcome, WorkWaitWakeReason,
    WorkWaitWakeRecipientKind,
};
use serde_json::json;
use wait_condition_support::Fixture;

const CHECKLIST: Option<&str> = Some("checklist");

/// A host of an earlier release over the same file: while it stands, the
/// file's ledger names no waits' domain, so its writes judge no wait.
struct EarlierHost {
    service: WorkGraphService,
    path: std::path::PathBuf,
    version: i64,
}

impl EarlierHost {
    fn over(fx: &Fixture) -> Self {
        let path = fx.path.clone().expect("the SQLite store's file");
        let version = wait_condition_support::hide_wait_domain(&path);
        Self {
            service: wait_condition_support::sqlite_service(&path),
            path,
            version,
        }
    }

    async fn current(&self, item: &WorkItem) -> WorkItem {
        self.service
            .get(None, None, item.id.clone())
            .await
            .expect("the item")
    }

    async fn add_evidence(&self, item: &WorkItem, id: &str) {
        let current = self.current(item).await;
        let add: AddEvidenceRequest = serde_json::from_value(json!({
            "id": current.id,
            "expected_revision": current.revision,
            "evidence": { "kind": "note", "id": id },
        }))
        .expect("evidence request");
        self.service
            .add_evidence(add)
            .await
            .expect("the earlier host's evidence");
    }

    async fn close(&self, item: &WorkItem, status: WorkStatus) {
        let current = self.current(item).await;
        self.service
            .close(CloseWorkItemRequest {
                id: current.id,
                realm_id: None,
                namespace: None,
                expected_revision: current.revision,
                status,
            })
            .await
            .expect("the earlier host's close");
    }

    /// The earlier host stops; the file is this release's again.
    fn leaves(self) {
        drop(self.service);
        wait_condition_support::show_wait_domain(&self.path, self.version);
    }
}

async fn checklist(fx: &Fixture, title: &str) -> (WorkItem, WorkItem) {
    let parent = fx.item(title).await;
    let entry = fx.item(&format!("entry of {title}")).await;
    fx.link_entry(&entry, &parent).await;
    (parent, entry)
}

fn deadline() -> chrono::DateTime<Utc> {
    Utc::now() + Duration::hours(1)
}

/// A host's observation of the wait, before its deadline, ends it with
/// `reason` for the waiter and nobody else. The observation's outcome says
/// the state the wait ended in: `item_closed` for a wait for evidence whose
/// item closed first, `satisfied` for every other ending it finds.
async fn the_observation_ends_it(
    fx: &Fixture,
    wait: &WorkWait,
    item: &WorkItem,
    reason: WorkWaitWakeReason,
) {
    fx.assert_still_waiting(wait, "the earlier host's writes")
        .await;
    let observed = fx.observe(wait, Utc::now()).await;
    let outcome = if reason == WorkWaitWakeReason::ItemClosedFirst
        && wait.until == WorkWaitCondition::Evidence
    {
        WorkWaitDeadlineOutcome::ItemClosed
    } else {
        WorkWaitDeadlineOutcome::Satisfied
    };
    assert_eq!(
        observed.outcome, outcome,
        "the outcome of the observation that ended a wait until {:?} on {:?} with {reason:?}",
        wait.until, wait.on
    );
    assert_eq!(observed.wakes.len(), 1, "{:?}", observed.wakes);
    assert_eq!(
        observed.wakes[0].recipient.kind(),
        WorkWaitWakeRecipientKind::Waiter
    );
    assert_eq!(observed.wakes[0].reason, reason, "{:?}", observed.wakes);
    fx.assert_ended_for_the_waiter(wait, item, reason).await;
    let again = fx
        .observe(wait, wait.deadline_at + Duration::seconds(1))
        .await;
    assert_eq!(again.outcome, WorkWaitDeadlineOutcome::AlreadyEnded);
    assert!(again.wakes.is_empty(), "{:?}", again.wakes);
}

// --- evidence above the count the wait was opened at, and the item closed --

#[tokio::test]
async fn evidence_and_the_items_close_found_in_one_commit_end_the_wait_as_condition_met() {
    let fx = wait_condition_support::sqlite();
    let item = fx.item("report an earlier host adds a source to").await;
    let wait = fx.wait(&item, "evidence", None, deadline()).await;

    let earlier = EarlierHost::over(&fx);
    earlier
        .add_evidence(&item, "added-by-the-earlier-host")
        .await;
    earlier.leaves();
    fx.assert_still_waiting(&wait, "the earlier host's evidence")
        .await;

    // This release's close of the item is the commit that finds both.
    fx.close(&item, WorkStatus::Completed).await;
    fx.assert_ended_for_the_waiter(&wait, &item, WorkWaitWakeReason::ConditionMet)
        .await;
}

#[tokio::test]
async fn evidence_and_the_items_close_found_in_one_observation_end_the_wait_as_condition_met() {
    let fx = wait_condition_support::sqlite();
    let item = fx.item("report an earlier host finishes").await;
    let wait = fx.wait(&item, "evidence", None, deadline()).await;

    let earlier = EarlierHost::over(&fx);
    earlier.add_evidence(&item, "added-before-the-close").await;
    earlier.close(&item, WorkStatus::Completed).await;
    earlier.leaves();

    the_observation_ends_it(&fx, &wait, &item, WorkWaitWakeReason::ConditionMet).await;
}

// --- a complete checklist, and its item closed ----------------------------

#[tokio::test]
async fn a_complete_checklist_and_its_items_close_found_in_one_commit_end_the_wait_as_condition_met()
 {
    let fx = wait_condition_support::sqlite();
    let (parent, entry) = checklist(&fx, "checklist an earlier host completes").await;
    let wait = fx.wait(&parent, "closed", CHECKLIST, deadline()).await;

    let earlier = EarlierHost::over(&fx);
    earlier.close(&entry, WorkStatus::Completed).await;
    earlier.leaves();
    fx.assert_still_waiting(&wait, "the earlier host's completion of the entry")
        .await;

    fx.close(&parent, WorkStatus::Completed).await;
    fx.assert_ended_for_the_waiter(&wait, &parent, WorkWaitWakeReason::ConditionMet)
        .await;
}

#[tokio::test]
async fn a_complete_checklist_and_its_items_close_found_in_one_observation_end_the_wait_as_condition_met()
 {
    let fx = wait_condition_support::sqlite();
    let (parent, entry) = checklist(&fx, "checklist an earlier host completes and closes").await;
    let wait = fx.wait(&parent, "closed", CHECKLIST, deadline()).await;

    let earlier = EarlierHost::over(&fx);
    earlier.close(&entry, WorkStatus::Completed).await;
    earlier.close(&parent, WorkStatus::Completed).await;
    earlier.leaves();

    the_observation_ends_it(&fx, &wait, &parent, WorkWaitWakeReason::ConditionMet).await;
}

// --- an entry's new evidence, and the item closed -------------------------

#[tokio::test]
async fn an_entrys_evidence_and_the_items_close_found_in_one_commit_end_the_wait_as_condition_met()
{
    let fx = wait_condition_support::sqlite();
    let (parent, entry) = checklist(&fx, "checklist an earlier host adds a source to").await;
    let wait = fx.wait(&parent, "evidence", CHECKLIST, deadline()).await;

    let earlier = EarlierHost::over(&fx);
    earlier
        .add_evidence(&entry, "added-by-the-earlier-host")
        .await;
    earlier.leaves();
    fx.assert_still_waiting(&wait, "the earlier host's evidence on the entry")
        .await;

    fx.close(&parent, WorkStatus::Cancelled).await;
    fx.assert_ended_for_the_waiter(&wait, &parent, WorkWaitWakeReason::ConditionMet)
        .await;
}

#[tokio::test]
async fn an_entrys_evidence_and_the_items_close_found_in_one_observation_end_the_wait_as_condition_met()
 {
    let fx = wait_condition_support::sqlite();
    let (parent, entry) = checklist(&fx, "checklist an earlier host sources and closes").await;
    let wait = fx.wait(&parent, "evidence", CHECKLIST, deadline()).await;

    let earlier = EarlierHost::over(&fx);
    earlier.add_evidence(&entry, "added-before-the-close").await;
    earlier.close(&parent, WorkStatus::Cancelled).await;
    earlier.leaves();

    the_observation_ends_it(&fx, &wait, &parent, WorkWaitWakeReason::ConditionMet).await;
}

// --- only the item closed: the close-first reason, at the observation -----

/// The item found closed with the condition not met ends the wait with the
/// close-first reason at a host's observation too: a wait for evidence on
/// the item, and a wait on its checklist for a close and for evidence.
#[tokio::test]
async fn an_item_found_closed_with_the_condition_not_met_ends_the_wait_as_closed_first() {
    let fx = wait_condition_support::sqlite();
    let item = fx
        .item("report an earlier host closes without a source")
        .await;
    let for_evidence = fx.wait(&item, "evidence", None, deadline()).await;
    let (parent, _entry) = checklist(&fx, "checklist an earlier host closes as a whole").await;
    let for_the_checklists_close = fx.wait(&parent, "closed", CHECKLIST, deadline()).await;
    let for_the_checklists_evidence = fx.wait(&parent, "evidence", CHECKLIST, deadline()).await;

    let earlier = EarlierHost::over(&fx);
    earlier.close(&item, WorkStatus::Completed).await;
    earlier.close(&parent, WorkStatus::Cancelled).await;
    earlier.leaves();

    the_observation_ends_it(
        &fx,
        &for_evidence,
        &item,
        WorkWaitWakeReason::ItemClosedFirst,
    )
    .await;
    the_observation_ends_it(
        &fx,
        &for_the_checklists_close,
        &parent,
        WorkWaitWakeReason::ItemClosedFirst,
    )
    .await;
    the_observation_ends_it(
        &fx,
        &for_the_checklists_evidence,
        &parent,
        WorkWaitWakeReason::ItemClosedFirst,
    )
    .await;
}

// --- a claim and a readiness observation are judging commits --------------

/// Every commit that writes an item judges the waits it can end and tells
/// the timer when it ended one, a claim too: the claim of an item whose
/// evidence an earlier host added ends the wait for that evidence as met,
/// in the claim's own commit, and tells the timer once.
#[tokio::test]
async fn a_claim_ends_the_wait_an_earlier_hosts_evidence_met_and_tells_the_timer() {
    let fx = wait_condition_support::sqlite();
    let item = fx
        .item("report an earlier host sourced before it was claimed")
        .await;
    let wait = fx.wait(&item, "evidence", None, deadline()).await;

    let earlier = EarlierHost::over(&fx);
    earlier
        .add_evidence(&item, "added-by-the-earlier-host")
        .await;
    earlier.leaves();
    fx.assert_still_waiting(&wait, "the earlier host's evidence")
        .await;
    let told_before = fx.told();

    fx.claim_as(&item, "claiming-worker").await;

    fx.assert_ended_for_the_waiter(&wait, &item, WorkWaitWakeReason::ConditionMet)
        .await;
    assert_eq!(
        fx.told(),
        told_before + 1,
        "the claim that ended the wait told the timer once"
    );
}

/// The same for a readiness observation: it writes the item, so it ends the
/// wait an earlier host's evidence met and tells the timer once.
#[tokio::test]
async fn a_readiness_observation_ends_the_wait_an_earlier_hosts_evidence_met_and_tells_the_timer() {
    let fx = wait_condition_support::sqlite();
    let item = fx
        .item("report an earlier host sourced before it was looked at")
        .await;
    let wait = fx.wait(&item, "evidence", None, deadline()).await;

    let earlier = EarlierHost::over(&fx);
    earlier
        .add_evidence(&item, "added-by-the-earlier-host")
        .await;
    earlier.leaves();
    fx.assert_still_waiting(&wait, "the earlier host's evidence")
        .await;
    let told_before = fx.told();

    let current = fx.current(&item).await;
    let request: ObserveReadinessRequest = serde_json::from_value(json!({
        "id": current.id,
        "expected_revision": current.revision,
        "observed_at": Utc::now(),
    }))
    .expect("readiness request");
    fx.service
        .observe_readiness(request)
        .await
        .expect("observe the item's readiness");

    fx.assert_ended_for_the_waiter(&wait, &item, WorkWaitWakeReason::ConditionMet)
        .await;
    assert_eq!(
        fx.told(),
        told_before + 1,
        "the readiness observation that ended the wait told the timer once"
    );
}
