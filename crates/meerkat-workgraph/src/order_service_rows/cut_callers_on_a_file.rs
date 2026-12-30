//! An order step whose caller is dropped while it waits in its store call.
//!
//! A step that stands on no answer of the host runs no hold, and the SQLite
//! store hands it to a blocking thread like every other call. Its caller can
//! then be dropped while the step waits there, and the step is committed
//! behind it. A host that carries the halves of an exchange learns that an
//! order moved from the notice the service gives it after the commit
//! (`WorkOrderHostFacts::exchange_order_moved`), and from nothing else until
//! something asks it for another pass.

use super::*;
use crate::store_worker_rows::{HANG_GUARD, SETTLE, Through, cut_while_its_write_waits};
use meerkat_core::store_work::{StoreWorkOwner, with_store_work_owner};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// The acceptor's decline of a half the other side offered stands on no
/// host answer. Cut in its store call it is still committed, once, and the
/// host is told of it once, after the commit and outside a hold. The repeat
/// of a caller that does not know whether its decline was made is answered
/// from the recorded key and tells nothing more.
#[test]
fn an_order_step_with_no_hold_whose_caller_is_dropped_in_its_store_call_is_told_to_the_host() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("a runtime of two workers");
    let graph = SeverGraph::sqlite(RowFacts::default());
    graph.facts.exchange(&exchange(), Some(4));
    let path = graph
        ._dir
        .as_ref()
        .expect("the graph is on a file")
        .path()
        .join("work.sqlite");
    let told = || graph.facts.moved().len();

    // The half the other side offers alice. Its offer stands on the host's
    // answers, and its caller stays: it is told once.
    let alice = graph.as_principal("alice");
    let offered =
        runtime.block_on(graph.offered_receiving_half(&exchange(), &principal_actor("alice")));
    assert_eq!(told(), 1, "the offer, whose caller stayed");
    let pending = runtime.block_on(read(&alice, &offered.order_id));

    // Alice's decline, cut while it waits for the file's write lock.
    {
        let alice = alice.clone();
        let decline = decline_of(&pending);
        cut_while_its_write_waits(&runtime, &path, Through::TheService, async move {
            alice.order_input(decline, key("decline-1")).await
        });
    }
    let declined = runtime.block_on(read(&alice, &offered.order_id));
    assert_eq!(
        declined.state,
        WorkOrderState::Declined,
        "the step was made"
    );
    assert_eq!(declined.version, pending.version + 1, "once");
    assert_eq!(told(), 2, "the host is told of the step, once");
    assert!(
        graph
            .facts
            .moved()
            .iter()
            .all(|moved| moved == exchange().as_str())
    );
    assert!(!graph.facts.told_inside_a_hold());

    // The repeat under the same key.
    let repeated = runtime
        .block_on(alice.order_input(decline_of(&pending), key("decline-1")))
        .expect("the repeat of the decline");
    assert!(
        matches!(repeated, WorkOrderOutcome::Replayed { .. }),
        "{repeated:?}"
    );
    assert_eq!(told(), 2, "a replay tells nothing");
}

