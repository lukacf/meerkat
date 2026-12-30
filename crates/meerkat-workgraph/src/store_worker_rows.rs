//! What a call on the SQLite store does to the runtime it is made on.
//!
//! A store call opens the database, checks its schema and runs one
//! transaction. That is synchronous work, and it can wait: for the file's
//! write lock, which another connection holds for as long as its own
//! transaction lasts, and for as long as the rows it reads take. A runtime
//! has a fixed number of worker threads for everything it runs, so a call
//! that does this work on a worker takes the worker from every other task
//! for that long.
//!
//! The rows here hold the store to three things. A call that waits leaves
//! the runtime's workers, and the other futures of its own task, to go on.
//! A call is answered wherever it is made: on a multi-thread runtime, on a
//! current-thread runtime, in a local task, under a paused clock and with
//! no tokio runtime at all. And the last module says, as rows over tokio
//! itself, why the work is handed to a blocking thread and is not blocked
//! in place.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::future::Future;
use std::path::Path;
use std::pin::pin;
use std::sync::Arc;
use std::sync::mpsc;
use std::task::{Context, Poll, Wake, Waker};
use std::time::Duration;

use crate::{CreateWorkItemRequest, SqliteWorkGraphStore, WorkGraphService, WorkNamespace};

/// How long a row gives a task with no store work to run while store calls
/// wait: far longer than a free worker needs, far shorter than a row holds
/// the lock.
pub(crate) const PROMPTLY: Duration = Duration::from_secs(10);
/// How long a row gives a store call to reach its wait.
pub(crate) const SETTLE: Duration = Duration::from_millis(750);
/// The bound on a row's own steps, under the store's wait for the lock.
pub(crate) const HANG_GUARD: Duration = Duration::from_secs(45);

/// The file's write lock, taken by a connection of the row's own and held
/// until it is released: what a writer in another process, or one long
/// transaction, is to every other store call.
pub(crate) struct HeldWriteLock(rusqlite::Connection);

impl HeldWriteLock {
    pub(crate) fn take(path: &Path) -> Self {
        let connection = rusqlite::Connection::open(path).expect("the row's own connection");
        connection
            .execute_batch("BEGIN IMMEDIATE")
            .expect("the row takes the write lock");
        Self(connection)
    }

    pub(crate) fn release(self) {
        self.0
            .execute_batch("ROLLBACK")
            .expect("the row releases the write lock");
    }
}

pub(crate) fn opened(path: &Path) -> Arc<SqliteWorkGraphStore> {
    Arc::new(SqliteWorkGraphStore::open(path).expect("the store opens"))
}

pub(crate) fn service_over(store: &Arc<SqliteWorkGraphStore>) -> WorkGraphService {
    WorkGraphService::with_scope(store.clone(), "realm", WorkNamespace::default())
}

fn titled(title: &str) -> CreateWorkItemRequest {
    CreateWorkItemRequest {
        title: title.to_string(),
        ..Default::default()
    }
}

/// One write and one read of what it wrote: the store call a row makes
/// where it asks only that the call is answered.
async fn written_and_read_back(service: &WorkGraphService, title: &str) -> String {
    let item = service.create(titled(title)).await.expect("the write");
    service
        .get(None, None, item.id)
        .await
        .expect("the read")
        .title
}

/// With every worker's task inside a store call that waits for the write
/// lock, a task that has nothing to do with the store still runs.
#[test]
fn a_store_call_that_waits_leaves_the_runtimes_workers_to_other_tasks() {
    const WORKERS: usize = 2;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(WORKERS)
        .enable_all()
        .build()
        .expect("a runtime of two workers");
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("workgraph.sqlite3");
    let store = opened(&path);
    let held = HeldWriteLock::take(&path);

    // As many writes as the runtime has workers, each in a task of its own.
    let (started, has_started) = mpsc::channel();
    let writes: Vec<_> = (0..WORKERS)
        .map(|index| {
            let service = service_over(&store);
            let started = started.clone();
            runtime.spawn(async move {
                let _ = started.send(());
                service.create(titled(&format!("write {index}"))).await
            })
        })
        .collect();
    for _ in 0..WORKERS {
        has_started
            .recv_timeout(HANG_GUARD)
            .expect("the task of a write started");
    }
    std::thread::sleep(SETTLE);

    // A task with no store work in it, spawned from outside the runtime.
    let (ran, has_run) = mpsc::channel();
    runtime.spawn(async move {
        let _ = ran.send(());
    });
    let other_task_ran = has_run.recv_timeout(PROMPTLY).is_ok();

    // Whatever was seen, the writes are let go so that the row ends.
    held.release();
    for write in writes {
        runtime
            .block_on(write)
            .expect("the task of a write ended")
            .expect("the write is made once the lock is free");
    }
    assert!(
        other_task_ran,
        "a task with no store work ran while the task of every worker waited in a store call"
    );
}

/// A store call that waits does not hold the other futures of its own
/// task: the calls of one batch are polled in one task, and the call that
/// waits for the lock leaves the others to be answered.
#[test]
fn a_store_call_that_waits_leaves_the_other_futures_of_its_task_to_go_on() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("a runtime of two workers");
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("workgraph.sqlite3");
    let store = opened(&path);
    let held = HeldWriteLock::take(&path);

    let (ran, has_run) = mpsc::channel();
    let service = service_over(&store);
    let batch = runtime.spawn(async move {
        let write = service.create(titled("the write that waits"));
        // Not answered at its first poll, so that the order in which the
        // two are first polled decides nothing.
        let beside = async {
            tokio::task::yield_now().await;
            let _ = ran.send(());
        };
        tokio::join!(write, beside).0
    });
    let beside_ran = has_run.recv_timeout(PROMPTLY).is_ok();

    held.release();
    runtime
        .block_on(batch)
        .expect("the task of the batch ended")
        .expect("the write is made once the lock is free");
    assert!(
        beside_ran,
        "a future with no store work was answered while a store call of its task waited"
    );
}

