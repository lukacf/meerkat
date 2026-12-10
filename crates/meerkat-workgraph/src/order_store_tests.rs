//! Rows of the order storage: what one commit writes, what each failed check
//! answers and that it then writes nothing, the hold, and the reads.
//!
//! Every row takes its store, and `order_store_rows!` at the end of this
//! file runs each of them on the Memory store and on the SQLite store, so
//! the two stores are held to the same assertions. Rows that only one store
//! can have (two connections, a reopened file, the schema) are in
//! `order_store_tests/sqlite_rows.rs`.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use chrono::{DateTime, TimeZone, Utc};

use crate::machine::WorkGraphMachine;
use crate::order::{
    WorkActor, WorkAuthorityBasis, WorkOrder, WorkOrderDecision, WorkOrderEvent,
    WorkOrderEventKind, WorkOrderId, WorkOrderInputKind, WorkOrderKind, WorkOrderParty,
    WorkOrderReceipt, WorkOrderState, WorkOrderStep, WorkOrderSubject, WorkOrderTerms,
};
use crate::order_hold::{WorkOrderCommitHold, WorkOrderHeldStepOutcome};
use crate::order_store::{
    WorkOrderEventQuery, WorkOrderItemCondition, WorkOrderItemPart, WorkOrderKeyedInput,
    WorkOrderLiveSlot, WorkOrderPagePosition, WorkOrderQuery, WorkOrderSecondWrite,
    WorkOrderStepCommit, WorkOrderStepOutcome,
};
use crate::store::WorkGraphEventFilter;
use crate::targets::WorkItemTargets;
use crate::types::{
    AttentionDelegatedAuthority, AttentionProjectionPolicy, ClaimWorkItemRequest,
    CreateWorkItemRequest, WorkAdmission, WorkAdmissionKey, WorkAttentionBinding,
    WorkAttentionBindingId, WorkAttentionMode, WorkAttentionStatus, WorkAttentionTarget, WorkEdge,
    WorkEdgeKind, WorkGraphEvent, WorkGraphEventKind, WorkItem, WorkItemId, WorkItemRef,
    WorkNamespace, WorkOwner, WorkOwnerKey,
};
use crate::{DisabledWorkGraphStore, WORK_ORDER_PROTOCOL, WorkGraphError, WorkGraphStore};

const REALM: &str = "realm-a";

pub(crate) fn namespace() -> WorkNamespace {
    WorkNamespace::default()
}

fn at(second: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 11, 28, 9, 0, second).unwrap()
}

fn principal(id: &str) -> WorkOwnerKey {
    WorkOwnerKey::principal(id).unwrap()
}

pub(crate) fn party(id: &str) -> WorkOrderParty {
    WorkOrderParty::local(principal(id)).unwrap()
}

fn admission(key: &str) -> WorkAdmission {
    WorkAdmission {
        key: WorkAdmissionKey::new(key).unwrap(),
        request_digest: format!("v1:sha256:{}", "a".repeat(64)),
    }
}

/// An offered order `id` from `ops` to `dev`, made under `key` at `second`.
pub(crate) fn offered(id: &str, key: &str, subject: WorkOrderSubject, second: u32) -> WorkOrder {
    let actor = WorkActor::host_principal(principal("ops")).unwrap();
    let kind = match subject {
        WorkOrderSubject::Item { .. } => WorkOrderKind::Transfer,
        WorkOrderSubject::Proposed(_) => WorkOrderKind::Assign,
    };
    WorkOrder {
        id: WorkOrderId::new(id).unwrap(),
        realm_id: REALM.to_string(),
        namespace: namespace(),
        protocol: WORK_ORDER_PROTOCOL,
        version: 1,
        kind,
        offerer: party("ops"),
        acceptor: party("dev"),
        subject,
        parent: None,
        terms: WorkOrderTerms::default(),
        state: WorkOrderState::Offered,
        closure: None,
        supersedes: None,
        superseded_by: None,
        counterpart_order: None,
        decisions: vec![WorkOrderDecision {
            step: WorkOrderStep::Offer,
            input: WorkOrderInputKind::Offer,
            actor: Some(actor.record()),
            authority: WorkAuthorityBasis::NamespaceGrant {
                realm_id: REALM.to_string(),
                namespace: namespace(),
            },
            identity: Some(admission(key)),
            order_version: 1,
            item_revision_before: None,
            item_revision_after: None,
            reason: None,
            lapse_cause: None,
            sever_cause: None,
            at: at(second),
        }],
        created_at: at(second),
        updated_at: at(second),
        terminal_at: None,
    }
}

pub(crate) fn proposed() -> WorkOrderSubject {
    WorkOrderSubject::Proposed(crate::ProposedWorkItem::new("write the report"))
}

fn event(order: &WorkOrder, kind: WorkOrderEventKind) -> WorkOrderEvent {
    WorkOrderEvent {
        seq: None,
        realm_id: order.realm_id.clone(),
        namespace: order.namespace.clone(),
        kind,
        at: order.updated_at,
        order: order.clone(),
        transfer: None,
    }
}

fn receipt(order: &WorkOrder) -> WorkOrderReceipt {
    order.receipt(WorkOrderStep::Offer).unwrap()
}

/// The offer step of `order`.
pub(super) fn offer_step(order: &WorkOrder) -> WorkOrderStepCommit {
    WorkOrderStepCommit::new(
        Some(WorkOrderKeyedInput::new(
            order.offerer.clone(),
            receipt(order),
        )),
        None,
        order.clone(),
        event(order, WorkOrderEventKind::Offered),
    )
}

/// `order` moved to `state` at the next version, by no keyed input.
fn moved(order: &WorkOrder, state: WorkOrderState, second: u32) -> WorkOrder {
    let mut after = order.clone();
    after.state = state;
    after.version += 1;
    after.updated_at = at(second);
    after
}

async fn item(store: &dyn WorkGraphStore, title: &str) -> WorkItem {
    let (item, created) = WorkGraphMachine::create_item(
        CreateWorkItemRequest {
            title: title.to_string(),
            ..CreateWorkItemRequest::default()
        },
        REALM.to_string(),
        namespace(),
        at(0),
    )
    .unwrap();
    store.insert_item(item, created).await.unwrap()
}

fn committed(outcome: WorkOrderStepOutcome) -> crate::WorkOrderStepCommitted {
    match outcome {
        WorkOrderStepOutcome::Committed(committed) => *committed,
        other => panic!("expected a committed step, got {other:?}"),
    }
}

async fn orders(store: &dyn WorkGraphStore) -> Vec<WorkOrder> {
    store
        .list_orders(WorkOrderQuery::new(REALM, namespace()))
        .await
        .unwrap()
}

async fn order_events(store: &dyn WorkGraphStore) -> Vec<WorkOrderEvent> {
    store
        .list_order_events(WorkOrderEventQuery::new(REALM, namespace()))
        .await
        .unwrap()
}

async fn one_commit_writes_the_order_its_key_and_its_ledger_entry(store: impl WorkGraphStore) {
    let order = offered("order-1", "key-1", proposed(), 1);

    let done = committed(store.commit_order_step(offer_step(&order)).await.unwrap());

    assert_eq!(done.order, order);
    assert_eq!(done.event_seq, 1);
    assert!(done.second.is_none() && done.item.is_none());
    assert_eq!(
        store
            .get_order(REALM, &namespace(), &order.id)
            .await
            .unwrap(),
        Some(order.clone())
    );
    assert_eq!(
        store
            .get_order_input(
                REALM,
                &namespace(),
                &party("ops"),
                &WorkAdmissionKey::new("key-1").unwrap()
            )
            .await
            .unwrap(),
        Some(receipt(&order))
    );
    let ledger = order_events(&store).await;
    assert_eq!(ledger.len(), 1);
    assert_eq!(ledger[0].seq, Some(1));
    assert_eq!(ledger[0].kind, WorkOrderEventKind::Offered);
    assert_eq!(ledger[0].order, order);
    // The order ledger is its own: the item ledger holds nothing.
    assert!(
        store
            .list_events(WorkGraphEventFilter::default())
            .await
            .unwrap()
            .is_empty()
    );
}

async fn a_read_is_scoped_to_its_realm_and_namespace(store: impl WorkGraphStore) {
    let order = offered("order-1", "key-1", proposed(), 1);
    committed(store.commit_order_step(offer_step(&order)).await.unwrap());
    let other = WorkNamespace::new("other").unwrap();

    assert_eq!(
        store
            .get_order("realm-b", &namespace(), &order.id)
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        store.get_order(REALM, &other, &order.id).await.unwrap(),
        None
    );
    assert_eq!(
        store
            .get_order_input(
                REALM,
                &other,
                &party("ops"),
                &WorkAdmissionKey::new("key-1").unwrap()
            )
            .await
            .unwrap(),
        None
    );
    assert!(
        store
            .list_orders(WorkOrderQuery::new(REALM, other.clone()))
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .list_order_events(WorkOrderEventQuery::new(REALM, other))
            .await
            .unwrap()
            .is_empty()
    );
}

