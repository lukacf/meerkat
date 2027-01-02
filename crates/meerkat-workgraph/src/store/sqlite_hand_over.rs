//! How a call on the SQLite store is run: its work is handed to a blocking
//! thread.
//!
//! [`OnThisThread`] is the store as it works. Every operation of it opens
//! the database, checks its schema and runs one transaction on the thread
//! that calls it, and is answered in one poll: nothing in it waits for a
//! wake. That thread is where the operation waits (for the file's write
//! lock, which another connection holds for as long as its transaction
//! lasts) and where it works (for as long as the rows it reads take), so it
//! is not a thread a runtime needs for its other tasks.
//!
//! [`SqliteWorkGraphStore`] is that store for its callers. A call owns its
//! arguments, hands the view's operation to a blocking thread and awaits
//! the answer. The runner is the one the other SQLite stores hand their
//! work to ([`meerkat_core::session_hosting::spawn_blocking_holding_claim`]).
//!
//! What follows for a caller:
//!
//! - A call that waits holds no worker of the runtime and none of the other
//!   futures of its own task.
//! - An operation is one transaction on one thread. A caller that is
//!   dropped while its operation runs (a deadline, an aborted task) does
//!   not stop it: the operation runs to its end, and until then it is
//!   counted by the caller's store work owner
//!   ([`meerkat_core::store_work::with_store_work_owner`]), if it has one.
//! - With no tokio runtime in the context of the call, the operation runs
//!   on the caller's thread. Nothing in the store needs a runtime.
//! - A runtime that shuts down before a blocking thread takes the operation
//!   answers the call that the backing store is unavailable. Nothing ran.
//!
//! Blocking in place is not used: tokio refuses it, with a panic, on a
//! current-thread runtime and in a local task whose set is driven from
//! outside the workers, and its word for the kind of runtime does not tell
//! the second apart (`store_worker_rows` holds tokio to that).
//!
//! Calls that stay on the caller's thread, each for its own reason:
//!
//! - the trait's synchronous methods, which have no future to hand over;
//! - an insert under an admission fence, a callback of the host's that runs
//!   inside the operation and so on the thread the host called from
//!   ([`WorkGraphStore::insert_item_admitted_with_fence`],
//!   [`WorkGraphStore::insert_item_admitted_with_targets`] with a fence);
//! - an order step under a hold the caller lends
//!   ([`WorkGraphStore::commit_order_step_while`]): a borrowed hold cannot
//!   be taken to another thread. A caller that owns its hold hands the step
//!   over with it ([`WorkGraphStore::commit_order_step_held`]), and the
//!   hold is then asked on the blocking thread, inside the transaction;
//! - a host's own acts at its start and an operator's reconciliation
//!   ([`WorkGraphStore::attention_ledger_host_start`],
//!   [`WorkGraphStore::opt_into_named_audiences`],
//!   [`WorkGraphStore::reconcile_attention_ledger_record_for_host`]);
//! - [`WorkGraphStore::get_store_time_utc`], which reads no store.
//!
//! The register also uses this runner for reads, unheld writes and writes
//! under owned holds. Borrowed register holds stay on the caller’s thread.
//! The attention weighing ledger is a separate face of this store.

use std::future::Future;
use std::pin::pin;
use std::task::{Context, Poll, Wake, Waker};

use super::*;

/// The SQLite store as it works: every operation on the thread that calls
/// it, answered in one poll. See the module.
pub(crate) struct OnThisThread<'a>(pub(crate) &'a SqliteWorkGraphStore);

impl std::ops::Deref for OnThisThread<'_> {
    type Target = SqliteWorkGraphStore;

    fn deref(&self) -> &SqliteWorkGraphStore {
        self.0
    }
}

impl SqliteWorkGraphStore {
    /// This same store, as a value a blocking thread can own: the file, the
    /// cells every view shares, and the caller this view writes for.
    fn for_a_blocking_thread(&self) -> Self {
        Self {
            path: self.path.clone(),
            register_writer: Arc::clone(&self.register_writer),
            attention_continuity_witness: Arc::clone(&self.attention_continuity_witness),
            built_for_an_opted_in_host: Arc::clone(&self.built_for_an_opted_in_host),
            wait_timer: self.wait_timer.clone(),
            actor: self.actor.clone(),
            snapshot_decodes: Arc::clone(&self.snapshot_decodes),
            slow_calls: Arc::clone(&self.slow_calls),
        }
    }
}

/// What a call answers when the runtime did not run its operation: it was
/// shutting down before a blocking thread took the work. Nothing ran.
pub(crate) trait NotRun {
    fn not_run() -> Self;
}

fn not_run() -> WorkGraphError {
    WorkGraphError::BackingStoreUnavailable {
        backend: "sqlite".to_string(),
        reason: "the runtime stopped before the store's work was run".to_string(),
    }
}

impl<T> NotRun for Result<T, WorkGraphError> {
    fn not_run() -> Self {
        Err(not_run())
    }
}

impl<T> NotRun for Result<T, AttentionMarkedWriteError> {
    fn not_run() -> Self {
        Err(AttentionMarkedWriteError::Write(not_run()))
    }
}

/// Drive `operation` of the view to its answer on this thread. An
/// operation of the view is answered at its first poll; were one ever to
/// wait for a wake, this thread parks until the wake comes. In a test
/// build of this library such an operation fails the row that made the
/// call instead, so every store call of the library's own rows holds its
/// operation to one poll.
pub(super) fn answered<F: Future>(operation: F) -> F::Output {
    struct Unpark(std::thread::Thread);
    impl Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
    let mut context = Context::from_waker(&waker);
    let mut operation = pin!(operation);
    loop {
        match operation.as_mut().poll(&mut context) {
            Poll::Ready(answer) => return answer,
            Poll::Pending => not_answered_at_once(),
        }
    }
}

/// An operation of the view was not answered at the poll just made: the
/// thread parks until the operation's wake.
#[cfg(not(test))]
fn not_answered_at_once() {
    std::thread::park();
}

