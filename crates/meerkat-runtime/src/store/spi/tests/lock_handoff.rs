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
//!
//! Two rows ask it for the share of the gate that a read of a session's
//! committed state holds while it recovers the session's scope. Such a read
//! takes its share outside a call's locks and lets it go at a place of its
//! own.

use std::sync::atomic::{AtomicBool, AtomicUsize};

use super::held_save_reads::{answer_of, committed_session};
use super::scope_recovery::the_writer_is_back;
use super::writer_generation::write_input;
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

        let (started, answers) = reads_by_tasks(
            &store,
            (0..WAITING_CALLS)
                .map(|call| LogicalRuntimeId::new(format!("waiting-{call}")))
                .collect(),
        );
        queued(&started, WAITING_CALLS).await;

        // The custody ends, and this task goes on to its wait without
        // yielding in between.
        drop(custody);
        let _ = done_tx.send(answers_within_bound(answers, wait).await);
    });
    let served = done_rx.recv_timeout(BOUND * 4);
    runtime.shutdown_background();
    served.expect("the row's task reports")
}

/// Reads of `runtime_ids`, each made by a task of the current runtime: how
/// many of them have started, and for each a channel that is told when it
/// answered.
fn reads_by_tasks<S: RuntimeStore + 'static>(
    store: &Arc<S>,
    runtime_ids: Vec<LogicalRuntimeId>,
) -> (Arc<AtomicUsize>, Vec<std::sync::mpsc::Receiver<()>>) {
    let started = Arc::new(AtomicUsize::new(0));
    let mut answers = Vec::with_capacity(runtime_ids.len());
    for runtime_id in runtime_ids {
        let (answer_tx, answer_rx) = std::sync::mpsc::channel::<()>();
        answers.push(answer_rx);
        tokio::spawn({
            let store = Arc::clone(store);
            let started = Arc::clone(&started);
            async move {
                started.fetch_add(1, Ordering::AcqRel);
                if RuntimeStore::load_input_states(store.as_ref(), &runtime_id)
                    .await
                    .is_ok()
                {
                    let _ = answer_tx.send(());
                }
            }
        });
    }
    (started, answers)
}