async fn a_recorded_key_answers_the_first_receipt_and_writes_nothing(store: impl WorkGraphStore) {
    let first = offered("order-1", "key-1", proposed(), 1);
    committed(store.commit_order_step(offer_step(&first)).await.unwrap());

    // Another order under the same key: the store does not judge, it hands
    // back what the key recorded first.
    let again = offered("order-2", "key-1", proposed(), 2);
    let outcome = store.commit_order_step(offer_step(&again)).await.unwrap();

    assert_eq!(
        outcome,
        WorkOrderStepOutcome::KeyRecorded(Box::new(receipt(&first)))
    );
    assert_eq!(orders(&store).await, vec![first]);
    assert_eq!(order_events(&store).await.len(), 1);
}

/// A stale submitter named a public item. Neither the primary nor the second
/// version conflict may return a winner whose subject or parent is private.
async fn a_version_conflict_checks_the_winners_own_items(store: impl WorkGraphStore) {
    use crate::{WorkAudience, WorkGraphAudienceGrant};

    store.opt_into_named_audiences().await.unwrap();
    let team = WorkAudience::new("reviewers").unwrap();
    let (private, created) = WorkGraphMachine::create_item_in_audience(
        CreateWorkItemRequest {
            title: "review notes".into(),
            ..Default::default()
        },
        REALM.into(),
        namespace(),
        at(0),
        &team,
    )
    .unwrap();
    let private = store.insert_item(private, created).await.unwrap();
    let public = item(&store, "public task").await;
    let by_subject = offered(
        "by-subject",
        "first",
        WorkOrderSubject::item(private.id.clone(), private.revision),
        1,
    );
    let mut by_parent = offered("by-parent", "second", proposed(), 1);
    by_parent.parent = Some(crate::order::WorkOrderParent::new(private.id.clone()));

    for winner in [by_subject, by_parent] {
        committed(store.commit_order_step(offer_step(&winner)).await.unwrap());
        let public_subject = || WorkOrderSubject::item(public.id.clone(), public.revision);
        let stale = offered(winner.id.as_str(), "new-key", public_subject(), 2);
        let replacement = offered("replacement", "replace-key", public_subject(), 2);
        let mut superseded = moved(&stale, WorkOrderState::Superseded, 3);
        superseded.version = 3;
        let attempts = || {
            [
                offer_step(&stale),
                offer_step(&replacement).with_second(WorkOrderSecondWrite::new(
                    2,
                    superseded.clone(),
                    event(&superseded, WorkOrderEventKind::Superseded),
                )),
            ]
        };
        for (mut outside, mut inside) in attempts().into_iter().zip(attempts()) {
            outside.item_reader = Some(WorkGraphAudienceGrant::outside_every_audience());
            assert!(matches!(store.commit_order_step(outside).await,
                Err(WorkGraphError::NotFound { id, .. }) if id == private.id));
            inside.item_reader = Some(WorkGraphAudienceGrant::member_of([team.clone()]));
            assert!(matches!(store.commit_order_step(inside).await.unwrap(),
                WorkOrderStepOutcome::OrderMoved { current: Some(row), .. } if *row == winner));
        }
    }
    assert_eq!(orders(&store).await.len(), 2);
    assert_eq!(order_events(&store).await.len(), 2);
}

async fn an_order_at_another_version_is_reported_and_nothing_is_written(
    store: impl WorkGraphStore,
) {
    let order = offered("order-1", "key-1", proposed(), 1);
    committed(store.commit_order_step(offer_step(&order)).await.unwrap());

    // An offer of an id that exists.
    let mut duplicate = offered("order-1", "key-2", proposed(), 2);
    duplicate.acceptor = party("qa");
    let outcome = store
        .commit_order_step(offer_step(&duplicate))
        .await
        .unwrap();
    assert_eq!(
        outcome,
        WorkOrderStepOutcome::OrderMoved {
            order_id: order.id.clone(),
            expected: None,
            current: Some(Box::new(order.clone())),
        }
    );

    // A step that expects version 2 of an order at version 1.
    let mut ahead = moved(&order, WorkOrderState::Declined, 3);
    ahead.version = 3;
    let step = WorkOrderStepCommit::new(
        None,
        Some(2),
        ahead.clone(),
        event(&ahead, WorkOrderEventKind::Declined),
    );
    let outcome = store.commit_order_step(step).await.unwrap();
    assert_eq!(
        outcome,
        WorkOrderStepOutcome::OrderMoved {
            order_id: order.id.clone(),
            expected: Some(2),
            current: Some(Box::new(order.clone())),
        }
    );

    // A step on an order that does not exist.
    let ghost = moved(
        &offered("order-9", "key-9", proposed(), 1),
        WorkOrderState::Declined,
        3,
    );
    let step = WorkOrderStepCommit::new(
        None,
        Some(1),
        ghost.clone(),
        event(&ghost, WorkOrderEventKind::Declined),
    );
    let outcome = store.commit_order_step(step).await.unwrap();
    assert_eq!(
        outcome,
        WorkOrderStepOutcome::OrderMoved {
            order_id: ghost.id.clone(),
            expected: Some(1),
            current: None,
        }
    );

    assert_eq!(orders(&store).await, vec![order]);
    assert_eq!(order_events(&store).await.len(), 1);
    assert_eq!(
        store
            .get_order_input(
                REALM,
                &namespace(),
                &party("ops"),
                &WorkAdmissionKey::new("key-2").unwrap()
            )
            .await
            .unwrap(),
        None
    );
}

async fn a_later_step_moves_the_order_and_keeps_the_first_receipt(store: impl WorkGraphStore) {
    let order = offered("order-1", "key-1", proposed(), 1);
    committed(store.commit_order_step(offer_step(&order)).await.unwrap());

    let declined = moved(&order, WorkOrderState::Declined, 5);
    let step = WorkOrderStepCommit::new(
        None,
        Some(1),
        declined.clone(),
        event(&declined, WorkOrderEventKind::Declined),
    );
    let done = committed(store.commit_order_step(step).await.unwrap());

    assert_eq!(done.event_seq, 2);
    assert_eq!(
        store
            .get_order(REALM, &namespace(), &order.id)
            .await
            .unwrap(),
        Some(declined)
    );
    // The key still answers the receipt of the offer, as recorded.
    assert_eq!(
        store
            .get_order_input(
                REALM,
                &namespace(),
                &party("ops"),
                &WorkAdmissionKey::new("key-1").unwrap()
            )
            .await
            .unwrap(),
        Some(receipt(&order))
    );
    let one = store
        .list_order_events(WorkOrderEventQuery {
            after_seq: Some(1),
            ..WorkOrderEventQuery::new(REALM, namespace())
        })
        .await
        .unwrap();
    assert_eq!(one.len(), 1);
    assert_eq!(one[0].kind, WorkOrderEventKind::Declined);
}

async fn a_pin_needs_the_item_at_its_revision_and_writes_nothing_of_it(store: impl WorkGraphStore) {
    let subject = item(&store, "the report").await;
    let item_events_before = store
        .list_events(WorkGraphEventFilter::default())
        .await
        .unwrap()
        .len();

    // The wrong revision.
    let stale = offered(
        "order-1",
        "key-1",
        WorkOrderSubject::item(subject.id.clone(), subject.revision + 1),
        1,
    );
    let step = offer_step(&stale).with_item(WorkOrderItemPart::pin(
        subject.id.clone(),
        subject.revision + 1,
    ));
    assert_eq!(
        store.commit_order_step(step).await.unwrap(),
        WorkOrderStepOutcome::ItemMoved {
            item_id: subject.id.clone(),
            expected: subject.revision + 1,
            current: Some(subject.revision),
        }
    );

    // No such item.
    let missing = WorkItemId::generated();
    let ghost = offered(
        "order-2",
        "key-2",
        WorkOrderSubject::item(missing.clone(), 1),
        1,
    );
    let step = offer_step(&ghost).with_item(WorkOrderItemPart::pin(missing.clone(), 1));
    assert_eq!(
        store.commit_order_step(step).await.unwrap(),
        WorkOrderStepOutcome::ItemMoved {
            item_id: missing,
            expected: 1,
            current: None,
        }
    );
    assert!(orders(&store).await.is_empty());
    assert!(order_events(&store).await.is_empty());

    // The right revision: the order is written, the item is not touched.
    let good = offered(
        "order-3",
        "key-3",
        WorkOrderSubject::item(subject.id.clone(), subject.revision),
        2,
    );
    let step =
        offer_step(&good).with_item(WorkOrderItemPart::pin(subject.id.clone(), subject.revision));
    let done = committed(store.commit_order_step(step).await.unwrap());
    assert!(done.item.is_none());
    assert_eq!(
        store
            .get_item(REALM, &namespace(), &subject.id)
            .await
            .unwrap()
            .unwrap(),
        subject
    );
    assert_eq!(
        store
            .list_events(WorkGraphEventFilter::default())
            .await
            .unwrap()
            .len(),
        item_events_before
    );
}

