//! A lock of the adapter is handed, at its release, to the call that queued
//! for it. Released by a task on a worker of a multi-thread runtime, that
//! call's task is woken on the same worker, and a task woken there is taken
//! by no other worker. If the releasing task then waits synchronously, for
//! whatever reason, the lock has an owner that cannot run, and every other
//! caller of that lock waits with it, while the runtime's other worker is
//! idle.
//!
//! The rows make that wait a plain one, for a store read made on another
//! thread: nothing in them is a registry or a session. They ask that such a
//! read is served. Each has a control in which the task yields its worker
//! instead of holding it. The custody rows ask the same for every call that
//! waited for a controller custody of the image, made by tasks of the row's
//! own runtime.

use std::sync::atomic::{AtomicBool, AtomicUsize};

use super::*;
use crate::store::spi::RUNTIME_FAMILY;

/// How long a read made on the thread outside may take.
const BOUND: Duration = Duration::from_secs(5);

/// How long the image rows give the queued read to reach the image's lock
/// after it said that it started.
const SETTLE: Duration = Duration::from_millis(200);

/// How a row's task waits for the thread outside once it let its lock go.
#[derive(Clone, Copy)]
enum Wait {
    /// In place, holding its worker: what a synchronous wait does.
    InPlace,
    /// Giving its worker up between looks: the control.
    Yielding,
}

/// What the thread outside the row's runtime saw.
struct Outside {
    /// Whether its read answered within [`BOUND`].
    served: bool,
    /// How long a task it spawned on the row's runtime, right before its
    /// read, took to run: the runtime had a worker to spare. `None` when it
    /// did not run within [`BOUND`].
    spare_worker_ran_after: Option<Duration>,
}

/// A thread of no runtime of the row's. On the signal it spawns a task on
/// the row's runtime, to see whether a worker is free, reads `runtime_id`
/// through the store on a runtime of its own, and reports.
fn outside_read(
    row_runtime: tokio::runtime::Handle,
    store: Arc<SpiRuntimeStore>,
    runtime_id: LogicalRuntimeId,
) -> (
    std::sync::mpsc::Sender<()>,
    std::sync::mpsc::Receiver<Outside>,
) {
    let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
    let (report_tx, report_rx) = std::sync::mpsc::channel::<Outside>();
    std::thread::spawn(move || {
        let own = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("the outside thread's runtime");
        if go_rx.recv().is_err() {
            return;
        }
        let (ran_tx, ran_rx) = std::sync::mpsc::channel::<Duration>();
        let spawned = std::time::Instant::now();
        row_runtime.spawn(async move {
            let _ = ran_tx.send(spawned.elapsed());
        });
        let served = own.block_on(async {
            matches!(
                tokio::time::timeout(
                    BOUND,
                    RuntimeStore::load_input_states(store.as_ref(), &runtime_id)
                )
                .await,
                Ok(Ok(_))
            )
        });
        let spare_worker_ran_after = ran_rx.recv_timeout(BOUND).ok();
        let _ = report_tx.send(Outside {
            served,
            spare_worker_ran_after,
        });
    });
    (go_tx, report_rx)
}

/// Wait for the thread outside as `wait` says.
async fn report_of(report: std::sync::mpsc::Receiver<Outside>, wait: Wait) -> Outside {
    match wait {
        Wait::InPlace => report
            .recv_timeout(BOUND * 3)
            .expect("the thread outside reports"),
        Wait::Yielding => loop {
            match report.try_recv() {
                Ok(outside) => break outside,
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    panic!("the thread outside ended without a report")
                }
            }
        },
    }
}

/// A runtime with two workers: one for the task that lets go and waits, one
/// to spare.
fn two_workers() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("the row's runtime")
}

fn assert_served(outside: &Outside, let_go: &str) {
    let Some(spare) = outside.spare_worker_ran_after else {
        panic!("the row's runtime had no worker to spare: the row shows nothing");
    };
    assert!(
        outside.served,
        "a read made on another thread was not served within {BOUND:?} while the worker whose \
         task let {let_go} go waited; the runtime's other worker was idle (a task spawned on the \
         runtime meanwhile ran after {spare:?})"
    );
}

