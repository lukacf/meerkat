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
use crate::store_worker_rows::cut_while_its_write_waits;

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
        cut_while_its_write_waits(&runtime, &path, async move {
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