async fn an_item_has_one_offered_and_one_accepted_order(store: impl WorkGraphStore) {
    let subject = item(&store, "the report").await;
    let on_item = |id: &str, key: &str, second: u32| {
        offered(
            id,
            key,
            WorkOrderSubject::item(subject.id.clone(), subject.revision),
            second,
        )
    };
    let first = on_item("order-1", "key-1", 1);
    committed(store.commit_order_step(offer_step(&first)).await.unwrap());

    // A second offered order on the item.
    let second = on_item("order-2", "key-2", 2);
    assert_eq!(
        store.commit_order_step(offer_step(&second)).await.unwrap(),
        WorkOrderStepOutcome::SlotTaken {
            item_id: subject.id.clone(),
            slot: WorkOrderLiveSlot::Offered,
            order_id: first.id.clone(),
        }
    );
    assert_eq!(orders(&store).await, vec![first.clone()]);

    // Once the first is accepted the offered slot is free again, and the
    // accepted slot is held.
    let accepted = moved(&first, WorkOrderState::Accepted, 3);
    let step = WorkOrderStepCommit::new(
        None,
        Some(1),
        accepted.clone(),
        event(&accepted, WorkOrderEventKind::Accepted),
    );
    committed(store.commit_order_step(step).await.unwrap());
    committed(store.commit_order_step(offer_step(&second)).await.unwrap());

    // The second cannot be accepted while the first is.
    let also_accepted = moved(&second, WorkOrderState::Accepted, 4);
    let step = WorkOrderStepCommit::new(
        None,
        Some(1),
        also_accepted.clone(),
        event(&also_accepted, WorkOrderEventKind::Accepted),
    );
    assert_eq!(
        store.commit_order_step(step.clone()).await.unwrap(),
        WorkOrderStepOutcome::SlotTaken {
            item_id: subject.id.clone(),
            slot: WorkOrderLiveSlot::Accepted,
            order_id: first.id.clone(),
        }
    );

    // The same step that also ends the first one (a hand-over) commits:
    // the slot is judged over the state the step leaves.
    let ended = moved(&accepted, WorkOrderState::Closed, 4);
    let step = step.with_second(WorkOrderSecondWrite::new(
        2,
        ended.clone(),
        event(&ended, WorkOrderEventKind::Closed),
    ));
    let done = committed(store.commit_order_step(step).await.unwrap());
    assert_eq!(done.second, Some(ended));
    let ledger = order_events(&store).await;
    let kinds: Vec<_> = ledger.iter().map(|entry| (entry.kind, entry.seq)).collect();
    assert_eq!(
        kinds,
        vec![
            (WorkOrderEventKind::Offered, Some(1)),
            (WorkOrderEventKind::Accepted, Some(2)),
            (WorkOrderEventKind::Offered, Some(3)),
            // The second order's entry first, then the step's own.
            (WorkOrderEventKind::Closed, Some(4)),
            (WorkOrderEventKind::Accepted, Some(5)),
        ]
    );
}

async fn a_second_order_at_another_version_stops_the_whole_step(store: impl WorkGraphStore) {
    let old = offered("order-1", "key-1", proposed(), 1);
    committed(store.commit_order_step(offer_step(&old)).await.unwrap());

    let replacement = offered("order-2", "key-2", proposed(), 2);
    let superseded = moved(&old, WorkOrderState::Superseded, 2);
    let mut wrong = superseded.clone();
    wrong.version = 6;
    let step = offer_step(&replacement).with_second(WorkOrderSecondWrite::new(
        5,
        wrong.clone(),
        event(&wrong, WorkOrderEventKind::Superseded),
    ));
    assert_eq!(
        store.commit_order_step(step).await.unwrap(),
        WorkOrderStepOutcome::OrderMoved {
            order_id: old.id.clone(),
            expected: Some(5),
            current: Some(Box::new(old.clone())),
        }
    );
    assert_eq!(orders(&store).await, vec![old.clone()]);

    let step = offer_step(&replacement).with_second(WorkOrderSecondWrite::new(
        1,
        superseded.clone(),
        event(&superseded, WorkOrderEventKind::Superseded),
    ));
    committed(store.commit_order_step(step).await.unwrap());
    assert_eq!(orders(&store).await, vec![replacement, superseded]);
}

