//! A thread's wait for an answer that another thread gives.
//!
//! The operations registry ([`crate::ops_lifecycle`]) is called from async
//! code and answers synchronously. An operation's end, which is shown to no
//! reader before it is durable, and a write of a completion cursor hand a
//! snapshot to the registry's persistence worker and wait, on the caller's
//! thread, for the store's answer; a second writer waits for the first
//! one's turn to end. Such a wait lasts as long as a store write.
//!
//! When the waiting thread is a worker of a multi-thread tokio runtime, a
//! plain blocking wait keeps two things from that runtime for as long as it
//! lasts:
//!
//! - the worker. A runtime with few workers is out of workers once each of
//!   them waits (the runtime-loop serving runtime and the machine cleanup
//!   runtime have two);
//! - the task in the worker's LIFO slot. A task that is woken or spawned by
//!   a task a worker runs goes to that worker's LIFO slot, and the other
//!   workers take tasks from a worker's run queue but never from that slot.
//!
//! The answer waited for may need either. A store hands a lock to the call
//! that queued for it at the moment the lock's holder lets go, and wakes
//! that call's task where the holder ran. When the holder's task goes on to
//! wait here, the lock's new holder sits behind the waiting worker and
//! cannot run to let the lock go; the persistence worker cannot take the
//! lock, and the wait does not end.
//!
//! [`wait_for_another_thread`] makes the wait without either hold where it
//! can, and without the second one everywhere on a multi-thread runtime.
//! Where it cannot hand the worker back, on a multi-thread runtime whose
//! threads carry no mark, a wait for a store write says so in the log, once
//! ([`wait_for_a_store_write`]).

#[cfg(not(target_arch = "wasm32"))]
thread_local! {
    /// Whether this thread was started by a multi-thread runtime whose
    /// builder calls [`mark_own_runtime_thread`].
    static OWN_RUNTIME_THREAD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The `on_thread_start` of a multi-thread tokio runtime whose waits hand
/// their worker back: every thread the runtime starts, its workers and its
/// blocking threads alike, is marked as that runtime's own. The mark tells
/// a thread the runtime started from a thread that drives the runtime from
/// outside; it does not tell a worker from a blocking thread.
///
/// [`wait_for_another_thread`] hands the worker back
/// (`tokio::task::block_in_place`) on a marked thread only. tokio refuses
/// that call with a panic on a thread that is no worker and polls a
/// `LocalSet` inside a `block_on`; the thread that drives a runtime from
/// outside is the usual such thread, and it carries no mark.
///
/// One marked position is left in which the call is refused: a blocking
/// thread of a marked runtime that drives a `LocalSet` with `block_on` and
/// reaches a wait inside it. The refusal comes after an operation's end has
/// handed its snapshot to the persistence worker, so the store can then
/// hold an end that the registry does not, one that no reader was told. The
/// process goes on meanwhile with the operation still running in the
/// registry, and the registry's next snapshot writes it as running over the
/// end the store holds. Nothing in this workspace waits from that position.
///
/// The hand-back is entered where the wait begins and not before the
/// snapshot is handed over, on purpose: entering it earlier would hand a
/// worker back for every end, also for one that never waits, or would move
/// the hand-over out of the registry's state lock.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn mark_own_runtime_thread() {
    // A thread that is ending has no thread-local left to mark.
    let _ = OWN_RUNTIME_THREAD.try_with(|own| own.set(true));
}

/// Whether this thread was started by a runtime whose builder marks its
/// threads ([`mark_own_runtime_thread`]).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn on_own_runtime_thread() -> bool {
    OWN_RUNTIME_THREAD
        .try_with(std::cell::Cell::get)
        .unwrap_or(false)
}

/// The waits that have handed a worker back and have not been answered yet.
///
/// Each of them keeps one thread until its answer comes, and the worker it
/// handed back goes on with another thread of its runtime. A tokio runtime
/// starts at most its worker count plus its blocking-thread limit of
/// threads (`Builder::max_blocking_threads`, 512 unless the builder sets
/// it). Once that many waits of one runtime are parked, a worker that is
/// handed back finds no thread: the runtime runs nothing, and a store whose
/// answer needs a task of that runtime does not give it.
#[cfg(not(target_arch = "wasm32"))]
struct HandedBackWaits {
    parked: std::sync::atomic::AtomicUsize,
    /// A warning was given and the count has not come back down since.
    warned: std::sync::atomic::AtomicBool,
}