/// A step whose notice to the host comes after a read. A step between two
/// local parties, on an item on which a half an exchange carries was closed
/// as handed over, reads the orders of its item after its commit and then
/// tells that exchange. That read is the one place where a caller can be
/// dropped after its step was committed and before the host was told.
///
/// The runtime here has one blocking thread. The row holds the file's write
/// lock until the step waits for it, puts work of its own behind the step on
/// that thread, and lets the step commit: the read that follows the commit
/// then waits for the thread. The caller is dropped there, and the read is
/// let go: the host is told once.
#[test]
fn an_order_step_whose_caller_is_dropped_after_its_commit_is_told_to_the_host() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .max_blocking_threads(1)
        .enable_all()
        .build()
        .expect("a runtime of two workers and one blocking thread");
    let graph = SeverGraph::sqlite(RowFacts::default());
    graph.facts.exchange(&exchange(), Some(4));
    let path = graph
        ._dir
        .as_ref()
        .expect("the graph is on a file")
        .path()
        .join("work.sqlite");
    let alice = graph.as_principal("alice");
    let bob = graph.as_principal("bob");

    // A half the other side offered, accepted by alice and handed on to bob.
    let received =
        runtime.block_on(graph.accepted_receiving_half(&exchange(), &principal_actor("alice")));
    let made = received
        .item
        .expect("the accepted assignment made its item");
    let item = runtime
        .block_on(graph.unbound().get(None, None, made.item_id.clone()))
        .expect("the item");
    let handed = committed(
        runtime
            .block_on(alice.offer_order(
                OfferWorkOrderRequest::transfer(
                    WorkOrderDesignation::local(principal("bob")),
                    item.id.clone(),
                    item.revision,
                ),
                key("hand-1"),
            ))
            .expect("alice offers the item on"),
    );
    let pending = runtime.block_on(read(&bob, &handed.order_id));
    committed(
        runtime
            .block_on(bob.order_input(acceptance_of(&pending), key("hand-accept-1")))
            .expect("bob accepts the item"),
    );
    let item = runtime
        .block_on(graph.unbound().get(None, None, made.item_id))
        .expect("the item");
    let told = graph.facts.moved().len();
    let stored = runtime.block_on(graph.stored_orders()).len();

    // Bob offers the item on to carol while the row holds the write lock.
    let lock = crate::store_worker_rows::HeldWriteLock::take(&path);
    let owner = StoreWorkOwner::new();
    let caller = runtime.spawn(with_store_work_owner(owner.clone(), async move {
        bob.offer_order(
            OfferWorkOrderRequest::transfer(
                WorkOrderDesignation::local(principal("carol")),
                item.id.clone(),
                item.revision,
            ),
            key("hand-2"),
        )
        .await
    }));
    // What the step reads before it writes is done by now; its write waits
    // for the lock.
    std::thread::sleep(SETTLE);

    // The row's own work for the blocking thread, behind the step's write
    // where that write is on the thread: it takes the thread, says so, and
    // keeps it until it is let go.
    let (taken, is_taken) = mpsc::channel();
    let (let_go, is_let_go) = mpsc::channel::<()>();
    let rows_own = runtime.spawn_blocking(move || {
        let _ = taken.send(());
        let _ = is_let_go.recv_timeout(HANG_GUARD);
    });
    lock.release();
    is_taken
        .recv_timeout(HANG_GUARD)
        .expect("the row's work has the blocking thread");
    // The step is committed, and its read of the item's orders waits for
    // the thread.
    let began = Instant::now();
    while owner.in_flight() != 1 {
        assert!(
            began.elapsed() < HANG_GUARD,
            "the read after the commit waits for the blocking thread"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    std::thread::sleep(SETTLE);
    assert_eq!(owner.in_flight(), 1, "the read still waits");
    assert_eq!(
        graph.facts.moved().len(),
        told,
        "the host is not told before the read"
    );

    // The caller is dropped there, and the read is let go.
    caller.abort();
    assert!(
        runtime
            .block_on(caller)
            .is_err_and(|ended| ended.is_cancelled()),
        "the caller is gone"
    );
    assert_eq!(
        owner.in_flight(),
        2,
        "the read and the rest of the step's unit are counted"
    );
    let_go
        .send(())
        .expect("the row lets the blocking thread go");
    runtime
        .block_on(rows_own)
        .expect("the row's own work ended");
    runtime
        .block_on(async { tokio::time::timeout(HANG_GUARD, owner.settled()).await })
        .expect("the rest of the step ends");

    assert_eq!(
        runtime.block_on(graph.stored_orders()).len(),
        stored + 1,
        "the step was committed, once"
    );
    let moved = graph.facts.moved();
    assert_eq!(
        moved.len(),
        told + 1,
        "the host is told of the committed step, once: {moved:?}"
    );
    assert_eq!(moved.last().map(String::as_str), Some(exchange().as_str()));
    assert!(!graph.facts.told_inside_a_hold());
}