async fn an_item_swap_and_an_item_insert_commit_with_their_order(store: impl WorkGraphStore) {
    let subject = item(&store, "the report").await;
    let owner = WorkOwner::new(principal("dev"));
    let (claimed, claimed_event) = WorkGraphMachine::claim_item(
        subject.clone(),
        ClaimWorkItemRequest {
            id: subject.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: subject.revision,
            owner: owner.clone(),
            lease_seconds: None,
            lease_expires_at: None,
        },
        at(2),
    )
    .unwrap();

    // A swap at the wrong revision writes nothing, the order included.
    let order = offered(
        "order-1",
        "key-1",
        WorkOrderSubject::item(subject.id.clone(), claimed.revision),
        2,
    );
    let step = offer_step(&order).with_item(WorkOrderItemPart::cas(
        claimed.clone(),
        subject.revision + 7,
        vec![claimed_event.clone()],
        Vec::new(),
    ));
    assert_eq!(
        store.commit_order_step(step).await.unwrap(),
        WorkOrderStepOutcome::ItemMoved {
            item_id: subject.id.clone(),
            expected: subject.revision + 7,
            current: Some(subject.revision),
        }
    );
    assert!(orders(&store).await.is_empty());

    let step = offer_step(&order).with_item(WorkOrderItemPart::cas(
        claimed.clone(),
        subject.revision,
        vec![claimed_event],
        Vec::new(),
    ));
    let done = committed(store.commit_order_step(step).await.unwrap());
    let stored = store
        .get_item(REALM, &namespace(), &subject.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(done.item.as_ref(), Some(&stored));
    assert_eq!(stored.revision, claimed.revision);
    assert_eq!(
        stored.claim.as_ref().map(|claim| &claim.owner),
        Some(&owner)
    );

    // An insert: the new item and its ledger entries arrive with the order.
    let (fresh, created_event) = WorkGraphMachine::create_item(
        CreateWorkItemRequest {
            title: "a new item".to_string(),
            ..CreateWorkItemRequest::default()
        },
        REALM.to_string(),
        namespace(),
        at(3),
    )
    .unwrap();
    let assign = offered(
        "order-2",
        "key-2",
        WorkOrderSubject::item(fresh.id.clone(), fresh.revision),
        3,
    );
    let step = offer_step(&assign).with_item(WorkOrderItemPart::insert(
        fresh.clone(),
        vec![created_event],
        None,
    ));
    committed(store.commit_order_step(step.clone()).await.unwrap());
    assert!(
        store
            .get_item(REALM, &namespace(), &fresh.id)
            .await
            .unwrap()
            .is_some()
    );
    let item_kinds: Vec<_> = store
        .list_events(WorkGraphEventFilter::default())
        .await
        .unwrap()
        .into_iter()
        .map(|entry| entry.kind)
        .collect();
    assert_eq!(
        item_kinds,
        vec![
            WorkGraphEventKind::Created,
            WorkGraphEventKind::Claimed,
            WorkGraphEventKind::Created,
        ]
    );

    // The same item id again is a conflict, with nothing written.
    let mut again = step;
    again.input = None;
    again.order.id = WorkOrderId::new("order-3").unwrap();
    again.event.order.id = again.order.id.clone();
    let error = store.commit_order_step(again).await.unwrap_err();
    assert!(matches!(error, WorkGraphError::Conflict(_)), "{error:?}");
    assert_eq!(orders(&store).await.len(), 2);
}

async fn a_malformed_step_is_refused_before_anything_is_read(store: impl WorkGraphStore) {
    let order = offered("order-1", "key-1", proposed(), 1);

    // The ledger entry carries another order.
    let mut step = offer_step(&order);
    step.event.order.version = 4;
    // An offer above version 1.
    let mut high = offer_step(&order);
    high.order.version = 2;
    high.event.order.version = 2;
    // A receipt of another order.
    let mut foreign = offer_step(&order);
    foreign.input = Some(WorkOrderKeyedInput::new(
        party("ops"),
        receipt(&offered("order-7", "key-1", proposed(), 1)),
    ));
    // A second order that is the step's own order.
    let own = moved(&order, WorkOrderState::Superseded, 2);
    let twice = offer_step(&order).with_second(WorkOrderSecondWrite::new(
        1,
        own.clone(),
        event(&own, WorkOrderEventKind::Superseded),
    ));

    for step in [step, high, foreign, twice] {
        let error = store.commit_order_step(step).await.unwrap_err();
        assert!(
            matches!(error, WorkGraphError::InvalidInput(_)),
            "{error:?}"
        );
    }
    assert!(orders(&store).await.is_empty());
    assert!(order_events(&store).await.is_empty());
}

async fn orders_are_listed_newest_first_by_the_query_and_cut_after_a_position(
    store: impl WorkGraphStore,
) {
    let mut made = Vec::new();
    for (index, second) in [5u32, 1, 9, 3].into_iter().enumerate() {
        let mut order = offered(
            &format!("order-{index}"),
            &format!("key-{index}"),
            proposed(),
            second,
        );
        if index == 2 {
            order.acceptor = party("qa");
        }
        committed(store.commit_order_step(offer_step(&order)).await.unwrap());
        made.push(order);
    }
    let ids = |orders: Vec<WorkOrder>| {
        orders
            .into_iter()
            .map(|order| order.id.as_str().to_string())
            .collect::<Vec<_>>()
    };

    // created_at descending: seconds 9, 5, 3, 1.
    assert_eq!(
        ids(orders(&store).await),
        vec!["order-2", "order-0", "order-3", "order-1"]
    );

    // Two orders at one instant fall back to the id, descending.
    let mut tie = offered("order-9", "key-9", proposed(), 5);
    tie.created_at = at(5);
    committed(store.commit_order_step(offer_step(&tie)).await.unwrap());
    assert_eq!(
        ids(orders(&store).await),
        vec!["order-2", "order-9", "order-0", "order-3", "order-1"]
    );

    // A page, then the page after its last row.
    let page = store
        .list_orders(WorkOrderQuery {
            limit: Some(2),
            ..WorkOrderQuery::new(REALM, namespace())
        })
        .await
        .unwrap();
    let last = WorkOrderPagePosition::of(page.last().unwrap());
    assert_eq!(ids(page), vec!["order-2", "order-9"]);
    let rest = store
        .list_orders(WorkOrderQuery {
            after: Some(last),
            ..WorkOrderQuery::new(REALM, namespace())
        })
        .await
        .unwrap();
    assert_eq!(ids(rest), vec!["order-0", "order-3", "order-1"]);

    // By party, by acceptor and by state.
    let by_party = |party: WorkOrderParty| WorkOrderQuery {
        party: Some(party),
        ..WorkOrderQuery::new(REALM, namespace())
    };
    assert_eq!(
        ids(store.list_orders(by_party(party("qa"))).await.unwrap()),
        vec!["order-2"]
    );
    assert_eq!(
        store
            .list_orders(by_party(party("ops")))
            .await
            .unwrap()
            .len(),
        5
    );
    assert!(
        store
            .list_orders(by_party(party("nobody")))
            .await
            .unwrap()
            .is_empty()
    );
    let dev_pending = WorkOrderQuery {
        acceptor_party: Some(party("dev")),
        states: BTreeSet::from([WorkOrderState::Offered]),
        ..WorkOrderQuery::new(REALM, namespace())
    };
    assert_eq!(store.list_orders(dev_pending).await.unwrap().len(), 4);
    let closed = WorkOrderQuery {
        states: BTreeSet::from([WorkOrderState::Closed]),
        ..WorkOrderQuery::new(REALM, namespace())
    };
    assert!(store.list_orders(closed).await.unwrap().is_empty());
}

async fn both_orders_of_a_step_cannot_take_one_slot(store: impl WorkGraphStore) {
    let subject = item(&store, "the report").await;
    let on_item = |id: &str, key: &str, second: u32| {
        offered(
            id,
            key,
            WorkOrderSubject::item(subject.id.clone(), subject.revision),
            second,
        )
    };
    let first = on_item("order-1", "key-1", 1);
    committed(store.commit_order_step(offer_step(&first)).await.unwrap());

    // A new offer on the item whose second order stays offered on it.
    let kept = moved(&first, WorkOrderState::Offered, 2);
    let another = on_item("order-2", "key-2", 2);
    let step = offer_step(&another).with_second(WorkOrderSecondWrite::new(
        1,
        kept.clone(),
        event(&kept, WorkOrderEventKind::Offered),
    ));
    let error = store.commit_order_step(step).await.unwrap_err();
    assert!(
        matches!(error, WorkGraphError::InvalidInput(_)),
        "{error:?}"
    );
    assert_eq!(orders(&store).await, vec![first]);
    assert_eq!(order_events(&store).await.len(), 1);
}

async fn the_two_orders_of_a_step_pass_a_slot_between_them(store: impl WorkGraphStore) {
    let subject = item(&store, "the report").await;
    let on_item = |id: &str, key: &str, second: u32| {
        offered(
            id,
            key,
            WorkOrderSubject::item(subject.id.clone(), subject.revision),
            second,
        )
    };
    let first = on_item("order-1", "key-1", 1);
    committed(store.commit_order_step(offer_step(&first)).await.unwrap());
    let accepted = moved(&first, WorkOrderState::Accepted, 2);
    let step = WorkOrderStepCommit::new(
        None,
        Some(1),
        accepted.clone(),
        event(&accepted, WorkOrderEventKind::Accepted),
    );
    committed(store.commit_order_step(step).await.unwrap());
    let second = on_item("order-2", "key-2", 3);
    committed(store.commit_order_step(offer_step(&second)).await.unwrap());

    // One step ends the first as its own order and gives the accepted slot
    // to the second, written as the step's second order: the slot is judged
    // over the state the step leaves, whichever of the two is written first.
    let ended = moved(&accepted, WorkOrderState::Closed, 4);
    let taken = moved(&second, WorkOrderState::Accepted, 4);
    let step = WorkOrderStepCommit::new(
        None,
        Some(2),
        ended.clone(),
        event(&ended, WorkOrderEventKind::Closed),
    )
    .with_second(WorkOrderSecondWrite::new(
        1,
        taken.clone(),
        event(&taken, WorkOrderEventKind::Accepted),
    ));
    let done = committed(store.commit_order_step(step).await.unwrap());
    assert_eq!(done.order, ended);
    assert_eq!(done.second, Some(taken.clone()));
    let holding = store
        .list_orders(WorkOrderQuery {
            item_id: Some(subject.id.clone()),
            states: BTreeSet::from([WorkOrderState::Accepted]),
            ..WorkOrderQuery::new(REALM, namespace())
        })
        .await
        .unwrap();
    assert_eq!(holding, vec![taken]);

    // The slot is the second's now: a third order cannot be accepted there.
    let third = on_item("order-3", "key-3", 5);
    committed(store.commit_order_step(offer_step(&third)).await.unwrap());
    let also = moved(&third, WorkOrderState::Accepted, 6);
    let step = WorkOrderStepCommit::new(
        None,
        Some(1),
        also.clone(),
        event(&also, WorkOrderEventKind::Accepted),
    );
    assert_eq!(
        store.commit_order_step(step).await.unwrap(),
        WorkOrderStepOutcome::SlotTaken {
            item_id: subject.id.clone(),
            slot: WorkOrderLiveSlot::Accepted,
            order_id: second.id.clone(),
        }
    );
}

async fn an_item_insert_links_its_parent_in_the_same_commit(store: impl WorkGraphStore) {
    let parent = item(&store, "the parent").await;
    let (child, created_event) = WorkGraphMachine::create_item(
        CreateWorkItemRequest {
            title: "the child".to_string(),
            ..CreateWorkItemRequest::default()
        },
        REALM.to_string(),
        namespace(),
        at(2),
    )
    .unwrap();
    let edge = WorkEdge {
        realm_id: REALM.to_string(),
        namespace: namespace(),
        kind: WorkEdgeKind::Parent,
        from_id: child.id.clone(),
        to_id: parent.id.clone(),
        created_at: at(2),
    };
    let linked = |edge: &WorkEdge| {
        WorkGraphEvent::graph(
            REALM.to_string(),
            namespace(),
            WorkGraphEventKind::Linked,
            at(2),
            serde_json::json!({ "edge": edge }),
        )
    };
    let order = offered(
        "order-1",
        "key-1",
        WorkOrderSubject::item(child.id.clone(), child.revision),
        2,
    );
    let insert = |edge: &WorkEdge| {
        offer_step(&order).with_item(WorkOrderItemPart::insert(
            child.clone(),
            vec![created_event.clone()],
            Some((edge.clone(), linked(edge))),
        ))
    };

    // A parent that is not stored: the link is refused as the item ledger's
    // own link is, and nothing is written, the new item included.
    let mut dangling = edge.clone();
    dangling.to_id = WorkItemId::generated();
    let error = store
        .commit_order_step(insert(&dangling))
        .await
        .unwrap_err();
    assert!(
        matches!(error, WorkGraphError::InvalidTransition(_)),
        "{error:?}"
    );
    assert!(orders(&store).await.is_empty());
    assert_eq!(
        store
            .get_item(REALM, &namespace(), &child.id)
            .await
            .unwrap(),
        None
    );
    assert!(
        store
            .list_edges(REALM, &namespace())
            .await
            .unwrap()
            .is_empty()
    );

    let done = committed(store.commit_order_step(insert(&edge)).await.unwrap());

    let stored = store
        .get_item(REALM, &namespace(), &child.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(done.item.as_ref(), Some(&stored));
    assert_eq!(
        store.list_edges(REALM, &namespace()).await.unwrap(),
        vec![edge]
    );
    let item_kinds: Vec<_> = store
        .list_events(WorkGraphEventFilter::default())
        .await
        .unwrap()
        .into_iter()
        .map(|entry| entry.kind)
        .collect();
    assert_eq!(
        item_kinds,
        vec![
            WorkGraphEventKind::Created,
            WorkGraphEventKind::Created,
            WorkGraphEventKind::Linked,
        ]
    );
}

fn attention(
    binding_id: &str,
    item: &WorkItem,
    status: WorkAttentionStatus,
) -> WorkAttentionBinding {
    WorkAttentionBinding {
        binding_id: WorkAttentionBindingId::new(binding_id).unwrap(),
        work_ref: WorkItemRef {
            realm_id: item.realm_id.clone(),
            namespace: item.namespace.clone(),
            item_id: item.id.clone(),
        },
        target: WorkAttentionTarget::LoweredOwner {
            owner_key: principal("dev"),
        },
        mode: WorkAttentionMode::Pursue,
        status,
        machine_state: Default::default(),
        delegated_authority: AttentionDelegatedAuthority::AddEvidence,
        projection_policy: AttentionProjectionPolicy::default(),
        created_at: at(1),
        updated_at: at(1),
    }
}

fn attention_event(binding: &WorkAttentionBinding) -> WorkGraphEvent {
    WorkGraphEvent::graph(
        binding.work_ref.realm_id.clone(),
        binding.work_ref.namespace.clone(),
        WorkGraphEventKind::AttentionUpdated,
        binding.updated_at,
        serde_json::json!({ "attention": binding }),
    )
}

/// `binding` as an update leaves it: in `status`, one revision on.
fn attention_moved(
    binding: &WorkAttentionBinding,
    status: WorkAttentionStatus,
) -> WorkAttentionBinding {
    let mut after = binding.clone();
    after.status = status;
    after.machine_state.revision += 1;
    after.updated_at = at(2);
    after
}

async fn a_swap_rewrites_the_items_attention_in_the_same_commit(store: impl WorkGraphStore) {
    let subject = item(&store, "the report").await;
    let active = attention("attention-1", &subject, WorkAttentionStatus::Active);
    let idle = attention("attention-2", &subject, WorkAttentionStatus::Stopped);
    for binding in [&active, &idle] {
        store
            .insert_attention_for_existing_item(
                binding.clone(),
                subject.revision,
                attention_event(binding),
            )
            .await
            .unwrap();
    }
    let (claimed, claimed_event) = WorkGraphMachine::claim_item(
        subject.clone(),
        ClaimWorkItemRequest {
            id: subject.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: subject.revision,
            owner: WorkOwner::new(principal("dev")),
            lease_seconds: None,
            lease_expires_at: None,
        },
        at(2),
    )
    .unwrap();
    let order = offered(
        "order-1",
        "key-1",
        WorkOrderSubject::item(subject.id.clone(), claimed.revision),
        2,
    );
    let swap = |updates: Vec<(WorkAttentionBinding, u64)>| {
        offer_step(&order).with_item(WorkOrderItemPart::cas(
            claimed.clone(),
            subject.revision,
            vec![claimed_event.clone()],
            updates
                .into_iter()
                .map(|(binding, expected)| {
                    let entry = attention_event(&binding);
                    (binding, expected, entry)
                })
                .collect(),
        ))
    };
    let revision = active.machine_state.revision;
    let stopped = attention_moved(&active, WorkAttentionStatus::Stopped);
    let woken = attention_moved(&idle, WorkAttentionStatus::Active);

    // A binding at another revision.
    let error = store
        .commit_order_step(swap(vec![(stopped.clone(), revision + 5)]))
        .await
        .unwrap_err();
    assert!(
        matches!(
            error,
            WorkGraphError::StaleRevision { expected, actual, .. }
                if expected == revision + 5 && actual == revision
        ),
        "{error:?}"
    );
    // A binding that is not stored.
    let mut ghost = stopped.clone();
    ghost.binding_id = WorkAttentionBindingId::new("attention-9").unwrap();
    let error = store
        .commit_order_step(swap(vec![(ghost, revision)]))
        .await
        .unwrap_err();
    assert!(
        matches!(error, WorkGraphError::NotFound { .. }),
        "{error:?}"
    );
    // A second active binding on a target the first still holds.
    let error = store
        .commit_order_step(swap(vec![(woken.clone(), revision)]))
        .await
        .unwrap_err();
    assert!(matches!(error, WorkGraphError::Conflict(_)), "{error:?}");
    // Two updates that would both hold the target once applied.
    let mut twice = attention_moved(&active, WorkAttentionStatus::Active);
    twice.updated_at = at(3);
    let error = store
        .commit_order_step(swap(vec![(woken.clone(), revision), (twice, revision)]))
        .await
        .unwrap_err();
    assert!(matches!(error, WorkGraphError::Conflict(_)), "{error:?}");

    // None of them wrote anything: not the order, the item or a binding.
    assert!(orders(&store).await.is_empty());
    assert!(order_events(&store).await.is_empty());
    assert_eq!(
        store
            .get_item(REALM, &namespace(), &subject.id)
            .await
            .unwrap(),
        Some(subject.clone())
    );
    for binding in [&active, &idle] {
        assert_eq!(
            store
                .get_attention(REALM, &namespace(), &binding.binding_id)
                .await
                .unwrap()
                .as_ref(),
            Some(binding)
        );
    }
    let item_events_before = store
        .list_events(WorkGraphEventFilter::default())
        .await
        .unwrap()
        .len();

    // The target passes from one binding to the other inside one batch.
    committed(
        store
            .commit_order_step(swap(vec![
                (woken.clone(), revision),
                (stopped.clone(), revision),
            ]))
            .await
            .unwrap(),
    );
    for binding in [&woken, &stopped] {
        assert_eq!(
            store
                .get_attention(REALM, &namespace(), &binding.binding_id)
                .await
                .unwrap()
                .as_ref(),
            Some(binding)
        );
    }
    let item_kinds: Vec<_> = store
        .list_events(WorkGraphEventFilter::default())
        .await
        .unwrap()
        .into_iter()
        .skip(item_events_before)
        .map(|entry| entry.kind)
        .collect();
    assert_eq!(
        item_kinds,
        vec![
            WorkGraphEventKind::Claimed,
            WorkGraphEventKind::AttentionUpdated,
            WorkGraphEventKind::AttentionUpdated,
        ]
    );
}

async fn the_order_ledger_is_read_by_order_after_a_seq_and_up_to_a_limit(
    store: impl WorkGraphStore,
) {
    let first = offered("order-1", "key-1", proposed(), 1);
    let second = offered("order-2", "key-2", proposed(), 2);
    for order in [&first, &second] {
        committed(store.commit_order_step(offer_step(order)).await.unwrap());
    }
    for (order, at_second) in [(&first, 3), (&second, 4)] {
        let declined = moved(order, WorkOrderState::Declined, at_second);
        let step = WorkOrderStepCommit::new(
            None,
            Some(1),
            declined.clone(),
            event(&declined, WorkOrderEventKind::Declined),
        );
        committed(store.commit_order_step(step).await.unwrap());
    }
    let read = |query: WorkOrderEventQuery| {
        let store = &store;
        async move {
            store
                .list_order_events(query)
                .await
                .unwrap()
                .into_iter()
                .map(|entry| (entry.seq, entry.order.id.as_str().to_string(), entry.kind))
                .collect::<Vec<_>>()
        }
    };
    let scope = || WorkOrderEventQuery::new(REALM, namespace());
    let offered_kind = WorkOrderEventKind::Offered;
    let declined_kind = WorkOrderEventKind::Declined;

    assert_eq!(
        read(WorkOrderEventQuery {
            order_id: Some(first.id.clone()),
            ..scope()
        })
        .await,
        vec![
            (Some(1), "order-1".to_string(), offered_kind),
            (Some(3), "order-1".to_string(), declined_kind),
        ]
    );
    assert_eq!(
        read(WorkOrderEventQuery {
            order_id: Some(second.id.clone()),
            after_seq: Some(2),
            ..scope()
        })
        .await,
        vec![(Some(4), "order-2".to_string(), declined_kind)]
    );
    assert_eq!(
        read(WorkOrderEventQuery {
            after_seq: Some(1),
            limit: Some(2),
            ..scope()
        })
        .await,
        vec![
            (Some(2), "order-2".to_string(), offered_kind),
            (Some(3), "order-1".to_string(), declined_kind),
        ]
    );
    assert!(
        read(WorkOrderEventQuery {
            after_seq: Some(4),
            ..scope()
        })
        .await
        .is_empty()
    );
    assert!(
        read(WorkOrderEventQuery {
            limit: Some(0),
            ..scope()
        })
        .await
        .is_empty()
    );
    assert!(
        store
            .list_orders(WorkOrderQuery {
                limit: Some(0),
                ..WorkOrderQuery::new(REALM, namespace())
            })
            .await
            .unwrap()
            .is_empty()
    );
}

/// A hold for rows: it runs the step or leaves it, and answers as it is
/// told to, whatever it did.
pub(crate) struct RowHold {
    runs: bool,
    answers: bool,
    asked: AtomicUsize,
}

impl RowHold {
    pub(crate) fn new(runs: bool, answers: bool) -> Self {
        Self {
            runs,
            answers,
            asked: AtomicUsize::new(0),
        }
    }

    /// The answer stands: the step runs.
    pub(crate) fn current() -> Self {
        Self::new(true, true)
    }

    /// The answer no longer stands: the step does not run.
    pub(crate) fn not_current() -> Self {
        Self::new(false, false)
    }

    pub(crate) fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }
}

impl WorkOrderCommitHold for RowHold {
    fn commit_if_current(&self, commit: &mut dyn FnMut()) -> bool {
        self.asked.fetch_add(1, Ordering::SeqCst);
        if self.runs {
            commit();
        }
        self.answers
    }
}

async fn a_held_step_runs_inside_its_hold_and_answers_as_the_step_does(store: impl WorkGraphStore) {
    let order = offered("order-1", "key-1", proposed(), 1);
    let hold = RowHold::current();
    let outcome = store
        .commit_order_step_while(offer_step(&order), &hold)
        .await
        .unwrap();
    let WorkOrderHeldStepOutcome::Step(outcome) = outcome else {
        panic!("expected the step's own outcome, got {outcome:?}");
    };
    assert_eq!(committed(outcome).order, order);
    assert_eq!(hold.asked(), 1);
    assert_eq!(orders(&store).await, vec![order.clone()]);
    assert_eq!(order_events(&store).await.len(), 1);

    // A check that fails inside the hold is answered as it is without one.
    let again = offered("order-2", "key-1", proposed(), 2);
    assert_eq!(
        store
            .commit_order_step_while(offer_step(&again), &RowHold::current())
            .await
            .unwrap(),
        WorkOrderHeldStepOutcome::Step(WorkOrderStepOutcome::KeyRecorded(Box::new(receipt(
            &order
        ))))
    );

    // A malformed step is refused before the hold is asked anything.
    let mut malformed = offer_step(&offered("order-3", "key-3", proposed(), 3));
    malformed.event.order.version = 4;
    let hold = RowHold::current();
    let error = store
        .commit_order_step_while(malformed, &hold)
        .await
        .unwrap_err();
    assert!(
        matches!(error, WorkGraphError::InvalidInput(_)),
        "{error:?}"
    );
    assert_eq!(hold.asked(), 0);
    assert_eq!(orders(&store).await, vec![order]);
}

#[derive(Default)]
struct WakeCounter(AtomicUsize);

#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
impl crate::WorkWaitTimer for WakeCounter {
    async fn arm(
        &self,
        _: &crate::WorkWaitTimerRequest,
    ) -> Result<crate::WorkWaitTimerArmed, crate::WorkWaitTimerError> {
        Err(crate::WorkWaitTimerError::refused(
            "this fixture opens waits directly",
        ))
    }

    fn wakes_may_be_owed(&self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

async fn an_order_item_commit_ends_its_wait_and_notifies_only_once(
    store: impl WorkGraphStore + 'static,
) {
    let store: Arc<dyn WorkGraphStore> = Arc::new(store);
    let service = crate::WorkGraphService::with_scope(Arc::clone(&store), REALM, namespace());
    let timer = Arc::new(WakeCounter::default());
    store.wait_timer_slot().unwrap().install(timer.clone());
    for (held, id) in [(false, "ordinary"), (true, "held")] {
        let subject = item(store.as_ref(), id).await;
        let now = store.get_store_time_utc().await.unwrap();
        let wait = service
            .open_wait(
                serde_json::from_value(serde_json::json!({
                    "id": subject.id,
                    "until": "closed",
                    "deadline_at": now + chrono::Duration::hours(1),
                    "waiter": {"kind": "owner", "owner_key": {"kind": "label", "id": "reader"}}
                }))
                .unwrap(),
            )
            .await
            .unwrap();
        let request = crate::CloseWorkItemRequest {
            id: subject.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: subject.revision,
            status: crate::WorkStatus::Completed,
        };
        let (closed, event) = WorkGraphMachine::close_item(
            subject.clone(),
            request,
            store.get_store_time_utc().await.unwrap(),
        )
        .unwrap();
        let order = offered(
            id,
            id,
            WorkOrderSubject::item(subject.id.clone(), subject.revision),
            1,
        );
        let step = offer_step(&order).with_item(WorkOrderItemPart::cas(
            closed,
            subject.revision,
            vec![event],
            vec![],
        ));
        let before = timer.0.load(Ordering::SeqCst);
        assert_eq!(
            store
                .commit_order_step_while(step.clone(), &RowHold::not_current())
                .await
                .unwrap(),
            WorkOrderHeldStepOutcome::NotCurrent
        );
        assert_eq!(
            store
                .get_wait(REALM, &namespace(), &wait.wait_id)
                .await
                .unwrap()
                .unwrap()
                .status,
            crate::WorkWaitStatus::Waiting
        );
        assert_eq!(timer.0.load(Ordering::SeqCst), before);
        if held {
            assert!(matches!(
                store
                    .commit_order_step_while(step.clone(), &RowHold::current())
                    .await
                    .unwrap(),
                WorkOrderHeldStepOutcome::Step(WorkOrderStepOutcome::Committed(_))
            ));
        } else {
            committed(store.commit_order_step(step.clone()).await.unwrap());
        }
        assert!(matches!(
            store
                .get_wait(REALM, &namespace(), &wait.wait_id)
                .await
                .unwrap()
                .unwrap()
                .status,
            crate::WorkWaitStatus::Satisfied { .. }
        ));
        assert_eq!(timer.0.load(Ordering::SeqCst), before + 1);
        assert!(matches!(
            store.commit_order_step(step).await.unwrap(),
            WorkOrderStepOutcome::KeyRecorded(_)
        ));
        assert_eq!(timer.0.load(Ordering::SeqCst), before + 1);
    }
}

async fn an_order_linking_a_new_entry_with_evidence_wakes_the_parent_waiter(
    store: impl WorkGraphStore + 'static,
) {
    let store: Arc<dyn WorkGraphStore> = Arc::new(store);
    let graph = crate::WorkGraphService::with_scope(Arc::clone(&store), REALM, namespace());
    let timer = Arc::new(WakeCounter::default());
    store.wait_timer_slot().unwrap().install(timer.clone());
    let parent = item(store.as_ref(), "checklist").await;
    let first = item(store.as_ref(), "existing entry without evidence").await;
    graph
        .link(crate::LinkWorkItemsRequest {
            realm_id: None,
            namespace: None,
            kind: WorkEdgeKind::Parent,
            from_id: first.id,
            to_id: parent.id.clone(),
        })
        .await
        .unwrap();
    let waiter = crate::GoalAttentionTarget::Owner {
        owner_key: principal("reader"),
    };
    let wait = graph
        .open_wait(crate::OpenWorkWaitRequest {
            realm_id: None,
            namespace: None,
            id: parent.id.clone(),
            until: crate::WorkWaitCondition::Evidence,
            on: Some(crate::WorkWaitOn::Checklist),
            waiter: waiter.clone(),
            deadline_at: store.get_store_time_utc().await.unwrap() + chrono::Duration::hours(1),
        })
        .await
        .unwrap();
    assert_eq!(wait.evidence_count_at_open, Some(0));

    let now = store.get_store_time_utc().await.unwrap();
    let (child, created) = WorkGraphMachine::create_item(
        CreateWorkItemRequest {
            title: "entry carrying evidence".into(),
            ..Default::default()
        },
        REALM.into(),
        namespace(),
        now,
    )
    .unwrap();
    let evidence = crate::AddEvidenceRequest {
        realm_id: None,
        namespace: None,
        id: child.id.clone(),
        expected_revision: child.revision,
        evidence: crate::WorkEvidenceRef::new("document", "source-1"),
    };
    let (child, evidenced) = WorkGraphMachine::add_evidence(child, evidence, now).unwrap();
    let edge = WorkEdge {
        realm_id: REALM.into(),
        namespace: namespace(),
        kind: WorkEdgeKind::Parent,
        from_id: child.id.clone(),
        to_id: parent.id.clone(),
        created_at: now,
    };
    let linked = WorkGraphEvent::graph(
        REALM.into(),
        namespace(),
        WorkGraphEventKind::Linked,
        now,
        serde_json::json!({"edge": &edge}),
    );
    let order = offered(
        "offer-child",
        "offer-child",
        WorkOrderSubject::item(child.id.clone(), child.revision),
        1,
    );
    let step = offer_step(&order).with_item(WorkOrderItemPart::insert(
        child.clone(),
        vec![created, evidenced],
        Some((edge.clone(), linked)),
    ));
    let before = timer.0.load(Ordering::SeqCst);
    assert_eq!(
        store
            .commit_order_step_while(step.clone(), &RowHold::not_current())
            .await
            .unwrap(),
        WorkOrderHeldStepOutcome::NotCurrent,
    );
    assert!(
        store
            .get_item(REALM, &namespace(), &child.id)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        store
            .get_wait(REALM, &namespace(), &wait.wait_id)
            .await
            .unwrap(),
        Some(wait.clone())
    );
    assert_eq!(timer.0.load(Ordering::SeqCst), before);

    assert!(matches!(
        store
            .commit_order_step_while(step.clone(), &RowHold::current())
            .await
            .unwrap(),
        WorkOrderHeldStepOutcome::Step(WorkOrderStepOutcome::Committed(_)),
    ));
    let stored = store
        .get_item(REALM, &namespace(), &child.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.evidence_refs, child.evidence_refs);
    assert!(
        store
            .list_edges(REALM, &namespace())
            .await
            .unwrap()
            .contains(&edge)
    );
    let ended = store
        .get_wait(REALM, &namespace(), &wait.wait_id)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        ended.status,
        crate::WorkWaitStatus::Satisfied { .. }
    ));
    let wakes = ended.undelivered_wakes();
    let [wake] = wakes.as_slice() else {
        panic!("expected one wake, got {wakes:?}")
    };
    assert_eq!(wake.wait_id, wait.wait_id);
    assert_eq!(wake.item_id, parent.id);
    assert_eq!(
        wake.recipient,
        crate::WorkWaitWakeRecipient::Waiter { target: waiter }
    );
    assert_eq!(wake.reason, crate::WorkWaitWakeReason::ConditionMet);
    assert_eq!(timer.0.load(Ordering::SeqCst), before + 1);

    assert!(matches!(
        store.commit_order_step(step).await.unwrap(),
        WorkOrderStepOutcome::KeyRecorded(_)
    ));
    assert_eq!(
        store
            .get_wait(REALM, &namespace(), &wait.wait_id)
            .await
            .unwrap(),
        Some(ended)
    );
    assert_eq!(timer.0.load(Ordering::SeqCst), before + 1);
}

async fn a_hold_that_is_not_current_writes_nothing(store: impl WorkGraphStore) {
    let order = offered("order-1", "key-1", proposed(), 1);
    let nothing_written = || async {
        assert!(orders(&store).await.is_empty());
        assert!(order_events(&store).await.is_empty());
        assert_eq!(
            store
                .get_order_input(
                    REALM,
                    &namespace(),
                    &party("ops"),
                    &WorkAdmissionKey::new("key-1").unwrap()
                )
                .await
                .unwrap(),
            None
        );
    };

    let hold = RowHold::not_current();
    assert_eq!(
        store
            .commit_order_step_while(offer_step(&order), &hold)
            .await
            .unwrap(),
        WorkOrderHeldStepOutcome::NotCurrent
    );
    assert_eq!(hold.asked(), 1);
    nothing_written().await;

    // A hold that says its answer stands and did not run the step wrote
    // nothing either: what ran decides, not what the hold says.
    assert_eq!(
        store
            .commit_order_step_while(offer_step(&order), &RowHold::new(false, true))
            .await
            .unwrap(),
        WorkOrderHeldStepOutcome::NotCurrent
    );
    nothing_written().await;

    // The store's write boundary was left: the same step commits now.
    committed(store.commit_order_step(offer_step(&order)).await.unwrap());

    // A hold that ran the step and then says it did not cannot unwrite it.
    let other = offered("order-2", "key-2", proposed(), 2);
    let outcome = store
        .commit_order_step_while(offer_step(&other), &RowHold::new(true, false))
        .await
        .unwrap();
    let WorkOrderHeldStepOutcome::Step(outcome) = outcome else {
        panic!("expected the step's own outcome, got {outcome:?}");
    };
    assert_eq!(committed(outcome).order, other);
    assert_eq!(orders(&store).await, vec![other, order]);
}

#[tokio::test]
async fn a_store_without_order_storage_refuses_every_order_method() {
    let store: Arc<dyn WorkGraphStore> = Arc::new(DisabledWorkGraphStore);
    let order = offered("order-1", "key-1", proposed(), 1);
    let unsupported = |error: WorkGraphError| {
        assert!(
            matches!(&error, WorkGraphError::UnsupportedBackend(kind) if kind == "disabled"),
            "{error:?}"
        );
    };

    unsupported(
        store
            .commit_order_step(offer_step(&order))
            .await
            .unwrap_err(),
    );
    unsupported(
        store
            .get_order(REALM, &namespace(), &order.id)
            .await
            .unwrap_err(),
    );
    unsupported(
        store
            .get_order_input(
                REALM,
                &namespace(),
                &party("ops"),
                &WorkAdmissionKey::new("key-1").unwrap(),
            )
            .await
            .unwrap_err(),
    );
    unsupported(
        store
            .list_orders(WorkOrderQuery::new(REALM, namespace()))
            .await
            .unwrap_err(),
    );
    unsupported(
        store
            .list_order_events(WorkOrderEventQuery::new(REALM, namespace()))
            .await
            .unwrap_err(),
    );
}

async fn a_key_is_recorded_per_caller_and_read_only_by_its_caller(store: impl WorkGraphStore) {
    let key = WorkAdmissionKey::new("key-1").unwrap();
    // Two orders by two callers under the same key text.
    let by_ops = offered("order-1", "key-1", proposed(), 1);
    let mut by_qa = offered("order-2", "key-1", proposed(), 2);
    by_qa.offerer = party("qa");

    committed(store.commit_order_step(offer_step(&by_ops)).await.unwrap());
    // The other caller's step is not answered from the first caller's key:
    // it commits, and records its own receipt.
    committed(store.commit_order_step(offer_step(&by_qa)).await.unwrap());

    let read = |caller: &'static str| {
        let key = key.clone();
        let store = &store;
        async move {
            store
                .get_order_input(REALM, &namespace(), &party(caller), &key)
                .await
                .unwrap()
        }
    };
    assert_eq!(read("ops").await, Some(receipt(&by_ops)));
    assert_eq!(read("qa").await, Some(receipt(&by_qa)));
    assert_eq!(read("dev").await, None);

    // The same caller again under its key is answered its own first
    // receipt, whatever the step is, and nothing is written.
    let again = offered("order-3", "key-1", proposed(), 3);
    assert_eq!(
        store.commit_order_step(offer_step(&again)).await.unwrap(),
        WorkOrderStepOutcome::KeyRecorded(Box::new(receipt(&by_ops)))
    );
    assert_eq!(orders(&store).await.len(), 2);

    // A caller is its whole party: the same owner in a seat is another.
    let seated = WorkOrderParty::mob_member(
        WorkOwnerKey::mob_agent("alpha", "liaison").unwrap(),
        crate::WorkMemberSeat::new("0190a7c8-1111-4222-8333-444455556666".parse().unwrap(), 3),
    )
    .unwrap();
    let reseated = WorkOrderParty::mob_member(
        WorkOwnerKey::mob_agent("alpha", "liaison").unwrap(),
        crate::WorkMemberSeat::new("0190a7c8-1111-4222-8333-444455556666".parse().unwrap(), 4),
    )
    .unwrap();
    let mut by_seat = offered("order-4", "key-1", proposed(), 4);
    by_seat.offerer = seated.clone();
    committed(store.commit_order_step(offer_step(&by_seat)).await.unwrap());
    assert_eq!(
        store
            .get_order_input(REALM, &namespace(), &seated, &key)
            .await
            .unwrap(),
        Some(receipt(&by_seat))
    );
    assert_eq!(
        store
            .get_order_input(REALM, &namespace(), &reseated, &key)
            .await
            .unwrap(),
        None
    );
}