/// On a current-thread runtime a store call is answered as before.
#[test]
fn a_store_call_is_answered_on_a_current_thread_runtime() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a current-thread runtime");
    let dir = tempfile::tempdir().expect("tempdir");
    let store = opened(&dir.path().join("workgraph.sqlite3"));
    let title = runtime.block_on(async {
        written_and_read_back(&service_over(&store), "on the one thread").await
    });
    assert_eq!(title, "on the one thread");
}

/// In a local task of a multi-thread runtime a store call is answered as
/// before. A local task runs on the thread that drives its set, which is
/// no worker of the runtime.
#[test]
fn a_store_call_is_answered_in_a_local_task_of_a_multi_thread_runtime() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("a runtime of two workers");
    let dir = tempfile::tempdir().expect("tempdir");
    let store = opened(&dir.path().join("workgraph.sqlite3"));
    let local = tokio::task::LocalSet::new();
    let title = local.block_on(&runtime, async {
        tokio::task::spawn_local(async move {
            written_and_read_back(&service_over(&store), "in a local task").await
        })
        .await
        .expect("the local task ended")
    });
    assert_eq!(title, "in a local task");
}

/// Under a paused clock a store call is answered, and no time passes for
/// it: a deadline around the call is not met by the call itself.
#[tokio::test(start_paused = true)]
async fn a_store_call_is_answered_under_a_paused_clock() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = opened(&dir.path().join("workgraph.sqlite3"));
    let before = tokio::time::Instant::now();
    let service = service_over(&store);
    let title = tokio::time::timeout(
        Duration::from_secs(1),
        written_and_read_back(&service, "under a paused clock"),
    )
    .await
    .expect("the call is answered inside its deadline");
    assert_eq!(title, "under a paused clock");
    assert_eq!(tokio::time::Instant::now(), before, "no time passed");
}

/// Polls `future` to its end on this thread, with no runtime.
fn driven_with_no_runtime<F: Future>(future: F) -> F::Output {
    struct Unpark(std::thread::Thread);
    impl Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
    let mut context = Context::from_waker(&waker);
    let mut future = pin!(future);
    loop {
        match future.as_mut().poll(&mut context) {
            Poll::Ready(output) => return output,
            Poll::Pending => std::thread::park_timeout(HANG_GUARD),
        }
    }
}

/// With no tokio runtime a store call is answered as before: nothing in it
/// needs one.
#[test]
fn a_store_call_is_answered_with_no_tokio_runtime() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = opened(&dir.path().join("workgraph.sqlite3"));
    let title = driven_with_no_runtime(async {
        written_and_read_back(&service_over(&store), "with no runtime").await
    });
    assert_eq!(title, "with no runtime");
}

/// Polls `future` once.
fn polled_once<F: Future>(future: F) -> Poll<F::Output> {
    pin!(future)
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
}

/// An operation of the store, as it runs on the thread it was handed to,
/// is answered at its first poll: nothing awaits inside its transaction,
/// so no caller that leaves can leave a transaction open half way.
///
/// The row polls six operations once each. Every other store call of this
/// library's rows is held to the same by the driver of the hand-over: in a
/// test build it fails a call whose operation is not answered at its first
/// poll, where the product build parks until the operation's wake
/// (`store/sqlite_hand_over.rs`, with a row of its own).
#[test]
fn an_operation_of_the_store_is_answered_in_one_poll() {
    use crate::WorkGraphStore as _;
    use crate::order_store_tests::{offer_step, offered, proposed};

    let dir = tempfile::tempdir().expect("tempdir");
    let store = opened(&dir.path().join("workgraph.sqlite3"));
    let item = driven_with_no_runtime(service_over(&store).create(titled("read in one poll")))
        .expect("an item to read");
    let view = crate::store::OnThisThread(&store);
    let namespace = WorkNamespace::default();

    assert!(
        matches!(
            polled_once(view.get_item("realm", &namespace, &item.id)),
            Poll::Ready(Ok(Some(_)))
        ),
        "a read by key"
    );
    assert!(
        matches!(
            polled_once(view.list_items(crate::WorkItemFilter::default())),
            Poll::Ready(Ok(_))
        ),
        "a list of items"
    );
    assert!(
        matches!(
            polled_once(view.read_namespace_snapshot("realm", &namespace)),
            Poll::Ready(Ok(_))
        ),
        "a snapshot of the namespace"
    );
    assert!(
        matches!(
            polled_once(view.list_events(crate::WorkGraphEventFilter::default())),
            Poll::Ready(Ok(_))
        ),
        "a list of events"
    );
    let order = offered("order-1", "key-1", proposed(), 5);
    assert!(
        matches!(
            polled_once(view.commit_order_step(offer_step(&order))),
            Poll::Ready(Ok(_))
        ),
        "a write: the first step of an order"
    );
    assert!(
        matches!(
            polled_once(
                view.list_orders(crate::WorkOrderQuery::new(order.realm_id, order.namespace))
            ),
            Poll::Ready(Ok(orders)) if orders.len() == 1
        ),
        "a list of orders"
    );
}

