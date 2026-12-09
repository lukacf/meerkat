//! An order step that carries a part for an item, on a SQLite file.
//!
//! The accept of a transfer releases the item and claims it for the
//! acceptor, the accept of an assignment makes its item, and a closure
//! closes it. Each writes the item in the order's one commit, and the store
//! reads for it what a write of that item reads: the items an edge joins to
//! it. An item that no edge joins to the step's item is not decoded for the
//! step, and a record of it that this build cannot decode does not fail it.
//! What the item is joined to still decides the step: the accept of a
//! transfer waits for the item's blockers and its children, as a claim
//! does, and the step's write of the item records the facts of that write.

use super::*;
use crate::store::item_read_probe;
use crate::store_neighbourhood_rows::make_undecodable;

/// `count` items that are finished and joined to nothing.
async fn finished_and_unlinked(graph: &SeverGraph, count: usize) -> Vec<WorkItem> {
    let service = graph.unbound();
    let mut finished = Vec::new();
    for index in 0..count {
        let item = service
            .create(create(&format!("finished {index}")))
            .await
            .expect("the create");
        finished.push(
            service
                .close(crate::CloseWorkItemRequest {
                    id: item.id,
                    realm_id: None,
                    namespace: None,
                    expected_revision: item.revision,
                    status: crate::WorkStatus::Completed,
                })
                .await
                .expect("the close"),
        );
    }
    finished
}

/// One order step with an item part of each kind: the accept of a transfer,
/// the accept of an assignment and the closure of that assignment. Each is
/// read with what it answered and the item rows the store decoded for it.
async fn one_step_of_each_kind(
    graph: &SeverGraph,
    item: &WorkItem,
) -> Vec<(&'static str, Result<(), String>, usize)> {
    let alice = graph.as_principal("alice");
    let bob = graph.as_principal("bob");
    let mut steps = Vec::new();
    let mut record = |kind: &'static str, answered: &Result<WorkOrderOutcome, WorkOrderError>| {
        steps.push((
            kind,
            answered
                .as_ref()
                .map(|_| ())
                .map_err(|error| format!("{error:?}")),
            item_read_probe::take(),
        ));
    };

    let transfer = committed(
        alice
            .offer_order(offer_to(&principal("bob"), item), key("transfer-1"))
            .await
            .expect("alice offers the item"),
    );
    let pending = read(&bob, &transfer.order_id).await;
    let _ = item_read_probe::take();
    let accepted = bob
        .order_input(acceptance_of(&pending), key("transfer-accept-1"))
        .await;
    record("the accept of a transfer", &accepted);

    let assignment = committed(
        alice
            .offer_order(
                OfferWorkOrderRequest::assign(
                    WorkOrderDesignation::local(principal("bob")),
                    ProposedWorkItem::new("write it up"),
                ),
                key("assign-1"),
            )
            .await
            .expect("alice assigns bob a piece of work"),
    );
    let pending = read(&bob, &assignment.order_id).await;
    let _ = item_read_probe::take();
    let accepted = bob
        .order_input(acceptance_of(&pending), key("assign-accept-1"))
        .await;
    record("the accept of an assignment", &accepted);

    let held = read(&bob, &assignment.order_id).await;
    let _ = item_read_probe::take();
    let closed = bob
        .order_input(
            WorkOrderInputRequest::new(
                held.id.clone(),
                held.version,
                WorkOrderInput::close(crate::order::WorkOrderCloseOutcome::Failed, Vec::new()),
            ),
            key("close-1"),
        )
        .await;
    record("a closure", &closed);
    steps
}

/// What an order step with an item part decodes does not grow with the
/// finished work of its realm: the same steps decode the same number of
/// item rows beside five finished items and beside forty.
#[tokio::test]
async fn an_order_step_with_an_item_part_decodes_no_item_it_is_not_joined_to() {
    let mut decoded = Vec::new();
    for finished in [5, 40] {
        let graph = SeverGraph::sqlite(RowFacts::default());
        finished_and_unlinked(&graph, finished).await;
        let item = claim_for_order(&graph.unbound(), &principal("alice"), "review").await;
        let steps = one_step_of_each_kind(&graph, &item).await;
        for (kind, answered, _) in &steps {
            assert_eq!(answered, &Ok(()), "{kind}");
        }
        decoded.push(
            steps
                .into_iter()
                .map(|(kind, _, item_rows_decoded)| (kind, item_rows_decoded))
                .collect::<Vec<_>>(),
        );
    }
    assert_eq!(
        decoded[0], decoded[1],
        "beside five finished items, and beside forty"
    );
}