async fn an_item_condition_needs_its_item_at_its_revision_and_writes_nothing_of_it(
    store: impl WorkGraphStore,
) {
    let parent = item(&store, "the release").await;
    let item_events_before = store
        .list_events(WorkGraphEventFilter::default())
        .await
        .unwrap()
        .len();
    let order = offered("order-1", "key-1", proposed(), 1);

    // The item stands at another revision.
    let step = offer_step(&order).with_item_condition(WorkOrderItemCondition::new(
        parent.id.clone(),
        parent.revision + 1,
    ));
    assert_eq!(
        store.commit_order_step(step).await.unwrap(),
        WorkOrderStepOutcome::ItemMoved {
            item_id: parent.id.clone(),
            expected: parent.revision + 1,
            current: Some(parent.revision),
        }
    );
    // There is no such item.
    let missing = WorkItemId::generated();
    let step =
        offer_step(&order).with_item_condition(WorkOrderItemCondition::new(missing.clone(), 1));
    assert_eq!(
        store.commit_order_step(step).await.unwrap(),
        WorkOrderStepOutcome::ItemMoved {
            item_id: missing,
            expected: 1,
            current: None,
        }
    );
    // One condition of two fails: the whole step writes nothing.
    let other = item(&store, "another item").await;
    let step = offer_step(&order)
        .with_item_condition(WorkOrderItemCondition::new(
            parent.id.clone(),
            parent.revision,
        ))
        .with_item_condition(WorkOrderItemCondition::new(
            other.id.clone(),
            other.revision + 1,
        ));
    assert!(matches!(
        store.commit_order_step(step).await.unwrap(),
        WorkOrderStepOutcome::ItemMoved { .. }
    ));
    assert!(orders(&store).await.is_empty());
    assert!(order_events(&store).await.is_empty());
    assert_eq!(
        store
            .get_order_input(
                REALM,
                &namespace(),
                &party("ops"),
                &WorkAdmissionKey::new("key-1").unwrap()
            )
            .await
            .unwrap(),
        None
    );

    // Every condition holds: the step commits beside an item part of its
    // own, and the conditioned item is not written.
    let step = offer_step(&order)
        .with_item(WorkOrderItemPart::pin(other.id.clone(), other.revision))
        .with_item_condition(WorkOrderItemCondition::new(
            parent.id.clone(),
            parent.revision,
        ));
    committed(store.commit_order_step(step).await.unwrap());
    assert_eq!(
        store
            .get_item(REALM, &namespace(), &parent.id)
            .await
            .unwrap()
            .unwrap(),
        parent
    );
    assert_eq!(
        store
            .list_events(WorkGraphEventFilter::default())
            .await
            .unwrap()
            .len(),
        item_events_before + 1
    );
}