/// The scope of one runtime. The row's task holds it as a store call of that
/// runtime does (`ArmedScopes`: what a call holds until it answers), a read
/// of the same runtime made by another task of the row's runtime queues for
/// it, and the row's task lets its own call end and waits for a read of that
/// runtime made on another thread.
fn scope_row(wait: Wait) -> Outside {
    let runtime = two_workers();
    let row_runtime = runtime.handle().clone();
    let (done_tx, done_rx) = std::sync::mpsc::channel::<Outside>();
    runtime.spawn(async move {
        let host = Arc::new(TestHost::new());
        let (realm, store) = open(&host).await;
        let store = Arc::new(store);
        let runtime_id = LogicalRuntimeId::new("handed-scope");
        let (go, report) = outside_read(row_runtime, Arc::clone(&store), runtime_id.clone());

        // From a poll of its own, whatever the setup above did: a worker
        // stops using its LIFO slot after a few tasks in a row from it, and
        // a task that yields is polled next from the run queue.
        tokio::task::yield_now().await;

        // This task's own store call of the runtime, about to end.
        let scope = ScopeId::new(RUNTIME_FAMILY, runtime_id.0.clone());
        let own_call = ArmedScopes::new(
            Arc::clone(&realm),
            realm.lock_scopes(std::slice::from_ref(&scope)).await,
        );
        // A read of the same runtime from a task of this runtime. It says
        // that it started and, in the same poll, queues for the scope: when
        // this task runs again, the read is queued.
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let _queued = tokio::spawn({
            let store = Arc::clone(&store);
            let runtime_id = runtime_id.clone();
            async move {
                let _ = started_tx.send(());
                RuntimeStore::load_input_states(store.as_ref(), &runtime_id)
                    .await
                    .map(|_| ())
            }
        });
        started_rx.await.expect("the queued read starts");

        // The own call ends, and this task goes on to its wait without
        // yielding in between.
        drop(own_call);
        let _ = go.send(());
        let _ = done_tx.send(report_of(report, wait).await);
    });
    let outside = done_rx.recv_timeout(BOUND * 4);
    runtime.shutdown_background();
    outside.expect("the row's task reports")
}