/// The reads an agent makes most are handed to a blocking thread: a read by
/// key, the read of the orders behind `workgraph_order_pending`, and a list
/// of items. A lock cannot show it, because a read does not wait for the
/// file's write lock. So the row takes the runtime's one blocking thread: a
/// call that is handed over then waits for that thread, where a call that
/// ran on the caller's thread would be answered at its first poll.
#[test]
fn the_reads_an_agent_makes_most_are_handed_to_a_blocking_thread() {
    use crate::{WorkGraphStore as _, WorkRegisterStore as _};

    let runtime = tokio::runtime::Builder::new_current_thread()
        .max_blocking_threads(1)
        .enable_all()
        .build()
        .expect("a runtime with one blocking thread");
    let dir = tempfile::tempdir().expect("tempdir");
    let store = opened(&dir.path().join("workgraph.sqlite3"));
    let item = driven_with_no_runtime(service_over(&store).create(titled("read by key")))
        .expect("an item to read");
    let namespace = WorkNamespace::default();

    // The runtime's one blocking thread, taken until the row lets it go.
    let (let_go, taken) = mpsc::channel::<()>();
    let the_one_thread = runtime.spawn_blocking(move || {
        let _ = taken.recv();
    });

    let _in_the_runtime = runtime.enter();
    let mut responsibilities = pin!(store.responsibility_page("realm", &namespace, None, 1));
    let mut events = pin!(store.register_events_page("realm", &namespace, 0, 1));
    let mut by_key = pin!(store.get_item("realm", &namespace, &item.id));
    let mut orders = pin!(store.list_orders(crate::WorkOrderQuery::new(
        "realm".to_string(),
        namespace.clone(),
    )));
    let mut items = pin!(store.list_items(crate::WorkItemFilter::default()));
    let mut first_poll = Context::from_waker(Waker::noop());
    assert!(responsibilities.as_mut().poll(&mut first_poll).is_pending());
    assert!(events.as_mut().poll(&mut first_poll).is_pending());
    assert!(
        by_key.as_mut().poll(&mut first_poll).is_pending(),
        "a read by key waits for the blocking thread"
    );
    assert!(
        orders.as_mut().poll(&mut first_poll).is_pending(),
        "the read of the orders waits for the blocking thread"
    );
    assert!(
        items.as_mut().poll(&mut first_poll).is_pending(),
        "a list of items waits for the blocking thread"
    );

    let_go.send(()).expect("the blocking thread is let go");
    runtime
        .block_on(the_one_thread)
        .expect("the task that had the blocking thread");
    assert!(runtime.block_on(responsibilities).unwrap().is_empty());
    assert!(runtime.block_on(events).unwrap().is_empty());
    assert!(
        matches!(runtime.block_on(by_key), Ok(Some(_))),
        "the read by key is answered"
    );
    assert!(
        matches!(runtime.block_on(orders), Ok(orders) if orders.is_empty()),
        "the read of the orders is answered"
    );
    assert!(
        runtime.block_on(items).is_ok(),
        "the list of items is answered"
    );
}

/// What a row makes the write it cuts through: it decides how much of the
/// write its caller's store work owner counts once the caller is gone.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Through {
    /// The store itself. The call's work on its blocking thread is counted.
    TheStore,
    /// The service. The store call is counted, and so is the rest of the
    /// write's unit, which goes on to tell of the write.
    TheService,
}

impl Through {
    fn counted_once_cut(self) -> usize {
        match self {
            Self::TheStore => 1,
            Self::TheService => 2,
        }
    }
}

