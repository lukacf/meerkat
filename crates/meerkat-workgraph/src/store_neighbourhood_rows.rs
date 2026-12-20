//! What a write of one item reads of the other items of its realm.
//!
//! A write judges the item it writes by the items an edge joins to it: its
//! blockers and its children, and, where it closes the item, its parents
//! and dependents with their own blockers and children. Of the rest of its
//! namespace it asks one thing, and only where it makes its own item
//! terminal: whether any other item is not. An item that no edge joins to
//! the write is nothing more to it.
//!
//! The rows hold the SQLite store to that. An item the write is not joined
//! to is not decoded by it: it does not add to what the write costs, and a
//! record of it that this build cannot decode does not fail the write. An
//! edge the write does not touch is not decoded either. What the write is
//! joined to still decides it: a joined item or edge that cannot be decoded
//! fails the write as it did, a joined item in an earlier record form is
//! read as it was, and the facts a write records are the facts the Memory
//! store records for the same writes, which reads everything it holds. The
//! parent join, which closes a parent for a child of it, reads what a close
//! reads and judges the parent's own parent.
//!
//! The one question about the rest of the namespace is held to the same. A
//! record that cannot be read does not fail it while an open item answers
//! it: the close beside open work is made, and does not say that the
//! namespace is done. Where no open item is left, the answer would have to
//! stand on that record, and the close fails and writes nothing. A close
//! that is joined to an open item does not ask the question at all: what it
//! decodes does not grow with the items finished since that open item was
//! last written.
//!
//! A new edge is not among the writes of these rows: it is judged by what
//! can be reached from its ends, and its write still reads its namespace.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use chrono::{DateTime, Duration, Utc};
use serde_json::json;

use crate::store::item_read_probe;
use crate::{
    CreateWorkItemRequest, FailedChildJoinPolicy, MemoryWorkGraphStore, ObserveReadinessRequest,
    SqliteWorkGraphStore, WorkAdmissionKey, WorkGraphError, WorkGraphEventFilter,
    WorkGraphEventKind, WorkGraphFact, WorkGraphService, WorkGraphStore, WorkItem, WorkItemFilter,
    WorkItemId, WorkNamespace,
};

fn service_over(path: &Path) -> WorkGraphService {
    let store = Arc::new(SqliteWorkGraphStore::open(path).expect("the store opens"));
    WorkGraphService::with_scope(store, "realm", WorkNamespace::default())
}