/// In a test build of this library an operation of the view that is not
/// answered at its first poll fails the row that made the call: something
/// awaits inside a transaction.
#[cfg(test)]
#[allow(clippy::panic)]
fn not_answered_at_once() {
    panic!("an operation of the SQLite WorkGraph store was not answered at its first poll");
}

/// Run `work` over the store's view on a blocking thread and await its
/// answer; on the caller's thread where the call has no tokio runtime.
///
/// The blocking thread writes its log lines where the caller's are written:
/// to the caller's dispatcher, inside the caller's span.
pub(crate) async fn hand_over<T, W>(store: &SqliteWorkGraphStore, work: W) -> T
where
    T: NotRun + Send + 'static,
    W: for<'a> FnOnce(OnThisThread<'a>) -> T + Send + 'static,
{
    if tokio::runtime::Handle::try_current().is_err() {
        return work(OnThisThread(store));
    }
    let store = store.for_a_blocking_thread();
    let dispatch = tracing::dispatcher::get_default(Clone::clone);
    let span = tracing::Span::current();
    let handed = meerkat_core::session_hosting::spawn_blocking_holding_claim(move || {
        tracing::dispatcher::with_default(&dispatch, || {
            let _in_the_callers_span = span.enter();
            let counted = counted_by_the_rows::begin();
            let answer = work(OnThisThread(&store));
            (answer, counted.end())
        })
    });
    match handed.await {
        Ok((answer, counted)) => {
            counted.carry_to_this_thread();
            answer
        }
        Err(ended) => match ended.try_into_panic() {
            // The operation panicked: the panic is the caller's, as it was
            // when the operation ran inside the caller's poll.
            Ok(panic) => std::panic::resume_unwind(panic),
            Err(_) => T::not_run(),
        },
    }
}

/// What this crate's own rows count on the thread that runs a store
/// operation (`wait_read_probe`, `item_read_probe`), taken to the thread
/// that awaited it. Outside those rows nothing is counted and nothing is
/// carried.
mod counted_by_the_rows {
    pub(super) struct Counting;

    pub(super) struct Counted {
        #[cfg(test)]
        reads: (usize, usize),
        #[cfg(test)]
        item_rows: usize,
    }

    pub(super) fn begin() -> Counting {
        // A blocking thread is reused: what an earlier operation left
        // counted on it is not this operation's.
        #[cfg(test)]
        {
            let _ = super::super::wait_read_probe::take();
            let _ = super::super::item_read_probe::take();
        }
        Counting
    }

    impl Counting {
        pub(super) fn end(self) -> Counted {
            Counted {
                #[cfg(test)]
                reads: super::super::wait_read_probe::take(),
                #[cfg(test)]
                item_rows: super::super::item_read_probe::take(),
            }
        }
    }

    impl Counted {
        pub(super) fn carry_to_this_thread(self) {
            #[cfg(test)]
            {
                super::super::wait_read_probe::add(self.reads);
                super::super::item_read_probe::add(self.item_rows);
            }
        }
    }
}

#[async_trait]
impl WorkGraphStore for SqliteWorkGraphStore {
    async fn work_disposition(
        &self,
        operation: crate::WorkDispositionOperation,
    ) -> Result<(Vec<crate::WorkDispositionReceipt>, Vec<WorkItem>), WorkGraphError> {
        hand_over(self, move |store| {
            answered(store.work_disposition(operation))
        })
        .await
    }

    fn kind(&self) -> WorkGraphStoreKind {
        OnThisThread(self).kind()
    }

    async fn attention_ledger_host_start(
        &self,
        start: &AttentionLedgerHostStart,
    ) -> Result<AttentionLedgerHostStartOutcome, WorkGraphError> {
        OnThisThread(self).attention_ledger_host_start(start).await
    }

    fn attention_ledger_host_stated(&self, statement: &AttentionLedgerHostStart) {
        OnThisThread(self).attention_ledger_host_stated(statement);
    }

    async fn reconcile_attention_ledger_record_for_host(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        reconciliation: &AttentionOperatorReconciliation,
    ) -> Result<AttentionReconciledRecord, AttentionReconciliationRefusal> {
        OnThisThread(self)
            .reconcile_attention_ledger_record_for_host(
                realm_id,
                namespace,
                binding_id,
                reconciliation,
            )
            .await
    }

    fn keeps_audiences(&self) -> bool {
        OnThisThread(self).keeps_audiences()
    }

    fn audience_keeping(&self) -> WorkGraphAudienceKeeping {
        OnThisThread(self).audience_keeping()
    }

    async fn opt_into_named_audiences(&self) -> Result<(), WorkGraphError> {
        OnThisThread(self).opt_into_named_audiences().await
    }