/// Starts `write` on `runtime` under a store work owner while the row holds
/// the write lock of the file at `path`, and drops its caller once the
/// write waits on its blocking thread. The write is counted for the caller
/// that left, as much as a write made through `through` is; the row then
/// gives the lock back and waits until the store work that caller started
/// has ended, and with it the rest of a service write's unit: its notices
/// are given by then.
pub(crate) fn cut_while_its_write_waits<W>(
    runtime: &tokio::runtime::Runtime,
    path: &Path,
    through: Through,
    write: W,
) where
    W: Future + Send + 'static,
    W::Output: Send + 'static,
{
    use meerkat_core::store_work::{StoreWorkOwner, with_store_work_owner};

    let held = HeldWriteLock::take(path);
    let owner = StoreWorkOwner::new();
    let caller = runtime.spawn(with_store_work_owner(owner.clone(), write));
    let began = std::time::Instant::now();
    while owner.in_flight() == 0 {
        assert!(
            began.elapsed() < HANG_GUARD,
            "the write was handed to a blocking thread"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    // What a call reads before it writes is done by now; the write waits
    // for the lock.
    std::thread::sleep(SETTLE);
    assert_eq!(
        owner.in_flight(),
        1,
        "the write waits on its blocking thread"
    );

    caller.abort();
    assert!(
        runtime
            .block_on(caller)
            .is_err_and(|ended| ended.is_cancelled()),
        "the caller is gone"
    );
    assert_eq!(
        owner.in_flight(),
        through.counted_once_cut(),
        "the write of the caller that left is still counted, as a write through {through:?} is"
    );

    held.release();
    runtime
        .block_on(async { tokio::time::timeout(HANG_GUARD, owner.settled()).await })
        .expect("the write ends once the lock is free");
}

/// A caller that is dropped while its store call runs does not stop the
/// call: the transaction runs to its end on its blocking thread, and the
/// caller's store work owner counts it until then. The write is then in
/// the store, whole and once, although nobody read its answer: what a
/// caller holds after a crash right after a commit. The row cuts a create,
/// a claim and an order step, and for the claim and the step it makes the
/// repeat of a caller that does not know whether its write was made.
#[test]
fn a_store_call_whose_caller_is_dropped_runs_to_its_end_and_is_counted_until_then() {
    use crate::WorkGraphEventKind::{Claimed, Created};
    use crate::WorkGraphStore as _;
    use crate::order_store_tests::{offer_step, offered, proposed};

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("a runtime of two workers");
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("workgraph.sqlite3");
    let store = opened(&path);
    let events_of = |item: &crate::WorkItemId| -> Vec<crate::WorkGraphEventKind> {
        runtime
            .block_on(store.list_events(crate::WorkGraphEventFilter::default()))
            .expect("the events")
            .into_iter()
            .filter(|event| event.item_id.as_ref() == Some(item))
            .map(|event| event.kind)
            .collect()
    };

    // A create.
    let service = service_over(&store);
    cut_while_its_write_waits(&runtime, &path, Through::TheService, async move {
        service
            .create(titled("written for a caller that left"))
            .await
    });
    let mut items = runtime
        .block_on(service_over(&store).list(crate::WorkItemFilter::default()))
        .expect("the list");
    let titles: Vec<&str> = items.iter().map(|item| item.title.as_str()).collect();
    assert_eq!(
        titles,
        ["written for a caller that left"],
        "the create was made"
    );
    let created = items.pop().expect("the item");
    // The whole write is there, and nothing of it twice: the item and the
    // event of its creation are one commit.
    assert_eq!(
        events_of(&created.id),
        [Created],
        "with the one event of its creation"
    );

    // A claim, at the revision its caller read.
    let claim: crate::ClaimWorkItemRequest = serde_json::from_value(serde_json::json!({
        "id": created.id,
        "expected_revision": created.revision,
        "owner": { "key": { "kind": "label", "id": "a-worker" } },
    }))
    .expect("a claim request");
    {
        let store = store.clone();
        let claim = claim.clone();
        let (realm_id, namespace) = (created.realm_id.clone(), created.namespace.clone());
        cut_while_its_write_waits(&runtime, &path, Through::TheStore, async move {
            store
                .claim_item_atomically(&realm_id, &namespace, claim, chrono::Utc::now())
                .await
        });
    }
    let claimed = runtime
        .block_on(service_over(&store).get(None, None, created.id.clone()))
        .expect("the claimed item");
    assert!(
        claimed
            .claim
            .as_ref()
            .is_some_and(|held| held.owner.key == claim.owner.key),
        "the claim was made: {claimed:?}"
    );
    let its_events = events_of(&created.id);
    assert_eq!(
        (
            its_events.iter().filter(|kind| **kind == Created).count(),
            its_events.iter().filter(|kind| **kind == Claimed).count(),
        ),
        (1, 1),
        "the claim is recorded once: {its_events:?}"
    );
    // The caller that left does not know that its claim was made. Its
    // repeat names the revision it read and is refused as stale.
    let repeated = runtime.block_on(service_over(&store).claim(claim));
    assert!(
        matches!(
            repeated,
            Err(crate::WorkGraphError::StaleRevision { expected, actual, .. })
                if expected == created.revision && actual == claimed.revision
        ),
        "{repeated:?}"
    );

    // An order step.
    let order = offered("order-1", "key-1", proposed(), 5);
    let orders_stored = || {
        runtime
            .block_on(store.list_orders(crate::WorkOrderQuery::new(
                order.realm_id.clone(),
                order.namespace.clone(),
            )))
            .expect("the orders")
            .len()
    };
    {
        let store = store.clone();
        let step = offer_step(&order);
        cut_while_its_write_waits(&runtime, &path, Through::TheStore, async move {
            store.commit_order_step(step).await
        });
    }
    assert_eq!(orders_stored(), 1, "the step was made");
    // The repeat under the step's key writes nothing and is answered the
    // receipt recorded first.
    let repeated = runtime
        .block_on(store.commit_order_step(offer_step(&order)))
        .expect("the repeat of the step");
    assert!(
        matches!(repeated, crate::WorkOrderStepOutcome::KeyRecorded(_)),
        "{repeated:?}"
    );
    assert_eq!(orders_stored(), 1, "and the order is stored once");
}

/// A fence that records the thread it was run on.
#[derive(Default)]
struct FenceOnItsThread {
    ran_on: std::sync::Mutex<Option<std::thread::ThreadId>>,
}

impl crate::WorkGraphAdmissionFence for FenceOnItsThread {
    fn execute_if_current(
        &self,
        _realm_id: &str,
        _namespace: &WorkNamespace,
        _admission: &crate::WorkAdmission,
        operation: Box<dyn FnOnce() -> Result<(), crate::WorkGraphError> + '_>,
    ) -> Result<(), crate::WorkGraphError> {
        *self.ran_on.lock().expect("the fence's record") = Some(std::thread::current().id());
        operation()
    }
}

/// A fence is the host's own callback, run inside the insert it admits. It
/// runs on the thread the host called the store from, as before.
#[tokio::test]
async fn a_fence_of_the_host_runs_on_the_thread_the_host_called_from() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = opened(&dir.path().join("workgraph.sqlite3"));
    let fence = Arc::new(FenceOnItsThread::default());
    service_over(&store)
        .create_idempotent_with_fence(
            crate::WorkAdmissionKey::new("setup-1").expect("a key"),
            titled("under a fence"),
            fence.clone(),
        )
        .await
        .expect("the fenced create");
    assert_eq!(
        *fence.ran_on.lock().expect("the fence's record"),
        Some(std::thread::current().id())
    );
}

/// A hold that records the thread it was asked on and lets the step run.
#[derive(Default)]
struct HoldOnItsThread {
    asked_on: std::sync::Mutex<Option<std::thread::ThreadId>>,
}

impl crate::WorkOrderCommitHold for HoldOnItsThread {
    fn commit_if_current(&self, commit: &mut dyn FnMut()) -> bool {
        *self.asked_on.lock().expect("the hold's record") = Some(std::thread::current().id());
        commit();
        true
    }
}

/// An order step committed under a hold the caller lends runs on the thread
/// the host called from, as before: a borrowed hold cannot be taken to
/// another thread, and it is asked where the host stands.
#[tokio::test]
async fn an_order_step_under_a_hold_runs_on_the_thread_the_host_called_from() {
    use crate::WorkGraphStore as _;
    use crate::order_store_tests::{offer_step, offered, proposed};

    let dir = tempfile::tempdir().expect("tempdir");
    let store = opened(&dir.path().join("workgraph.sqlite3"));
    let hold = HoldOnItsThread::default();
    let order = offered("order-1", "key-1", proposed(), 5);
    let outcome = store
        .commit_order_step_while(offer_step(&order), &hold)
        .await
        .expect("the held step");
    assert!(
        matches!(
            outcome,
            crate::WorkOrderHeldStepOutcome::Step(crate::WorkOrderStepOutcome::Committed(_))
        ),
        "{outcome:?}"
    );
    assert_eq!(
        *hold.asked_on.lock().expect("the hold's record"),
        Some(std::thread::current().id())
    );
}

/// A hold that records, each time it is asked, the thread it is asked on
/// and whether the store had the file's write lock then, and lets the step
/// run.
struct HoldInsideTheWrite {
    path: std::path::PathBuf,
    asked: std::sync::Mutex<Vec<(std::thread::ThreadId, bool)>>,
}

impl HoldInsideTheWrite {
    fn over(path: &Path) -> Arc<Self> {
        Arc::new(Self {
            path: path.to_path_buf(),
            asked: std::sync::Mutex::default(),
        })
    }

    fn asked(&self) -> Vec<(std::thread::ThreadId, bool)> {
        self.asked.lock().expect("the hold's record").clone()
    }
}

impl crate::WorkOrderCommitHold for HoldInsideTheWrite {
    fn commit_if_current(&self, commit: &mut dyn FnMut()) -> bool {
        // While the store has the write lock, no other connection takes it.
        let the_lock_is_the_stores = {
            let other = rusqlite::Connection::open(&self.path).expect("the row's own connection");
            other
                .busy_timeout(Duration::ZERO)
                .expect("the row does not wait for the lock");
            match other.execute_batch("BEGIN IMMEDIATE") {
                Err(_) => true,
                Ok(()) => {
                    other
                        .execute_batch("ROLLBACK")
                        .expect("the row gives the lock back");
                    false
                }
            }
        };
        self.asked
            .lock()
            .expect("the hold's record")
            .push((std::thread::current().id(), the_lock_is_the_stores));
        commit();
        true
    }
}

/// An order step committed under a hold the caller owns is handed to a
/// blocking thread like every other call. The hold is asked there, once,
/// inside the store's write: the transaction begins before the hold is
/// asked, so the wait for the file's write lock is not inside the hold.
#[tokio::test]
async fn an_order_step_under_an_owned_hold_is_handed_over_and_asked_once_inside_the_write() {
    use crate::WorkGraphStore as _;
    use crate::order_store_tests::{offer_step, offered, proposed};

    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("workgraph.sqlite3");
    let store = opened(&path);
    let hold = HoldInsideTheWrite::over(&path);
    let order = offered("order-1", "key-1", proposed(), 5);
    let outcome = store
        .commit_order_step_held(offer_step(&order), hold.clone())
        .await
        .expect("the held step");
    assert!(
        matches!(
            outcome,
            crate::WorkOrderHeldStepOutcome::Step(crate::WorkOrderStepOutcome::Committed(_))
        ),
        "{outcome:?}"
    );
    let asked = hold.asked();
    assert_eq!(asked.len(), 1, "the hold is asked once: {asked:?}");
    let (asked_on, the_lock_was_the_stores) = asked[0];
    assert_ne!(
        asked_on,
        std::thread::current().id(),
        "the hold is asked on the thread the step was handed to"
    );
    assert!(
        the_lock_was_the_stores,
        "the hold is asked inside the store's write"
    );
}

/// A caller that is dropped while its held step waits for the write lock
/// does not stop the step: the store then begins its write, asks the hold
/// once and commits the step whole. The repeat under the step's key writes
/// nothing.
#[test]
fn an_order_step_under_an_owned_hold_whose_caller_is_dropped_runs_to_its_end() {
    use crate::WorkGraphStore as _;
    use crate::order_store_tests::{offer_step, offered, proposed};

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("a runtime of two workers");
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("workgraph.sqlite3");
    let store = opened(&path);
    let hold = HoldInsideTheWrite::over(&path);
    let order = offered("order-1", "key-1", proposed(), 5);
    {
        let (store, hold, step) = (store.clone(), hold.clone(), offer_step(&order));
        cut_while_its_write_waits(&runtime, &path, Through::TheStore, async move {
            store.commit_order_step_held(step, hold).await
        });
    }
    let orders_stored = || {
        runtime
            .block_on(store.list_orders(crate::WorkOrderQuery::new(
                order.realm_id.clone(),
                order.namespace.clone(),
            )))
            .expect("the orders")
            .len()
    };
    assert_eq!(orders_stored(), 1, "the step was made");
    assert_eq!(
        hold.asked().len(),
        1,
        "the hold was asked once, after the lock came free"
    );
    assert!(hold.asked()[0].1, "inside the store's write");

    let repeated = runtime
        .block_on(store.commit_order_step_held(offer_step(&order), hold))
        .expect("the repeat of the step");
    assert!(
        matches!(
            repeated,
            crate::WorkOrderHeldStepOutcome::Step(crate::WorkOrderStepOutcome::KeyRecorded(_))
        ),
        "{repeated:?}"
    );
    assert_eq!(orders_stored(), 1, "and the order is stored once");
}

/// The warnings a row's thread, and the store work handed over from it,
/// wrote: each line as its fields.
#[derive(Clone, Default)]
struct WarnLines(Arc<std::sync::Mutex<Vec<WarnLine>>>);

#[derive(Debug, Clone, Default)]
struct WarnLine(std::collections::BTreeMap<String, String>);

impl WarnLine {
    fn text(&self, field: &str) -> Option<&str> {
        self.0.get(field).map(String::as_str)
    }

    fn number(&self, field: &str) -> Option<u64> {
        self.text(field)?.parse().ok()
    }
}

impl tracing::field::Visit for WarnLine {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        self.0
            .insert(field.name().to_string(), format!("{value:?}"));
    }

    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        self.0.insert(field.name().to_string(), value.to_string());
    }

    fn record_u64(&mut self, field: &tracing::field::Field, value: u64) {
        self.0.insert(field.name().to_string(), value.to_string());
    }
}