/// A step that rewrites an item leaves the targets of the item's row where
/// they are and records the rewritten item in the item ledger with them, as
/// the store's own writes of the item do. An item that a step creates has
/// no target.
async fn an_item_swap_keeps_the_targets_the_items_row_holds(store: impl WorkGraphStore) {
    let targets = WorkItemTargets::with_finish_by(at(50));
    let (subject, created) = WorkGraphMachine::create_item(
        CreateWorkItemRequest {
            title: "the report".to_string(),
            ..CreateWorkItemRequest::default()
        },
        REALM.to_string(),
        namespace(),
        at(0),
    )
    .unwrap();
    let subject = store
        .insert_item_with_targets(subject, created, targets.clone())
        .await
        .unwrap();
    let row_of = |id: &WorkItemId| WorkItemRef {
        realm_id: REALM.to_string(),
        namespace: namespace(),
        item_id: id.clone(),
    };

    // The step claims the item for the order's accepting party.
    let (claimed, claimed_event) = WorkGraphMachine::claim_item(
        subject.clone(),
        ClaimWorkItemRequest {
            id: subject.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: subject.revision,
            owner: WorkOwner::new(principal("dev")),
            lease_seconds: None,
            lease_expires_at: None,
        },
        at(2),
    )
    .unwrap();
    let order = offered(
        "order-1",
        "key-1",
        WorkOrderSubject::item(subject.id.clone(), claimed.revision),
        2,
    );
    let step = offer_step(&order).with_item(WorkOrderItemPart::cas(
        claimed.clone(),
        subject.revision,
        vec![claimed_event],
        Vec::new(),
    ));
    let done = committed(store.commit_order_step(step).await.unwrap());
    assert_eq!(
        done.item.as_ref().map(|item| item.revision),
        Some(claimed.revision)
    );

    // The row: the rewritten item, and beside it the target it had.
    assert_eq!(
        store
            .read_item_targets(&[row_of(&subject.id)])
            .await
            .unwrap(),
        vec![targets.clone()]
    );

    // The item ledger: the step's entry records the item as its row holds
    // it, the target beside the released members.
    let wanted = serde_json::to_value(&targets).unwrap()["finish_by"].clone();
    let recorded: Vec<_> = store
        .list_events(WorkGraphEventFilter::default())
        .await
        .unwrap()
        .into_iter()
        .map(|entry| (entry.kind, entry.payload["item"]["finish_by"].clone()))
        .collect();
    assert_eq!(
        recorded,
        vec![
            (WorkGraphEventKind::Created, wanted.clone()),
            (WorkGraphEventKind::Claimed, wanted),
        ]
    );

    // An item that a step creates starts with no target.
    let (fresh, created_event) = WorkGraphMachine::create_item(
        CreateWorkItemRequest {
            title: "a new item".to_string(),
            ..CreateWorkItemRequest::default()
        },
        REALM.to_string(),
        namespace(),
        at(3),
    )
    .unwrap();
    let assign = offered(
        "order-2",
        "key-2",
        WorkOrderSubject::item(fresh.id.clone(), fresh.revision),
        3,
    );
    let step = offer_step(&assign).with_item(WorkOrderItemPart::insert(
        fresh.clone(),
        vec![created_event],
        None,
    ));
    committed(store.commit_order_step(step).await.unwrap());
    assert_eq!(
        store
            .read_item_targets(&[row_of(&fresh.id), row_of(&subject.id)])
            .await
            .unwrap(),
        vec![WorkItemTargets::none(), targets]
    );
}