    async fn audience_history(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<WorkGraphAudienceHistory, WorkGraphError> {
        let realm_id = realm_id.to_owned();
        let namespace = namespace.clone();
        hand_over(self, move |store| {
            answered(store.audience_history(&realm_id, &namespace))
        })
        .await
    }

    async fn get_store_time_utc(&self) -> Result<DateTime<Utc>, WorkGraphError> {
        OnThisThread(self).get_store_time_utc().await
    }

    async fn insert_item(
        &self,
        item: WorkItem,
        event: WorkGraphEvent,
    ) -> Result<WorkItem, WorkGraphError> {
        hand_over(self, move |store| answered(store.insert_item(item, event))).await
    }

    fn keeps_item_targets(&self) -> bool {
        OnThisThread(self).keeps_item_targets()
    }

    fn reads_items_with_their_targets_at_once(&self) -> bool {
        OnThisThread(self).reads_items_with_their_targets_at_once()
    }

    async fn read_item_targets(
        &self,
        items: &[WorkItemRef],
    ) -> Result<Vec<WorkItemTargets>, WorkGraphError> {
        let items = items.to_vec();
        hand_over(self, move |store| answered(store.read_item_targets(&items))).await
    }

    async fn insert_item_with_targets(
        &self,
        item: WorkItem,
        event: WorkGraphEvent,
        targets: WorkItemTargets,
    ) -> Result<WorkItem, WorkGraphError> {
        hand_over(self, move |store| {
            answered(store.insert_item_with_targets(item, event, targets))
        })
        .await
    }

    async fn insert_item_admitted_with_targets(
        &self,
        item: WorkItem,
        event: WorkGraphEvent,
        admission: WorkItemAdmissionState,
        fence: Option<Arc<dyn WorkGraphAdmissionFence>>,
        targets: WorkItemTargets,
    ) -> Result<WorkItemAdmissionInsert, WorkGraphError> {
        if fence.is_some() {
            // A fence is the host's own callback, run inside the insert: it
            // runs on the thread the host called from.
            return OnThisThread(self)
                .insert_item_admitted_with_targets(item, event, admission, fence, targets)
                .await;
        }
        hand_over(self, move |store| {
            answered(
                store.insert_item_admitted_with_targets(item, event, admission, fence, targets),
            )
        })
        .await
    }

    async fn update_item_with_targets_cas(
        &self,
        item: WorkItem,
        expected_previous_revision: u64,
        event: WorkGraphEvent,
        targets: WorkItemTargetsUpdate,
    ) -> Result<(WorkItem, WorkItemTargets), WorkGraphError> {
        hand_over(self, move |store| {
            answered(store.update_item_with_targets_cas(
                item,
                expected_previous_revision,
                event,
                targets,
            ))
        })
        .await
    }

    async fn update_item_with_targets_cas_written_by(
        &self,
        item: WorkItem,
        expected_previous_revision: u64,
        event: WorkGraphEvent,
        targets: WorkItemTargetsUpdate,
        written_by: AttentionItemWriteMark,
    ) -> Result<(WorkItem, WorkItemTargets), AttentionMarkedWriteError> {
        hand_over(self, move |store| {
            answered(store.update_item_with_targets_cas_written_by(
                item,
                expected_previous_revision,
                event,
                targets,
                written_by,
            ))
        })
        .await
    }

    async fn insert_item_admitted(
        &self,
        item: WorkItem,
        event: WorkGraphEvent,
        admission: WorkItemAdmissionState,
    ) -> Result<WorkItemAdmissionInsert, WorkGraphError> {
        hand_over(self, move |store| {
            answered(store.insert_item_admitted(item, event, admission))
        })
        .await
    }

    async fn insert_item_admitted_with_fence(
        &self,
        item: WorkItem,
        event: WorkGraphEvent,
        admission: WorkItemAdmissionState,
        fence: Arc<dyn WorkGraphAdmissionFence>,
    ) -> Result<WorkItemAdmissionInsert, WorkGraphError> {
        // The fence is the host's own callback, run inside the insert: it
        // runs on the thread the host called from.
        OnThisThread(self)
            .insert_item_admitted_with_fence(item, event, admission, fence)
            .await
    }

    async fn observe_item_admission(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        admission_key: &WorkAdmissionKey,
    ) -> Result<Option<(WorkItem, WorkItemAdmissionState)>, WorkGraphError> {
        let realm_id = realm_id.to_owned();
        let namespace = namespace.clone();
        let admission_key = admission_key.clone();
        hand_over(self, move |store| {
            answered(store.observe_item_admission(&realm_id, &namespace, &admission_key))
        })
        .await
    }

    async fn update_item_cas(
        &self,
        item: WorkItem,
        expected_previous_revision: u64,
        event: WorkGraphEvent,
    ) -> Result<WorkItem, WorkGraphError> {
        hand_over(self, move |store| {
            answered(store.update_item_cas(item, expected_previous_revision, event))
        })
        .await
    }

    async fn update_item_cas_written_by(
        &self,
        item: WorkItem,
        expected_previous_revision: u64,
        event: WorkGraphEvent,
        written_by: AttentionItemWriteMark,
    ) -> Result<WorkItem, AttentionMarkedWriteError> {
        hand_over(self, move |store| {
            answered(store.update_item_cas_written_by(
                item,
                expected_previous_revision,
                event,
                written_by,
            ))
        })
        .await
    }

    async fn claim_item_atomically(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        request: ClaimWorkItemRequest,
        observed_at: DateTime<Utc>,
    ) -> Result<Option<WorkItem>, WorkGraphError> {
        let realm_id = realm_id.to_owned();
        let namespace = namespace.clone();
        hand_over(self, move |store| {
            answered(store.claim_item_atomically(&realm_id, &namespace, request, observed_at))
        })
        .await
    }

    async fn claim_item_atomically_written_by(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        request: ClaimWorkItemRequest,
        observed_at: DateTime<Utc>,
        written_by: AttentionItemWriteMark,
    ) -> Result<Option<WorkItem>, AttentionMarkedWriteError> {
        let realm_id = realm_id.to_owned();
        let namespace = namespace.clone();
        hand_over(self, move |store| {
            answered(store.claim_item_atomically_written_by(
                &realm_id,
                &namespace,
                request,
                observed_at,
                written_by,
            ))
        })
        .await
    }

    async fn observe_readiness_atomically(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        request: ObserveReadinessRequest,
    ) -> Result<Option<WorkItem>, WorkGraphError> {
        let realm_id = realm_id.to_owned();
        let namespace = namespace.clone();
        hand_over(self, move |store| {
            answered(store.observe_readiness_atomically(&realm_id, &namespace, request))
        })
        .await
    }

    async fn observe_readiness_atomically_written_by(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        request: ObserveReadinessRequest,
        written_by: AttentionItemWriteMark,
    ) -> Result<Option<WorkItem>, AttentionMarkedWriteError> {
        let realm_id = realm_id.to_owned();
        let namespace = namespace.clone();
        hand_over(self, move |store| {
            answered(store.observe_readiness_atomically_written_by(
                &realm_id, &namespace, request, written_by,
            ))
        })
        .await
    }

    async fn reconcile_child_join_atomically(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        parent_id: &WorkItemId,
        expected_revision: u64,
        observed_at: DateTime<Utc>,
    ) -> Result<Option<WorkItem>, WorkGraphError> {
        let realm_id = realm_id.to_owned();
        let namespace = namespace.clone();
        let parent_id = parent_id.clone();
        hand_over(self, move |store| {
            answered(store.reconcile_child_join_atomically(
                &realm_id,
                &namespace,
                &parent_id,
                expected_revision,
                observed_at,
            ))
        })
        .await
    }

    async fn get_item(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        id: &WorkItemId,
    ) -> Result<Option<WorkItem>, WorkGraphError> {
        let realm_id = realm_id.to_owned();
        let namespace = namespace.clone();
        let id = id.clone();
        hand_over(self, move |store| {
            answered(store.get_item(&realm_id, &namespace, &id))
        })
        .await
    }

    async fn list_items(&self, filter: WorkItemFilter) -> Result<Vec<WorkItem>, WorkGraphError> {
        hand_over(self, move |store| answered(store.list_items(filter))).await
    }

    async fn read_namespace_graph(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<(DateTime<Utc>, Vec<WorkItem>, Vec<WorkEdge>), WorkGraphError> {
        let realm_id = realm_id.to_owned();
        let namespace = namespace.clone();
        hand_over(self, move |store| {
            answered(store.read_namespace_graph(&realm_id, &namespace))
        })
        .await
    }

    async fn read_namespace_snapshot(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<WorkGraphNamespaceRead, WorkGraphError> {
        let realm_id = realm_id.to_owned();
        let namespace = namespace.clone();
        hand_over(self, move |store| {
            answered(store.read_namespace_snapshot(&realm_id, &namespace))
        })
        .await
    }

    async fn get_item_with_targets(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        id: &WorkItemId,
    ) -> Result<Option<(WorkItem, WorkItemTargets)>, WorkGraphError> {
        let realm_id = realm_id.to_owned();
        let namespace = namespace.clone();
        let id = id.clone();
        hand_over(self, move |store| {
            answered(store.get_item_with_targets(&realm_id, &namespace, &id))
        })
        .await
    }

    async fn list_items_with_targets(
        &self,
        filter: WorkItemFilter,
    ) -> Result<(Vec<WorkItem>, Vec<WorkItemTargets>), WorkGraphError> {
        hand_over(self, move |store| {
            answered(store.list_items_with_targets(filter))
        })
        .await
    }

    async fn read_namespace_graph_with_targets(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<
        (
            DateTime<Utc>,
            Vec<WorkItem>,
            Vec<WorkItemTargets>,
            Vec<WorkEdge>,
        ),
        WorkGraphError,
    > {
        let realm_id = realm_id.to_owned();
        let namespace = namespace.clone();
        hand_over(self, move |store| {
            answered(store.read_namespace_graph_with_targets(&realm_id, &namespace))
        })
        .await
    }

    async fn read_namespace_snapshot_with_targets(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<(WorkGraphNamespaceRead, Vec<WorkItemTargets>), WorkGraphError> {
        let realm_id = realm_id.to_owned();
        let namespace = namespace.clone();
        hand_over(self, move |store| {
            answered(store.read_namespace_snapshot_with_targets(&realm_id, &namespace))
        })
        .await
    }

    async fn insert_execution_binding(
        &self,
        commit: crate::WorkExecutionBindCommit,
        expected_item_revision: u64,
        event: WorkGraphEvent,
    ) -> Result<WorkExecutionBinding, WorkGraphError> {
        hand_over(self, move |store| {
            answered(store.insert_execution_binding(commit, expected_item_revision, event))
        })
        .await
    }

    async fn get_execution_binding(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkExecutionBindingId,
    ) -> Result<Option<WorkExecutionBinding>, WorkGraphError> {
        let realm_id = realm_id.to_owned();
        let namespace = namespace.clone();
        let binding_id = binding_id.clone();
        hand_over(self, move |store| {
            answered(store.get_execution_binding(&realm_id, &namespace, &binding_id))
        })
        .await
    }

    async fn execution_bind_event(
        &self,
        binding: &WorkExecutionBinding,
    ) -> Result<Option<WorkGraphEvent>, WorkGraphError> {
        let binding = binding.clone();
        hand_over(self, move |store| {
            answered(store.execution_bind_event(&binding))
        })
        .await
    }

    async fn get_execution_binding_by_target_run(
        &self,
        realm_id: &str,
        run_id: &str,
    ) -> Result<Option<WorkExecutionBinding>, WorkGraphError> {
        let realm_id = realm_id.to_owned();
        let run_id = run_id.to_owned();
        hand_over(self, move |store| {
            answered(store.get_execution_binding_by_target_run(&realm_id, &run_id))
        })
        .await
    }

    async fn update_execution_binding_cas(
        &self,
        commit: crate::WorkExecutionObservationCommit,
        expected_previous_revision: u64,
        event: WorkGraphEvent,
    ) -> Result<WorkExecutionBinding, WorkGraphError> {
        hand_over(self, move |store| {
            answered(store.update_execution_binding_cas(commit, expected_previous_revision, event))
        })
        .await
    }

    async fn list_execution_bindings(
        &self,
        filter: WorkExecutionBindingFilter,
    ) -> Result<Vec<WorkExecutionBinding>, WorkGraphError> {
        hand_over(self, move |store| {
            answered(store.list_execution_bindings(filter))
        })
        .await
    }

    async fn list_execution_bindings_for_recovery(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<Vec<WorkExecutionBinding>, WorkGraphError> {
        let realm_id = realm_id.to_owned();
        let namespace = namespace.clone();
        hand_over(self, move |store| {
            answered(store.list_execution_bindings_for_recovery(&realm_id, &namespace))
        })
        .await
    }

    async fn insert_goal(
        &self,
        item: WorkItem,
        item_event: WorkGraphEvent,
        attention: WorkAttentionBinding,
        attention_event: WorkGraphEvent,
    ) -> Result<(WorkItem, WorkAttentionBinding), WorkGraphError> {
        hand_over(self, move |store| {
            answered(store.insert_goal(item, item_event, attention, attention_event))
        })
        .await
    }

    async fn insert_goal_with_targets(
        &self,
        item: WorkItem,
        item_event: WorkGraphEvent,
        attention: WorkAttentionBinding,
        attention_event: WorkGraphEvent,
        targets: WorkItemTargets,
    ) -> Result<(WorkItem, WorkAttentionBinding), WorkGraphError> {
        hand_over(self, move |store| {
            answered(store.insert_goal_with_targets(
                item,
                item_event,
                attention,
                attention_event,
                targets,
            ))
        })
        .await
    }

    async fn insert_goal_created_by(
        &self,
        item: WorkItem,
        item_event: WorkGraphEvent,
        attention: WorkAttentionBinding,
        attention_event: WorkGraphEvent,
        creator: AttentionBindingCreator,
    ) -> Result<(WorkItem, WorkAttentionBinding), WorkGraphError> {
        hand_over(self, move |store| {
            answered(store.insert_goal_created_by(
                item,
                item_event,
                attention,
                attention_event,
                creator,
            ))
        })
        .await
    }

    async fn insert_goal_with_targets_created_by(
        &self,
        item: WorkItem,
        item_event: WorkGraphEvent,
        attention: WorkAttentionBinding,
        attention_event: WorkGraphEvent,
        targets: WorkItemTargets,
        creator: AttentionBindingCreator,
    ) -> Result<(WorkItem, WorkAttentionBinding), WorkGraphError> {
        hand_over(self, move |store| {
            answered(store.insert_goal_with_targets_created_by(
                item,
                item_event,
                attention,
                attention_event,
                targets,
                creator,
            ))
        })
        .await
    }

    async fn insert_goal_recreated(
        &self,
        item: WorkItem,
        item_event: WorkGraphEvent,
        attention: WorkAttentionBinding,
        attention_event: WorkGraphEvent,
    ) -> Result<(WorkItem, WorkAttentionBinding), WorkGraphError> {
        hand_over(self, move |store| {
            answered(store.insert_goal_recreated(item, item_event, attention, attention_event))
        })
        .await
    }

    async fn insert_goal_with_targets_recreated(
        &self,
        item: WorkItem,
        item_event: WorkGraphEvent,
        attention: WorkAttentionBinding,
        attention_event: WorkGraphEvent,
        targets: WorkItemTargets,
    ) -> Result<(WorkItem, WorkAttentionBinding), WorkGraphError> {
        hand_over(self, move |store| {
            answered(store.insert_goal_with_targets_recreated(
                item,
                item_event,
                attention,
                attention_event,
                targets,
            ))
        })
        .await
    }

    async fn insert_attention_for_existing_item(
        &self,
        attention: WorkAttentionBinding,
        expected_item_revision: u64,
        event: WorkGraphEvent,
    ) -> Result<WorkAttentionBinding, WorkGraphError> {
        hand_over(self, move |store| {
            answered(store.insert_attention_for_existing_item(
                attention,
                expected_item_revision,
                event,
            ))
        })
        .await
    }

    async fn insert_attention_for_existing_item_created_by(
        &self,
        attention: WorkAttentionBinding,
        expected_item_revision: u64,
        event: WorkGraphEvent,
        creator: AttentionBindingCreator,
    ) -> Result<WorkAttentionBinding, WorkGraphError> {
        hand_over(self, move |store| {
            answered(store.insert_attention_for_existing_item_created_by(
                attention,
                expected_item_revision,
                event,
                creator,
            ))
        })
        .await
    }

    async fn update_attention_cas(
        &self,
        attention: WorkAttentionBinding,
        expected_previous_revision: u64,
        event: WorkGraphEvent,
    ) -> Result<WorkAttentionBinding, WorkGraphError> {
        hand_over(self, move |store| {
            answered(store.update_attention_cas(attention, expected_previous_revision, event))
        })
        .await
    }

    async fn reassign_attention_cas(
        &self,
        previous: WorkAttentionBinding,
        expected_previous_revision: u64,
        previous_event: WorkGraphEvent,
        replacement: WorkAttentionBinding,
        replacement_event: WorkGraphEvent,
    ) -> Result<(WorkAttentionBinding, WorkAttentionBinding), WorkGraphError> {
        hand_over(self, move |store| {
            answered(store.reassign_attention_cas(
                previous,
                expected_previous_revision,
                previous_event,
                replacement,
                replacement_event,
            ))
        })
        .await
    }

    async fn reassign_attention_cas_created_by(
        &self,
        previous: WorkAttentionBinding,
        expected_previous_revision: u64,
        previous_event: WorkGraphEvent,
        replacement: WorkAttentionBinding,
        replacement_event: WorkGraphEvent,
        creator: AttentionBindingCreator,
    ) -> Result<(WorkAttentionBinding, WorkAttentionBinding), WorkGraphError> {
        hand_over(self, move |store| {
            answered(store.reassign_attention_cas_created_by(
                previous,
                expected_previous_revision,
                previous_event,
                replacement,
                replacement_event,
                creator,
            ))
        })
        .await
    }

    async fn update_item_and_attention_cas(
        &self,
        item: WorkItem,
        expected_previous_revision: u64,
        item_event: WorkGraphEvent,
        attention_updates: Vec<(WorkAttentionBinding, u64, WorkGraphEvent)>,
    ) -> Result<WorkItem, WorkGraphError> {
        hand_over(self, move |store| {
            answered(store.update_item_and_attention_cas(
                item,
                expected_previous_revision,
                item_event,
                attention_updates,
            ))
        })
        .await
    }

    async fn update_item_and_attention_cas_written_by(
        &self,
        item: WorkItem,
        expected_previous_revision: u64,
        item_event: WorkGraphEvent,
        attention_updates: Vec<(WorkAttentionBinding, u64, WorkGraphEvent)>,
        written_by: AttentionItemWriteMark,
    ) -> Result<WorkItem, AttentionMarkedWriteError> {
        hand_over(self, move |store| {
            answered(store.update_item_and_attention_cas_written_by(
                item,
                expected_previous_revision,
                item_event,
                attention_updates,
                written_by,
            ))
        })
        .await
    }

    async fn update_item_and_attention_with_readiness(
        &self,
        item: WorkItem,
        expected_previous_revision: u64,
        item_event: WorkGraphEvent,
        attention_updates: Vec<(WorkAttentionBinding, u64, WorkGraphEvent)>,
        written_by: Option<AttentionItemWriteMark>,
    ) -> Result<(WorkItem, Option<crate::WorkGraphDependenciesReady>), AttentionMarkedWriteError>
    {
        hand_over(self, move |store| {
            answered(store.update_item_and_attention_with_readiness(
                item,
                expected_previous_revision,
                item_event,
                attention_updates,
                written_by,
            ))
        })
        .await
    }

    async fn insert_wait(&self, wait: WorkWait) -> Result<WorkWait, WorkGraphError> {
        hand_over(self, move |store| answered(store.insert_wait(wait))).await
    }

    async fn get_wait(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        wait_id: &WorkWaitId,
    ) -> Result<Option<WorkWait>, WorkGraphError> {
        let realm_id = realm_id.to_owned();
        let namespace = namespace.clone();
        let wait_id = wait_id.clone();
        hand_over(self, move |store| {
            answered(store.get_wait(&realm_id, &namespace, &wait_id))
        })
        .await
    }

    async fn observe_wait_deadline_atomically(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        wait_id: &WorkWaitId,
        observed_at: DateTime<Utc>,
    ) -> Result<Option<WorkWaitDeadlineObservation>, WorkGraphError> {
        let realm_id = realm_id.to_owned();
        let namespace = namespace.clone();
        let wait_id = wait_id.clone();
        hand_over(self, move |store| {
            answered(store.observe_wait_deadline_atomically(
                &realm_id,
                &namespace,
                &wait_id,
                observed_at,
            ))
        })
        .await
    }

    async fn record_wait_wake_delivered_atomically(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        wait_id: &WorkWaitId,
        recipient: WorkWaitWakeRecipientKind,
    ) -> Result<Option<(WorkWait, WorkWaitWakeDeliveryOutcome)>, WorkGraphError> {
        let realm_id = realm_id.to_owned();
        let namespace = namespace.clone();
        let wait_id = wait_id.clone();
        hand_over(self, move |store| {
            answered(
                store.record_wait_wake_delivered_atomically(
                    &realm_id, &namespace, &wait_id, recipient,
                ),
            )
        })
        .await
    }

    async fn record_wait_wake_undeliverable_atomically(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        wait_id: &WorkWaitId,
        recipient: WorkWaitWakeRecipientKind,
    ) -> Result<Option<(WorkWait, WorkWaitWakeDeliveryOutcome)>, WorkGraphError> {
        let realm_id = realm_id.to_owned();
        let namespace = namespace.clone();
        let wait_id = wait_id.clone();
        hand_over(self, move |store| {
            answered(store.record_wait_wake_undeliverable_atomically(
                &realm_id, &namespace, &wait_id, recipient,
            ))
        })
        .await
    }

    async fn list_waits_with_undelivered_wakes(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        limit: usize,
    ) -> Result<Vec<WorkWait>, WorkGraphError> {
        let realm_id = realm_id.to_owned();
        let namespace = namespace.clone();
        hand_over(self, move |store| {
            answered(store.list_waits_with_undelivered_wakes(&realm_id, &namespace, limit))
        })
        .await
    }

    async fn list_waiting_waits(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        limit: usize,
    ) -> Result<Vec<WorkWait>, WorkGraphError> {
        let realm_id = realm_id.to_owned();
        let namespace = namespace.clone();
        hand_over(self, move |store| {
            answered(store.list_waiting_waits(&realm_id, &namespace, limit))
        })
        .await
    }

    async fn list_due_waiting_waits_store_wide(
        &self,
        observed_at: DateTime<Utc>,
        after: Option<&WorkWaitPageCursor>,
        limit: usize,
    ) -> Result<WorkWaitPage, WorkGraphError> {
        let after = after.cloned();
        hand_over(self, move |store| {
            answered(store.list_due_waiting_waits_store_wide(observed_at, after.as_ref(), limit))
        })
        .await
    }

    async fn list_waits_with_undelivered_wakes_store_wide(
        &self,
        after: Option<&WorkWaitPageCursor>,
        limit: usize,
    ) -> Result<WorkWaitPage, WorkGraphError> {
        let after = after.cloned();
        hand_over(self, move |store| {
            answered(store.list_waits_with_undelivered_wakes_store_wide(after.as_ref(), limit))
        })
        .await
    }

    async fn record_wait_wake_carrier_atomically(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        wait_id: &WorkWaitId,
        carrier_schedule_id: Option<&str>,
    ) -> Result<Option<WorkWait>, WorkGraphError> {
        let realm_id = realm_id.to_owned();
        let namespace = namespace.clone();
        let wait_id = wait_id.clone();
        let carrier_schedule_id = carrier_schedule_id.map(str::to_owned);
        hand_over(self, move |store| {
            answered(store.record_wait_wake_carrier_atomically(
                &realm_id,
                &namespace,
                &wait_id,
                carrier_schedule_id.as_deref(),
            ))
        })
        .await
    }

    async fn record_wait_wake_owner_not_found_atomically(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        wait_id: &WorkWaitId,
        recipient: WorkWaitWakeRecipientKind,
        observed_at: DateTime<Utc>,
    ) -> Result<Option<(WorkWait, WorkWaitWakeDeliveryOutcome)>, WorkGraphError> {
        let realm_id = realm_id.to_owned();
        let namespace = namespace.clone();
        let wait_id = wait_id.clone();
        hand_over(self, move |store| {
            answered(store.record_wait_wake_owner_not_found_atomically(
                &realm_id,
                &namespace,
                &wait_id,
                recipient,
                observed_at,
            ))
        })
        .await
    }

    async fn record_wait_wake_never_delivered_here_atomically(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        wait_id: &WorkWaitId,
        recipient: WorkWaitWakeRecipientKind,
        observed_at: DateTime<Utc>,
    ) -> Result<Option<(WorkWait, WorkWaitWakeDeliveryOutcome)>, WorkGraphError> {
        let realm_id = realm_id.to_owned();
        let namespace = namespace.clone();
        let wait_id = wait_id.clone();
        hand_over(self, move |store| {
            answered(store.record_wait_wake_never_delivered_here_atomically(
                &realm_id,
                &namespace,
                &wait_id,
                recipient,
                observed_at,
            ))
        })
        .await
    }

    fn wait_timer_slot(&self) -> Option<&WorkWaitTimerSlot> {
        Some(&self.wait_timer)
    }

    async fn get_attention(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
    ) -> Result<Option<WorkAttentionBinding>, WorkGraphError> {
        let realm_id = realm_id.to_owned();
        let namespace = namespace.clone();
        let binding_id = binding_id.clone();
        hand_over(self, move |store| {
            answered(store.get_attention(&realm_id, &namespace, &binding_id))
        })
        .await
    }

    async fn list_attention(
        &self,
        filter: AttentionListRequest,
    ) -> Result<Vec<WorkAttentionBinding>, WorkGraphError> {
        hand_over(self, move |store| answered(store.list_attention(filter))).await
    }

    async fn list_attention_bounded(
        &self,
        filter: AttentionListRequest,
        limit: usize,
    ) -> Result<Vec<WorkAttentionBinding>, WorkGraphError> {
        hand_over(self, move |store| {
            answered(store.list_attention_bounded(filter, limit))
        })
        .await
    }

    async fn list_attention_matching_bounded(
        &self,
        filter: AttentionListRequest,
        observed_at: DateTime<Utc>,
        limit: usize,
    ) -> Result<Vec<WorkAttentionBinding>, WorkGraphError> {
        hand_over(self, move |store| {
            answered(store.list_attention_matching_bounded(filter, observed_at, limit))
        })
        .await
    }

    async fn prune_terminal_attention(
        &self,
        filter: AttentionPruneRequest,
    ) -> Result<u64, WorkGraphError> {
        hand_over(self, move |store| {
            answered(store.prune_terminal_attention(filter))
        })
        .await
    }

    async fn read_attention_weighing(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        turn_starts_enabled: bool,
    ) -> Result<AttentionWeighingReading, WorkGraphError> {
        let realm_id = realm_id.to_owned();
        let namespace = namespace.clone();
        let binding_id = binding_id.clone();
        hand_over(self, move |store| {
            answered(store.read_attention_weighing(
                &realm_id,
                &namespace,
                &binding_id,
                turn_starts_enabled,
            ))
        })
        .await
    }

    async fn read_attention_incomplete_ends(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<AttentionIncompleteEndsView, WorkGraphError> {
        let realm_id = realm_id.to_owned();
        let namespace = namespace.clone();
        hand_over(self, move |store| {
            answered(store.read_attention_incomplete_ends(&realm_id, &namespace))
        })
        .await
    }

    async fn insert_edge(
        &self,
        edge: WorkEdge,
        event: WorkGraphEvent,
    ) -> Result<WorkEdge, WorkGraphError> {
        hand_over(self, move |store| answered(store.insert_edge(edge, event))).await
    }

    async fn insert_edge_validated(
        &self,
        edge: WorkEdge,
        event: WorkGraphEvent,
    ) -> Result<WorkEdge, WorkGraphError> {
        hand_over(self, move |store| {
            answered(store.insert_edge_validated(edge, event))
        })
        .await
    }

    async fn list_edges(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<Vec<WorkEdge>, WorkGraphError> {
        let realm_id = realm_id.to_owned();
        let namespace = namespace.clone();
        hand_over(self, move |store| {
            answered(store.list_edges(&realm_id, &namespace))
        })
        .await
    }

    async fn list_edges_bounded(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        limit: usize,
    ) -> Result<Vec<WorkEdge>, WorkGraphError> {
        let realm_id = realm_id.to_owned();
        let namespace = namespace.clone();
        hand_over(self, move |store| {
            answered(store.list_edges_bounded(&realm_id, &namespace, limit))
        })
        .await
    }

    async fn list_events(
        &self,
        filter: WorkGraphEventFilter,
    ) -> Result<Vec<WorkGraphEvent>, WorkGraphError> {
        hand_over(self, move |store| answered(store.list_events(filter))).await
    }

    async fn list_public_events(
        &self,
        filter: WorkGraphEventFilter,
    ) -> Result<Vec<WorkGraphEvent>, WorkGraphError> {
        hand_over(self, move |store| {
            answered(store.list_public_events(filter))
        })
        .await
    }

    async fn latest_event_seq(
        &self,
        filter: WorkGraphEventFilter,
    ) -> Result<Option<i64>, WorkGraphError> {
        hand_over(self, move |store| answered(store.latest_event_seq(filter))).await
    }

    fn attention_weighing_ledger(
        &self,
    ) -> Option<crate::attention_turn_start::AttentionLedgerHandle<'_>> {
        Some(crate::attention_turn_start::AttentionLedgerHandle::new(
            self,
        ))
    }

    async fn list_public_events_for_reader(
        &self,
        filter: WorkGraphEventFilter,
        reader: &crate::WorkGraphAudienceGrant,
    ) -> Result<Vec<WorkGraphEvent>, WorkGraphError> {
        let reader = reader.clone();
        hand_over(self, move |store| {
            answered(store.list_public_events_for_reader(filter, &reader))
        })
        .await
    }

    async fn latest_event_seq_for_reader(
        &self,
        filter: WorkGraphEventFilter,
        reader: &crate::WorkGraphAudienceGrant,
    ) -> Result<Option<i64>, WorkGraphError> {
        let reader = reader.clone();
        hand_over(self, move |store| {
            answered(store.latest_event_seq_for_reader(filter, &reader))
        })
        .await
    }

    async fn reader_is_given_item(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        id: &WorkItemId,
        reader: &crate::WorkGraphAudienceGrant,
    ) -> Result<bool, WorkGraphError> {
        let realm_id = realm_id.to_owned();
        let namespace = namespace.clone();
        let id = id.clone();
        let reader = reader.clone();
        hand_over(self, move |store| {
            answered(store.reader_is_given_item(&realm_id, &namespace, &id, &reader))
        })
        .await
    }

    async fn item_audiences(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        id: &WorkItemId,
    ) -> Result<Option<std::collections::BTreeSet<crate::WorkAudience>>, WorkGraphError> {
        let realm_id = realm_id.to_owned();
        let namespace = namespace.clone();
        let id = id.clone();
        hand_over(self, move |store| {
            answered(store.item_audiences(&realm_id, &namespace, &id))
        })
        .await
    }

    async fn item_close_event(
        &self,
        work: &WorkItemRef,
        revision: u64,
    ) -> Result<Option<WorkGraphEvent>, WorkGraphError> {
        let work = work.clone();
        hand_over(self, move |store| {
            answered(store.item_close_event(&work, revision))
        })
        .await
    }

    async fn item_revision_event_seq(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        item_id: &WorkItemId,
        revision: u64,
    ) -> Result<Option<i64>, WorkGraphError> {
        let realm_id = realm_id.to_owned();
        let namespace = namespace.clone();
        let item_id = item_id.clone();
        hand_over(self, move |store| {
            answered(store.item_revision_event_seq(&realm_id, &namespace, &item_id, revision))
        })
        .await
    }

    async fn list_edges_touching(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        item_ids: &[WorkItemId],
    ) -> Result<Vec<WorkEdge>, WorkGraphError> {
        let realm_id = realm_id.to_owned();
        let namespace = namespace.clone();
        let item_ids = item_ids.to_vec();
        hand_over(self, move |store| {
            answered(store.list_edges_touching(&realm_id, &namespace, &item_ids))
        })
        .await
    }

    async fn commit_order_step(
        &self,
        step: WorkOrderStepCommit,
    ) -> Result<WorkOrderStepOutcome, WorkGraphError> {
        hand_over(self, move |store| answered(store.commit_order_step(step))).await
    }

    fn holds_order_steps(&self) -> bool {
        OnThisThread(self).holds_order_steps()
    }

    async fn commit_order_step_while(
        &self,
        step: WorkOrderStepCommit,
        hold: &dyn crate::order_hold::WorkOrderCommitHold,
    ) -> Result<crate::order_hold::WorkOrderHeldStepOutcome, WorkGraphError> {
        OnThisThread(self).commit_order_step_while(step, hold).await
    }

    async fn commit_order_step_held(
        &self,
        step: WorkOrderStepCommit,
        hold: Arc<dyn crate::order_hold::WorkOrderCommitHold>,
    ) -> Result<crate::order_hold::WorkOrderHeldStepOutcome, WorkGraphError> {
        hand_over(self, move |store| {
            answered(store.commit_order_step_held(step, hold))
        })
        .await
    }

    async fn visit_order_subject_held(
        &self,
        scope: crate::WorkOrderScope,
        id: WorkOrderId,
        reader: crate::WorkGraphAudienceGrant,
        visit: crate::WorkOrderSubjectVisit,
    ) -> Result<bool, WorkGraphError> {
        hand_over(self, move |store| {
            answered(store.visit_order_subject_held(scope, id, reader, visit))
        })
        .await
    }

    async fn get_order(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        id: &WorkOrderId,
    ) -> Result<Option<WorkOrder>, WorkGraphError> {
        let realm_id = realm_id.to_owned();
        let namespace = namespace.clone();
        let id = id.clone();
        hand_over(self, move |store| {
            answered(store.get_order(&realm_id, &namespace, &id))
        })
        .await
    }

    async fn get_order_input(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        caller: &WorkOrderParty,
        key: &WorkAdmissionKey,
    ) -> Result<Option<WorkOrderReceipt>, WorkGraphError> {
        let realm_id = realm_id.to_owned();
        let namespace = namespace.clone();
        let caller = caller.clone();
        let key = key.clone();
        hand_over(self, move |store| {
            answered(store.get_order_input(&realm_id, &namespace, &caller, &key))
        })
        .await
    }

    async fn list_orders(&self, query: WorkOrderQuery) -> Result<Vec<WorkOrder>, WorkGraphError> {
        hand_over(self, move |store| answered(store.list_orders(query))).await
    }

    async fn list_order_events(
        &self,
        query: WorkOrderEventQuery,
    ) -> Result<Vec<WorkOrderEvent>, WorkGraphError> {
        hand_over(self, move |store| answered(store.list_order_events(query))).await
    }

    fn attributed(&self) -> Option<&dyn WorkGraphAttributedStore> {
        Some(self)
    }
}

#[cfg(test)]
mod rows {
    /// What holds every operation of the view to its first poll in the
    /// rows of this library: where the product build parks its thread until
    /// the operation's wake, a test build fails the row that made the call.
    /// Every call those rows make on a SQLite store is driven through it.
    #[test]
    fn an_operation_that_is_not_answered_at_its_first_poll_fails_the_row_that_made_the_call() {
        let driven = std::panic::catch_unwind(|| super::answered(std::future::pending::<()>()));
        assert!(driven.is_err(), "the operation waited and its row went on");
    }

    /// A panic inside an operation is the caller's panic: it is carried
    /// from the blocking thread and raised again where the call was made,
    /// as it was raised there while the operation ran on the caller's
    /// thread. It is not answered as an error of the store.
    #[tokio::test]
    #[allow(clippy::expect_used, clippy::panic)]
    async fn a_panic_inside_an_operation_is_raised_in_the_caller() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = super::SqliteWorkGraphStore::open(dir.path().join("workgraph.sqlite3"))
            .expect("the store opens");
        let caller = tokio::spawn(async move {
            super::hand_over(&store, |_view| -> Result<(), super::WorkGraphError> {
                panic!("inside an operation")
            })
            .await
        });
        let ended = caller
            .await
            .expect_err("the caller is answered nothing: it ends by the panic");
        assert!(ended.is_panic(), "{ended:?}");
        assert_eq!(
            ended.into_panic().downcast_ref::<&str>(),
            Some(&"inside an operation"),
            "the operation's own panic"
        );
    }
}