impl tracing::Subscriber for WarnLines {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        *metadata.level() <= tracing::Level::WARN
    }

    fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        let mut line = WarnLine::default();
        event.record(&mut line);
        // The thread that wrote the line.
        line.0.insert(
            WRITTEN_ON_THREAD.to_string(),
            format!("{:?}", std::thread::current().id()),
        );
        self.0.lock().expect("the lines").push(line);
    }

    fn enter(&self, _span: &tracing::span::Id) {}

    fn exit(&self, _span: &tracing::span::Id) {}
}

/// What the rows' subscriber adds to a line: the thread that wrote it.
const WRITTEN_ON_THREAD: &str = "written on thread";

/// A store call that took longer than the threshold says so in the host's
/// log once it has ended, with the time of each of its parts: the wait for
/// the write lock is in the body, and is no longer silent.
#[test]
fn a_store_call_that_was_slow_says_so_with_the_time_of_each_part() {
    let slow = crate::store::slow_call::SLOW_STORE_CALL;
    let lines = WarnLines::default();
    // Keep callsite registration interested even if another test thread
    // without a subscriber reaches the warning first.
    let _callsite_anchor = tracing::Dispatch::new(WarnLines::default());
    let _capturing = tracing::subscriber::set_default(lines.clone());

    // Another row can reach the warning first without a subscriber while
    // this row's capture is installed. Complete that call on another thread
    // before this row's calls, using a separate store and notice counter.
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("the other row's runtime");
        let dir = tempfile::tempdir().expect("the other row's directory");
        let path = dir.path().join("workgraph.sqlite3");
        let store = opened(&path);
        let service = service_over(&store);
        let held = HeldWriteLock::take(&path);
        let releaser = std::thread::spawn(move || {
            std::thread::sleep(slow + Duration::from_millis(300));
            held.release();
        });
        runtime
            .block_on(service.create(titled("another row's slow write")))
            .expect("the other row's write");
        releaser.join().expect("the other row's lock was released");
    })
    .join()
    .expect("the other row's slow call ended");

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a current-thread runtime");
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("workgraph.sqlite3");
    let store = opened(&path);
    let service = service_over(&store);

    // A call that is not slow says nothing.
    runtime
        .block_on(service.create(titled("a write that did not wait")))
        .expect("the write");
    let said = |lines: &WarnLines| -> Vec<WarnLine> {
        lines
            .0
            .lock()
            .expect("the lines")
            .iter()
            .filter(|line| line.text("message") == Some("workgraph store call was slow"))
            .cloned()
            .collect()
    };
    assert!(said(&lines).is_empty(), "{:?}", said(&lines));

    // The lock is held for longer than the threshold, then released.
    let held = HeldWriteLock::take(&path);
    let releaser = std::thread::spawn(move || {
        std::thread::sleep(slow + Duration::from_millis(300));
        held.release();
    });
    let callers_thread = format!("{:?}", std::thread::current().id());
    runtime
        .block_on(service.create(titled("the write that waited")))
        .expect("the write is made once the lock is free");
    releaser.join().expect("the lock was released");

    let said = said(&lines);
    assert_eq!(said.len(), 1, "one line for the one slow call: {said:?}");
    let line = &said[0];
    // The line is written by the thread the call was handed to, to the
    // caller's subscriber.
    assert_ne!(
        line.text(WRITTEN_ON_THREAD),
        Some(callers_thread.as_str()),
        "{line:?}"
    );
    let slow_ms = u64::try_from(slow.as_millis()).expect("milliseconds");
    assert_eq!(line.text("call"), Some("write"), "{line:?}");
    assert_eq!(line.text("ended_in"), Some("body"), "{line:?}");
    assert!(
        line.number("body_ms").is_some_and(|body| body >= slow_ms),
        "the wait for the lock is the body's: {line:?}"
    );
    // Each part is written in whole milliseconds, so the parts may add up
    // to as much as two milliseconds less than the whole.
    let total = line.number("total_ms").expect("total");
    let of_the_parts = line.number("open_ms").expect("open")
        + line.number("schema_check_ms").expect("schema check")
        + line.number("body_ms").expect("body");
    assert!(
        of_the_parts <= total && total - of_the_parts <= 2,
        "the parts are the whole: {line:?}"
    );
    assert_eq!(
        line.number("slow_calls_not_reported_before"),
        Some(0),
        "{line:?}"
    );
    assert!(
        line.text("path")
            .is_some_and(|path| path.ends_with("workgraph.sqlite3")),
        "{line:?}"
    );
}

