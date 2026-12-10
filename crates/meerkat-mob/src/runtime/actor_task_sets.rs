//! The mob actor's own task accounting: one work set and one service set.
//!
//! Every task the actor hands off through its general task set names one of
//! two classes at its spawn site:
//!
//! - WORK ([`ActorTaskSets::spawn_work`]): a task that carries work of the
//!   mob. It counts from its spawn to the actor's JOIN of it, so a task that
//!   is not polled yet, is running, or has ended and is not joined yet is in
//!   [`ActorTaskSets::work_len`]. A panicked or aborted work task is released
//!   at its join like any other.
//! - SERVICE ([`ActorTaskSets::spawn_service`]): a read, a timer that outlives
//!   what it bounds, or a loop that serves the mob for the actor's lifetime.
//!   It never counts.
//!
//! Both sets are joined and torn down by the actor exactly as its one general
//! set was: the actor is the only spawner and the only joiner, the join only
//! reconciles a panic or an unexpected cancel, and the teardown aborts and
//! joins both sets. There is no way to spawn into either set without naming
//! its class.

use crate::ids::MobId;
#[cfg(target_arch = "wasm32")]
use crate::tokio;
use std::future::Future;

/// What a task of the actor's sets is: a future with no output that is
/// `Send` where the platform's tasks are sent between threads. On wasm32
/// the actor's tasks stay on one thread and are not `Send` (the crate's
/// async traits are not there either), so the bound is not asked.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) trait ActorTask: Future<Output = ()> + Send + 'static {}
#[cfg(not(target_arch = "wasm32"))]
impl<F> ActorTask for F where F: Future<Output = ()> + Send + 'static {}

/// What a task of the actor's sets is on wasm32: see the other definition.
#[cfg(target_arch = "wasm32")]
pub(crate) trait ActorTask: Future<Output = ()> + 'static {}
#[cfg(target_arch = "wasm32")]
impl<F> ActorTask for F where F: Future<Output = ()> + 'static {}

/// The actor's two task sets. See the module documentation.
pub(crate) struct ActorTaskSets {
    /// The mob these sets serve: for the spawn diagnostics and, in tests,
    /// for the hold that names one mob's labelled work task.
    mob_id: MobId,
    work: tokio::task::JoinSet<()>,
    service: tokio::task::JoinSet<()>,
}

impl ActorTaskSets {
    pub(crate) fn new(mob_id: MobId) -> Self {
        Self {
            mob_id,
            work: tokio::task::JoinSet::new(),
            service: tokio::task::JoinSet::new(),
        }
    }