/// The lock of the in-memory image, which every call of every runtime takes.
/// The row's task holds it, a read of one runtime made by another task of the
/// row's runtime queues for it, and the row's task lets it go and waits for a
/// read of ANOTHER runtime made on another thread.
fn image_row(wait: Wait) -> Outside {
    let runtime = two_workers();
    let row_runtime = runtime.handle().clone();
    let (done_tx, done_rx) = std::sync::mpsc::channel::<Outside>();
    runtime.spawn(async move {
        let host = Arc::new(TestHost::new());
        let (_realm, store) = open(&host).await;
        let store = Arc::new(store);
        let queued_runtime = LogicalRuntimeId::new("queued-for-the-image");
        let other_runtime = LogicalRuntimeId::new("another-runtime");
        let (go, report) = outside_read(row_runtime, Arc::clone(&store), other_runtime);

        let image = store.hold_image_lock_for_test().await;
        // A read from a task of this runtime: it passes the gate and its
        // scope and queues for the image.
        let started = Arc::new(AtomicBool::new(false));
        let _queued = tokio::spawn({
            let store = Arc::clone(&store);
            let started = Arc::clone(&started);
            async move {
                started.store(true, Ordering::Release);
                RuntimeStore::load_input_states(store.as_ref(), &queued_runtime)
                    .await
                    .map(|_| ())
            }
        });
        while !started.load(Ordering::Acquire) {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        tokio::time::sleep(SETTLE).await;

        // The image is let go, and this task goes on to its wait without
        // yielding in between.
        drop(image);
        let _ = go.send(());
        let _ = done_tx.send(report_of(report, wait).await);
    });
    let outside = done_rx.recv_timeout(BOUND * 4);
    runtime.shutdown_background();
    outside.expect("the row's task reports")
}

/// How many calls the custody rows make wait for the custody.
const WAITING_CALLS: usize = 3;

/// The in-memory image under a controller custody, which keeps every call
/// out until it ends. Calls made by tasks of the row's runtime wait for it,
/// and the row's task ends the custody and waits, as `wait` says, for their
/// answers: for each call, whether it answered within [`BOUND`].
fn custody_row(wait: Wait) -> Vec<bool> {
    let runtime = two_workers();
    let (done_tx, done_rx) = std::sync::mpsc::channel::<Vec<bool>>();
    runtime.spawn(async move {
        let store = Arc::new(crate::store::InMemoryRuntimeStore::new());
        let claim = RuntimeStore::execution_custody(store.as_ref())
            .expect("the store's execution custody")
            .try_acquire_governed()
            .expect("the governed claim");
        tokio::task::yield_now().await;
        let custody = RuntimeStore::try_controller_mutation_custody(store.as_ref(), &claim)
            .expect("the controller custody");

        let started = Arc::new(AtomicUsize::new(0));
        let mut answers = Vec::with_capacity(WAITING_CALLS);
        for call in 0..WAITING_CALLS {
            let (answer_tx, answer_rx) = std::sync::mpsc::channel::<()>();
            answers.push(answer_rx);
            tokio::spawn({
                let store = Arc::clone(&store);
                let started = Arc::clone(&started);
                async move {
                    started.fetch_add(1, Ordering::AcqRel);
                    let runtime_id = LogicalRuntimeId::new(format!("waiting-{call}"));
                    if RuntimeStore::load_input_states(store.as_ref(), &runtime_id)
                        .await
                        .is_ok()
                    {
                        let _ = answer_tx.send(());
                    }
                }
            });
        }
        while started.load(Ordering::Acquire) < WAITING_CALLS {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        tokio::time::sleep(SETTLE).await;

        // The custody ends, and this task goes on to its wait without
        // yielding in between.
        drop(custody);
        let deadline = std::time::Instant::now() + BOUND;
        let mut served = Vec::with_capacity(WAITING_CALLS);
        for answer in answers {
            served.push(match wait {
                Wait::InPlace => answer
                    .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
                    .is_ok(),
                Wait::Yielding => loop {
                    match answer.try_recv() {
                        Ok(()) => break true,
                        Err(std::sync::mpsc::TryRecvError::Empty)
                            if std::time::Instant::now() < deadline =>
                        {
                            tokio::time::sleep(Duration::from_millis(1)).await;
                        }
                        Err(_) => break false,
                    }
                },
            });
        }
        let _ = done_tx.send(served);
    });
    let served = done_rx.recv_timeout(BOUND * 4);
    runtime.shutdown_background();
    served.expect("the row's task reports")
}

fn assert_all_served(served: &[bool]) {
    let answered = served.iter().filter(|answered| **answered).count();
    assert_eq!(
        answered,
        served.len(),
        "{answered} of {} calls that waited for the custody were served within {BOUND:?} while \
         the worker whose task ended the custody waited",
        served.len()
    );
}

#[test]
fn a_scope_let_go_by_a_task_that_then_waits_is_served_to_a_read_on_another_thread() {
    assert_served(&scope_row(Wait::InPlace), "the scope");
}

// The control: the same, and the task gives its worker up while it waits.
#[test]
fn a_scope_let_go_by_a_task_that_then_yields_is_served_to_a_read_on_another_thread() {
    assert_served(&scope_row(Wait::Yielding), "the scope");
}

#[test]
fn the_image_let_go_by_a_task_that_then_waits_is_served_to_a_read_of_another_runtime() {
    assert_served(&image_row(Wait::InPlace), "the image");
}

// The control: the same, and the task gives its worker up while it waits.
#[test]
fn the_image_let_go_by_a_task_that_then_yields_is_served_to_a_read_of_another_runtime() {
    assert_served(&image_row(Wait::Yielding), "the image");
}

// Every call that waited for the custody, not only the first: a custody's
// end hands the image to none of them.
#[test]
fn a_custody_ended_by_a_task_that_then_waits_leaves_every_waiting_call_to_another_worker() {
    assert_all_served(&custody_row(Wait::InPlace));
}

// The control: the same, and the task gives its worker up while it waits.
#[test]
fn a_custody_ended_by_a_task_that_then_yields_serves_every_waiting_call() {
    assert_all_served(&custody_row(Wait::Yielding));
}