/// Why the store's work is handed to a blocking thread and is not blocked
/// in place: tokio refuses blocking in place, with a panic, in two places
/// where a store call is made, and its own word for the kind of runtime
/// does not tell the second of them apart. These rows are over tokio
/// alone. Where one of them fails, tokio changed, and the way the store
/// hands its work over is to be read again.
mod why_the_work_is_not_blocked_in_place {
    /// Refused on a current-thread runtime.
    #[test]
    #[should_panic(expected = "can call blocking only when running on the multi-threaded runtime")]
    fn blocking_in_place_is_refused_on_a_current_thread_runtime() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("a current-thread runtime");
        runtime.block_on(async { tokio::task::block_in_place(|| ()) });
    }

    /// Refused in a local task of a multi-thread runtime whose set is driven
    /// from outside the workers, while the runtime says of itself that it
    /// is multi-thread.
    #[test]
    fn blocking_in_place_is_refused_in_a_local_task_of_a_multi_thread_runtime() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .build()
            .expect("a runtime of two workers");
        let local = tokio::task::LocalSet::new();
        let seen = local.block_on(&runtime, async {
            let flavor = tokio::runtime::Handle::current().runtime_flavor();
            let blocked = tokio::task::spawn_local(async { tokio::task::block_in_place(|| ()) });
            (flavor, blocked.await.is_err_and(|error| error.is_panic()))
        });
        assert_eq!(
            seen,
            (tokio::runtime::RuntimeFlavor::MultiThread, true),
            "the runtime's kind does not say where blocking in place is refused"
        );
    }

    /// Blocking in place holds the other futures of its task; a blocking
    /// task does not.
    #[test]
    fn blocking_in_place_holds_its_task_and_a_blocking_task_does_not() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("a runtime of two workers");
        let wait = || std::thread::sleep(std::time::Duration::from_millis(300));
        // The second future of each pair yields once, so that it is
        // answered at its second poll at the earliest.
        let beside = || async {
            tokio::task::yield_now().await;
            std::time::Instant::now()
        };
        let (in_place_ended, beside_in_place) = runtime.block_on(async move {
            tokio::spawn(async move {
                tokio::join!(
                    async {
                        tokio::task::block_in_place(wait);
                        std::time::Instant::now()
                    },
                    beside()
                )
            })
            .await
            .expect("the task ended")
        });
        assert!(
            beside_in_place >= in_place_ended,
            "blocked in place, the wait held the future beside it"
        );
        let (handed_over_ended, beside_handed_over) = runtime.block_on(async move {
            tokio::spawn(async move {
                tokio::join!(
                    async {
                        tokio::task::spawn_blocking(wait)
                            .await
                            .expect("the blocking task ended");
                        std::time::Instant::now()
                    },
                    beside()
                )
            })
            .await
            .expect("the task ended")
        });
        assert!(
            beside_handed_over < handed_over_ended,
            "handed to a blocking thread, the wait left the future beside it to go on"
        );
    }
}

