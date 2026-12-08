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