fn service_in_memory() -> WorkGraphService {
    WorkGraphService::with_scope(
        Arc::new(MemoryWorkGraphStore::new()),
        "realm",
        WorkNamespace::default(),
    )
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

/// The item as the store holds it now.
async fn stored(service: &WorkGraphService, item: &WorkItem) -> WorkItem {
    service
        .get(None, None, item.id.clone())
        .await
        .expect("the item")
}

/// Close `item`, read at its stored revision, with `status`.
async fn closed_as(
    service: &WorkGraphService,
    item: &WorkItem,
    status: &str,
) -> Result<WorkItem, WorkGraphError> {
    let item = stored(service, item).await;
    service
        .close(
            serde_json::from_value(json!({
                "id": item.id,
                "expected_revision": item.revision,
                "status": status,
            }))
            .expect("a close request"),
        )
        .await
}

/// Claim `item`, read at its stored revision, for a worker.
async fn claimed(service: &WorkGraphService, item: &WorkItem) -> Result<WorkItem, WorkGraphError> {
    let item = stored(service, item).await;
    service
        .claim(
            serde_json::from_value(json!({
                "id": item.id,
                "expected_revision": item.revision,
                "owner": { "key": { "kind": "label", "id": "a-worker" } },
            }))
            .expect("a claim request"),
        )
        .await
}

/// Retitle `item`, read at its stored revision.
async fn retitled(service: &WorkGraphService, item: &WorkItem) -> Result<WorkItem, WorkGraphError> {
    let item = stored(service, item).await;
    service
        .update(
            serde_json::from_value(json!({
                "id": item.id,
                "expected_revision": item.revision,
                "title": format!("{}, again", item.title),
            }))
            .expect("an update request"),
        )
        .await
}

/// Join `from` to `to` by an edge of `kind` ("parent": `from` is a child of
/// `to`; "blocks": `from` blocks `to`).
async fn linked(service: &WorkGraphService, kind: &str, from: &WorkItem, to: &WorkItem) {
    service
        .link(
            serde_json::from_value(json!({
                "kind": kind,
                "from_id": from.id,
                "to_id": to.id,
            }))
            .expect("a link request"),
        )
        .await
        .expect("the link");
}

/// `count` items that are finished and joined to nothing.
async fn finished_and_unlinked(service: &WorkGraphService, count: usize) -> Vec<WorkItem> {
    let mut finished = Vec::new();
    for index in 0..count {
        let item = created(service, &format!("finished {index}")).await;
        finished.push(
            closed_as(service, &item, "completed")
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

/// The items of the writes of [`one_write_of_each_kind`]. None of them is
/// joined by an edge to an item outside this set: the child and its parent
/// are joined to each other.
struct OwnItems {
    updated: WorkItem,
    claimed: WorkItem,
    /// Not ready before `gate`.
    gated: WorkItem,
    gate: DateTime<Utc>,
    closing: WorkItem,
    /// A child whose failure fails its parent.
    failing_child: WorkItem,
}

async fn own_items(service: &WorkGraphService) -> OwnItems {
    let gate = Utc::now() + Duration::hours(1);
    let mut gated = titled("not ready yet");
    gated.not_before = Some(gate);
    let mut parent = titled("a parent that fails with a child");
    parent.failed_child_join_policy = FailedChildJoinPolicy::Propagate;
    let parent = service.create(parent).await.expect("the parent");
    let failing_child = created(service, "a child that fails").await;
    linked(service, "parent", &failing_child, &parent).await;
    OwnItems {
        updated: created(service, "to be updated").await,
        claimed: created(service, "to be claimed").await,
        gated: service.create(gated).await.expect("the gated item"),
        gate,
        closing: created(service, "to be closed").await,
        failing_child,
    }
}

/// One item write of each kind over `items`, each read with the item rows
/// the store decoded for it: a create, a create under a key, the creation
/// of a goal, an update, a claim, an observation of readiness, a close, and
/// the close of a child whose failure closes its parent.
async fn one_write_of_each_kind(service: &WorkGraphService, items: &OwnItems) -> Vec<Write> {
    let mut writes = Vec::new();
    let mut record = |kind: &'static str, answered: Result<(), WorkGraphError>| {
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
        "create under a key",
        service
            .create_idempotent(
                WorkAdmissionKey::new("a-key").expect("a key"),
                titled("created under a key"),
            )
            .await
            .map(|_| ()),
    );
    record(
        "goal",
        service
            .create_goal(
                serde_json::from_value(json!({
                    "title": "a goal",
                    "target": {
                        "kind": "session",
                        "session_id": "019e63c2-0000-7000-8000-0000000000d1",
                    },
                    "mode": "pursue",
                }))
                .expect("a goal request"),
            )
            .await
            .map(|_| ()),
    );
    record(
        "update",
        retitled(service, &items.updated).await.map(|_| ()),
    );
    record("claim", claimed(service, &items.claimed).await.map(|_| ()));
    let gated = stored(service, &items.gated).await;
    let _ = item_read_probe::take();
    record(
        "readiness observation",
        service
            .observe_readiness(ObserveReadinessRequest {
                id: gated.id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: gated.revision,
                observed_at: items.gate,
            })
            .await
            .map(|_| ()),
    );
    let closing = stored(service, &items.closing).await;
    let _ = item_read_probe::take();
    record(
        "close",
        service
            .close(
                serde_json::from_value(json!({
                    "id": closing.id,
                    "expected_revision": closing.revision,
                    "status": "cancelled",
                }))
                .expect("a close request"),
            )
            .await
            .map(|_| ()),
    );
    let failing = stored(service, &items.failing_child).await;
    let _ = item_read_probe::take();
    record(
        "close of a child that fails its parent",
        service
            .close(
                serde_json::from_value(json!({
                    "id": failing.id,
                    "expected_revision": failing.revision,
                    "status": "failed",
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

/// The stored text of one row of `table`, found by `key` in `column`,
/// rewritten by `rewrite`.
fn rewrite_stored(
    path: &Path,
    (table, json_column, key_column, key): (&str, &str, &str, &str),
    rewrite: impl FnOnce(&mut serde_json::Value),
) {
    let connection = rusqlite::Connection::open(path).expect("the row's own connection");
    let stored: String = connection
        .query_row(
            &format!("SELECT {json_column} FROM {table} WHERE {key_column} = ?1"),
            [key],
            |row| row.get(0),
        )
        .expect("the stored record");
    let mut record: serde_json::Value = serde_json::from_str(&stored).expect("a JSON record");
    rewrite(&mut record);
    assert_eq!(
        connection
            .execute(
                &format!("UPDATE {table} SET {json_column} = ?1 WHERE {key_column} = ?2"),
                rusqlite::params![record.to_string(), key],
            )
            .expect("the rewrite"),
        1
    );
}

/// Rewrite the stored record of `item` so that this build cannot decode it:
/// the record of an item with a priority only a later release knows. Its
/// stored status is left as it is.
pub(crate) fn make_undecodable(path: &Path, item: &WorkItem) {
    rewrite_stored(
        path,
        ("workgraph_items", "item_json", "item_id", item.id.as_str()),
        |record| record["priority"] = json!("a_priority_of_a_later_release"),
    );
}

/// Rewrite the stored record of the edge that starts from `from` so that
/// this build cannot decode it: an edge of a kind only a later release
/// knows. The row's own columns are left as they are.
fn make_edge_undecodable(path: &Path, from: &WorkItem) {
    rewrite_stored(
        path,
        ("workgraph_edges", "edge_json", "from_id", from.id.as_str()),
        |record| record["kind"] = json!("a_kind_of_a_later_release"),
    );
}

/// Rewrite the stored record of `item` into a form an earlier release
/// wrote: without the policies that have a default.
fn make_earlier_form(path: &Path, item: &WorkItem) {
    rewrite_stored(
        path,
        ("workgraph_items", "item_json", "item_id", item.id.as_str()),
        |record| {
            let members = record.as_object_mut().expect("an item record");
            for later in [
                "completion_policy",
                "failed_child_join_policy",
                "cancelled_child_join_policy",
            ] {
                assert!(
                    members.remove(later).is_some(),
                    "the record this build writes holds `{later}`"
                );
            }
        },
    );
}

/// Rewrite the stored record of a finished `item` so that it still decodes
/// but the item machine cannot class it: its status is no longer the one
/// its machine state holds.
fn make_unclassifiable(path: &Path, item: &WorkItem) {
    rewrite_stored(
        path,
        ("workgraph_items", "item_json", "item_id", item.id.as_str()),
        |record| {
            assert_eq!(record["status"], json!("completed"), "a finished item");
            record["status"] = json!("failed");
        },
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
    // The items of the writes are made first: some of them stay open, so
    // no close below ends the work of the namespace.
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

/// An edge that this build cannot decode, between two finished items, fails
/// no write of an item it does not touch.
#[tokio::test]
async fn an_edge_that_cannot_be_decoded_fails_no_write_it_does_not_touch() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("workgraph.sqlite3");
    let service = service_over(&path);
    let before = created(&service, "done first").await;
    let after = created(&service, "done second").await;
    linked(&service, "blocks", &before, &after).await;
    for item in [&before, &after] {
        closed_as(&service, item, "completed")
            .await
            .expect("the close");
    }
    let items = own_items(&service).await;
    make_edge_undecodable(&path, &before);

    for write in one_write_of_each_kind(&service, &items).await {
        assert_eq!(write.answered, Ok(()), "{write:?}");
    }
}

/// What a write is joined to still decides it. A blocker, a child, and a
/// child of a parent the write's item is a child of, each fail the write
/// where their record cannot be decoded; and so does an edge that ends at
/// the written item.
#[tokio::test]
async fn what_cannot_be_decoded_fails_the_write_it_is_joined_to() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("workgraph.sqlite3");
    let service = service_over(&path);

    // A blocker of the written item.
    let blocker = created(&service, "a blocker").await;
    let blocked = created(&service, "blocked by it").await;
    linked(&service, "blocks", &blocker, &blocked).await;
    // A child of the written item.
    let parent = created(&service, "a parent").await;
    let child = created(&service, "its child").await;
    linked(&service, "parent", &child, &parent).await;
    // Two children of one parent: the close of one reads the other.
    let shared = created(&service, "a parent of two").await;
    let first = created(&service, "its first child").await;
    let second = created(&service, "its second child").await;
    linked(&service, "parent", &first, &shared).await;
    linked(&service, "parent", &second, &shared).await;
    // An edge that ends at the written item.
    let source = created(&service, "the start of an edge").await;
    let target = created(&service, "the end of an edge").await;
    linked(&service, "blocks", &source, &target).await;

    make_undecodable(&path, &blocker);
    make_undecodable(&path, &child);
    make_undecodable(&path, &first);
    make_edge_undecodable(&path, &source);

    for (what, answered) in [
        (
            "an update of an item whose blocker does not decode",
            retitled(&service, &blocked).await,
        ),
        (
            "a claim of an item whose blocker does not decode",
            claimed(&service, &blocked).await,
        ),
        (
            "an update of an item whose child does not decode",
            retitled(&service, &parent).await,
        ),
        (
            "the close of a child whose parent has a child that does not decode",
            closed_as(&service, &second, "completed").await,
        ),
        (
            "an update of an item an edge that does not decode ends at",
            retitled(&service, &target).await,
        ),
    ] {
        assert!(
            matches!(answered, Err(WorkGraphError::Store(_))),
            "{what}: {answered:?}"
        );
    }
}

/// A joined item whose record is in the form an earlier release wrote is
/// read as it was: a blocker in that form that is still open refuses the
/// claim of what it blocks, and one that is finished admits it. The one
/// question about the rest of the namespace reads such records too: a close
/// that ends the work of a namespace whose other items are in that form
/// says that the namespace is done.
#[tokio::test]
async fn a_joined_item_in_an_earlier_record_form_is_read_as_it_was() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("workgraph.sqlite3");
    let service = service_over(&path);
    let blocker = created(&service, "a blocker").await;
    let blocked = created(&service, "blocked by it").await;
    linked(&service, "blocks", &blocker, &blocked).await;

    make_earlier_form(&path, &blocker);
    assert!(
        claimed(&service, &blocked).await.is_err(),
        "an open blocker in the earlier form still blocks"
    );

    closed_as(&service, &blocker, "completed")
        .await
        .expect("the blocker is finished");
    make_earlier_form(&path, &blocker);
    claimed(&service, &blocked)
        .await
        .expect("a finished blocker in the earlier form admits the claim");

    closed_as(&service, &blocked, "completed")
        .await
        .expect("the last open item is closed");
    let events = service
        .events(WorkGraphEventFilter::default())
        .await
        .expect("the events");
    let last = events.last().expect("the last event");
    assert_eq!(last.kind, WorkGraphEventKind::Closed);
    assert!(
        last.facts
            .iter()
            .any(|fact| matches!(fact, WorkGraphFact::NamespaceTerminal { .. })),
        "the close that ends the work of the namespace says so: {:?}",
        last.facts
    );
}

/// The item of the file that the store's own order holds as written last.
fn written_last(path: &Path) -> String {
    rusqlite::Connection::open(path)
        .expect("the row's own connection")
        .query_row(
            "SELECT item_id FROM workgraph_items ORDER BY updated_at_utc DESC LIMIT 1",
            [],
            |row| row.get(0),
        )
        .expect("the item written last")
}

/// A record that cannot be read does not fail the one question about the
/// rest of the namespace while an open item answers it. A finished item
/// that this build cannot decode, joined to nothing and written after every
/// open item, is the first record the question meets: the close of another
/// item beside open work is made, and it does not say that the namespace is
/// done.
#[tokio::test]
async fn a_record_that_cannot_be_read_fails_no_close_beside_open_work() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("workgraph.sqlite3");
    let service = service_over(&path);
    let open = created(&service, "still open").await;
    let closing = created(&service, "to be closed").await;
    // Finished after both were made: the record written last.
    let finished = finished_and_unlinked(&service, 1).await;
    make_undecodable(&path, &finished[0]);
    assert_eq!(
        written_last(&path),
        finished[0].id.as_str(),
        "the record that cannot be read is met before every open item"
    );
    let open = stored(&service, &open).await;

    let closed = closed_as(&service, &closing, "completed")
        .await
        .expect("the close beside open work");
    assert_eq!(
        stored(&service, &closing).await.revision,
        closed.revision,
        "the close is stored"
    );
    let events = service
        .events(WorkGraphEventFilter::default())
        .await
        .expect("the events");
    let last = events.last().expect("the last event");
    assert_eq!(last.kind, WorkGraphEventKind::Closed);
    assert_eq!(last.item_id.as_ref(), Some(&closing.id));
    assert!(
        !last
            .facts
            .iter()
            .any(|fact| matches!(fact, WorkGraphFact::NamespaceTerminal { .. })),
        "an item is still open: {:?}",
        last.facts
    );
    assert_eq!(
        stored(&service, &open).await,
        open,
        "the open item is as it was"
    );
}

/// Where no open item is left to answer the question, a record that cannot
/// be read would have to: the close that would end the work of the
/// namespace fails, and it writes nothing. So it is whether that record is
/// the newest of the other items, with finished items that do read behind
/// it, or the oldest of them.
#[tokio::test]
async fn a_record_that_cannot_be_read_fails_the_close_that_would_end_the_work_of_its_namespace() {
    for newest in [true, false] {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("workgraph.sqlite3");
        let service = service_over(&path);
        let last_open = created(&service, "the last open item").await;
        let finished = finished_and_unlinked(&service, 3).await;
        make_undecodable(&path, if newest { &finished[2] } else { &finished[0] });
        if newest {
            assert_eq!(written_last(&path), finished[2].id.as_str());
        }
        let events = async || {
            service
                .events(WorkGraphEventFilter::default())
                .await
                .expect("the events")
                .len()
        };
        let events_before = events().await;
        let before = stored(&service, &last_open).await;

        let answered = closed_as(&service, &last_open, "completed").await;
        assert!(
            matches!(answered, Err(WorkGraphError::Store(_))),
            "newest: {newest}: {answered:?}"
        );
        assert_eq!(
            stored(&service, &last_open).await,
            before,
            "newest: {newest}: the item is as it was"
        );
        assert_eq!(
            events().await,
            events_before,
            "newest: {newest}: no event was recorded"
        );
    }
}

/// A record that still decodes but that the item machine cannot class is
/// held to the same as one that does not decode, also where it is joined to
/// the closed item. A parent is closed whose only child is such a record,
/// the record written last. Beside an open item the close is made and does
/// not say that the namespace is done; with no open item left it fails and
/// writes nothing.
#[tokio::test]
async fn a_joined_record_the_machine_cannot_class_is_held_to_the_same() {
    for open_beside in [true, false] {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("workgraph.sqlite3");
        let service = service_over(&path);
        // Written first, where there is one: every other record is newer.
        if open_beside {
            created(&service, "still open").await;
        }
        let parent = created(&service, "a parent").await;
        let child = created(&service, "its child").await;
        linked(&service, "parent", &child, &parent).await;
        let child = closed_as(&service, &child, "completed")
            .await
            .expect("the child is finished");
        make_unclassifiable(&path, &child);
        assert_eq!(written_last(&path), child.id.as_str());
        let events = async || {
            service
                .events(WorkGraphEventFilter::default())
                .await
                .expect("the events")
        };
        let events_before = events().await.len();
        let before = stored(&service, &parent).await;

        // A claim needs this child's join, even with other work open.
        let claim = claimed(&service, &parent).await;
        assert!(
            matches!(claim, Err(WorkGraphError::Store(_))),
            "a live claim needs the complete join: {claim:?}"
        );
        assert_eq!(stored(&service, &parent).await, before);
        assert_eq!(events().await.len(), events_before);

        let answered = closed_as(&service, &parent, "completed").await;
        if open_beside {
            answered.expect("the close beside open work");
            let events = events().await;
            let last = events.last().expect("the last event");
            assert!(!last.facts.iter().any(|fact| matches!(
                fact, WorkGraphFact::ItemReady { item_id, .. } if item_id == &parent.id
            )));
            assert_eq!(last.kind, WorkGraphEventKind::Closed);
            assert_eq!(last.item_id.as_ref(), Some(&parent.id));
            assert!(
                !last
                    .facts
                    .iter()
                    .any(|fact| matches!(fact, WorkGraphFact::NamespaceTerminal { .. })),
                "an item is still open: {:?}",
                last.facts
            );
        } else {
            assert!(
                matches!(answered, Err(WorkGraphError::Store(_))),
                "{answered:?}"
            );
            assert_eq!(
                stored(&service, &parent).await,
                before,
                "the parent is as it was"
            );
            assert_eq!(events().await.len(), events_before, "no event was recorded");
        }
    }
}

/// A sibling participates in a live parent's readiness. After that parent
/// closes, only the namespace may still need the sibling's terminality.
#[tokio::test]
async fn a_closed_parent_needs_no_sibling_join_on_child_close() {
    for close_parent in [true, false] {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("workgraph.sqlite3");
        let service = service_over(&path);
        created(&service, "still open").await;
        let parent = created(&service, "a parent").await;
        let sibling = created(&service, "a sibling").await;
        let child = created(&service, "a child").await;
        linked(&service, "parent", &sibling, &parent).await;
        linked(&service, "parent", &child, &parent).await;
        let sibling = closed_as(&service, &sibling, "completed")
            .await
            .expect("close the sibling");
        if close_parent {
            closed_as(&service, &parent, "completed")
                .await
                .expect("close the parent");
        }
        make_unclassifiable(&path, &sibling);
        let before = stored(&service, &child).await;
        let result = closed_as(&service, &child, "completed").await;
        if close_parent {
            result.expect("the closed parent cannot become ready");
            let events = service
                .events(WorkGraphEventFilter::default())
                .await
                .unwrap();
            let last = events.last().expect("the child close");
            assert_eq!(last.item_id.as_ref(), Some(&child.id));
            assert_eq!(last.kind, WorkGraphEventKind::Closed);
            assert!(!last.facts.iter().any(|fact| matches!(
                fact,
                WorkGraphFact::ItemReady { .. } | WorkGraphFact::NamespaceTerminal { .. }
            )));
        } else {
            assert!(matches!(result, Err(WorkGraphError::Store(_))));
            assert_eq!(stored(&service, &child).await, before);
        }
    }
}

/// SQLite walks newest first. Like memory, it must still check the older
/// candidates if membership depends on their lifecycle.
#[tokio::test]
async fn a_bounded_sqlite_list_checks_lifecycle_beyond_the_limit() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("workgraph.sqlite3");
    let store = Arc::new(SqliteWorkGraphStore::open(&path).expect("the store opens"));
    let service = WorkGraphService::with_scope(store.clone(), "realm", WorkNamespace::default());
    let older = finished_and_unlinked(&service, 1).await;
    let newest = created(&service, "still open").await;
    assert_eq!(written_last(&path), newest.id.as_str());
    make_unclassifiable(&path, &older[0]);
    let filter = WorkItemFilter {
        limit: Some(1),
        ..Default::default()
    };
    for selection in [
        filter.clone(),
        WorkItemFilter {
            include_terminal: true,
            statuses: vec![newest.status],
            ..filter.clone()
        },
    ] {
        assert!(matches!(
            store.list_items(selection.clone()).await,
            Err(WorkGraphError::Store(_))
        ));
        assert!(matches!(
            store.list_items_with_targets(selection).await,
            Err(WorkGraphError::Store(_))
        ));
    }
    // With no lifecycle filter the first row settles the bounded read.
    make_undecodable(&path, &older[0]);
    let all = WorkItemFilter {
        include_terminal: true,
        ..filter
    };
    assert_eq!(store.list_items(all.clone()).await.unwrap(), vec![newest]);
    assert!(
        store
            .list_items(WorkItemFilter {
                limit: Some(0),
                ..all
            })
            .await
            .unwrap()
            .is_empty()
    );
}

/// A close that is joined to an open item asks nothing of the rest of its
/// namespace: the open item already says that the namespace is not done. A
/// child is closed under a parent that stays open and was written before
/// every finished item of the namespace, so a read of the namespace from
/// the most recently updated back would meet each of them before the
/// parent. The close decodes the same number of item rows beside five such
/// items and beside forty, and does not say that the namespace is done.
#[tokio::test]
async fn a_close_joined_to_an_open_item_asks_nothing_of_the_rest_of_its_namespace() {
    let mut decoded = Vec::new();
    for finished in [5, 40] {
        let dir = tempfile::tempdir().expect("tempdir");
        let service = service_over(&dir.path().join("workgraph.sqlite3"));
        let parent = created(&service, "a parent that stays open").await;
        let child = created(&service, "its child").await;
        linked(&service, "parent", &child, &parent).await;
        // Finished after the parent and its child were written.
        finished_and_unlinked(&service, finished).await;

        let _ = item_read_probe::take();
        closed_as(&service, &child, "completed")
            .await
            .expect("the close of the child");
        decoded.push(item_read_probe::take());
        let events = service
            .events(WorkGraphEventFilter::default())
            .await
            .expect("the events");
        let last = events.last().expect("the last event");
        assert_eq!(last.item_id.as_ref(), Some(&child.id));
        assert!(
            !last
                .facts
                .iter()
                .any(|fact| matches!(fact, WorkGraphFact::NamespaceTerminal { .. })),
            "the parent is still open: {:?}",
            last.facts
        );
    }
    assert_eq!(
        decoded[0], decoded[1],
        "beside five finished items, and beside forty"
    );
}

/// What the store reads for a write of one item, edge by edge and item by
/// item. Every write reads the incoming edges and their sources. A close
/// also reads the parents and dependents of the written item with their
/// own incoming edges and sources. Each edge appears once in namespace
/// order. The read excludes the written item, unrelated edges and items,
/// and the parents of parents.
#[tokio::test]
async fn what_a_write_is_joined_to_is_read_once_each_and_nothing_else() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("workgraph.sqlite3");
    let service = service_over(&path);
    let mut titles = BTreeMap::new();
    let mut item = async |title: &'static str| {
        let item = created(&service, title).await;
        titles.insert(item.id.clone(), title);
        item
    };
    let written = item("written").await;
    let blocker = item("blocker").await;
    let child = item("child").await;
    let near = item("related, ends at it").await;
    let far = item("related, starts from it").await;
    let first_parent = item("first parent").await;
    let second_parent = item("second parent").await;
    let sibling = item("sibling").await;
    let parents_blocker = item("blocker of the first parent").await;
    let dependent = item("dependent").await;
    let other_blocker = item("other blocker").await;
    let dependent_child = item("dependent child").await;
    let grandparent = item("grandparent").await;
    let apart = item("apart").await;
    let apart_too = item("apart too").await;
    linked(&service, "blocks", &blocker, &written).await;
    linked(&service, "parent", &child, &written).await;
    linked(&service, "related", &near, &written).await;
    linked(&service, "related", &written, &far).await;
    linked(&service, "parent", &written, &first_parent).await;
    linked(&service, "parent", &written, &second_parent).await;
    linked(&service, "parent", &sibling, &first_parent).await;
    linked(&service, "blocks", &parents_blocker, &first_parent).await;
    linked(&service, "blocks", &written, &dependent).await;
    linked(&service, "blocks", &other_blocker, &dependent).await;
    linked(&service, "parent", &dependent_child, &dependent).await;
    linked(&service, "parent", &first_parent, &grandparent).await;
    linked(&service, "blocks", &apart, &apart_too).await;

    let named = |edge: &crate::WorkEdge| {
        format!(
            "{:?} {} -> {}",
            edge.kind, titles[&edge.from_id], titles[&edge.to_id]
        )
    };
    let every_edge = service
        .store()
        .list_edges("realm", &WorkNamespace::default())
        .await
        .expect("every edge of the namespace");
    let connection = rusqlite::Connection::open(&path).expect("the row's own connection");
    for (closes, edges, items) in [
        (
            false,
            vec![
                "Blocks blocker -> written",
                "Parent child -> written",
                "Related related, ends at it -> written",
            ],
            vec!["blocker", "child", "related, ends at it"],
        ),
        (
            true,
            vec![
                "Blocks blocker -> written",
                "Blocks blocker of the first parent -> first parent",
                "Blocks other blocker -> dependent",
                "Blocks written -> dependent",
                "Parent child -> written",
                "Parent dependent child -> dependent",
                "Parent sibling -> first parent",
                "Parent written -> first parent",
                "Parent written -> second parent",
                "Related related, ends at it -> written",
            ],
            vec![
                "blocker",
                "blocker of the first parent",
                "child",
                "dependent",
                "dependent child",
                "first parent",
                "other blocker",
                "related, ends at it",
                "second parent",
                "sibling",
            ],
        ),
    ] {
        let joined = crate::store::sqlite_joined_to_a_write(
            &connection,
            "realm",
            &WorkNamespace::default(),
            &written.id,
            closes,
        )
        .expect("what the write is joined to");
        let mut read = joined.edges.iter().map(named).collect::<Vec<_>>();
        // As the namespace's edge list orders them, each once.
        assert_eq!(
            joined.edges,
            every_edge
                .iter()
                .filter(|edge| joined.edges.contains(edge))
                .cloned()
                .collect::<Vec<_>>(),
            "closes: {closes}: {read:?}"
        );
        read.sort();
        assert_eq!(read, edges, "the edges, closes: {closes}");
        let mut read = joined
            .items
            .iter()
            .map(|item| titles[&item.id])
            .collect::<Vec<_>>();
        read.sort_unstable();
        assert_eq!(read, items, "the items, closes: {closes}");
    }
}

/// The items of [`the_facts_of_a_script_of_writes`], by title.
struct Scripted {
    service: WorkGraphService,
    titles: BTreeMap<WorkItemId, String>,
}

impl Scripted {
    async fn item(&mut self, title: &str) -> WorkItem {
        let item = created(&self.service, title).await;
        self.titles.insert(item.id.clone(), title.to_string());
        item
    }

    fn title(&self, id: &WorkItemId) -> &str {
        self.titles.get(id).map_or("?", String::as_str)
    }
}

/// One script of writes over a graph of parents, children and blockers,
/// beside finished items joined to nothing, and what it left: one line for
/// each write's answer and one for each event with the facts it carries,
/// items named by their titles.
async fn the_facts_of_a_script_of_writes(service: WorkGraphService) -> Vec<String> {
    let mut script = Scripted {
        service,
        titles: BTreeMap::new(),
    };
    let mut lines = Vec::new();

    // The goal is made first and closed last, so the namespace has open
    // work from the first write of the script to its last.
    let goal = script.item("goal").await;
    for index in 0..3 {
        let old = script.item(&format!("old {index}")).await;
        closed_as(&script.service, &old, "completed")
            .await
            .expect("an old item is finished");
    }
    let plan = script.item("plan").await;
    let draft = script.item("draft").await;
    let review = script.item("review").await;
    let access = script.item("access").await;
    let report = script.item("report").await;
    let data = script.item("data").await;
    let notes = script.item("notes").await;
    let service = script.service.clone();
    linked(&service, "parent", &plan, &goal).await;
    linked(&service, "parent", &draft, &plan).await;
    linked(&service, "parent", &review, &plan).await;
    linked(&service, "blocks", &access, &plan).await;
    linked(&service, "blocks", &data, &report).await;

    let titles = script.titles.clone();
    let mut answer = |what: &str, answered: Result<WorkItem, WorkGraphError>| {
        lines.push(format!(
            "{what}: {}",
            match answered {
                Ok(item) => format!("{:?} at {}", item.status, item.revision),
                Err(error) => {
                    // An item's id differs from one store to the next: name
                    // the item by its title.
                    let mut said = error.to_string();
                    for (id, title) in &titles {
                        said = said.replace(id.as_str(), title);
                    }
                    format!("refused ({said})")
                }
            }
        ));
    };
    answer("claim notes", claimed(&service, &notes).await);
    answer("update notes", retitled(&service, &notes).await);
    answer(
        "close notes",
        closed_as(&service, &notes, "completed").await,
    );
    answer("claim report, blocked", claimed(&service, &report).await);
    answer("close data", closed_as(&service, &data, "completed").await);
    answer("claim report", claimed(&service, &report).await);
    answer("claim plan, blocked", claimed(&service, &plan).await);
    answer(
        "close access",
        closed_as(&service, &access, "completed").await,
    );
    answer(
        "close draft",
        closed_as(&service, &draft, "completed").await,
    );
    answer(
        "close review",
        closed_as(&service, &review, "completed").await,
    );
    answer("claim plan", claimed(&service, &plan).await);
    answer("close plan", closed_as(&service, &plan, "completed").await);
    answer(
        "close report",
        closed_as(&service, &report, "completed").await,
    );
    answer("close goal", closed_as(&service, &goal, "completed").await);

    for event in service
        .events(WorkGraphEventFilter::default())
        .await
        .expect("the events")
    {
        let facts = event
            .facts
            .iter()
            .map(|fact| match fact {
                WorkGraphFact::ItemReady {
                    item_id,
                    item_revision,
                } => format!("ready({} at {item_revision})", script.title(item_id)),
                WorkGraphFact::LeaseExpired { item_id, .. } => {
                    format!("lease expired({})", script.title(item_id))
                }
                WorkGraphFact::NamespaceTerminal { .. } => "namespace done".to_string(),
            })
            .collect::<Vec<_>>();
        lines.push(format!(
            "{:?} {}: [{}]",
            event.kind,
            event.item_id.as_ref().map_or("-", |id| script.title(id)),
            facts.join(", ")
        ));
    }
    lines
}

/// The facts a write records are the same over a SQLite file as over the
/// Memory store, which reads everything it holds: the readiness of the
/// written item, the readiness of a parent when its last child closes (the
/// parent's other children and its blockers decide it), and that the
/// namespace is done, said once, by the write that closes its last open
/// item.
#[tokio::test]
async fn the_facts_of_a_write_are_the_same_on_a_file_as_in_memory() {
    let dir = tempfile::tempdir().expect("tempdir");
    let on_a_file =
        the_facts_of_a_script_of_writes(service_over(&dir.path().join("workgraph.sqlite3"))).await;
    let in_memory = the_facts_of_a_script_of_writes(service_in_memory()).await;
    assert_eq!(on_a_file, in_memory, "on a file, and in memory");

    // The script reaches what it is there for.
    let events = |holds: &str| -> Vec<&String> {
        on_a_file
            .iter()
            .filter(|line| line.contains(holds))
            .collect()
    };
    assert!(
        events("ready(plan at")
            .iter()
            .any(|line| line.starts_with("Closed review:")),
        "the close of its last child makes the parent ready: {on_a_file:#?}"
    );
    assert!(
        events("ready(goal at")
            .iter()
            .any(|line| line.starts_with("Closed plan:")),
        "and the close of that parent its own parent: {on_a_file:#?}"
    );
    assert!(
        events("ready(report at")
            .iter()
            .any(|line| line.starts_with("Closed data:")),
        "the last blocker's close records readiness before any claim: {on_a_file:#?}"
    );
    let done = events("namespace done");
    assert_eq!(done.len(), 1, "said once: {on_a_file:#?}");
    assert!(
        done[0].starts_with("Closed goal:"),
        "by the close of the last open item: {on_a_file:#?}"
    );
    assert!(
        on_a_file
            .iter()
            .any(|line| line.starts_with("claim report, blocked: refused")),
        "an open blocker refuses a claim: {on_a_file:#?}"
    );
}

/// A close observes readiness under the same gates as a claim. It does
/// not write the dependent or issue a second fact for a second edge.
#[tokio::test]
async fn only_the_last_completed_blocker_makes_a_dependent_ready() {
    let dir = tempfile::tempdir().expect("tempdir");
    for service in [
        service_in_memory(),
        service_over(&dir.path().join("workgraph.sqlite3")),
    ] {
        let first = created(&service, "first").await;
        let last = created(&service, "last").await;
        let both = created(&service, "also a parent").await;
        let dependent = created(&service, "dependent").await;
        let awaiting_child = created(&service, "awaiting child").await;
        let child = created(&service, "child").await;
        let mut future = titled("deferred");
        future.snoozed_until = Some(Utc::now() + Duration::days(1));
        let deferred = service.create(future).await.expect("deferred");
        let mut paused = titled("manual hold");
        paused.status = Some(crate::WorkStatus::Blocked);
        let held = service.create(paused).await.expect("held");
        let busy = created(&service, "in progress").await;
        let busy = claimed(&service, &busy).await.expect("claim");
        let targets = [&dependent, &both, &awaiting_child, &deferred, &held, &busy];
        linked(&service, "parent", &child, &awaiting_child).await;
        linked(&service, "parent", &last, &both).await;
        for target in targets {
            linked(&service, "blocks", &first, target).await;
            linked(&service, "blocks", &last, target).await;
        }
        for blocker in [&first, &last] {
            closed_as(&service, blocker, "completed")
                .await
                .expect("close");
            let events = service.events(Default::default()).await.expect("events");
            let event = events.last().expect("close");
            assert_eq!(event.kind, WorkGraphEventKind::Closed);
            assert_eq!(event.item_id.as_ref(), Some(&blocker.id));
            let ready = service.ready(Default::default()).await.expect("ready");
            let expected: &[&WorkItem] = if blocker.id == first.id {
                &[]
            } else {
                &[&dependent, &both]
            };
            assert_eq!(event.facts.len(), expected.len(), "{:?}", event.facts);
            for item in expected {
                assert!(event.facts.contains(&WorkGraphFact::ItemReady {
                    item_id: item.id.clone(),
                    item_revision: item.revision,
                }));
            }
            for target in targets {
                assert_eq!(ready.contains(target), expected.contains(&target));
                assert_eq!(stored(&service, target).await, *target);
            }
        }
        for status in ["failed", "cancelled"] {
            let dependent = created(&service, "requires success").await;
            let blocker = created(&service, status).await;
            linked(&service, "blocks", &blocker, &dependent).await;
            closed_as(&service, &blocker, status).await.expect("close");
            let events = service.events(Default::default()).await.expect("events");
            assert!(events.last().expect("close").facts.is_empty());
            assert!(
                !service
                    .ready(Default::default())
                    .await
                    .expect("ready")
                    .contains(&dependent)
            );
        }
    }
}

/// A child fails under a parent that hands the failure on, and the claim of
/// that parent closes it. What that left: the answer of each write and each
/// event with the facts it carries.
async fn the_facts_of_a_parent_closed_by_its_child(service: WorkGraphService) -> Vec<String> {
    let mut grandparent = titled("grandparent");
    grandparent.failed_child_join_policy = FailedChildJoinPolicy::Accept;
    let grandparent = service.create(grandparent).await.expect("the grandparent");
    let mut parent = titled("parent");
    parent.failed_child_join_policy = FailedChildJoinPolicy::Propagate;
    let parent = service.create(parent).await.expect("the parent");
    let child = created(&service, "child").await;
    linked(&service, "parent", &parent, &grandparent).await;
    linked(&service, "parent", &child, &parent).await;
    let titles = [
        (grandparent.id.clone(), "grandparent"),
        (parent.id.clone(), "parent"),
        (child.id.clone(), "child"),
    ]
    .into_iter()
    .collect::<BTreeMap<_, _>>();

    let mut lines = Vec::new();
    for (what, answered) in [
        (
            "close child as failed",
            closed_as(&service, &child, "failed").await,
        ),
        ("claim parent", claimed(&service, &parent).await),
    ] {
        lines.push(format!(
            "{what}: {}",
            match answered {
                Ok(item) => format!("{:?}", item.status),
                Err(error) => format!("refused ({error})"),
            }
        ));
    }
    for event in service
        .events(WorkGraphEventFilter::default())
        .await
        .expect("the events")
    {
        let facts = event
            .facts
            .iter()
            .map(|fact| match fact {
                WorkGraphFact::ItemReady { item_id, .. } => format!("ready({})", titles[item_id]),
                WorkGraphFact::LeaseExpired { item_id, .. } => {
                    format!("lease expired({})", titles[item_id])
                }
                WorkGraphFact::NamespaceTerminal { .. } => "namespace done".to_string(),
            })
            .collect::<Vec<_>>();
        lines.push(format!(
            "{:?} {}: [{}]",
            event.kind,
            event.item_id.as_ref().map_or("-", |id| titles[id]),
            facts.join(", ")
        ));
    }
    lines
}

/// The parent join judges the parent's own parent, as any close does. A
/// child fails under a parent that hands the failure on; the claim of that
/// parent closes it as failed; and the event of that close says that the
/// parent's own parent, which accepts a failed child, is ready. On a file
/// as in memory.
#[tokio::test]
async fn a_parent_closed_by_its_child_makes_its_own_parent_ready() {
    let dir = tempfile::tempdir().expect("tempdir");
    let on_a_file = the_facts_of_a_parent_closed_by_its_child(service_over(
        &dir.path().join("workgraph.sqlite3"),
    ))
    .await;
    let in_memory = the_facts_of_a_parent_closed_by_its_child(service_in_memory()).await;
    assert_eq!(on_a_file, in_memory, "on a file, and in memory");

    assert!(
        on_a_file.contains(&"claim parent: Failed".to_string()),
        "the claim of the parent closes it as failed: {on_a_file:#?}"
    );
    let closed = on_a_file
        .iter()
        .filter(|line| line.starts_with("Closed parent:"))
        .collect::<Vec<_>>();
    assert_eq!(closed.len(), 1, "{on_a_file:#?}");
    assert!(
        closed[0].contains("ready(grandparent)"),
        "the close of the parent makes its own parent ready: {on_a_file:#?}"
    );
}
