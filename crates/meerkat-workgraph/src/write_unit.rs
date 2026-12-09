//! A write and what it owes after it, as one unit.
//!
//! A service write commits through the store and then tells: the host's
//! commit observer of each item and attention binding it advanced, and, for
//! an order step, the host of each exchange that carries the order. On the
//! SQLite store the commit runs on a blocking thread while its caller
//! waits, so a caller can be dropped between the two: a tool call past its
//! deadline, an aborted task, an interrupted run. The commit is then made
//! behind the caller, and what was owed after it would be owed by nobody. A
//! host's pursuit of an item asks the item's pursuers only when it is told
//! of a write, and a host that carries the halves of an exchange runs a
//! pass only when it is asked for one.
//!
//! A [`WriteUnit`] is the part of a call from its store write to its last
//! notice. Its caller polls it like any other future, on the caller's own
//! task, so a call that is not cut runs exactly as it would without the
//! unit. A caller that is dropped before the unit has ended does not end
//! it: the rest of the unit is moved to a task of its own, on the runtime
//! the unit began on, where the store call's answer is taken and the
//! notices are given. The rest takes along two things its caller held for
//! the call:
//!
//! - the place of the call among its session's calls ([`PlaceOfACall`]),
//!   so that the session's next call is applied after this write and told
//!   after it;
//! - one count of the caller's store work owner
//!   (`meerkat_core::store_work`), so that a host that waits for that owner
//!   waits for the rest as well.
//!
//! Both are given back when the rest ends, however it ends: by its answer,
//! by a panic inside it, or with its runtime.
//!
//! What the rest runs without: its caller's task. A store call the rest
//! makes after it was moved (an order step reads the orders of its item
//! between its commit and its notice to the host) is counted by no owner
//! of its own and holds no write-hosting claim of the caller. The count
//! the rest took covers the first, and what a rest does after its commit
//! is reads and notices.
//!
//! What is not moved:
//!
//! - a unit that was never polled: nothing of it has begun;
//! - a unit that has ended;
//! - a unit that began with no tokio runtime in its context (the SQLite
//!   store then ran its call inside the caller's poll), and a unit whose
//!   runtime is shutting down when it is dropped. Its rest is dropped as
//!   every dropped future is. A store call that had begun on a blocking
//!   thread still runs to its end, and nothing is told of it; the host's
//!   next start asks again, as after a crash.
//!
//! The runtime is the one the unit's first poll ran in. The drop asks for
//! nothing and cannot find the wrong one: a unit can be dropped on a thread
//! that is in no runtime at all.
//!
//! A unit holds for every store, not only for one that hands its work to
//! another thread: where a store call can be dropped while it waits (the
//! Memory store waits for its own lock), the rest of a cut call now makes
//! the write and tells of it, where the write was not made before.
//!
//! A unit owns what it runs with: the future it is made of is `'static`,
//! so nothing of the caller is borrowed by a rest that outlives it. That
//! includes the observer and the host's answers: a notice can be given
//! after the caller is gone, and so after a host that stopped by dropping
//! its callers without waiting for their store work owner. An observer is
//! told identifiers and reads the rest from the store; one that no longer
//! serves the realm drops the notice.

use std::future::Future;
use std::sync::{Arc, Mutex};

#[cfg(target_arch = "wasm32")]
use crate::tokio::sync::OwnedRwLockWriteGuard;
#[cfg(not(target_arch = "wasm32"))]
use tokio::sync::OwnedRwLockWriteGuard;

/// The place of one call among the calls of its session, as the session's
/// dispatcher holds it while the call runs
/// ([`crate::CurrentSessionWorkGraphToolDispatcher`]).
///
/// The dispatcher makes the call inside [`Self::while_calling`] and drops
/// its own handle when the call has its answer or is dropped. The place is
/// then free, unless a unit of the call was moved meanwhile: that unit took
/// the place out of the handle and keeps it until its rest has ended.
#[derive(Clone)]
pub(crate) struct PlaceOfACall(
    // A browser build only holds the place: it moves no unit, so nothing
    // there takes the place out of the handle.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    Arc<Mutex<Option<OwnedRwLockWriteGuard<()>>>>,
);

impl PlaceOfACall {
    pub(crate) fn held(place: OwnedRwLockWriteGuard<()>) -> Self {
        Self(Arc::new(Mutex::new(Some(place))))
    }