/// The store's own implementation of its trait, read as text.
///
/// Each of its methods hands the same method of the view to a blocking
/// thread, or calls it on the caller's thread. The compiler holds a
/// forwarder to its signature and to nothing else: a forwarder that calls
/// another method of the same shape, or passes two arguments of one type in
/// the other order, compiles. So the row reads the file: every method names
/// its own operation, passes its parameters in the order they are declared,
/// and is handed over unless it is one of the methods listed here.
mod the_forwarders_of_the_store {
    /// `store/sqlite_hand_over.rs`, as written.
    const SOURCE: &str = include_str!("store/sqlite_hand_over.rs");

    /// The methods that run on the caller's thread: the synchronous ones,
    /// the calls that carry a callback of the host's, the host's own start,
    /// opt-in and reconciliation, and the store's clock. Every other method
    /// is handed over.
    const ON_THE_CALLERS_THREAD: [&str; 16] = [
        "attention_ledger_host_start",
        "attention_ledger_host_stated",
        "attention_weighing_ledger",
        "attributed",
        "audience_keeping",
        "commit_order_step_while",
        "get_store_time_utc",
        "holds_order_steps",
        "insert_item_admitted_with_fence",
        "keeps_audiences",
        "keeps_item_targets",
        "kind",
        "opt_into_named_audiences",
        "reads_items_with_their_targets_at_once",
        "reconcile_attention_ledger_record_for_host",
        "wait_timer_slot",
    ];