/// Run every listed row on the Memory store and on the SQLite store: one
/// test per row and store, named `on_memory::<row>` and `on_sqlite::<row>`.
/// A row that is not listed here runs on neither, so a new row is added to
/// the list below.
macro_rules! order_store_rows {
    ($($row:ident),* $(,)?) => {
        mod on_memory {
            $(
                #[tokio::test]
                async fn $row() {
                    super::$row(crate::MemoryWorkGraphStore::new()).await;
                }
            )*
        }

        #[cfg(not(target_arch = "wasm32"))]
        mod on_sqlite {
            $(
                #[tokio::test]
                async fn $row() {
                    let dir = tempfile::tempdir().unwrap();
                    let store = crate::SqliteWorkGraphStore::open(
                        dir.path().join("workgraph.sqlite3"),
                    )
                    .unwrap();
                    super::$row(store).await;
                }
            )*
        }
    };
}

order_store_rows!(
    one_commit_writes_the_order_its_key_and_its_ledger_entry,
    a_read_is_scoped_to_its_realm_and_namespace,
    a_recorded_key_answers_the_first_receipt_and_writes_nothing,
    a_version_conflict_checks_the_winners_own_items,
    an_order_at_another_version_is_reported_and_nothing_is_written,
    a_later_step_moves_the_order_and_keeps_the_first_receipt,
    a_pin_needs_the_item_at_its_revision_and_writes_nothing_of_it,
    an_item_has_one_offered_and_one_accepted_order,
    a_second_order_at_another_version_stops_the_whole_step,
    an_item_swap_and_an_item_insert_commit_with_their_order,
    a_malformed_step_is_refused_before_anything_is_read,
    orders_are_listed_newest_first_by_the_query_and_cut_after_a_position,
    both_orders_of_a_step_cannot_take_one_slot,
    the_two_orders_of_a_step_pass_a_slot_between_them,
    an_item_insert_links_its_parent_in_the_same_commit,
    a_swap_rewrites_the_items_attention_in_the_same_commit,
    the_order_ledger_is_read_by_order_after_a_seq_and_up_to_a_limit,
    a_held_step_runs_inside_its_hold_and_answers_as_the_step_does,
    an_order_item_commit_ends_its_wait_and_notifies_only_once,
    an_order_linking_a_new_entry_with_evidence_wakes_the_parent_waiter,
    a_hold_that_is_not_current_writes_nothing,
    a_key_is_recorded_per_caller_and_read_only_by_its_caller,
    an_item_condition_needs_its_item_at_its_revision_and_writes_nothing_of_it,
    an_item_swap_keeps_the_targets_the_items_row_holds,
);

#[cfg(not(target_arch = "wasm32"))]
mod sqlite_rows;
