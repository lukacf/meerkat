#![allow(dead_code)]

//! A host's own work store, as one written before item targets existed.

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use meerkat_workgraph::{
    AttentionListRequest, MemoryWorkGraphStore, WorkAttentionBinding, WorkEdge, WorkGraphError,
    WorkGraphEvent, WorkGraphEventFilter, WorkGraphStore, WorkGraphStoreKind, WorkItem,
    WorkItemFilter, WorkItemId, WorkNamespace,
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