/// A finished item that this build cannot decode, joined to nothing, fails
/// no order step with an item part.
#[tokio::test]
async fn an_item_that_cannot_be_decoded_fails_no_order_step_it_is_not_joined_to() {
    let graph = SeverGraph::sqlite(RowFacts::default());
    let path = graph
        ._dir
        .as_ref()
        .expect("the graph is on a file")
        .path()
        .join("work.sqlite");
    let finished = finished_and_unlinked(&graph, 1).await;
    let item = claim_for_order(&graph.unbound(), &principal("alice"), "review").await;
    make_undecodable(&path, &finished[0]);

    for (kind, answered, _) in one_step_of_each_kind(&graph, &item).await {
        assert_eq!(answered, Ok(()), "{kind}");
    }
}

/// Alice holds an item, another item is joined to it by an edge of `kind`
/// that ends at it ("blocks": the other blocks it; "parent": the other is
/// its child), and alice offers her item to bob. The joined item, and the
/// order as bob reads it.
async fn offered_with_a_joined_item(graph: &SeverGraph, kind: &str) -> (WorkItem, WorkOrderRead) {
    let service = graph.unbound();
    let item = claim_for_order(&service, &principal("alice"), "review").await;
    let joined = service
        .create(create("the figures"))
        .await
        .expect("the joined item");
    service
        .link(
            serde_json::from_value(serde_json::json!({
                "kind": kind,
                "from_id": joined.id,
                "to_id": item.id,
            }))
            .expect("a link request"),
        )
        .await
        .expect("the link");
    let item = service
        .get(None, None, item.id.clone())
        .await
        .expect("the item");
    let offer = committed(
        graph
            .as_principal("alice")
            .offer_order(offer_to(&principal("bob"), &item), key("transfer-1"))
            .await
            .expect("alice offers the item"),
    );
    let pending = read(&graph.as_principal("bob"), &offer.order_id).await;
    (joined, pending)
}

/// Close `item`, read as it stands, with `status`.
async fn finished_as(graph: &SeverGraph, item: &WorkItem, status: crate::WorkStatus) {
    let service = graph.unbound();
    let item = service
        .get(None, None, item.id.clone())
        .await
        .expect("the item");
    service
        .close(crate::CloseWorkItemRequest {
            id: item.id,
            realm_id: None,
            namespace: None,
            expected_revision: item.revision,
            status,
        })
        .await
        .expect("the close");
}

/// Bob's accept of `pending` is not committed, and the order is as it was.
async fn the_accept_is_not_committed(graph: &SeverGraph, pending: &WorkOrderRead, why: &str) {
    let on = graph.on;
    let bob = graph.as_principal("bob");
    let answered = bob
        .order_input(acceptance_of(pending), key("accept-1"))
        .await;
    assert!(
        !matches!(answered, Ok(WorkOrderOutcome::Committed { .. })),
        "{on}: {why} does not let the accept commit: {answered:?}"
    );
    let still = read(&bob, &pending.id).await;
    assert_eq!(
        (still.state, still.version),
        (WorkOrderState::Offered, pending.version),
        "{on}: {why}: the order is as it was"
    );
}

/// Bob's accept of `pending` is admitted.
async fn the_accept_is_admitted(graph: &SeverGraph, pending: &WorkOrderRead, why: &str) {
    let on = graph.on;
    let admitted = graph
        .as_principal("bob")
        .order_input(acceptance_of(pending), key("accept-2"))
        .await;
    assert!(
        matches!(admitted, Ok(WorkOrderOutcome::Committed { .. })),
        "{on}: the accept is admitted {why}: {admitted:?}"
    );
}