    /// Run `call` as the call this place is held for.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) async fn while_calling<F: Future>(&self, call: F) -> F::Output {
        native::PLACE.scope(self.clone(), call).await
    }

    /// Run `call` as the call this place is held for. A browser build runs
    /// a store call inside its caller's poll and moves no unit.
    #[cfg(target_arch = "wasm32")]
    pub(crate) async fn while_calling<F: Future>(&self, call: F) -> F::Output {
        call.await
    }

    /// The place, taken out of this handle: its holder is whoever is
    /// answered it.
    #[cfg(not(target_arch = "wasm32"))]
    fn taken(&self) -> Option<OwnedRwLockWriteGuard<()>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use native::{WriteUnit, write_unit};

/// A browser build runs a store call inside its caller's poll: a unit there
/// is the future it is made of.
#[cfg(target_arch = "wasm32")]
pub(crate) async fn write_unit<T, F>(unit: F) -> T
where
    F: Future<Output = T>,
{
    unit.await
}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use std::future::Future;
    use std::pin::Pin;
    use std::task::{Context, Poll};

    use super::PlaceOfACall;

    tokio::task_local! {
        /// The place its caller holds for the call that is being made on
        /// this task.
        pub(super) static PLACE: PlaceOfACall;
    }

    /// The part of a call from its store write to its last notice. See the
    /// module's text.
    #[must_use = "a unit does nothing until it is awaited"]
    pub(crate) struct WriteUnit<T: Send + 'static> {
        /// The unit, until it has ended or has been moved.
        rest: Option<Pin<Box<dyn Future<Output = T> + Send>>>,
        /// Whether the unit was polled at all: only a unit that began is
        /// moved.
        begun: bool,
        /// The runtime the unit's first poll ran in, if it ran in one: where
        /// its rest is moved to. Read once, when the unit begins, so that
        /// the drop asks for nothing.
        runtime: Option<tokio::runtime::Handle>,
    }

    /// `unit` as a write unit.
    pub(crate) fn write_unit<T, F>(unit: F) -> WriteUnit<T>
    where
        F: Future<Output = T> + Send + 'static,
        T: Send + 'static,
    {
        WriteUnit {
            rest: Some(Box::pin(unit)),
            begun: false,
            runtime: None,
        }
    }

    impl<T: Send + 'static> Future for WriteUnit<T> {
        type Output = T;

        fn poll(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<T> {
            let unit = self.get_mut();
            if !unit.begun {
                unit.begun = true;
                // Asked without a panic: a unit that begins outside a
                // runtime has none, and is never moved.
                unit.runtime = tokio::runtime::Handle::try_current().ok();
            }
            // Taken out for the poll and put back while the unit is not
            // done: a unit whose poll panics holds nothing to move.
            let Some(mut rest) = unit.rest.take() else {
                // An awaited unit is not polled again after its answer.
                return Poll::Pending;
            };
            match rest.as_mut().poll(context) {
                Poll::Ready(answer) => Poll::Ready(answer),
                Poll::Pending => {
                    unit.rest = Some(rest);
                    Poll::Pending
                }
            }
        }
    }

    impl<T: Send + 'static> Drop for WriteUnit<T> {
        fn drop(&mut self) {
            // A unit that never began has no runtime either.
            let Some(runtime) = self.runtime.take() else {
                return;
            };
            let Some(rest) = self.rest.take() else {
                return;
            };
            // Both are read where the unit is dropped, which is its
            // caller's task unless the caller's future was taken elsewhere:
            // the place its dispatcher holds for the call, and its store
            // work owner. Neither read panics where there is none.
            let place = PLACE.try_with(PlaceOfACall::taken).ok().flatten();
            let counted = meerkat_core::store_work::begin_store_work();
            // On a runtime that is shutting down the task is dropped at
            // once, and the rest with it: what it held is given back and
            // nothing of it runs on.
            drop(runtime.spawn(async move {
                // Held while the rest runs and given back when this task
                // ends: with the rest's answer, with a panic inside the
                // rest, or with the runtime. The place is given back
                // first, so whoever waits for the count finds it free.
                let _counted = counted;
                let _place = place;
                rest.await;
            }));
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod rows {
    use std::future::Future;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::task::{Context, Poll, Waker};
    use std::time::Duration;

    use meerkat_core::store_work::{StoreWorkOwner, with_store_work_owner};
    use tokio::sync::{Notify, RwLock};

    use super::{PlaceOfACall, write_unit};

    /// The bound on a row's own waits.
    const HANG_GUARD: Duration = Duration::from_secs(30);

    /// A unit that waits to be let go and then counts that it ended.
    struct Held {
        let_go: Arc<Notify>,
        ended: Arc<AtomicUsize>,
    }

    impl Held {
        fn new() -> Self {
            Self {
                let_go: Arc::new(Notify::new()),
                ended: Arc::new(AtomicUsize::new(0)),
            }
        }

        fn unit(&self) -> impl Future<Output = String> + Send + 'static + use<> {
            let (let_go, ended) = (self.let_go.clone(), self.ended.clone());
            async move {
                let_go.notified().await;
                ended.fetch_add(1, Ordering::SeqCst);
                "the unit's answer".to_string()
            }
        }

        fn ended(&self) -> usize {
            self.ended.load(Ordering::SeqCst)
        }

        /// Waits until the unit has ended `times` times.
        async fn until_ended(&self, times: usize) {
            let ended = self.ended.clone();
            tokio::time::timeout(HANG_GUARD, async move {
                while ended.load(Ordering::SeqCst) < times {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("the unit ends");
        }
    }

    /// A caller that awaits its unit is answered by it, on its own task,
    /// and the unit runs once.
    #[tokio::test]
    async fn a_unit_whose_caller_stays_answers_its_caller_and_runs_once() {
        let held = Held::new();
        held.let_go.notify_one();
        assert_eq!(write_unit(held.unit()).await, "the unit's answer");
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(held.ended(), 1, "the unit ran once");
    }

    /// A unit whose caller is dropped after it began runs to its end on a
    /// task of its own.
    #[tokio::test]
    async fn a_unit_whose_caller_is_dropped_runs_to_its_end() {
        let held = Held::new();
        let caller = tokio::spawn(write_unit(held.unit()));
        tokio::time::sleep(Duration::from_millis(100)).await;
        caller.abort();
        assert!(caller.await.is_err_and(|ended| ended.is_cancelled()));
        assert_eq!(held.ended(), 0, "the unit still waits");

        held.let_go.notify_one();
        held.until_ended(1).await;
    }

    /// A unit that was never polled is not run: nothing of it had begun.
    #[tokio::test]
    async fn a_unit_that_was_never_polled_is_not_run() {
        let held = Held::new();
        drop(write_unit(held.unit()));
        held.let_go.notify_one();
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(held.ended(), 0);
    }

    /// A panic inside a unit that its caller polls is the caller's, as a
    /// panic in the caller's own code is.
    #[tokio::test]
    async fn a_panic_inside_a_unit_its_caller_polls_is_the_callers() {
        let caller = tokio::spawn(write_unit(async {
            panic!("inside a unit");
        }));
        let ended = caller
            .await
            .expect_err("the caller's task ended in the panic");
        assert!(ended.is_panic());
        assert_eq!(
            ended.into_panic().downcast_ref::<&str>().copied(),
            Some("inside a unit")
        );
    }

    /// A unit that began with no tokio runtime in its context is dropped
    /// whole: nothing runs its rest on, and the drop does not panic.
    #[test]
    fn a_unit_that_began_with_no_runtime_is_dropped() {
        let held = Held::new();
        let mut unit = Box::pin(write_unit(held.unit()));
        assert!(matches!(
            unit.as_mut().poll(&mut Context::from_waker(Waker::noop())),
            Poll::Pending
        ));
        drop(unit);
        held.let_go.notify_one();
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(held.ended(), 0);
    }

    /// A unit is moved to the runtime it began on, wherever it is dropped.
    /// Here it is polled once inside the runtime and dropped on a thread
    /// that is in none.
    #[test]
    fn a_unit_dropped_outside_the_runtime_it_began_on_runs_to_its_end_there() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("a runtime");
        let held = Held::new();
        let mut unit = Box::pin(write_unit(held.unit()));
        {
            let _inside = runtime.enter();
            assert!(matches!(
                unit.as_mut().poll(&mut Context::from_waker(Waker::noop())),
                Poll::Pending
            ));
        }
        assert!(
            tokio::runtime::Handle::try_current().is_err(),
            "the row's thread is in no runtime"
        );
        drop(unit);
        held.let_go.notify_one();
        runtime.block_on(held.until_ended(1));
    }

    /// A unit that is dropped while its runtime shuts down is dropped with
    /// it: the shutdown ends, the count the drop took is given back, and
    /// the rest does not run on.
    #[test]
    fn a_unit_dropped_with_its_runtime_is_dropped() {
        let held = Held::new();
        let owner = StoreWorkOwner::new();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("a runtime");
        let caller = runtime.spawn(with_store_work_owner(
            owner.clone(),
            write_unit(held.unit()),
        ));
        std::thread::sleep(Duration::from_millis(100));
        assert!(!caller.is_finished());
        runtime.shutdown_timeout(HANG_GUARD);
        assert_eq!(
            owner.in_flight(),
            0,
            "nothing of the unit is counted once its runtime is gone"
        );
        held.let_go.notify_one();
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(held.ended(), 0);
    }

    /// The rest of a moved unit holds one count of its caller's store work
    /// owner, taken when the caller is dropped, and gives it back when it
    /// ends.
    #[tokio::test]
    async fn a_moved_unit_is_counted_by_its_callers_owner_until_it_ends() {
        let held = Held::new();
        let owner = StoreWorkOwner::new();
        let caller = tokio::spawn(with_store_work_owner(
            owner.clone(),
            write_unit(held.unit()),
        ));
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(
            owner.in_flight(),
            0,
            "a unit that is awaited counts nothing"
        );
        caller.abort();
        assert!(caller.await.is_err_and(|ended| ended.is_cancelled()));
        assert_eq!(owner.in_flight(), 1, "the rest is counted");

        held.let_go.notify_one();
        tokio::time::timeout(HANG_GUARD, owner.settled())
            .await
            .expect("the count is given back when the rest ends");
        assert_eq!(held.ended(), 1, "and by then the rest has ended");
    }

    /// A rest that panics gives its count back too.
    #[tokio::test]
    async fn a_moved_unit_that_panics_gives_its_count_back() {
        let let_go = Arc::new(Notify::new());
        let owner = StoreWorkOwner::new();
        let caller = tokio::spawn(with_store_work_owner(owner.clone(), {
            let let_go = let_go.clone();
            write_unit(async move {
                let_go.notified().await;
                panic!("inside the rest of a unit");
            })
        }));
        tokio::time::sleep(Duration::from_millis(100)).await;
        caller.abort();
        assert!(caller.await.is_err_and(|ended| ended.is_cancelled()));
        assert_eq!(owner.in_flight(), 1, "the rest is counted");

        let_go.notify_one();
        tokio::time::timeout(HANG_GUARD, owner.settled())
            .await
            .expect("the count is given back when the rest panics");
    }

    /// The rest of a moved unit keeps the place its caller's dispatcher
    /// held for the call, until it ends; a call whose unit was not moved
    /// gives the place back when its dispatcher drops its handle.
    #[tokio::test]
    async fn a_moved_unit_keeps_the_place_of_its_call_until_it_ends() {
        let in_order = Arc::new(RwLock::new(()));
        let call_through = |held: &Held| {
            let (in_order, unit) = (in_order.clone(), held.unit());
            async move {
                let place = PlaceOfACall::held(in_order.write_owned().await);
                place.while_calling(write_unit(unit)).await
            }
        };

        // A call that stays: the place is free once it is answered.
        let stays = Held::new();
        stays.let_go.notify_one();
        assert_eq!(call_through(&stays).await, "the unit's answer");
        assert!(in_order.try_write().is_ok(), "the place is free");

        // A call that is cut while its unit waits: the place stays taken
        // until the rest has ended.
        let cut = Held::new();
        let caller = tokio::spawn(call_through(&cut));
        tokio::time::sleep(Duration::from_millis(100)).await;
        caller.abort();
        assert!(caller.await.is_err_and(|ended| ended.is_cancelled()));
        assert!(
            in_order.try_write().is_err(),
            "the rest of the cut call keeps the place"
        );
        cut.let_go.notify_one();
        drop(
            tokio::time::timeout(HANG_GUARD, in_order.write())
                .await
                .expect("the place is free once the rest has ended"),
        );
        assert_eq!(cut.ended(), 1);
    }
}
