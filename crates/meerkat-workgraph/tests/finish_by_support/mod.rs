#![allow(dead_code)]

//! A host's own work store, as one written before item targets existed.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use meerkat_workgraph::{
    AttentionListRequest, MemoryWorkGraphStore, WorkAttentionBinding, WorkAttentionBindingId,
    WorkEdge, WorkGraphError, WorkGraphEvent, WorkGraphEventFilter, WorkGraphNamespaceRead,
    WorkGraphStore, WorkGraphStoreKind, WorkItem, WorkItemFilter, WorkItemId, WorkItemRef,
    WorkItemTargets, WorkItemTargetsUpdate, WorkNamespace,
};

/// A store that implements what the trait requires and nothing more: the
/// provided methods for targets are the trait's own.
pub struct HostStore {
    pub inner: MemoryWorkGraphStore,
}

/// A fresh [`HostStore`] behind the trait.
pub fn host_store() -> Arc<dyn WorkGraphStore> {
    Arc::new(HostStore {
        inner: MemoryWorkGraphStore::new(),
    })
}

#[async_trait]
impl WorkGraphStore for HostStore {
    fn kind(&self) -> WorkGraphStoreKind {
        WorkGraphStoreKind::Custom
    }

    async fn get_store_time_utc(&self) -> Result<DateTime<Utc>, WorkGraphError> {
        self.inner.get_store_time_utc().await
    }

    async fn insert_item(
        &self,
        item: WorkItem,
        event: WorkGraphEvent,
    ) -> Result<WorkItem, WorkGraphError> {
        self.inner.insert_item(item, event).await
    }

    async fn update_item_cas(
        &self,
        item: WorkItem,
        expected_previous_revision: u64,
        event: WorkGraphEvent,
    ) -> Result<WorkItem, WorkGraphError> {
        self.inner
            .update_item_cas(item, expected_previous_revision, event)
            .await
    }

    async fn update_item_and_attention_cas(
        &self,
        item: WorkItem,
        expected_previous_revision: u64,
        item_event: WorkGraphEvent,
        attention_updates: Vec<(WorkAttentionBinding, u64, WorkGraphEvent)>,
    ) -> Result<WorkItem, WorkGraphError> {
        self.inner
            .update_item_and_attention_cas(
                item,
                expected_previous_revision,
                item_event,
                attention_updates,
            )
            .await
    }

    async fn get_item(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        id: &WorkItemId,
    ) -> Result<Option<WorkItem>, WorkGraphError> {
        self.inner.get_item(realm_id, namespace, id).await
    }

    async fn list_items(&self, filter: WorkItemFilter) -> Result<Vec<WorkItem>, WorkGraphError> {
        self.inner.list_items(filter).await
    }

    async fn list_attention_matching_bounded(
        &self,
        filter: AttentionListRequest,
        observed_at: DateTime<Utc>,
        limit: usize,
    ) -> Result<Vec<WorkAttentionBinding>, WorkGraphError> {
        self.inner
            .list_attention_matching_bounded(filter, observed_at, limit)
            .await
    }

    async fn insert_edge(
        &self,
        edge: WorkEdge,
        event: WorkGraphEvent,
    ) -> Result<WorkEdge, WorkGraphError> {
        self.inner.insert_edge(edge, event).await
    }

    async fn list_edges(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<Vec<WorkEdge>, WorkGraphError> {
        self.inner.list_edges(realm_id, namespace).await
    }

    async fn list_events(
        &self,
        filter: WorkGraphEventFilter,
    ) -> Result<Vec<WorkGraphEvent>, WorkGraphError> {
        self.inner.list_events(filter).await
    }
}

/// A write that lands between an item read and the read of its targets.
pub type WriteBetween = Pin<Box<dyn Future<Output = ()> + Send>>;

/// A view of a store that forwards every read to it, and holds the read of
/// targets alone ([`WorkGraphStore::read_item_targets`], the second read of
/// a view made by two) until a write of the row's has landed.
///
/// A view that the store answers from one read never asks that second read,
/// so nothing can land between its item and its targets.
///
/// It also forwards the two writes of an item's update (the released one
/// and the one that applies targets in the same write), and it can be told
/// to fail the read of targets alone: a write that answers from itself is
/// then answered, and one that reads the targets after its commit is not.
pub struct HeldSecondRead {
    inner: Arc<dyn WorkGraphStore>,
    between: tokio::sync::Mutex<Option<WriteBetween>>,
    before_update: tokio::sync::Mutex<Option<WriteBetween>>,
    second_reads: AtomicUsize,
    second_reads_fail: AtomicBool,
}

impl HeldSecondRead {
    pub fn over(inner: Arc<dyn WorkGraphStore>) -> Arc<Self> {
        Arc::new(Self {
            inner,
            between: tokio::sync::Mutex::new(None),
            before_update: tokio::sync::Mutex::new(None),
            second_reads: AtomicUsize::new(0),
            second_reads_fail: AtomicBool::new(false),
        })
    }

    /// The write that lands when the next read of targets alone is asked.
    pub async fn land_between(&self, write: WriteBetween) {
        *self.between.lock().await = Some(write);
    }

    /// The write that lands when the next update of an item is asked of the
    /// store, before that update reaches it: after the service read the item
    /// and before its own write.
    pub async fn land_before_update(&self, write: WriteBetween) {
        *self.before_update.lock().await = Some(write);
    }

    async fn landed_before_update(&self) {
        let write = self.before_update.lock().await.take();
        if let Some(write) = write {
            write.await;
        }
    }

    /// From now on a read of targets alone is counted and then fails.
    pub fn fail_second_reads(&self) {
        self.second_reads_fail.store(true, Ordering::SeqCst);
    }

