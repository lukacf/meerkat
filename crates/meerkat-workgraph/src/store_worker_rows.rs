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
const PROMPTLY: Duration = Duration::from_secs(10);
/// How long a row gives a store call to reach its wait.
const SETTLE: Duration = Duration::from_millis(750);
/// The bound on a row's own steps, under the store's wait for the lock.
const HANG_GUARD: Duration = Duration::from_secs(45);

/// The file's write lock, taken by a connection of the row's own and held
/// until it is released: what a writer in another process, or one long
/// transaction, is to every other store call.
struct HeldWriteLock(rusqlite::Connection);

impl HeldWriteLock {
    fn take(path: &Path) -> Self {
        let connection = rusqlite::Connection::open(path).expect("the row's own connection");
        connection
            .execute_batch("BEGIN IMMEDIATE")
            .expect("the row takes the write lock");
        Self(connection)
    }

    fn release(self) {
        self.0
            .execute_batch("ROLLBACK")
            .expect("the row releases the write lock");
    }
}

fn opened(path: &Path) -> Arc<SqliteWorkGraphStore> {
    Arc::new(SqliteWorkGraphStore::open(path).expect("the store opens"))
}

fn service_over(store: &Arc<SqliteWorkGraphStore>) -> WorkGraphService {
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

/// A caller that is dropped while its store call runs does not stop the
/// call: the transaction runs to its end on its blocking thread, and the
/// caller's store work owner counts it until then.
#[test]
fn a_store_call_whose_caller_is_dropped_runs_to_its_end_and_is_counted_until_then() {
    use meerkat_core::store_work::{StoreWorkOwner, with_store_work_owner};

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("a runtime of two workers");
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("workgraph.sqlite3");
    let store = opened(&path);
    let held = HeldWriteLock::take(&path);

    let owner = StoreWorkOwner::new();
    let service = service_over(&store);
    let caller = runtime.spawn(with_store_work_owner(owner.clone(), async move {
        service
            .create(titled("written for a caller that left"))
            .await
    }));
    let began = std::time::Instant::now();
    while owner.in_flight() == 0 {
        assert!(
            began.elapsed() < HANG_GUARD,
            "the write was handed to a blocking thread"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    // What the create reads before it writes is done by now; the write
    // waits for the lock.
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
        1,
        "the write of the caller that left is still counted"
    );

    held.release();
    runtime
        .block_on(async { tokio::time::timeout(HANG_GUARD, owner.settled()).await })
        .expect("the write ends once the lock is free");
    let titles: Vec<String> = runtime
        .block_on(service_over(&store).list(crate::WorkItemFilter::default()))
        .expect("the list")
        .into_iter()
        .map(|item| item.title)
        .collect();
    assert_eq!(
        titles,
        ["written for a caller that left"],
        "the write was made"
    );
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
        self.0.lock().expect("the lines").push(line);
    }

    fn enter(&self, _span: &tracing::span::Id) {}

    fn exit(&self, _span: &tracing::span::Id) {}
}

/// A store call that took longer than the threshold says so in the host's
/// log once it has ended, with the time of each of its parts: the wait for
/// the write lock is in the body, and is no longer silent.
#[test]
fn a_store_call_that_was_slow_says_so_with_the_time_of_each_part() {
    let slow = crate::store::slow_call::SLOW_STORE_CALL;
    let lines = WarnLines::default();
    let _capturing = tracing::subscriber::set_default(lines.clone());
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
    runtime
        .block_on(service.create(titled("the write that waited")))
        .expect("the write is made once the lock is free");
    releaser.join().expect("the lock was released");

    let said = said(&lines);
    assert_eq!(said.len(), 1, "one line for the one slow call: {said:?}");
    let line = &said[0];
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
