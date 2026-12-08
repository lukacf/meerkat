//! What a write of one item reads of the other items of its realm.
//!
//! A write judges the item it writes by the items an edge joins to it: its
//! blockers and its children, the parents it is a child of where it closes,
//! and for a new edge the items that can be reached from the edge's ends.
//! An item that no edge joins to the write is nothing to it.
//!
//! The rows hold the SQLite store to that. An item the write is not joined
//! to is not decoded by it: it does not add to what the write costs, and a
//! record of it that this build cannot decode does not fail the write.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::path::Path;
use std::sync::Arc;

use serde_json::json;

use crate::store::item_read_probe;
use crate::{
    CreateWorkItemRequest, SqliteWorkGraphStore, WorkGraphService, WorkItem, WorkNamespace,
};

fn service_over(path: &Path) -> WorkGraphService {
    let store = Arc::new(SqliteWorkGraphStore::open(path).expect("the store opens"));
    WorkGraphService::with_scope(store, "realm", WorkNamespace::default())
}

fn titled(title: &str) -> CreateWorkItemRequest {
    CreateWorkItemRequest {
        title: title.to_string(),
        ..Default::default()
    }
}

async fn created(service: &WorkGraphService, title: &str) -> WorkItem {
    service.create(titled(title)).await.expect("the create")
}

/// `count` items that are finished and joined to nothing.
async fn finished_and_unlinked(service: &WorkGraphService, count: usize) -> Vec<WorkItem> {
    let mut finished = Vec::new();
    for index in 0..count {
        let item = created(service, &format!("finished {index}")).await;
        finished.push(
            service
                .close(
                    serde_json::from_value(json!({
                        "id": item.id,
                        "expected_revision": item.revision,
                    }))
                    .expect("a close request"),
                )
                .await
                .expect("the close"),
        );
    }
    finished
}

/// One write, as a row reads it: what it answered and how many item rows
/// the store decoded for it.
#[derive(Debug, PartialEq, Eq)]
struct Write {
    kind: &'static str,
    answered: Result<(), String>,
    item_rows_decoded: usize,
}

/// The items of the writes of [`one_write_of_each_kind`]: none of them is
/// joined by an edge to another item of the realm.
struct OwnItems {
    updated: WorkItem,
    claimed: WorkItem,
    blocker: WorkItem,
    blocked: WorkItem,
    closing: WorkItem,
}

async fn own_items(service: &WorkGraphService) -> OwnItems {
    OwnItems {
        updated: created(service, "to be updated").await,
        claimed: created(service, "to be claimed").await,
        blocker: created(service, "a blocker").await,
        blocked: created(service, "blocked by it").await,
        closing: created(service, "to be closed").await,
    }
}

/// One write of each kind over `items` (the link joins two of them to each
/// other), each read with the item rows the store decoded for it.
async fn one_write_of_each_kind(service: &WorkGraphService, items: &OwnItems) -> Vec<Write> {
    let OwnItems {
        updated,
        claimed,
        blocker,
        blocked,
        closing,
    } = items;

    let mut writes = Vec::new();
    let mut record = |kind: &'static str, answered: Result<(), crate::WorkGraphError>| {
        writes.push(Write {
            kind,
            answered: answered.map_err(|error| error.to_string()),
            item_rows_decoded: item_read_probe::take(),
        });
    };

    let _ = item_read_probe::take();
    record(
        "create",
        service.create(titled("created")).await.map(|_| ()),
    );
    record(
        "update",
        service
            .update(
                serde_json::from_value(json!({
                    "id": updated.id,
                    "expected_revision": updated.revision,
                    "title": "updated",
                }))
                .expect("an update request"),
            )
            .await
            .map(|_| ()),
    );
    record(
        "claim",
        service
            .claim(
                serde_json::from_value(json!({
                    "id": claimed.id,
                    "expected_revision": claimed.revision,
                    "owner": { "key": { "kind": "label", "id": "a-worker" } },
                }))
                .expect("a claim request"),
            )
            .await
            .map(|_| ()),
    );
    record(
        "link",
        service
            .link(
                serde_json::from_value(json!({
                    "kind": "blocks",
                    "from_id": blocker.id,
                    "to_id": blocked.id,
                }))
                .expect("a link request"),
            )
            .await
            .map(|_| ()),
    );
    record(
        "close",
        service
            .close(
                serde_json::from_value(json!({
                    "id": closing.id,
                    "expected_revision": closing.revision,
                }))
                .expect("a close request"),
            )
            .await
            .map(|_| ()),
    );
    writes
}

/// What a write decodes does not grow with the finished work of its realm:
/// the same writes decode the same number of item rows beside five finished
/// items and beside forty.
#[tokio::test]
async fn a_write_decodes_no_item_it_is_not_joined_to() {
    let mut decoded = Vec::new();
    for finished in [5, 40] {
        let dir = tempfile::tempdir().expect("tempdir");
        let service = service_over(&dir.path().join("workgraph.sqlite3"));
        finished_and_unlinked(&service, finished).await;
        let items = own_items(&service).await;
        let writes = one_write_of_each_kind(&service, &items).await;
        for write in &writes {
            assert_eq!(write.answered, Ok(()), "{write:?}");
        }
        decoded.push(
            writes
                .into_iter()
                .map(|write| (write.kind, write.item_rows_decoded))
                .collect::<Vec<_>>(),
        );
    }
    assert_eq!(
        decoded[0], decoded[1],
        "beside five finished items, and beside forty"
    );
}

/// Rewrite the stored record of `item` so that this build cannot decode it:
/// the record of an item with a priority only a later release knows. Its
/// stored status is left as it is.
fn make_undecodable(path: &Path, item: &WorkItem) {
    let connection = rusqlite::Connection::open(path).expect("the row's own connection");
    let stored: String = connection
        .query_row(
            "SELECT item_json FROM workgraph_items WHERE item_id = ?1",
            [item.id.as_str()],
            |row| row.get(0),
        )
        .expect("the stored record");
    let mut record: serde_json::Value = serde_json::from_str(&stored).expect("a JSON record");
    record["priority"] = json!("a_priority_of_a_later_release");
    assert_eq!(
        connection
            .execute(
                "UPDATE workgraph_items SET item_json = ?1 WHERE item_id = ?2",
                rusqlite::params![record.to_string(), item.id.as_str()],
            )
            .expect("the rewrite"),
        1
    );
}

/// A finished item that this build cannot decode, joined to nothing, fails
/// no write of another item. A read of that item itself still says that it
/// cannot be read.
#[tokio::test]
async fn an_item_that_cannot_be_decoded_fails_no_write_it_is_not_joined_to() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("workgraph.sqlite3");
    let service = service_over(&path);
    let finished = finished_and_unlinked(&service, 1).await;
    // The items of the writes are made first: one of them stays open, so
    // the close below does not end the work of the namespace.
    let items = own_items(&service).await;
    make_undecodable(&path, &finished[0]);

    assert!(
        service
            .get(None, None, finished[0].id.clone())
            .await
            .is_err(),
        "the item itself does not read"
    );
    for write in one_write_of_each_kind(&service, &items).await {
        assert_eq!(write.answered, Ok(()), "{write:?}");
    }
}
