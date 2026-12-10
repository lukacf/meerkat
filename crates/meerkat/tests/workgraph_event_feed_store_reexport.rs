//! A store of a host's own, written against the facade alone, takes the
//! attributed face of the WorkGraph event feed and bounds its own reads.
//!
//! The facade re-exports the face (`WorkGraphAttributedStore`) and what its
//! bounded read answers (`WorkGraphEventRecordsRead`). This file names
//! WorkGraph items through `meerkat` only, so it compiles only while every
//! type in the face's methods, the provided one included, can be named
//! there; its row holds an override of the provided read to what the trait
//! asks of one.

#![cfg(all(feature = "workgraph", not(target_arch = "wasm32")))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use meerkat::{
    CreateWorkItemRequest, MemoryWorkGraphStore, WorkGraphAttributedStore, WorkGraphAudienceGrant,
    WorkGraphError, WorkGraphEventFilter, WorkGraphEventRecord, WorkGraphEventRecordsRead,
    WorkGraphService, WorkGraphStore, WorkNamespace, WorkOwnerKey,
};

/// What this store counts as the size of one event it holds.
const EVENT_BYTES: usize = 100;

/// The attributed face of a host's own store. It keeps its events in a
/// built-in store and bounds its reads by its own measure of an event.
struct HostFace {
    events: Arc<dyn WorkGraphStore>,
    bounded_reads: AtomicUsize,
}

impl HostFace {
    fn kept(&self) -> &dyn WorkGraphAttributedStore {
        self.events
            .attributed()
            .expect("the memory store records who wrote an event")
    }
}

#[async_trait]
impl WorkGraphAttributedStore for HostFace {
    fn for_actor(&self, actor: WorkOwnerKey) -> Arc<dyn WorkGraphStore> {
        self.kept().for_actor(actor)
    }

    fn actor(&self) -> Option<&WorkOwnerKey> {
        None
    }

    async fn list_public_event_records(
        &self,
        filter: WorkGraphEventFilter,
    ) -> Result<Vec<WorkGraphEventRecord>, WorkGraphError> {
        self.kept().list_public_event_records(filter).await
    }

    async fn list_public_event_records_for_reader(
        &self,
        filter: WorkGraphEventFilter,
        reader: &WorkGraphAudienceGrant,
    ) -> Result<Vec<WorkGraphEventRecord>, WorkGraphError> {
        self.kept()
            .list_public_event_records_for_reader(filter, reader)
            .await
    }

    /// The override: the read ends at the filter's limit, or with the
    /// record that reaches `max_bytes` by this store's measure, and says
    /// that the ledger may go on behind its last record in both cases.
    async fn read_public_event_records_for_reader(
        &self,
        filter: WorkGraphEventFilter,
        max_bytes: usize,
        reader: &WorkGraphAudienceGrant,
    ) -> Result<WorkGraphEventRecordsRead, WorkGraphError> {
        self.bounded_reads.fetch_add(1, Ordering::SeqCst);
        let limit = filter.limit.unwrap_or(usize::MAX);
        let listed = self
            .list_public_event_records_for_reader(filter, reader)
            .await?;
        let as_long_as_its_limit = listed.len() >= limit;
        let mut records = Vec::new();
        let mut bytes = 0_usize;
        let mut ended_at_its_bytes = false;
        for record in listed {
            bytes = bytes.saturating_add(EVENT_BYTES);
            records.push(record);
            if bytes >= max_bytes {
                ended_at_its_bytes = true;
                break;
            }
        }
        let continues_after = if ended_at_its_bytes || as_long_as_its_limit {
            records.last().and_then(|record| record.event.seq)
        } else {
            None
        };
        Ok(WorkGraphEventRecordsRead::new(
            records,
            bytes,
            continues_after,
        ))
    }
}

fn the_ledger_after(after_seq: Option<i64>) -> WorkGraphEventFilter {
    WorkGraphEventFilter {
        realm_id: Some("default".to_string()),
        namespace: Some(WorkNamespace::default()),
        all_namespaces: false,
        after_seq,
        limit: Some(10),
    }
}

/// A STORE WRITTEN AGAINST THE FACADE OVERRIDES THE BOUNDED READ. Three
/// events, read two events' worth of bytes at a time through the face as a
/// trait object: the first read holds two events, reports their size and
/// goes on after its last record; the read from there holds the third and
/// ends the ledger. Both are the override's answers, which the provided
/// read (bounded by the limit alone, no size) would not give.
#[tokio::test]
async fn a_store_written_against_the_facade_bounds_its_own_event_reads() {
    let events: Arc<dyn WorkGraphStore> = Arc::new(MemoryWorkGraphStore::new());
    let service = WorkGraphService::new(Arc::clone(&events));
    for title in ["one", "two", "three"] {
        service
            .create(CreateWorkItemRequest {
                title: title.to_string(),
                ..Default::default()
            })
            .await
            .expect("an item");
    }
    let host = HostFace {
        events,
        bounded_reads: AtomicUsize::new(0),
    };
    let face: &dyn WorkGraphAttributedStore = &host;
    let reader = WorkGraphAudienceGrant::host();
    let ledger = face
        .list_public_event_records(the_ledger_after(None))
        .await
        .expect("the ledger")
        .iter()
        .map(|record| record.event.seq.expect("an event of the memory store"))
        .collect::<Vec<_>>();
    assert_eq!(ledger.len(), 3, "one event for each item: {ledger:?}");

    let first: WorkGraphEventRecordsRead = face
        .read_public_event_records_for_reader(the_ledger_after(None), 2 * EVENT_BYTES, &reader)
        .await
        .expect("the first read");
    assert_eq!(
        (
            first
                .records
                .iter()
                .map(|record| record.event.seq)
                .collect::<Vec<_>>(),
            first.bytes,
            first.continues_after,
        ),
        (
            vec![Some(ledger[0]), Some(ledger[1])],
            2 * EVENT_BYTES,
            Some(ledger[1]),
        ),
        "a read that reaches its bytes ends there, says its size and goes on after its last \
         record"
    );

    let rest = face
        .read_public_event_records_for_reader(
            the_ledger_after(first.continues_after),
            2 * EVENT_BYTES,
            &reader,
        )
        .await
        .expect("the read from there");
    assert_eq!(
        (
            rest.records
                .iter()
                .map(|record| record.event.seq)
                .collect::<Vec<_>>(),
            rest.bytes,
            rest.continues_after,
        ),
        (vec![Some(ledger[2])], EVENT_BYTES, None),
        "a read short of its limit and of its bytes is the ledger's end"
    );
    assert_eq!(
        host.bounded_reads.load(Ordering::SeqCst),
        2,
        "both reads were the store's own"
    );
}
