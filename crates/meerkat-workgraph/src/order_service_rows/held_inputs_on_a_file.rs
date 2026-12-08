//! An order input that stands on an answer of the host, on a SQLite file.
//!
//! Such an input is committed inside the host's hold. The store enters its
//! write boundary first, and so waits there for the file's write lock, and
//! then asks the hold to run the step. The rows hold these inputs to what
//! every other call on the SQLite store is held to: one that waits takes no
//! worker of the runtime from other tasks, and does not hold the other
//! futures of its own task.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use super::*;
use crate::store_worker_rows::{HANG_GUARD, HeldWriteLock, PROMPTLY, SETTLE};

/// A graph on a SQLite file whose host declares the exchange of the rows,
/// and the file's path. An offer to the other side of that exchange stands
/// on the host's answer about it, so its commit runs inside the host's
/// hold.
fn graph_on_a_file() -> (SeverGraph, std::path::PathBuf) {
    let graph = SeverGraph::sqlite(RowFacts::default());
    graph.facts.exchange(&exchange(), Some(4));
    let path = graph
        ._dir
        .as_ref()
        .expect("the directory of the file")
        .path()
        .join("work.sqlite");
    (graph, path)
}

fn runtime_of(workers: usize) -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(workers)
        .enable_all()
        .build()
        .expect("a runtime")
}

/// With every worker's task inside an order input that waits for the write
/// lock under the host's hold, a task that has nothing to do with the store
/// still runs.
#[test]
fn an_order_input_under_a_hold_that_waits_leaves_the_runtimes_workers_to_other_tasks() {
    const WORKERS: usize = 2;
    let runtime = runtime_of(WORKERS);
    let (graph, path) = graph_on_a_file();
    let alice = graph.as_principal("alice");
    let held = HeldWriteLock::take(&path);

    // As many offers as the runtime has workers, each in a task of its own.
    let (started, has_started) = mpsc::channel();
    let offers: Vec<_> = (0..WORKERS)
        .map(|index| {
            let (alice, started) = (alice.clone(), started.clone());
            runtime.spawn(async move {
                let _ = started.send(());
                alice
                    .offer_order(to_the_other_side(), key(&format!("out-{index}")))
                    .await
            })
        })
        .collect();
    for _ in 0..WORKERS {
        has_started
            .recv_timeout(HANG_GUARD)
            .expect("the task of an offer started");
    }
    std::thread::sleep(SETTLE);

    // A task with no store work in it, spawned from outside the runtime.
    let (ran, has_run) = mpsc::channel();
    runtime.spawn(async move {
        let _ = ran.send(());
    });
    let other_task_ran = has_run.recv_timeout(PROMPTLY).is_ok();

    // Whatever was seen, the offers are let go so that the row ends.
    held.release();
    for offer in offers {
        committed(
            runtime
                .block_on(offer)
                .expect("the task of an offer ended")
                .expect("the offer is made once the lock is free"),
        );
    }
    assert!(
        other_task_ran,
        "a task with no store work ran while the task of every worker waited in an order \
         input under a hold"
    );
    assert_eq!(
        runtime.block_on(graph.stored_orders()).len(),
        WORKERS,
        "each offer was made once"
    );
}

/// An order input that waits under the host's hold does not hold the other
/// futures of its own task: the calls of one tool batch are polled in one
/// task, and the one that waits for the lock leaves the others to go on.
#[test]
fn an_order_input_under_a_hold_that_waits_leaves_the_other_futures_of_its_task_to_go_on() {
    let runtime = runtime_of(2);
    let (graph, path) = graph_on_a_file();
    let alice = graph.as_principal("alice");
    let held = HeldWriteLock::take(&path);

    // Beside the offer, in the same task, a future that says each time it
    // is polled again, until the offer is answered.
    let (went_on, has_gone_on) = mpsc::channel();
    let answered = Arc::new(AtomicBool::new(false));
    let batch = runtime.spawn({
        let answered = answered.clone();
        async move {
            let offer = async {
                let outcome = alice.offer_order(to_the_other_side(), key("out-1")).await;
                answered.store(true, Ordering::SeqCst);
                outcome
            };
            let beside = async {
                while !answered.load(Ordering::SeqCst) {
                    tokio::time::sleep(Duration::from_millis(2)).await;
                    let _ = went_on.send(());
                }
            };
            tokio::join!(offer, beside).0
        }
    });

    // By now the offer waits for the write lock inside the hold. What the
    // future beside it said before that does not count.
    std::thread::sleep(SETTLE);
    while has_gone_on.try_recv().is_ok() {}
    let beside_went_on = has_gone_on.recv_timeout(PROMPTLY).is_ok();

    held.release();
    committed(
        runtime
            .block_on(batch)
            .expect("the task of the batch ended")
            .expect("the offer is made once the lock is free"),
    );
    assert!(
        beside_went_on,
        "a future with no store work went on while an order input of its task waited \
         under a hold"
    );
}