/// Wait until `count` calls have started, and give them the time to reach
/// the lock they queue for.
async fn queued(started: &AtomicUsize, count: usize) {
    while started.load(Ordering::Acquire) < count {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    tokio::time::sleep(SETTLE).await;
}

/// For each read, whether it answered within [`BOUND`] from now, waited for
/// as `wait` says.
async fn answers_within_bound(
    answers: Vec<std::sync::mpsc::Receiver<()>>,
    wait: Wait,
) -> Vec<bool> {
    let deadline = std::time::Instant::now() + BOUND;
    let mut served = Vec::with_capacity(answers.len());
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
    served
}

fn assert_all_served(served: &[bool], waited_for: &str, let_go: &str) {
    let answered = served.iter().filter(|answered| **answered).count();
    assert_eq!(
        answered,
        served.len(),
        "{answered} of {} calls that waited for {waited_for} were served within {BOUND:?} while \
         the worker whose task {let_go} waited",
        served.len()
    );
}

/// The store's gate, held shared by a call of one runtime. A listing, which
/// takes the gate whole, queues behind that share from a task of the row's
/// runtime. The row's task lets its call end and waits for a read of ANOTHER
/// runtime made on another thread.
fn gate_share_row(wait: Wait) -> Outside {
    let runtime = two_workers();
    let row_runtime = runtime.handle().clone();
    let (done_tx, done_rx) = std::sync::mpsc::channel::<Outside>();
    runtime.spawn(async move {
        let host = Arc::new(TestHost::new());
        let (_realm, store) = open(&host).await;
        let store = Arc::new(store);
        let own_runtime = ScopeId::new(RUNTIME_FAMILY, "holds-a-share");
        let other_runtime = LogicalRuntimeId::new("another-runtime");
        let (go, report) = outside_read(row_runtime, Arc::clone(&store), other_runtime);
        tokio::task::yield_now().await;

        // This task's own store call, about to end.
        let own_call = store
            .locked_for_test(std::slice::from_ref(&own_runtime))
            .await
            .expect("the own call's locks");
        let started = Arc::new(AtomicUsize::new(0));
        let _listing = tokio::spawn({
            let store = Arc::clone(&store);
            let started = Arc::clone(&started);
            async move {
                started.fetch_add(1, Ordering::AcqRel);
                RuntimeStore::list_runtime_delivery_authorities_or_unavailable(store.as_ref())
                    .await
                    .map(|_| ())
            }
        });
        queued(&started, 1).await;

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

/// The read of a session's committed state the next rows make: one of the
/// reads that recover a poisoned scope themselves.
const RECOVERING_READ: &str = "load_runtime_session_catalog_entry";

/// What a row of a read that recovers a scope saw.
struct RecoveringRead {
    /// What the row's read answered, as text.
    answer: String,
    /// Whether a call that takes the gate whole was queued behind the
    /// read's share when the store answered the recovery.
    call_queued: bool,
    /// What the thread outside the row's runtime saw.
    outside: Outside,
}

/// A host whose writer renews once a second and whose lease lasts half a
/// minute. The rows' clock is not paused: a writer that a loaded machine
/// keeps from its renews for seconds must not stop for it.
fn patient_host() -> Arc<TestHost> {
    let timing = FenceTiming::try_new(Duration::from_secs(1), Duration::from_secs(30))
        .expect("the rows' fence timing");
    Arc::new(TestHost::with_timing(timing))
}

/// The store's gate, with a share held by a read of a session's committed
/// state while that read recovers the session's scope. The scope is poisoned
/// as a dropped call leaves it and its writer stopped and acquired again, so
/// the read recovers it, and the store holds the recovery's read of the
/// runtime's rows. Meanwhile a call that takes the gate whole queues behind
/// the read's share from a task of the row's runtime; then the store
/// answers. The read ends on the row's task, which lets the share go there,
/// and the row's task waits for a read of ANOTHER runtime made on another
/// thread.
fn recovering_read_row(wait: Wait) -> RecoveringRead {
    let runtime = two_workers();
    let row_runtime = runtime.handle().clone();
    let (done_tx, done_rx) = std::sync::mpsc::channel::<RecoveringRead>();
    runtime.spawn(async move {
        let host = patient_host();
        let (realm, store) = open(&host).await;
        let store = Arc::new(store);
        let (_session, runtime_id, _base) = committed_session(store.as_ref()).await;
        // An accepted input is work the runtime owes, so a recovery reads
        // the runtime's rows: the read the store holds below.
        write_input(store.as_ref(), &runtime_id)
            .await
            .expect("the runtime's input lands");
        let other_runtime = LogicalRuntimeId::new("another-runtime");

        // Poisoned as a call dropped while its change was armed leaves it,
        // under the token the writer holds. One renew fails: the writer
        // stops, and its next tick acquires again, under the next token.
        let scope = ScopeId::new(RUNTIME_FAMILY, runtime_id.0.clone());
        let held = realm.fence();
        let mut dropped = store
            .locked_for_test(std::slice::from_ref(&scope))
            .await
            .expect("a call's locks");
        dropped.arm();
        drop(dropped);
        host.faults.lock().unwrap().renew_unavailable = 1;
        the_writer_is_back(&realm, held).await;

        let (go, report) = outside_read(row_runtime, Arc::clone(&store), other_runtime);
        let answers = Arc::new(tokio::sync::Notify::new());
        *host.session_read_gate.lock().unwrap() = Some(Arc::clone(&answers));
        let read = host.session_reads_started.load(Ordering::Acquire);
        let call_queued = Arc::new(AtomicBool::new(false));
        // From another task: once the recovery's read of the runtime's rows
        // is with the store, the row's read holds its share of the gate. A
        // call that takes the gate whole queues behind that share, and then
        // the store answers that read and every later one. The answer comes
        // from a thread of no runtime, so the row's task is next polled
        // from its runtime's queue, where a worker's LIFO slot is in use.
        let _queues_and_answers = tokio::spawn({
            let host = Arc::clone(&host);
            let store = Arc::clone(&store);
            let call_queued = Arc::clone(&call_queued);
            async move {
                while host.session_reads_started.load(Ordering::Acquire) == read {
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
                let _whole = tokio::spawn({
                    let store = Arc::clone(&store);
                    async move { drop(store.hold_whole_gate_for_test().await) }
                });
                let asked = std::time::Instant::now();
                while asked.elapsed() < BOUND {
                    if store.whole_gate_calls_for_test().1 == Some("hold_whole_gate_for_test") {
                        call_queued.store(true, Ordering::Release);
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
                tokio::time::sleep(SETTLE).await;
                std::thread::spawn(move || {
                    *host.session_read_gate.lock().unwrap() = None;
                    answers.notify_one();
                });
            }
        });

        // This task's read recovers the scope and lets its share of the gate
        // go as the recovery ends, and this task goes on to its wait without
        // yielding in between.
        let answer = answer_of(store.as_ref(), &runtime_id, RECOVERING_READ).await;
        let call_queued = call_queued.load(Ordering::Acquire);
        let _ = go.send(());
        let outside = report_of(report, wait).await;
        let _ = done_tx.send(RecoveringRead {
            answer,
            call_queued,
            outside,
        });
    });
    let saw = done_rx.recv_timeout(BOUND * 8);
    runtime.shutdown_background();
    saw.expect("the row's task reports")
}

fn assert_recovered_and_served(saw: &RecoveringRead) {
    assert!(
        saw.call_queued,
        "no call queued for the gate whole while the store held a read of the recovery: the \
         recovery read no rows of the runtime, or the read held no share of the gate across \
         it; the row shows nothing"
    );
    assert!(
        !saw.answer.starts_with("refused"),
        "the row's read recovers the scope and answers: {}",
        saw.answer
    );
    assert_served(
        &saw.outside,
        "the share of the gate its read recovered a scope under",
    );
}

/// The store's gate, held whole as a cross-scope read holds it. Reads made
/// by tasks of the row's runtime queue for it, and the row's task lets the
/// gate go and waits for their answers.
fn whole_gate_row(wait: Wait) -> Vec<bool> {
    let runtime = two_workers();
    let (done_tx, done_rx) = std::sync::mpsc::channel::<Vec<bool>>();
    runtime.spawn(async move {
        let host = Arc::new(TestHost::new());
        let (_realm, store) = open(&host).await;
        let store = Arc::new(store);
        tokio::task::yield_now().await;

        let whole = store.hold_whole_gate_for_test().await;
        let (started, answers) = reads_by_tasks(
            &store,
            (0..WAITING_CALLS)
                .map(|call| LogicalRuntimeId::new(format!("queued-{call}")))
                .collect(),
        );
        queued(&started, WAITING_CALLS).await;

        // The gate is let go, and this task goes on to its wait without
        // yielding in between.
        drop(whole);
        let _ = done_tx.send(answers_within_bound(answers, wait).await);
    });
    let served = done_rx.recv_timeout(BOUND * 4);
    runtime.shutdown_background();
    served.expect("the row's task reports")
}

/// A read that is given up while it waits for a scope. The row's task holds
/// the scope of one runtime, polls a read of that runtime once, so that it
/// queues, and another task's read of the runtime queues behind it. The
/// scope's holder lets go, so the scope is the first read's; the row's task
/// drops that read unpolled and waits for a read of the runtime made on
/// another thread.
fn abandoned_read_row(wait: Wait) -> Outside {
    let runtime = two_workers();
    let row_runtime = runtime.handle().clone();
    let (done_tx, done_rx) = std::sync::mpsc::channel::<Outside>();
    runtime.spawn(async move {
        let host = Arc::new(TestHost::new());
        let (realm, store) = open(&host).await;
        let store = Arc::new(store);
        let runtime_id = LogicalRuntimeId::new("abandoned-in-its-queue");
        let (go, report) = outside_read(row_runtime, Arc::clone(&store), runtime_id.clone());
        tokio::task::yield_now().await;

        let scope = ScopeId::new(RUNTIME_FAMILY, runtime_id.0.clone());
        let holder = ArmedScopes::new(
            Arc::clone(&realm),
            realm.lock_scopes(std::slice::from_ref(&scope)).await,
        );
        let mut abandoned = Box::pin(RuntimeStore::load_input_states(store.as_ref(), &runtime_id));
        assert!(
            futures::poll!(abandoned.as_mut()).is_pending(),
            "the read queues for the held scope"
        );
        let (started, _behind) = reads_by_tasks(&store, vec![runtime_id.clone()]);
        queued(&started, 1).await;
        drop(holder);
        tokio::time::sleep(SETTLE).await;

        // The read is given up, and this task goes on to its wait without
        // yielding in between.
        drop(abandoned);
        let _ = go.send(());
        let _ = done_tx.send(report_of(report, wait).await);
    });
    let outside = done_rx.recv_timeout(BOUND * 4);
    runtime.shutdown_background();
    outside.expect("the row's task reports")
}

/// A listing that is given up while it waits for the gate. A call of one
/// runtime holds the gate shared, the row's task polls a listing once, so
/// that it queues for the whole gate, and reads made by other tasks queue
/// behind the listing. The row's task drops the listing and waits for the
/// reads' answers; the share is held throughout.
fn abandoned_listing_row(wait: Wait) -> Vec<bool> {
    let runtime = two_workers();
    let (done_tx, done_rx) = std::sync::mpsc::channel::<Vec<bool>>();
    runtime.spawn(async move {
        let host = Arc::new(TestHost::new());
        let (_realm, store) = open(&host).await;
        let store = Arc::new(store);
        tokio::task::yield_now().await;

        let share = store
            .locked_for_test(&[ScopeId::new(RUNTIME_FAMILY, "holds-a-share")])
            .await
            .expect("a call's locks");
        let mut abandoned = Box::pin(
            RuntimeStore::list_runtime_delivery_authorities_or_unavailable(store.as_ref()),
        );
        assert!(
            futures::poll!(abandoned.as_mut()).is_pending(),
            "the listing queues for the gate"
        );
        let (started, answers) = reads_by_tasks(
            &store,
            (0..WAITING_CALLS)
                .map(|call| LogicalRuntimeId::new(format!("behind-the-listing-{call}")))
                .collect(),
        );
        queued(&started, WAITING_CALLS).await;

        // The listing is given up, and this task goes on to its wait
        // without yielding in between.
        drop(abandoned);
        let served = answers_within_bound(answers, wait).await;
        drop(share);
        let _ = done_tx.send(served);
    });
    let served = done_rx.recv_timeout(BOUND * 4);
    runtime.shutdown_background();
    served.expect("the row's task reports")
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
    assert_all_served(
        &custody_row(Wait::InPlace),
        "the custody",
        "ended the custody",
    );
}

// The control: the same, and the task gives its worker up while it waits.
#[test]
fn a_custody_ended_by_a_task_that_then_yields_serves_every_waiting_call() {
    assert_all_served(
        &custody_row(Wait::Yielding),
        "the custody",
        "ended the custody",
    );
}

// The listing gets the gate whole when the last share is let go. It must run
// to give the gate back, or no call of any runtime passes.
#[test]
fn a_gate_share_let_go_by_a_task_that_then_waits_leaves_the_gate_to_a_queued_listing() {
    assert_served(&gate_share_row(Wait::InPlace), "its share of the gate");
}

// The control: the same, and the task gives its worker up while it waits.
#[test]
fn a_gate_share_let_go_by_a_task_that_then_yields_leaves_the_gate_to_a_queued_listing() {
    assert_served(&gate_share_row(Wait::Yielding), "its share of the gate");
}

// The same for the share a read of a session's committed state holds while
// it recovers the session's scope: the read lets it go through the realm's
// record, as a call lets its share go.
#[test]
fn a_gate_share_let_go_by_a_recovering_read_that_then_waits_leaves_the_gate_to_a_queued_call() {
    assert_recovered_and_served(&recovering_read_row(Wait::InPlace));
}

// The control: the same, and the task gives its worker up while it waits.
#[test]
fn a_gate_share_let_go_by_a_recovering_read_that_then_yields_leaves_the_gate_to_a_queued_call() {
    assert_recovered_and_served(&recovering_read_row(Wait::Yielding));
}

#[test]
fn the_whole_gate_let_go_by_a_task_that_then_waits_serves_every_queued_read() {
    assert_all_served(
        &whole_gate_row(Wait::InPlace),
        "the gate",
        "let the whole gate go",
    );
}

// The control: the same, and the task gives its worker up while it waits.
#[test]
fn the_whole_gate_let_go_by_a_task_that_then_yields_serves_every_queued_read() {
    assert_all_served(
        &whole_gate_row(Wait::Yielding),
        "the gate",
        "let the whole gate go",
    );
}

// A wait that is given up may already own the lock it waited for: giving it
// up hands the lock on, as a release does.
#[test]
fn a_read_given_up_in_a_scopes_queue_by_a_task_that_then_waits_leaves_the_scope_to_the_next() {
    assert_served(
        &abandoned_read_row(Wait::InPlace),
        "a read that waited for the scope",
    );
}

// The control: the same, and the task gives its worker up while it waits.
#[test]
fn a_read_given_up_in_a_scopes_queue_by_a_task_that_then_yields_leaves_the_scope_to_the_next() {
    assert_served(
        &abandoned_read_row(Wait::Yielding),
        "a read that waited for the scope",
    );
}

#[test]
fn a_listing_given_up_in_the_gates_queue_by_a_task_that_then_waits_serves_every_queued_read() {
    assert_all_served(
        &abandoned_listing_row(Wait::InPlace),
        "the gate behind a listing",
        "gave the listing up",
    );
}

// The control: the same, and the task gives its worker up while it waits.
#[test]
fn a_listing_given_up_in_the_gates_queue_by_a_task_that_then_yields_serves_every_queued_read() {
    assert_all_served(
        &abandoned_listing_row(Wait::Yielding),
        "the gate behind a listing",
        "gave the listing up",
    );
}

// A wait that is given up in a queue after the lock was assigned to it gives
// the lock back when it is dropped. With no other call counted it does so in
// place, and a call that arrives between its look at the count and that drop
// must not be handed the lock there: handed in place, the call is woken on
// the thread that gave the wait up. The row stands a second thread in that
// gap, through a seam of the record that only tests compile, and asks how
// the call it makes there came by the scope: it found it free, or it was
// woken on a thread other than the one that gave the wait up. No runtime is
// in the row: the two threads use the record as a worker's task does.
#[test]
fn a_call_that_arrives_while_a_wait_is_given_up_is_not_handed_the_lock_in_place() {
    /// How long the row gives the second thread to queue once it asked.
    const STAND: Duration = Duration::from_millis(300);

    /// A waker that keeps the thread it was woken on.
    struct WokenOn(std::sync::Mutex<Option<std::thread::ThreadId>>);
    impl std::task::Wake for WokenOn {
        fn wake(self: Arc<Self>) {
            *self.0.lock().expect("the waker's record") = Some(std::thread::current().id());
        }
    }

    let host = Arc::new(TestHost::new());
    let opening = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime for the open");
    let (realm, _store) = opening.block_on(open(&host));
    let scope = ScopeId::new(RUNTIME_FAMILY, "given-up");
    let cell = realm.cell(&scope);
    let record = realm.handoff();

    // The scope is held and a wait is queued for it. The holder lets go, so
    // the scope is assigned to the wait, which is not polled again.
    let holder = record
        .try_or_queue_scope(&scope, &cell, None)
        .expect("the scope is free");
    let queued = record
        .try_or_queue_scope(&scope, &cell, None)
        .expect_err("the scope is taken");
    let mut given_up = Box::pin(queued.wait(Box::pin(Arc::clone(&cell).lock_owned())));
    assert!(
        given_up
            .as_mut()
            .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
            .is_pending(),
        "the wait queues for the held scope"
    );
    record.release(vec![holder], None);

    // The second thread. Told to, it asks for the scope through the record.
    let (ask, asked) = std::sync::mpsc::channel::<()>();
    let (asking, asks) = std::sync::mpsc::channel::<()>();
    let (queued_now, queues) = std::sync::mpsc::channel::<()>();
    let woken_on = Arc::new(WokenOn(std::sync::Mutex::new(None)));
    let arriving = std::thread::spawn({
        let realm = Arc::clone(&realm);
        let scope = scope.clone();
        let cell = Arc::clone(&cell);
        let woken_on = Arc::clone(&woken_on);
        move || {
            if asked.recv().is_err() {
                return false;
            }
            let record = realm.handoff();
            let _ = asking.send(());
            let guard = match record.try_or_queue_scope(&scope, &cell, None) {
                Ok(guard) => guard,
                Err(queued) => {
                    let mut wait = Box::pin(queued.wait(Box::pin(Arc::clone(&cell).lock_owned())));
                    let waker = std::task::Waker::from(Arc::clone(&woken_on));
                    let mut context = std::task::Context::from_waker(&waker);
                    let mut polled = wait.as_mut().poll(&mut context);
                    let _ = queued_now.send(());
                    let waiting = std::time::Instant::now();
                    loop {
                        match polled {
                            std::task::Poll::Ready(guard) => break guard,
                            std::task::Poll::Pending => {
                                assert!(
                                    waiting.elapsed() < BOUND,
                                    "the arriving call never has the scope"
                                );
                                std::thread::sleep(Duration::from_millis(1));
                                polled = wait.as_mut().poll(&mut context);
                            }
                        }
                    }
                }
            };
            record.release(vec![guard], None);
            true
        }
    });

    // This thread gives the wait up. Where the wait is about to be dropped
    // in place, the second thread asks, and this thread stays until that
    // call is queued or cannot be.
    crate::store::spi::handoff::test_seam::stand_at_the_next_in_place_leave(move || {
        let _ = ask.send(());
        if asks.recv_timeout(BOUND).is_ok() {
            let _ = queues.recv_timeout(STAND);
        }
    });
    drop(given_up);
    assert!(
        !crate::store::spi::handoff::test_seam::forget_the_stand(),
        "the wait was not dropped in place: the row shows nothing"
    );

    assert!(
        arriving.join().expect("the arriving thread"),
        "the arriving call was made"
    );
    assert_ne!(
        *woken_on.0.lock().expect("the waker's record"),
        Some(std::thread::current().id()),
        "a call that arrived while a wait was given up was handed the scope in place: it was \
         woken on the thread that gave the wait up"
    );
}
