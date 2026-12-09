//! Counting the blocking store work a task started, so that whoever drops
//! or aborts the task can wait for that work.
//!
//! The SQLite stores run an operation's work on a blocking thread. Dropping
//! the future that awaits an operation, as an aborted task does, does not
//! stop work that was already handed to the blocking pool: it runs to its
//! end, with the store's database open. A [`StoreWorkOwner`] counts such
//! work from the moment it is handed over until it has returned and closed
//! what it opened. What the work hands back is not part of that: an answer
//! that itself holds something open (a lock) stays counted only where the
//! runner keeps the count with it until the answer is taken or dropped, as
//! the mob crate's runner does for the claims of its maintenance fence.
//!
//! A task chooses its owner with [`with_store_work_owner`]. The runners
//! that hand store work to the blocking pool ask for the calling task's
//! owner once per piece of work ([`begin_store_work`]):
//! [`crate::session_hosting::spawn_blocking_holding_claim`], through which
//! the SQLite runtime store, the SQLite session store and the SQLite
//! WorkGraph store run their blocking operations, and the runner of the mob
//! crate's SQLite stores.

use std::future::Future;
use std::sync::Arc;

/// Counts the blocking store work started for the tasks that run under it
/// ([`with_store_work_owner`]), so a host can wait for that work after it
/// dropped or aborted those tasks.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct StoreWorkOwner {
    in_flight: Arc<tokio::sync::watch::Sender<usize>>,
}

impl Default for StoreWorkOwner {
    fn default() -> Self {
        Self::new()
    }
}

impl StoreWorkOwner {
    /// An owner that counts nothing yet.
    #[must_use]
    pub fn new() -> Self {
        Self {
            in_flight: Arc::new(tokio::sync::watch::Sender::new(0)),
        }
    }

    /// The blocking store work started under this owner that has not
    /// returned yet.
    #[must_use]
    pub fn in_flight(&self) -> usize {
        *self.in_flight.borrow()
    }

    /// Wait until no blocking store work started under this owner is still
    /// running. Work started under it afterwards is not waited for.
    pub async fn settled(&self) {
        let mut in_flight = self.in_flight.subscribe();
        // The sender lives in `self`, so the wait never ends on a closed
        // channel.
        let _ = in_flight.wait_for(|count| *count == 0).await;
    }

    fn begin(&self) -> StoreWorkInFlight {
        self.in_flight.send_modify(|count| *count += 1);
        StoreWorkInFlight {
            in_flight: Arc::clone(&self.in_flight),
        }
    }
}

/// One piece of blocking work its owner counts until this is dropped. A
/// runner takes it on the calling task ([`begin_store_work`]) and drops it
/// on the blocking thread once the work has returned.
#[derive(Debug)]
#[non_exhaustive]
pub struct StoreWorkInFlight {
    in_flight: Arc<tokio::sync::watch::Sender<usize>>,
}

impl Drop for StoreWorkInFlight {
    fn drop(&mut self) {
        self.in_flight
            .send_modify(|count| *count = count.saturating_sub(1));
    }
}

tokio::task_local! {
    /// The owner of the task that awaits the store's work.
    static OF_THE_TASK: StoreWorkOwner;
}

/// Run `work` with `owner` counting the blocking store work it starts.
///
/// While `work` runs, every piece of blocking work that a runner named in
/// this module's doc starts for the store work `work` itself awaits is
/// counted by `owner`: the blocking operations of the SQLite runtime store
/// and of the SQLite session store, the calls the SQLite WorkGraph store
/// hands to a blocking thread, the operations of the mob crate's SQLite
/// stores, and file work run through that crate's runner. The count
/// goes up when the work is handed to the blocking pool and down when it
/// has returned, whether or not `work` is still there to take its answer.
/// A caller that drops or aborts `work` can therefore wait for
/// [`StoreWorkOwner::settled`] and know that no such work of it is still
/// running.
///
/// Nothing else changes, and nothing changes for any other caller. Work
/// that `work` spawns onto another task, or asks another task to do, is
/// that task's: it is not counted. Store work that runs inside the
/// caller's poll, with no blocking thread, ends with the poll and is not
/// counted either. A store that keeps no SQLite database starts no such
/// work, and a store a host supplies counts only what it starts through
/// one of these runners.
pub async fn with_store_work_owner<F: Future>(owner: StoreWorkOwner, work: F) -> F::Output {
    OF_THE_TASK.scope(owner, work).await
}

/// Count one piece of blocking work for the calling task's owner, if the
/// task has one ([`with_store_work_owner`]). For a runner that hands store
/// work to the blocking pool: it calls this on the calling task, before the
/// hand-over, and drops the answer on the blocking thread after the work
/// has returned and closed what it opened.
#[must_use]
pub fn begin_store_work() -> Option<StoreWorkInFlight> {
    OF_THE_TASK.try_with(StoreWorkOwner::begin).ok()
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::session_hosting::spawn_blocking_holding_claim;
    use std::time::Duration;

    const HANG_GUARD: Duration = Duration::from_secs(10);

    /// Blocking work started through the claim-holding runner is counted
    /// by the owner of the task that started it, from the hand-over until
    /// the work has returned, also once that task was aborted.
    #[tokio::test]
    async fn work_of_an_aborted_task_is_counted_by_its_owner_until_it_returns() {
        let owner = StoreWorkOwner::new();
        let (entered, has_entered) = std::sync::mpsc::channel::<()>();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let task = tokio::spawn(with_store_work_owner(owner.clone(), async move {
            spawn_blocking_holding_claim(move || {
                let _ = entered.send(());
                let _ = released.recv_timeout(HANG_GUARD);
            })
            .await
        }));
        tokio::task::spawn_blocking(move || has_entered.recv_timeout(HANG_GUARD))
            .await
            .expect("the wait for the work's start returns")
            .expect("the work started");
        assert_eq!(owner.in_flight(), 1, "counted while it runs");
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        assert_eq!(
            (
                owner.in_flight(),
                tokio::time::timeout(Duration::from_millis(50), owner.settled())
                    .await
                    .is_ok()
            ),
            (1, false),
            "still counted after its task was aborted"
        );
        release.send(()).expect("the work is still there");
        tokio::time::timeout(HANG_GUARD, owner.settled())
            .await
            .expect("the work returns once it is released");
        assert_eq!(owner.in_flight(), 0);
    }

    /// Work that panics on its blocking thread answers its caller as a
    /// failed join, as before, and is counted no more.
    #[tokio::test]
    async fn work_that_panics_answers_as_a_failed_join_and_is_counted_no_more() {
        let owner = StoreWorkOwner::new();
        let joined = with_store_work_owner(owner.clone(), async {
            spawn_blocking_holding_claim::<_, ()>(|| panic!("store work panics")).await
        })
        .await;
        assert!(joined.unwrap_err().is_panic());
        tokio::time::timeout(HANG_GUARD, owner.settled())
            .await
            .expect("no work is counted after the panic");
        assert_eq!(owner.in_flight(), 0);
    }

    /// Work started by a task that chose no owner is counted nowhere, and
    /// an owner counts nothing of a task that does not run under it.
    #[tokio::test]
    async fn work_started_under_no_owner_is_counted_nowhere() {
        let owner = StoreWorkOwner::new();
        assert!(begin_store_work().is_none());
        spawn_blocking_holding_claim(|| ())
            .await
            .expect("the work returns");
        assert_eq!(owner.in_flight(), 0);
        tokio::time::timeout(HANG_GUARD, owner.settled())
            .await
            .expect("an owner with no work is settled");
    }
}