/// The accept of a transfer makes the claim of the item for the acceptor,
/// and that claim is decided by what the item is joined to, as any claim
/// is. While an open item blocks the transferred one the accept is not
/// committed and the order stays as it was; once the blocker is finished
/// the same accept is admitted. On both stores.
#[tokio::test]
async fn the_accept_of_a_transfer_is_decided_by_the_blockers_of_its_item() {
    for graph in SeverGraph::both(RowFacts::default) {
        let (blocker, pending) = offered_with_a_joined_item(&graph, "blocks").await;
        the_accept_is_not_committed(&graph, &pending, "an open blocker of the item").await;
        finished_as(&graph, &blocker, crate::WorkStatus::Completed).await;
        the_accept_is_admitted(&graph, &pending, "once the blocker is finished").await;
    }
}

/// The children of the transferred item decide the accept as its blockers
/// do. While a child of the item is active the accept is not committed, and
/// once the child is completed the same accept is admitted. A child that
/// failed, under an item that requires its children to succeed, does not
/// let it commit either. On both stores.
#[tokio::test]
async fn the_accept_of_a_transfer_is_decided_by_the_children_of_its_item() {
    for graph in SeverGraph::both(RowFacts::default) {
        let (child, pending) = offered_with_a_joined_item(&graph, "parent").await;
        the_accept_is_not_committed(&graph, &pending, "an active child of the item").await;
        finished_as(&graph, &child, crate::WorkStatus::Completed).await;
        the_accept_is_admitted(&graph, &pending, "once the child is completed").await;
    }
    for graph in SeverGraph::both(RowFacts::default) {
        let (child, pending) = offered_with_a_joined_item(&graph, "parent").await;
        finished_as(&graph, &child, crate::WorkStatus::Failed).await;
        the_accept_is_not_committed(&graph, &pending, "a failed child of the item").await;
    }
}

/// The closures of the namespace of `graph`: for each `Closed` event,
/// whether it says that the namespace is done.
async fn closures_saying_the_namespace_is_done(graph: &SeverGraph) -> Vec<bool> {
    graph
        .unbound()
        .events(crate::WorkGraphEventFilter::default())
        .await
        .expect("the events")
        .into_iter()
        .filter(|event| event.kind == crate::WorkGraphEventKind::Closed)
        .map(|event| {
            event
                .facts
                .iter()
                .any(|fact| matches!(fact, crate::WorkGraphFact::NamespaceTerminal { .. }))
        })
        .collect()
}

/// An order step that rewrites an item records the facts of that write, as
/// a write of the item by itself does. The closure of an assignment closes
/// its item: where that item is the only work of its namespace the event of
/// the close says that the namespace is done, and beside an open item it
/// does not. On both stores.
#[tokio::test]
async fn the_closure_of_an_order_records_the_facts_of_its_item() {
    for beside_open_work in [false, true] {
        for graph in SeverGraph::both(RowFacts::default) {
            let on = graph.on;
            if beside_open_work {
                graph
                    .unbound()
                    .create(create("still open"))
                    .await
                    .expect("the open item");
            }
            let alice = graph.as_principal("alice");
            let bob = graph.as_principal("bob");
            let assignment = committed(
                alice
                    .offer_order(
                        OfferWorkOrderRequest::assign(
                            WorkOrderDesignation::local(principal("bob")),
                            ProposedWorkItem::new("write it up"),
                        ),
                        key("assign-1"),
                    )
                    .await
                    .expect("alice assigns bob a piece of work"),
            );
            let pending = read(&bob, &assignment.order_id).await;
            bob.order_input(acceptance_of(&pending), key("assign-accept-1"))
                .await
                .expect("bob accepts");
            let held = read(&bob, &assignment.order_id).await;
            bob.order_input(
                WorkOrderInputRequest::new(
                    held.id.clone(),
                    held.version,
                    WorkOrderInput::close(crate::order::WorkOrderCloseOutcome::Failed, Vec::new()),
                ),
                key("close-1"),
            )
            .await
            .expect("bob closes");

            assert_eq!(
                closures_saying_the_namespace_is_done(&graph).await,
                vec![!beside_open_work],
                "{on}: beside open work: {beside_open_work}"
            );
        }
    }
}