    /// One method of the implementation: its name, the names of its
    /// parameters in the order declared, and its body.
    struct Method<'a> {
        name: &'a str,
        parameters: Vec<&'a str>,
        body: &'a str,
    }

    /// The index just past the bracket that closes the round bracket
    /// opened at `open`.
    fn closed(text: &str, open: usize) -> usize {
        let mut depth = 0usize;
        for (at, byte) in text.bytes().enumerate().skip(open) {
            match byte {
                b'(' => depth += 1,
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        return at + 1;
                    }
                }
                _ => {}
            }
        }
        panic!("a round bracket that is never closed: {}", &text[open..]);
    }

    /// The parts of a list between its commas, where a comma inside any
    /// bracket does not divide.
    fn parts(list: &str) -> Vec<&str> {
        let mut parts = Vec::new();
        let (mut depth, mut from, mut before) = (0usize, 0usize, b' ');
        for (at, byte) in list.bytes().enumerate() {
            match byte {
                b'(' | b'[' | b'{' | b'<' => depth += 1,
                // The `>` of an arrow closes nothing.
                b')' | b']' | b'}' => depth -= 1,
                b'>' if before != b'-' => depth -= 1,
                b',' if depth == 0 => {
                    parts.push(&list[from..at]);
                    from = at + 1;
                }
                _ => {}
            }
            before = byte;
        }
        parts.push(&list[from..]);
        parts
            .into_iter()
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .collect()
    }

    /// The name a part of an argument list begins with: `&name`,
    /// `name.as_ref()` and `name` all begin with `name`.
    fn begins_with(argument: &str) -> &str {
        let argument = argument
            .trim_start_matches('&')
            .trim_start()
            .trim_start_matches("mut ");
        let end = argument
            .find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_'))
            .unwrap_or(argument.len());
        &argument[..end]
    }

    /// The methods of `impl WorkGraphStore for SqliteWorkGraphStore`.
    fn methods() -> Vec<Method<'static>> {
        let block = &SOURCE[SOURCE
            .find("impl WorkGraphStore for SqliteWorkGraphStore {")
            .expect("the store's implementation of its trait")..];
        let block = &block[..block.find("\n}\n").expect("the end of the implementation")];
        let mut methods = Vec::new();
        // A method ends at a closing bracket of its own indentation.
        for text in block.split("\n    }") {
            let Some(start) = ["\n    async fn ", "\n    fn "]
                .iter()
                .filter_map(|opening| text.find(opening).map(|at| at + opening.len()))
                .min()
            else {
                continue;
            };
            let text = &text[start..];
            let open = text.find('(').expect("a parameter list");
            let name = &text[..open];
            let close = closed(text, open);
            let parameters = parts(&text[open + 1..close - 1])
                .into_iter()
                .filter(|parameter| {
                    !parameter
                        .trim_start_matches("&mut ")
                        .trim_start_matches('&')
                        .starts_with("self")
                })
                .map(|parameter| {
                    let name = parameter.split(':').next().expect("a parameter's name");
                    name.trim().trim_start_matches("mut ")
                })
                .collect();
            let body_starts = close + text[close..].find("{\n").expect("a body") + 2;
            methods.push(Method {
                name,
                parameters,
                body: &text[body_starts..],
            });
        }
        methods
    }

    /// The calls of the view's operations in `body`: for each, the name of
    /// the operation and what each argument begins with. `opening` is what
    /// stands in front of the operation's name, in parts that white space
    /// may separate.
    fn operations<'a>(body: &'a str, opening: &[&str]) -> Vec<(&'a str, Vec<&'a str>)> {
        let mut found = Vec::new();
        let mut rest = body;
        'calls: while let Some(at) = rest.find(opening[0]) {
            rest = &rest[at + opening[0].len()..];
            let mut call = rest;
            for part in &opening[1..] {
                match call.trim_start().strip_prefix(part) {
                    Some(after) => call = after,
                    None => continue 'calls,
                }
            }
            let Some(after_the_dot) = call.trim_start().strip_prefix('.') else {
                continue;
            };
            let open = after_the_dot.find('(').expect("an argument list");
            let close = closed(after_the_dot, open);
            found.push((
                &after_the_dot[..open],
                parts(&after_the_dot[open + 1..close - 1])
                    .into_iter()
                    .map(begins_with)
                    .collect(),
            ));
            rest = &after_the_dot[close..];
        }
        found
    }

    /// Every method of the store's implementation goes to its own
    /// operation of the view, with its own parameters in their order, and
    /// off the caller's thread unless it is listed.
    #[test]
    fn every_method_of_the_store_goes_to_its_own_operation_in_its_declared_form() {
        let methods = methods();
        assert_eq!(
            methods.len(),
            101,
            "the methods of the trait this store implements"
        );

        let mut on_the_callers_thread = Vec::new();
        for method in &methods {
            let handed_over = operations(method.body, &["answered(", "store"]);
            let on_this_thread = operations(method.body, &["OnThisThread(self)"]);
            for (operation, arguments) in handed_over.iter().chain(&on_this_thread) {
                assert_eq!(
                    operation, &method.name,
                    "`{}` goes to another operation",
                    method.name
                );
                assert_eq!(
                    arguments, &method.parameters,
                    "`{}` passes its parameters in another order, or others",
                    method.name
                );
            }
            // What a forwarder keeps of an argument it does not own is a
            // copy made from that argument and named as it: a copy made
            // from another argument would hand the operation that one under
            // this one's name.
            for (name, made_from) in owned_copies(method.body) {
                assert_eq!(
                    name, made_from,
                    "`{}` makes its copy of `{name}` from another argument",
                    method.name
                );
            }
            // A method that is handed over hands over once, inside the
            // hand-over; the fenced branch of the keyed create with targets
            // is the one call that stays on the caller's thread beside it.
            let hands_over = method.body.matches("hand_over(self, move |store|").count();
            assert_eq!(
                hands_over,
                handed_over.len(),
                "`{}` drives an operation outside a hand-over",
                method.name
            );
            match (hands_over, on_this_thread.len()) {
                (1, 0) => {}
                (1, 1) if method.name == "insert_item_admitted_with_targets" => {
                    // The whole condition, and the branch it guards: a
                    // create that carries a fence returns the inline call.
                    let fenced = method
                        .body
                        .find("        if fence.is_some() {\n")
                        .expect("the fenced branch, on a fence alone");
                    let first_statement = method.body[fenced..]
                        .lines()
                        .skip(1)
                        .map(str::trim)
                        .find(|line| !line.starts_with("//"))
                        .expect("the branch's body");
                    assert!(
                        first_statement.starts_with("return OnThisThread(self)"),
                        "a keyed create that carries a fence returns the call made on the \
                         caller's thread"
                    );
                    let handed = method.body.find("hand_over(").expect("the hand-over");
                    assert!(
                        fenced < handed,
                        "a keyed create that carries a fence stays on the caller's thread"
                    );
                }
                (0, _) => on_the_callers_thread.push(method.name),
                other => panic!("`{}` is in neither form: {other:?}", method.name),
            }
        }
        on_the_callers_thread.sort_unstable();
        assert_eq!(
            on_the_callers_thread, ON_THE_CALLERS_THREAD,
            "the methods that are not handed over"
        );
    }

    /// The owned copies a forwarder's body makes: for each `let`, the name
    /// it binds and what the value it is made from begins with.
    fn owned_copies(body: &str) -> Vec<(&str, &str)> {
        let mut copies = Vec::new();
        for statement in body.split(';') {
            let Some(binding) = statement.trim_start().strip_prefix("let ") else {
                continue;
            };
            let (name, made_from) = binding
                .split_once('=')
                .expect("a `let` of a forwarder binds a value");
            let name = name.trim().trim_start_matches("mut ");
            assert!(
                !name.is_empty()
                    && name
                        .chars()
                        .all(|ch| ch.is_ascii_alphanumeric() || ch == '_'),
                "a `let` of a forwarder binds one plain name: `{name}`"
            );
            copies.push((name, begins_with(made_from.trim_start())));
        }
        copies
    }
}