#[cfg(not(target_arch = "wasm32"))]
impl HandedBackWaits {
    const fn new() -> Self {
        Self {
            parked: std::sync::atomic::AtomicUsize::new(0),
            warned: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// Count one more parked wait, until the guard answered here is
    /// dropped. Also answers the count when it has reached `warn_at` and no
    /// warning was given since it was last at half of `warn_at` or below:
    /// the caller then warns, once for each such rise.
    fn park(&self, warn_at: usize) -> (ParkedWait<'_>, Option<usize>) {
        use std::sync::atomic::Ordering;
        let parked = self.parked.fetch_add(1, Ordering::SeqCst) + 1;
        let warns = parked >= warn_at && !self.warned.swap(true, Ordering::SeqCst);
        (
            ParkedWait {
                waits: self,
                rearm_at: warn_at / 2,
            },
            warns.then_some(parked),
        )
    }
}

/// One parked wait in the count of [`HandedBackWaits`]; dropping it takes
/// the wait out again, also when the wait unwinds.
#[cfg(not(target_arch = "wasm32"))]
struct ParkedWait<'a> {
    waits: &'a HandedBackWaits,
    rearm_at: usize,
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for ParkedWait<'_> {
    fn drop(&mut self) {
        use std::sync::atomic::Ordering;
        let parked = self
            .waits
            .parked
            .fetch_sub(1, Ordering::SeqCst)
            .saturating_sub(1);
        if parked <= self.rearm_at {
            self.waits.warned.store(false, Ordering::SeqCst);
        }
    }
}

/// The parked handed-back waits of this process. A runtime has no stable
/// identity to count by, so the count is not one runtime's: it reaches the
/// warning early when the waits are spread over several runtimes.
#[cfg(not(target_arch = "wasm32"))]
static HANDED_BACK_WAITS: HandedBackWaits = HandedBackWaits::new();

/// The count of parked handed-back waits at which a warning is logged: half
/// of tokio's default blocking-thread limit, so the approach to a runtime's
/// thread limit is not silent.
#[cfg(not(target_arch = "wasm32"))]
const HANDED_BACK_WAITS_WARN_AT: usize = 256;

/// The notice that a wait for a store write was made on a multi-thread
/// runtime whose threads carry no mark, where the wait keeps the worker it
/// is made on. It is given once, by the first such wait.
#[cfg(not(target_arch = "wasm32"))]
struct UnmarkedRuntimeNotice {
    given: std::sync::atomic::AtomicBool,
}

#[cfg(not(target_arch = "wasm32"))]
impl UnmarkedRuntimeNotice {
    const fn new() -> Self {
        Self {
            given: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// Whether the caller is the one that gives the notice: the first to
    /// ask.
    fn first(&self) -> bool {
        !self.given.swap(true, std::sync::atomic::Ordering::SeqCst)
    }
}

/// The notice of this process: one line in its log, however many runtimes
/// and waits follow. A host needs it once to learn that its runtime's
/// builder lacks the thread mark.
#[cfg(not(target_arch = "wasm32"))]
static UNMARKED_RUNTIME_NOTICE: UnmarkedRuntimeNotice = UnmarkedRuntimeNotice::new();

/// The path of an item of [`crate::host_stack`] as a host writes it, taken
/// from the item: the notice names what a host calls, and a line built
/// from the item cannot name one that was renamed or moved, since it stops
/// compiling then.
#[cfg(not(target_arch = "wasm32"))]
macro_rules! host_stack_path {
    ($item:ident) => {{
        #[allow(unused_imports)]
        use crate::host_stack::$item as _;
        concat!("meerkat_runtime::host_stack::", stringify!($item))
    }};
}

/// The section of the deploying guide (`docs/guides/deploying.mdx`) the
/// notice sends a host to, by its heading. No row reads the guide: a
/// change of that heading is made here by hand.
#[cfg(not(target_arch = "wasm32"))]
const WORKER_THREADS_SECTION: &str = "Worker Threads";

/// Run `wait`, a blocking wait for an answer that another thread gives and
/// that can last as long as a store write, and answer what it answers.
///
/// - On a thread of a multi-thread runtime this crate builds (the
///   runtime-loop serving runtime, the machine cleanup runtime, a host
///   runtime built by [`crate::host_stack`]), or of a runtime a host builds
///   itself with [`crate::host_stack::mark_runtime_thread`] as its
///   thread-start hook, the worker is handed back to the runtime for the
///   wait (`tokio::task::block_in_place`): its run queue and the task in its
///   LIFO slot go on with another thread, and the runtime keeps its number
///   of workers. The wait keeps its own thread meanwhile, one thread for
///   each wait, up to the runtime's thread limit ([`HandedBackWaits`]); a
///   warning is logged when [`HANDED_BACK_WAITS_WARN_AT`] of them are
///   parked at once. tokio takes the thread that goes on with the worker
///   from the runtime's blocking pool, and when the system refuses to start
///   that thread with a temporary error (a limit on threads, or no memory
///   for a stack) while that pool has no thread beside the runtime's
///   workers, `block_in_place` panics in the task that waits, before the
///   wait is made (tokio 1.54.0 and later; with a pool thread alive, or at
///   the pool's own limit, tokio queues the request and the wait is made).
/// - On a thread of any other multi-thread runtime the wait is made in
///   place, after the task in the worker's LIFO slot was moved to the
///   worker's run queue, where the other workers take it: a task spawned
///   from a worker takes the slot and moves the task that was there. The
///   worker itself stays with the wait.
/// - Anywhere else (a thread of no runtime, a current-thread runtime) the
///   wait is made in place. On a current-thread runtime nothing else runs
///   on the thread meanwhile, so the wait ends only when the store can
///   answer without a task of that thread. The store's contract for the
///   snapshot write ([`crate::store::RuntimeStore::persist_ops_lifecycle`])
///   asks for exactly that. The host store adapter does not meet it: its
///   snapshot write queues for the runtime's scope, a lock that a store
///   call holds across awaits, and when that call, or the one the scope is
///   handed to next, is a task of the waiting thread, the wait does not
///   end.
pub(crate) fn wait_for_another_thread<R>(wait: impl FnOnce() -> R) -> R {
    #[cfg(not(target_arch = "wasm32"))]
    {
        wait_counted_in(&HANDED_BACK_WAITS, HANDED_BACK_WAITS_WARN_AT, None, wait)
    }
    #[cfg(target_arch = "wasm32")]
    {
        wait()
    }
}

/// [`wait_for_another_thread`] for a wait that lasts as long as a store
/// write: a registry's wait for its own durable write, and a writer's wait
/// for its turn in a registry that writes to a store.
///
/// On a multi-thread runtime whose threads carry no mark such a wait keeps
/// the worker it is made on. The first one a process makes from a task of
/// such a runtime is told in its log, once, with what the host can do: a
/// host that builds its own runtime learns there that its builder lacks
/// [`crate::host_stack::mark_runtime_thread`]. A task runs on a worker or,
/// as a blocking task, on a blocking thread, and tokio tells neither apart
/// from outside; the notice says what holds for a worker. The thread that
/// drives a runtime from outside (`block_on`) runs no task and is not told.
pub(crate) fn wait_for_a_store_write<R>(wait: impl FnOnce() -> R) -> R {
    #[cfg(not(target_arch = "wasm32"))]
    {
        wait_counted_in(
            &HANDED_BACK_WAITS,
            HANDED_BACK_WAITS_WARN_AT,
            Some(&UNMARKED_RUNTIME_NOTICE),
            wait,
        )
    }
    #[cfg(target_arch = "wasm32")]
    {
        wait()
    }
}

/// [`wait_for_another_thread`], with the count a handed-back wait is kept
/// in while it waits, the count at which a warning is logged and, for a
/// wait for a store write, the notice it gives on an unmarked runtime.
#[cfg(not(target_arch = "wasm32"))]
fn wait_counted_in<R>(
    waits: &HandedBackWaits,
    warn_at: usize,
    unmarked: Option<&UnmarkedRuntimeNotice>,
    wait: impl FnOnce() -> R,
) -> R {
    if let Ok(runtime) = tokio::runtime::Handle::try_current()
        && runtime.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread
    {
        if on_own_runtime_thread() {
            let (_parked, warns) = waits.park(warn_at);
            if let Some(parked) = warns {
                tracing::warn!(
                    parked,
                    "many waits for a durable write of an operations registry have handed their worker back at once; each keeps a thread until the store answers, and a runtime has no thread left for a handed-back worker once its worker count plus its blocking-thread limit are in use"
                );
            }
            return tokio::task::block_in_place(wait);
        }
        if let Some(notice) = unmarked
            && tokio::task::try_id().is_some()
            && notice.first()
        {
            tracing::warn!(
                workers = runtime.metrics().num_workers(),
                "a wait for a durable write of an operations registry was made on a thread of a multi-thread tokio runtime whose threads do not carry Meerkat's thread mark. On a worker each such wait keeps its worker, and so does every change to the same session's operations that queues behind it. When as many of them wait at once as the runtime has workers, the runtime runs nothing else, and it starts again only if the store can answer without it: a store whose answer needs a task of that runtime does not answer then, and the runtime stays stopped. To have such a wait hand its worker back instead, start the host through {}, or pass {} to the on_thread_start of the builder of this runtime (see {} in the deploying guide). This is logged once in a process.",
                host_stack_path!(run_host),
                host_stack_path!(mark_runtime_thread),
                WORKER_THREADS_SECTION,
            );
        }
        drop(runtime.spawn(std::future::ready(())));
    }
    wait()
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;
    use std::time::Duration;

    const BOUND: Duration = Duration::from_secs(5);

    /// On a runtime whose threads are marked, a wait hands the worker back:
    /// a runtime with one worker runs another task while that worker's task
    /// waits for it.
    #[test]
    fn a_wait_on_an_own_runtime_thread_hands_the_worker_back() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .on_thread_start(mark_own_runtime_thread)
            .enable_all()
            .build()
            .expect("runtime");
        let (answered_tx, answered_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        runtime.spawn(async move {
            let own = on_own_runtime_thread();
            // Runs only on the runtime's one worker, which this task has.
            tokio::spawn(async move {
                let _ = answered_tx.send(());
            });
            let answered = wait_for_another_thread(|| answered_rx.recv_timeout(BOUND));
            let _ = done_tx.send((own, answered.is_ok()));
        });
        let answered = done_rx.recv_timeout(BOUND + BOUND);
        runtime.shutdown_background();
        assert_eq!(
            answered,
            Ok((true, true)),
            "the worker is the runtime's own, and the task spawned behind it runs during its wait"
        );
    }

    /// On a multi-thread runtime whose threads are not marked, the wait
    /// keeps its worker and lets the task in the worker's LIFO slot go: the
    /// runtime's other worker runs it.
    #[test]
    fn a_wait_on_another_multi_thread_runtime_lets_the_lifo_task_go() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("runtime");
        let (answered_tx, answered_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        runtime.spawn(async move {
            let own = on_own_runtime_thread();
            // From a poll of its own, so the spawn below goes to the LIFO
            // slot of the worker that polls this task.
            tokio::task::yield_now().await;
            tokio::spawn(async move {
                let _ = answered_tx.send(());
            });
            let answered = wait_for_another_thread(|| answered_rx.recv_timeout(BOUND));
            let _ = done_tx.send((own, answered.is_ok()));
        });
        let answered = done_rx.recv_timeout(BOUND + BOUND);
        runtime.shutdown_background();
        assert_eq!(
            answered,
            Ok((false, true)),
            "the worker is not marked, and the task in its LIFO slot runs on the other worker during its wait"
        );
    }

    /// Off a multi-thread runtime the wait is made in place: on a thread of
    /// no runtime, and on a current-thread runtime, where a worker cannot be
    /// handed back, also when the thread is marked.
    #[test]
    fn a_wait_off_a_multi_thread_runtime_is_made_in_place() {
        assert_eq!(wait_for_another_thread(|| 7), 7);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("runtime");
        mark_own_runtime_thread();
        assert_eq!(runtime.block_on(async { wait_for_another_thread(|| 7) }), 7);
    }

    /// The machine cleanup runtime marks its threads: a task of it that
    /// waits hands its worker back. (The runtime-loop serving runtime has
    /// the same row beside its other rows.)
    #[test]
    fn the_machine_cleanup_runtime_marks_its_threads() {
        let cleanup =
            crate::meerkat_machine::RuntimeCleanupTaskSpawner::acquire().expect("cleanup runtime");
        let (tx, on_cleanup) = std::sync::mpsc::channel();
        cleanup.spawn_detached(async move {
            let _ = tx.send(on_own_runtime_thread());
        });
        assert_eq!(on_cleanup.recv_timeout(BOUND), Ok(true));
    }

    /// A host runtime built on the host stack budget marks the threads it
    /// starts, workers and blocking threads alike. The thread that drives
    /// the runtime from outside is not one of them.
    #[test]
    fn a_host_stack_runtime_marks_the_threads_it_starts() {
        let runtime = crate::host_stack::HostStackBudget::default_budget()
            .build_runtime("worker-wait-row")
            .expect("host runtime");
        let (on_worker, on_blocking, on_driver) = runtime.block_on(async {
            (
                tokio::spawn(async { on_own_runtime_thread() })
                    .await
                    .expect("worker task"),
                tokio::task::spawn_blocking(on_own_runtime_thread)
                    .await
                    .expect("blocking task"),
                on_own_runtime_thread(),
            )
        });
        assert_eq!((on_worker, on_blocking, on_driver), (true, true, false));
    }

    /// A multi-thread runtime that marks the threads it starts.
    fn marked_runtime(workers: usize) -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(workers)
            .on_thread_start(mark_own_runtime_thread)
            .enable_all()
            .build()
            .expect("runtime")
    }

    /// A marked worker that has handed itself back already
    /// (`block_in_place`) and drives a future from there
    /// (`Handle::block_on`), as a host's driver task does around a
    /// synchronous start-up: a wait directly under the hand-back and a wait
    /// under the `block_on` are both made, without a panic. The runtime has
    /// one worker, and each answer comes from a task of it.
    #[test]
    fn a_wait_under_a_marked_workers_own_hand_back_is_made() {
        let runtime = marked_runtime(1);
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        runtime.spawn(async move {
            let handle = tokio::runtime::Handle::current();
            let answers = tokio::task::block_in_place(|| {
                let (direct_tx, direct_rx) = std::sync::mpsc::channel();
                handle.spawn(async move {
                    let _ = direct_tx.send(());
                });
                let direct = wait_for_another_thread(|| direct_rx.recv_timeout(BOUND)).is_ok();
                let driven = handle.block_on(async {
                    let (driven_tx, driven_rx) = std::sync::mpsc::channel();
                    tokio::spawn(async move {
                        let _ = driven_tx.send(());
                    });
                    wait_for_another_thread(|| driven_rx.recv_timeout(BOUND)).is_ok()
                });
                (on_own_runtime_thread(), direct, driven)
            });
            let _ = done_tx.send(answers);
        });
        let answers = done_rx.recv_timeout(BOUND + BOUND + BOUND);
        runtime.shutdown_background();
        assert_eq!(
            answers,
            Ok((true, true, true)),
            "the thread is marked, and both waits under its own hand-back are answered by tasks of the runtime"
        );
    }

    /// A marked blocking thread is no worker: a wait on it is made in place,
    /// plainly and under a `Handle::block_on`.
    #[test]
    fn a_wait_on_a_marked_blocking_thread_is_made_in_place() {
        let runtime = marked_runtime(1);
        let handle = runtime.handle().clone();
        let answers = runtime.block_on(async move {
            tokio::task::spawn_blocking(move || {
                let plain = wait_for_another_thread(|| 7);
                let driven = handle.block_on(async { wait_for_another_thread(|| 7) });
                (on_own_runtime_thread(), plain, driven)
            })
            .await
        });
        assert!(
            matches!(answers, Ok((true, 7, 7))),
            "the blocking thread is marked and makes both waits: {answers:?}"
        );
    }

    /// The thread that drives a marked runtime from outside may poll a
    /// `LocalSet`. tokio refuses `block_in_place` there with a panic, which
    /// is why a wait hands the worker back on marked threads only: this
    /// thread carries no mark, its wait is made in place, and a task of the
    /// runtime answers it.
    #[test]
    fn a_local_set_on_the_thread_that_drives_a_marked_runtime_can_wait() {
        let runtime = marked_runtime(1);
        let local = tokio::task::LocalSet::new();
        let observed = runtime.block_on(local.run_until(async {
            let refused = std::panic::catch_unwind(|| tokio::task::block_in_place(|| ())).is_err();
            let (answered_tx, answered_rx) = std::sync::mpsc::channel();
            tokio::spawn(async move {
                let _ = answered_tx.send(());
            });
            let answered = wait_for_another_thread(|| answered_rx.recv_timeout(BOUND)).is_ok();
            (refused, on_own_runtime_thread(), answered)
        }));
        assert_eq!(
            observed,
            (true, false, true),
            "tokio refuses the hand-back here, the thread is not marked, and its wait is answered"
        );
    }

    /// The position the mark does not support, as
    /// [`crate::host_stack::mark_runtime_thread`] says: a blocking thread of
    /// a marked runtime that drives a `LocalSet` with `block_on` and waits
    /// inside it. The thread is marked and is no worker, so tokio refuses
    /// the hand-back with a panic.
    #[test]
    fn a_local_set_driven_on_a_marked_blocking_thread_cannot_wait() {
        let runtime = marked_runtime(1);
        let handle = runtime.handle().clone();
        let waited = runtime.block_on(async move {
            tokio::task::spawn_blocking(move || {
                let local = tokio::task::LocalSet::new();
                handle.block_on(local.run_until(async { wait_for_another_thread(|| 7) }))
            })
            .await
        });
        assert!(
            waited.as_ref().is_err_and(|refused| refused.is_panic()),
            "a wait inside a LocalSet that a marked blocking thread drives is refused: {waited:?}"
        );
    }

    /// The count of parked handed-back waits answers a warning once for
    /// each rise to the threshold: not again while the count stays up, and
    /// again after it has come down to half the threshold. Every wait is
    /// taken out of the count when it ends.
    #[test]
    fn parked_waits_warn_once_for_each_rise_to_the_threshold() {
        use std::sync::atomic::Ordering;
        const WARN_AT: usize = 4;
        let waits = HandedBackWaits::new();

        let mut parked = Vec::new();
        for expected in [None, None, None, Some(4), None, None] {
            let (wait, warns) = waits.park(WARN_AT);
            assert_eq!(warns, expected, "with {} parked before", parked.len());
            parked.push(wait);
        }

        // Down to three: above half the threshold, so the warning given
        // still stands for a rise back to it.
        parked.truncate(3);
        let (wait, warns) = waits.park(WARN_AT);
        assert_eq!(warns, None, "the count never came down to half");
        parked.push(wait);

        // Down to two, half the threshold: the next rise warns again.
        parked.truncate(2);
        for expected in [None, Some(4)] {
            let (wait, warns) = waits.park(WARN_AT);
            assert_eq!(warns, expected, "with {} parked before", parked.len());
            parked.push(wait);
        }

        drop(parked);
        assert_eq!(waits.parked.load(Ordering::SeqCst), 0);
    }

    /// A wait that hands its worker back is in the count while it waits and
    /// out of it afterwards, also when it unwinds. A wait made in place is
    /// never in it.
    #[test]
    fn a_handed_back_wait_is_counted_while_it_waits() {
        use std::sync::atomic::Ordering;
        static WAITS: HandedBackWaits = HandedBackWaits::new();
        let parked = || WAITS.parked.load(Ordering::SeqCst);
        let counted = |wait: fn() -> usize| wait_counted_in(&WAITS, usize::MAX, None, wait);

        assert_eq!(
            counted(parked),
            0,
            "a wait made in place, on a thread of no runtime"
        );

        let runtime = marked_runtime(1);
        let (during, unwound) = runtime.block_on(async {
            tokio::spawn(async move {
                let during = counted(parked);
                let unwound = std::panic::catch_unwind(|| {
                    counted(|| std::panic::resume_unwind(Box::new(())))
                })
                .is_err();
                (during, unwound)
            })
            .await
            .expect("the waiting task")
        });
        assert_eq!(during, 1, "a handed-back wait counts itself while it waits");
        assert!(unwound, "the unwinding wait unwound");
        assert_eq!(parked(), 0, "both waits were taken out of the count");
    }

    /// What a row's thread logs, as text.
    #[derive(Clone, Default)]
    struct LoggedLines(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

    impl LoggedLines {
        /// Take the warnings this thread logs from now on, until the guard
        /// answered here is dropped.
        fn take_the_warnings_of_this_thread(
            &self,
        ) -> (tracing::subscriber::DefaultGuard, tracing::Dispatch) {
            let subscriber = |lines: Self| {
                tracing_subscriber::fmt()
                    .with_max_level(tracing::Level::WARN)
                    .with_ansi(false)
                    .with_writer(move || lines.clone())
                    .finish()
            };
            // Keep both dispatches registered until capture ends, even if an
            // unsubscribed thread reaches a callsite first. The factory gives
            // both subscribers the same concrete type and separate buffers.
            let anchor = tracing::Dispatch::new(subscriber(Self::default()));
            let guard = tracing::subscriber::set_default(subscriber(self.clone()));
            (guard, anchor)
        }

        fn text(&self) -> String {
            let logged = self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone();
            String::from_utf8(logged).expect("the log is text")
        }
    }

    impl std::io::Write for LoggedLines {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn warning_capture_survives_registration_on_an_unsubscribed_thread() {
        fn emit(origin: &str) {
            tracing::warn!(origin, "worker wait capture control");
        }

        let lines = LoggedLines::default();
        let _capture = lines.take_the_warnings_of_this_thread();
        std::thread::spawn(|| {
            tracing::dispatcher::with_default(&tracing::Dispatch::none(), || {
                emit("outside capture");
                tracing::callsite::rebuild_interest_cache();
            });
        })
        .join()
        .expect("the unsubscribed emitter ends");
        emit("inside capture");
        let logged = lines.text();
        assert_eq!(
            logged.matches("worker wait capture control").count(),
            1,
            "{logged}"
        );
        assert!(logged.contains("inside capture"), "{logged}");
        assert!(!logged.contains("outside capture"), "{logged}");
    }

    /// The rise of the parked waits to the threshold is logged, once. Here
    /// the threshold is two, and three waits are parked one inside the
    /// other on a marked worker.
    #[test]
    fn the_rise_of_parked_waits_to_the_threshold_is_logged_once() {
        static WAITS: HandedBackWaits = HandedBackWaits::new();
        let runtime = marked_runtime(1);
        let logged = runtime.block_on(async {
            tokio::spawn(async {
                let lines = LoggedLines::default();
                let _logs_of_this_thread = lines.take_the_warnings_of_this_thread();
                wait_counted_in(&WAITS, 2, None, || {
                    wait_counted_in(&WAITS, 2, None, || {
                        wait_counted_in(&WAITS, 2, None, || ());
                    });
                });
                lines.text()
            })
            .await
            .expect("the waiting task")
        });
        assert_eq!(
            logged
                .matches("have handed their worker back at once")
                .count(),
            1,
            "one warning for the rise to the threshold: {logged}"
        );
        assert!(logged.contains("parked=2"), "{logged}");
    }

    /// A multi-thread runtime that does not mark its threads, as a host
    /// builds one without the thread-start hook.
    fn unmarked_runtime(workers: usize) -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(workers)
            .enable_all()
            .build()
            .expect("runtime")
    }

    /// The first wait for a store write that a task of an unmarked
    /// multi-thread runtime makes is told in the log, and no later one is:
    /// the line names the runtime's worker count, the function a host
    /// passes to its builder and the guide's section. A wait that is not
    /// for a store write is never told.
    #[test]
    fn a_store_write_waited_for_on_an_unmarked_runtime_is_told_once() {
        static WAITS: HandedBackWaits = HandedBackWaits::new();
        static NOTICE: UnmarkedRuntimeNotice = UnmarkedRuntimeNotice::new();
        let runtime = unmarked_runtime(2);
        let (before, logged) = runtime.block_on(async {
            tokio::spawn(async {
                let lines = LoggedLines::default();
                let _logs_of_this_thread = lines.take_the_warnings_of_this_thread();
                wait_counted_in(&WAITS, usize::MAX, None, || ());
                let before = lines.text();
                for _ in 0..3 {
                    wait_counted_in(&WAITS, usize::MAX, Some(&NOTICE), || ());
                }
                (before, lines.text())
            })
            .await
            .expect("the waiting task")
        });
        assert_eq!(before, "", "a wait that is not for a store write");
        assert_eq!(
            logged.matches("do not carry Meerkat's thread mark").count(),
            1,
            "one line for three waits for a store write: {logged}"
        );
        // The two functions are named through the items themselves, so a
        // renamed one is a row that does not compile, not a line that sends
        // a host to a name that is gone.
        for named in [
            "workers=2",
            host_stack_path!(mark_runtime_thread),
            host_stack_path!(run_host),
            "Worker Threads in the deploying guide",
        ] {
            assert!(logged.contains(named), "the line names {named}: {logged}");
        }
        assert_eq!(
            host_stack_path!(mark_runtime_thread),
            "meerkat_runtime::host_stack::mark_runtime_thread",
            "the path is the one a host writes"
        );
    }

    /// The notice is for a task of a multi-thread runtime without the mark
    /// and for nothing else. A wait for a store write gives none on a
    /// thread of no runtime, on the thread that drives an unmarked runtime
    /// from outside (it keeps no worker), in a task of a current-thread
    /// runtime, and on a worker that carries the mark (it is handed back).
    #[test]
    fn a_store_write_waited_for_elsewhere_is_not_told() {
        use std::sync::atomic::Ordering;
        static WAITS: HandedBackWaits = HandedBackWaits::new();
        static NOTICE: UnmarkedRuntimeNotice = UnmarkedRuntimeNotice::new();
        let waited = || wait_counted_in(&WAITS, usize::MAX, Some(&NOTICE), || ());
        let as_a_task_of = |runtime: tokio::runtime::Runtime| {
            runtime
                .block_on(async move { tokio::spawn(async move { waited() }).await })
                .expect("the waiting task");
        };

        waited();
        unmarked_runtime(2).block_on(async { waited() });
        as_a_task_of(
            tokio::runtime::Builder::new_current_thread()
                .build()
                .expect("runtime"),
        );
        as_a_task_of(marked_runtime(1));
        assert!(
            !NOTICE.given.load(Ordering::SeqCst),
            "none of these waits keeps a worker of an unmarked runtime"
        );

        as_a_task_of(unmarked_runtime(2));
        assert!(
            NOTICE.given.load(Ordering::SeqCst),
            "a task of an unmarked multi-thread runtime is the one position that is told"
        );
    }

    /// A marked worker that has handed itself back already
    /// (`block_in_place`) and polls a `LocalSet` from there
    /// (`Handle::block_on`): tokio accepts a hand-back under the worker's
    /// own, inside the `LocalSet` too, so the wait is made without a panic,
    /// and a task of the runtime answers it.
    #[test]
    fn a_local_set_under_a_marked_workers_own_hand_back_can_wait() {
        let runtime = marked_runtime(1);
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        runtime.spawn(async move {
            let handle = tokio::runtime::Handle::current();
            let observed = tokio::task::block_in_place(|| {
                let local = tokio::task::LocalSet::new();
                handle.block_on(local.run_until(async {
                    let (answered_tx, answered_rx) = std::sync::mpsc::channel();
                    tokio::spawn(async move {
                        let _ = answered_tx.send(());
                    });
                    let answered =
                        wait_for_another_thread(|| answered_rx.recv_timeout(BOUND)).is_ok();
                    (on_own_runtime_thread(), answered)
                }))
            });
            let _ = done_tx.send(observed);
        });
        let observed = done_rx.recv_timeout(BOUND + BOUND);
        runtime.shutdown_background();
        assert_eq!(
            observed,
            Ok((true, true)),
            "the thread is marked, and its wait inside the LocalSet is answered by a task of the runtime"
        );
    }

    /// The thread-start hook given to a current-thread runtime changes no
    /// wait. The thread that drives the runtime carries no mark; the
    /// blocking threads it starts do. A wait on either is made in place,
    /// also inside a `LocalSet` that a blocking thread drives: a
    /// current-thread runtime has no worker to hand back, so tokio is not
    /// asked for one.
    #[test]
    fn the_mark_on_a_current_thread_runtime_changes_no_wait() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .on_thread_start(crate::host_stack::mark_runtime_thread)
            .build()
            .expect("runtime");
        let handle = runtime.handle().clone();
        let observed = runtime.block_on(async move {
            let driving = (on_own_runtime_thread(), wait_for_another_thread(|| 7));
            let blocking = tokio::task::spawn_blocking(move || {
                let plain = wait_for_another_thread(|| 8);
                let local = tokio::task::LocalSet::new();
                let in_a_local_set =
                    handle.block_on(local.run_until(async { wait_for_another_thread(|| 9) }));
                (on_own_runtime_thread(), plain, in_a_local_set)
            })
            .await
            .map_err(|refused| refused.to_string());
            (driving, blocking)
        });
        assert_eq!(observed, ((false, 7), Ok((true, 8, 9))));
    }
}
