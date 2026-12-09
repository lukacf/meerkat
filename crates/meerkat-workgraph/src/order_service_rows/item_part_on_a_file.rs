//! An order step that carries a part for an item, on a SQLite file.
//!
//! The accept of a transfer releases the item and claims it for the
//! acceptor, the accept of an assignment makes its item, and a closure
//! closes it. Each writes the item in the order's one commit, and the store
//! reads for it what a write of that item reads: the items an edge joins to
//! it. An item that no edge joins to the step's item is not decoded for the
//! step, and a record of it that this build cannot decode does not fail it.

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

/// The accept of a transfer makes the claim of the item for the acceptor,
/// and that claim is decided by what the item is joined to, as any claim
/// is. While an open item blocks the transferred one the accept is not
/// committed and the order stays as it was; once the blocker is finished
/// the same accept is admitted. On both stores.
#[tokio::test]
async fn the_accept_of_a_transfer_is_decided_by_the_blockers_of_its_item() {
    for graph in SeverGraph::both(RowFacts::default) {
        let on = graph.on;
        let service = graph.unbound();
        let item = claim_for_order(&service, &principal("alice"), "review").await;
        let blocker = service
            .create(create("the figures"))
            .await
            .expect("the blocker");
        service
            .link(
                serde_json::from_value(serde_json::json!({
                    "kind": "blocks",
                    "from_id": blocker.id,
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
        let alice = graph.as_principal("alice");
        let bob = graph.as_principal("bob");
        let offer = committed(
            alice
                .offer_order(offer_to(&principal("bob"), &item), key("transfer-1"))
                .await
                .expect("alice offers the item"),
        );
        let pending = read(&bob, &offer.order_id).await;

        let blocked = bob
            .order_input(acceptance_of(&pending), key("accept-1"))
            .await;
        assert!(
            !matches!(blocked, Ok(WorkOrderOutcome::Committed { .. })),
            "{on}: an open blocker of the item does not let the accept commit: {blocked:?}"
        );
        let still = read(&bob, &offer.order_id).await;
        assert_eq!(
            (still.state, still.version),
            (WorkOrderState::Offered, pending.version),
            "{on}: the order is as it was"
        );

        service
            .close(crate::CloseWorkItemRequest {
                id: blocker.id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: blocker.revision,
                status: crate::WorkStatus::Completed,
            })
            .await
            .expect("the blocker is finished");
        let admitted = bob
            .order_input(acceptance_of(&pending), key("accept-2"))
            .await;
        assert!(
            matches!(admitted, Ok(WorkOrderOutcome::Committed { .. })),
            "{on}: the accept is admitted once the blocker is finished: {admitted:?}"
        );
    }
}