    /// Spawn a task that carries work of the mob. `label` is the static name
    /// of the spawn site.
    ///
    /// The task counts in [`Self::work_len`] from this call until the actor
    /// has joined it.
    pub(crate) fn spawn_work<F>(&mut self, label: &'static str, task: F)
    where
        F: ActorTask,
    {
        tracing::trace!(
            mob_id = %self.mob_id,
            label,
            class = "work",
            "actor task spawned"
        );
        #[cfg(test)]
        if let Some(hold) = test_hold::held(&self.mob_id, label) {
            self.work.spawn(async move {
                hold.wait_released().await;
                task.await;
            });
            return;
        }
        self.work.spawn(task);
    }

    /// Spawn an exempt task: a read, a timer that outlives what it bounds, or
    /// a loop that serves the mob for the actor's lifetime. `label` is the
    /// static name of the spawn site. The task never counts as work.
    pub(crate) fn spawn_service<F>(&mut self, label: &'static str, task: F)
    where
        F: ActorTask,
    {
        tracing::trace!(
            mob_id = %self.mob_id,
            label,
            class = "service",
            "actor task spawned"
        );
        self.service.spawn(task);
    }

    /// The number of work tasks spawned and not yet joined by the actor.
    ///
    /// Only the actor spawns into the work set and joins from it, so nothing
    /// else changes this value.
    pub(crate) fn work_len(&self) -> usize {
        self.work.len()
    }

    /// Whether neither set holds a task that is not joined yet.
    pub(crate) fn is_empty(&self) -> bool {
        self.work.is_empty() && self.service.is_empty()
    }

    /// Join one task that has already ended, of either set, without waiting.
    pub(crate) fn try_join_next(&mut self) -> Option<Result<(), tokio::task::JoinError>> {
        if let Some(joined) = self.work.try_join_next() {
            return Some(joined);
        }
        self.service.try_join_next()
    }

    /// Wait for the next task of either set to end and join it. `None` when
    /// both sets are empty. Cancel safe, like the join of one set.
    pub(crate) async fn join_next(&mut self) -> Option<Result<(), tokio::task::JoinError>> {
        let work_pending = !self.work.is_empty();
        let service_pending = !self.service.is_empty();
        tokio::select! {
            biased;
            joined = self.work.join_next(), if work_pending => joined,
            joined = self.service.join_next(), if service_pending => joined,
            else => None,
        }
    }

    /// Abort every task of both sets. The tasks stay in their sets until
    /// they are joined.
    pub(crate) fn abort_all(&mut self) {
        self.work.abort_all();
        self.service.abort_all();
    }
}

/// Test-only: hold a labelled work task of one mob before it starts.
#[cfg(test)]
pub(crate) mod test_hold {
    use crate::ids::MobId;
    use crate::tokio::sync::watch;
    use std::sync::Mutex;

    struct Entry {
        mob_id: MobId,
        label: &'static str,
        released: watch::Receiver<bool>,
        spawned: watch::Sender<usize>,
    }

    static HOLDS: Mutex<Vec<Entry>> = Mutex::new(Vec::new());

    fn holds() -> std::sync::MutexGuard<'static, Vec<Entry>> {
        HOLDS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// What a held work task waits on before its own body starts.
    pub(super) struct HeldWorkTask {
        released: watch::Receiver<bool>,
    }

    impl HeldWorkTask {
        pub(super) async fn wait_released(mut self) {
            // A hold that was dropped has released: the sender is gone.
            let _ = self.released.wait_for(|released| *released).await;
        }
    }

    /// The hold a spawn of `label` in `mob_id` must wait on, if a row set one.
    /// Counts the spawn on the hold.
    pub(super) fn held(mob_id: &MobId, label: &'static str) -> Option<HeldWorkTask> {
        let holds = holds();
        let entry = holds
            .iter()
            .find(|entry| &entry.mob_id == mob_id && entry.label == label)?;
        entry.spawned.send_modify(|spawned| *spawned += 1);
        Some(HeldWorkTask {
            released: entry.released.clone(),
        })
    }

    /// A row's hold on every work task one mob's actor spawns under one
    /// label from now on. Each such task is spawned and counts as work, but
    /// its body does not start until the hold is released or dropped.
    pub(crate) struct WorkTaskHold {
        mob_id: MobId,
        label: &'static str,
        release: watch::Sender<bool>,
        spawned: watch::Receiver<usize>,
    }

    /// Hold the work tasks `mob_id`'s actor spawns under `label`.
    pub(crate) fn hold_work_task(mob_id: &MobId, label: &'static str) -> WorkTaskHold {
        let (release, released) = watch::channel(false);
        let (spawned_tx, spawned) = watch::channel(0);
        holds().push(Entry {
            mob_id: mob_id.clone(),
            label,
            released,
            spawned: spawned_tx,
        });
        WorkTaskHold {
            mob_id: mob_id.clone(),
            label,
            release,
            spawned,
        }
    }

    impl WorkTaskHold {
        /// Wait until the actor has spawned at least `count` tasks under
        /// this hold.
        pub(crate) async fn wait_spawned(&mut self, count: usize) {
            let _ = self.spawned.wait_for(|spawned| *spawned >= count).await;
        }

        /// Let every held task start, and hold no later one.
        pub(crate) fn release(self) {}
    }

    impl Drop for WorkTaskHold {
        fn drop(&mut self) {
            holds().retain(|entry| !(entry.mob_id == self.mob_id && entry.label == self.label));
            let _ = self.release.send(true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokio::sync::oneshot;

    fn sets(name: &str) -> ActorTaskSets {
        ActorTaskSets::new(MobId::from(name))
    }

    /// Let the runtime poll every task that is ready.
    async fn settle_runtime() {
        for _ in 0..16 {
            tokio::task::yield_now().await;
        }
    }

    #[tokio::test]
    async fn actor_task_sets_work_task_counts_from_spawn_to_join() {
        let mut sets = sets("actor-task-sets-work-count");
        assert_eq!(sets.work_len(), 0);
        assert!(sets.is_empty());

        let (started_tx, started_rx) = oneshot::channel::<()>();
        let (finish_tx, finish_rx) = oneshot::channel::<()>();
        sets.spawn_work("row_work", async move {
            let _ = started_tx.send(());
            let _ = finish_rx.await;
        });
        // Asked before the task was polled: this test's own task has not
        // yielded since the spawn on the current-thread runtime.
        assert_eq!(sets.work_len(), 1, "an unpolled work task counts");
        assert!(sets.try_join_next().is_none());

        // While it runs.
        started_rx.await.expect("the work task starts");
        assert_eq!(sets.work_len(), 1, "a running work task counts");
        assert!(sets.try_join_next().is_none());

        // After it ended, before the join.
        finish_tx.send(()).expect("the work task waits for its end");
        settle_runtime().await;
        assert_eq!(
            sets.work_len(),
            1,
            "a work task that ended and is not joined yet counts"
        );

        // After the join.
        let joined = sets.try_join_next().expect("the ended task is joined");
        assert!(joined.is_ok());
        assert_eq!(sets.work_len(), 0, "the join releases the work task");
        assert!(sets.is_empty());
        assert!(sets.join_next().await.is_none());
    }

    #[tokio::test]
    async fn actor_task_sets_service_task_never_counts() {
        let mut sets = sets("actor-task-sets-service");
        let (finish_tx, finish_rx) = oneshot::channel::<()>();
        sets.spawn_service("row_service", async move {
            let _ = finish_rx.await;
        });
        assert_eq!(
            sets.work_len(),
            0,
            "an unpolled service task does not count"
        );
        assert!(
            !sets.is_empty(),
            "the service task is still owned and joined"
        );
        settle_runtime().await;
        assert_eq!(sets.work_len(), 0, "a running service task does not count");

        finish_tx
            .send(())
            .expect("the service task waits for its end");
        let joined = sets.join_next().await.expect("the service task is joined");
        assert!(joined.is_ok());
        assert_eq!(sets.work_len(), 0);
        assert!(sets.is_empty());
    }

    #[tokio::test]
    async fn actor_task_sets_panicked_work_task_is_released_at_the_join() {
        let mut sets = sets("actor-task-sets-panic");
        sets.spawn_work("row_panics", async move {
            panic!("the row's work task panics");
        });
        settle_runtime().await;
        assert_eq!(
            sets.work_len(),
            1,
            "a panicked work task counts until the actor joins it"
        );
        let joined = sets.join_next().await.expect("the panicked task is joined");
        let error = joined.expect_err("the join carries the panic");
        assert!(error.is_panic());
        assert_eq!(sets.work_len(), 0, "the join releases the panicked task");
    }

    #[tokio::test]
    async fn actor_task_sets_teardown_aborts_and_joins_both_sets() {
        let mut sets = sets("actor-task-sets-teardown");
        let (_work_tx, work_rx) = oneshot::channel::<()>();
        let (_service_tx, service_rx) = oneshot::channel::<()>();
        sets.spawn_work("row_work", async move {
            let _ = work_rx.await;
        });
        sets.spawn_service("row_service", async move {
            let _ = service_rx.await;
        });
        settle_runtime().await;
        assert_eq!(sets.work_len(), 1);

        sets.abort_all();
        assert_eq!(
            sets.work_len(),
            1,
            "an aborted work task counts until the actor joins it"
        );
        let mut cancelled = 0;
        while let Some(joined) = sets.join_next().await {
            let error = joined.expect_err("an aborted task joins as cancelled");
            assert!(error.is_cancelled());
            cancelled += 1;
        }
        assert_eq!(cancelled, 2, "the teardown joins the tasks of both sets");
        assert_eq!(sets.work_len(), 0);
        assert!(sets.is_empty());
    }

    #[tokio::test]
    async fn actor_task_sets_join_next_joins_a_service_task_behind_running_work() {
        let mut sets = sets("actor-task-sets-join-either");
        let (_work_tx, work_rx) = oneshot::channel::<()>();
        sets.spawn_work("row_work", async move {
            let _ = work_rx.await;
        });
        sets.spawn_service("row_service", async move {});
        let joined = sets
            .join_next()
            .await
            .expect("the ended service task is joined while work still runs");
        assert!(joined.is_ok());
        assert_eq!(sets.work_len(), 1, "the running work task still counts");
        sets.abort_all();
        while sets.join_next().await.is_some() {}
        assert_eq!(sets.work_len(), 0);
    }

    #[tokio::test]
    async fn actor_task_sets_labelled_hold_keeps_a_work_task_from_starting() {
        let mob_id = MobId::from("actor-task-sets-hold");
        let mut sets = ActorTaskSets::new(mob_id.clone());
        let mut hold = test_hold::hold_work_task(&mob_id, "row_held");

        let (started_tx, mut started_rx) = oneshot::channel::<()>();
        sets.spawn_work("row_held", async move {
            let _ = started_tx.send(());
        });
        // Another label of the same mob, and the same label of another mob,
        // are not held.
        let (other_tx, other_rx) = oneshot::channel::<()>();
        sets.spawn_work("row_not_held", async move {
            let _ = other_tx.send(());
        });
        let mut other_sets = ActorTaskSets::new(MobId::from("actor-task-sets-hold-other"));
        let (other_mob_tx, other_mob_rx) = oneshot::channel::<()>();
        other_sets.spawn_work("row_held", async move {
            let _ = other_mob_tx.send(());
        });

        hold.wait_spawned(1).await;
        other_rx.await.expect("an unheld label starts");
        other_mob_rx.await.expect("another mob's task starts");
        settle_runtime().await;
        assert!(
            started_rx.try_recv().is_err(),
            "the held task's body has not started"
        );
        assert_eq!(sets.work_len(), 2, "the held task counts as work");

        hold.release();
        started_rx.await.expect("the released task starts");
        while sets.join_next().await.is_some() {}
        while other_sets.join_next().await.is_some() {}
        assert_eq!(sets.work_len(), 0);
    }
}