    /// How many reads of targets alone were asked.
    pub fn second_reads(&self) -> usize {
        self.second_reads.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl WorkGraphStore for HeldSecondRead {
    fn kind(&self) -> WorkGraphStoreKind {
        self.inner.kind()
    }

    // The store behind this one is told what the host states of the
    // ledger, as a store that wraps another forwards it.
    fn attention_ledger_host_stated(
        &self,
        statement: &meerkat_workgraph::AttentionLedgerHostStart,
    ) {
        self.inner.attention_ledger_host_stated(statement);
    }

    async fn get_store_time_utc(&self) -> Result<DateTime<Utc>, WorkGraphError> {
        self.inner.get_store_time_utc().await
    }

    async fn insert_item(
        &self,
        item: WorkItem,
        event: WorkGraphEvent,
    ) -> Result<WorkItem, WorkGraphError> {
        self.inner.insert_item(item, event).await
    }

    async fn update_item_cas(
        &self,
        item: WorkItem,
        expected_previous_revision: u64,
        event: WorkGraphEvent,
    ) -> Result<WorkItem, WorkGraphError> {
        self.landed_before_update().await;
        self.inner
            .update_item_cas(item, expected_previous_revision, event)
            .await
    }

    async fn update_item_and_attention_cas(
        &self,
        item: WorkItem,
        expected_previous_revision: u64,
        item_event: WorkGraphEvent,
        attention_updates: Vec<(WorkAttentionBinding, u64, WorkGraphEvent)>,
    ) -> Result<WorkItem, WorkGraphError> {
        self.inner
            .update_item_and_attention_cas(
                item,
                expected_previous_revision,
                item_event,
                attention_updates,
            )
            .await
    }

    async fn get_item(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        id: &WorkItemId,
    ) -> Result<Option<WorkItem>, WorkGraphError> {
        self.inner.get_item(realm_id, namespace, id).await
    }

    async fn list_items(&self, filter: WorkItemFilter) -> Result<Vec<WorkItem>, WorkGraphError> {
        self.inner.list_items(filter).await
    }

    async fn read_namespace_graph(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<(DateTime<Utc>, Vec<WorkItem>, Vec<WorkEdge>), WorkGraphError> {
        self.inner.read_namespace_graph(realm_id, namespace).await
    }

    async fn read_namespace_snapshot(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<WorkGraphNamespaceRead, WorkGraphError> {
        self.inner
            .read_namespace_snapshot(realm_id, namespace)
            .await
    }

    async fn get_attention(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
    ) -> Result<Option<WorkAttentionBinding>, WorkGraphError> {
        self.inner
            .get_attention(realm_id, namespace, binding_id)
            .await
    }

    async fn list_attention_matching_bounded(
        &self,
        filter: AttentionListRequest,
        observed_at: DateTime<Utc>,
        limit: usize,
    ) -> Result<Vec<WorkAttentionBinding>, WorkGraphError> {
        self.inner
            .list_attention_matching_bounded(filter, observed_at, limit)
            .await
    }

    async fn insert_edge(
        &self,
        edge: WorkEdge,
        event: WorkGraphEvent,
    ) -> Result<WorkEdge, WorkGraphError> {
        self.inner.insert_edge(edge, event).await
    }

    async fn list_edges(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<Vec<WorkEdge>, WorkGraphError> {
        self.inner.list_edges(realm_id, namespace).await
    }

    async fn list_events(
        &self,
        filter: WorkGraphEventFilter,
    ) -> Result<Vec<WorkGraphEvent>, WorkGraphError> {
        self.inner.list_events(filter).await
    }

    async fn latest_event_seq(
        &self,
        filter: WorkGraphEventFilter,
    ) -> Result<Option<i64>, WorkGraphError> {
        self.inner.latest_event_seq(filter).await
    }

    fn keeps_item_targets(&self) -> bool {
        self.inner.keeps_item_targets()
    }

    async fn read_item_targets(
        &self,
        items: &[WorkItemRef],
    ) -> Result<Vec<WorkItemTargets>, WorkGraphError> {
        self.second_reads.fetch_add(1, Ordering::SeqCst);
        let between = self.between.lock().await.take();
        if let Some(write) = between {
            write.await;
        }
        if self.second_reads_fail.load(Ordering::SeqCst) {
            return Err(WorkGraphError::Store(
                "this view cannot read targets alone".to_string(),
            ));
        }
        self.inner.read_item_targets(items).await
    }

    async fn update_item_with_targets_cas(
        &self,
        item: WorkItem,
        expected_previous_revision: u64,
        event: WorkGraphEvent,
        targets: WorkItemTargetsUpdate,
    ) -> Result<(WorkItem, WorkItemTargets), WorkGraphError> {
        self.landed_before_update().await;
        self.inner
            .update_item_with_targets_cas(item, expected_previous_revision, event, targets)
            .await
    }

    async fn get_item_with_targets(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        id: &WorkItemId,
    ) -> Result<Option<(WorkItem, WorkItemTargets)>, WorkGraphError> {
        self.inner
            .get_item_with_targets(realm_id, namespace, id)
            .await
    }

    async fn list_items_with_targets(
        &self,
        filter: WorkItemFilter,
    ) -> Result<(Vec<WorkItem>, Vec<WorkItemTargets>), WorkGraphError> {
        self.inner.list_items_with_targets(filter).await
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
        self.inner
            .read_namespace_graph_with_targets(realm_id, namespace)
            .await
    }

    async fn read_namespace_snapshot_with_targets(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<(WorkGraphNamespaceRead, Vec<WorkItemTargets>), WorkGraphError> {
        self.inner
            .read_namespace_snapshot_with_targets(realm_id, namespace)
            .await
    }
}
