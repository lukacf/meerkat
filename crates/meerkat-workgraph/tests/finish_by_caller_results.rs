#![allow(clippy::expect_used, clippy::panic)]

//! What a caller that asks for a finish-by target gets back from the one
//! call it made, on the two caller surfaces of this crate: the service (a
//! Rust caller) and the tool door.
//!
//! There are three results and the caller can tell them apart without
//! sending anything again:
//!
//! - the item is committed with its target, and the answer carries both;
//! - the create is refused before anything is written (a store that keeps
//!   no targets): a refusal, and no item exists afterwards;
//! - a host of the last release, which does not know the target, commits
//!   the item without it: its answer names the committed item (id and
//!   revision) and carries no target.
//!
//! "The item was created and the target was refused" is not a result.

mod finish_by_support;

use std::sync::Arc;

use chrono::{DateTime, Utc};
use meerkat_workgraph::{
    AttentionListRequest, ClaimWorkItemRequest, CreateWorkItemRequest, CreateWorkItemWithTargets,
    GoalCreateWithTargets, MemoryWorkGraphStore, ReadyWorkFilter, UpdateWorkItemWithTargets,
    WorkAdmissionKey, WorkAdmissionOutcome, WorkGraphError, WorkGraphEventFilter,
    WorkGraphEventKind, WorkGraphFeedFilter, WorkGraphService, WorkGraphStore,
    WorkGraphToolErrorCode, WorkItem, WorkItemFilter, WorkItemId, WorkItemView, WorkOwner,
    WorkOwnerKey, WorkStatus, handle_unscoped_workgraph_tools_call,
};
use serde_json::{Value, json};

const FINISH: &str = "2030-01-02T03:04:05Z";
const LATER: &str = "2030-01-03T03:04:05Z";

fn at(text: &str) -> DateTime<Utc> {
    text.parse().expect("time")
}

fn sqlite_store() -> (
    tempfile::TempDir,
    Arc<meerkat_workgraph::SqliteWorkGraphStore>,
) {
    let directory = tempfile::tempdir().expect("temporary directory");
    let store = Arc::new(
        meerkat_workgraph::SqliteWorkGraphStore::open(directory.path().join("work.sqlite3"))
            .expect("open"),
    );
    (directory, store)
}

fn every_item() -> WorkItemFilter {
    WorkItemFilter {
        include_terminal: true,
        ..Default::default()
    }
}

/// Every stored item with its targets.
async fn stored(service: &WorkGraphService) -> Vec<WorkItemView> {
    let items = service.list(every_item()).await.expect("list");
    service.item_views(items).await.expect("items with targets")
}

/// How many items the event log says were created.
async fn created_events(store: &dyn WorkGraphStore) -> usize {
    store
        .list_events(Default::default())
        .await
        .expect("events")
        .iter()
        .filter(|event| event.kind == WorkGraphEventKind::Created)
        .count()
}

async fn all_events(store: &dyn WorkGraphStore) -> usize {
    store
        .list_events(Default::default())
        .await
        .expect("events")
        .len()
}

/// Goal arguments for `owner`. One owner holds one active goal binding, so
/// each goal of a row names its own.
fn goal_arguments(owner: &str, finish_by: Option<&str>) -> GoalCreateWithTargets {
    let mut arguments = json!({
        "title": "A goal asked with a target",
        "target": {"kind": "owner", "owner_key": WorkOwnerKey::agent(owner).expect("owner")},
    });
    if let Some(finish_by) = finish_by {
        arguments["finish_by"] = json!(finish_by);
    }
    serde_json::from_value(arguments).expect("goal arguments")
}

// ---- a host that drops the target: the committed item, told in the answer

/// A host of the last release reads the request body through the released
/// request type, which is unchanged here, commits through the released
/// create and answers the released item. The caller asked for a target; the
/// answer of that same call names a committed item, by id and revision, that
/// carries none. A read by that id shows the item without a target, and one
/// item exists: nothing was created twice.
async fn a_host_that_drops_the_target_answers_the_committed_item_without_it(
    store: Arc<dyn WorkGraphStore>,
) {
    let service = WorkGraphService::new(store.clone());
    let body = json!({"title": "Asked with a target", "finish_by": FINISH});

    let read_by_that_host: CreateWorkItemRequest =
        serde_json::from_value(body.clone()).expect("the released request reads the body");
    let committed = service
        .create(read_by_that_host)
        .await
        .expect("that host commits the item");
    let answer = json!({ "item": committed });

    // What the caller holds after its one call.
    assert_eq!(body["finish_by"], FINISH, "the caller asked for a target");
    assert!(
        answer["item"].get("finish_by").is_none(),
        "the answer carries no target"
    );
    let id: WorkItemId =
        serde_json::from_value(answer["item"]["id"].clone()).expect("the committed item's id");
    let revision = answer["item"]["revision"]
        .as_u64()
        .expect("the committed item's revision");

    let read = service
        .get_view(None, None, id.clone())
        .await
        .expect("a read by the id the answer named");
    assert_eq!(read.item.id, id);
    assert_eq!(read.item.revision, revision);
    assert!(read.targets.is_none(), "committed without the target");
    assert!(
        serde_json::to_value(&read)
            .expect("the read's answer")
            .get("finish_by")
            .is_none()
    );

    assert_eq!(stored(&service).await.len(), 1, "one item, created once");
    assert_eq!(created_events(store.as_ref()).await, 1);
}

#[tokio::test]
async fn memory_a_host_that_drops_the_target_answers_the_committed_item_without_it() {
    a_host_that_drops_the_target_answers_the_committed_item_without_it(Arc::new(
        MemoryWorkGraphStore::new(),
    ))
    .await;
}

#[tokio::test]
async fn sqlite_a_host_that_drops_the_target_answers_the_committed_item_without_it() {
    let (_directory, store) = sqlite_store();
    a_host_that_drops_the_target_answers_the_committed_item_without_it(store).await;
}

// ---- a create that cannot keep the target: refused before any write

/// On a store that keeps no targets every create that carries one is
/// refused with the unsupported-backend refusal before anything is written:
/// the plain create, the keyed create and the goal create. Afterwards a list
/// read shows no item, no attention binding exists and the event log is
/// empty.
#[tokio::test]
async fn a_service_create_that_cannot_keep_the_target_is_refused_before_any_write() {
    let store = finish_by_support::host_store();
    assert!(!store.keeps_item_targets());
    let service = WorkGraphService::new(store.clone());

    let create: CreateWorkItemWithTargets =
        serde_json::from_value(json!({"title": "Asked with a target", "finish_by": FINISH}))
            .expect("create arguments");
    assert!(matches!(
        service
            .create_with_targets(create.request.clone(), create.targets.clone())
            .await,
        Err(WorkGraphError::UnsupportedBackend(_))
    ));
    assert!(matches!(
        service
            .create_idempotent_with_targets(
                WorkAdmissionKey::new("asked-with-a-target").expect("key"),
                create.request.clone(),
                create.targets.clone(),
            )
            .await,
        Err(WorkGraphError::UnsupportedBackend(_))
    ));
    let goal = goal_arguments("goal-owner", Some(FINISH));
    assert!(matches!(
        service
            .create_goal_with_targets(goal.request, goal.targets)
            .await,
        Err(WorkGraphError::UnsupportedBackend(_))
    ));

    assert!(
        service.list(every_item()).await.expect("list").is_empty(),
        "no refused create left an item"
    );
    let attention: AttentionListRequest = serde_json::from_value(json!({})).expect("request");
    assert!(
        service
            .list_attention(attention)
            .await
            .expect("attention")
            .attention
            .is_empty(),
        "the refused goal left no attention binding"
    );
    assert_eq!(all_events(store.as_ref()).await, 0);

    // The refusal is about the target alone: the same create without one is
    // the released create and is taken.
    let plain = service
        .create_with_targets(create.request, Default::default())
        .await
        .expect("the same create without a target");
    assert!(plain.targets.is_none());
    assert_eq!(stored(&service).await, vec![plain]);
}

/// The same refusal at the tool door: a typed tool error, and a list call
/// afterwards answers no item.
#[tokio::test]
async fn a_tool_create_that_cannot_keep_the_target_is_refused_before_any_write() {
    let store = finish_by_support::host_store();
    let service = WorkGraphService::new(store.clone());
    let refused = handle_unscoped_workgraph_tools_call(
        &service,
        "workgraph_create",
        &json!({"title": "Asked with a target", "finish_by": FINISH}),
    )
    .await
    .expect_err("a store that keeps no targets refuses the create");
    assert_eq!(refused.code, WorkGraphToolErrorCode::CapabilityUnavailable);
    assert!(!refused.message.is_empty());

    let listed = handle_unscoped_workgraph_tools_call(
        &service,
        "workgraph_list",
        &json!({"include_terminal": true}),
    )
    .await
    .expect("list");
    assert_eq!(
        listed["items"],
        json!([]),
        "the refused create left no item"
    );
    assert_eq!(all_events(store.as_ref()).await, 0);
}

// ---- built-in stores: the item and its target, committed together

/// The tool door on a built-in store: the answer of the create carries the
/// committed item's id and revision and its target; a get by that id answers
/// the same item; one item exists.
async fn a_tool_create_answers_the_committed_item_with_its_target(store: Arc<dyn WorkGraphStore>) {
    let service = WorkGraphService::new(store.clone());
    let answer = handle_unscoped_workgraph_tools_call(
        &service,
        "workgraph_create",
        &json!({"title": "Asked with a target", "finish_by": FINISH}),
    )
    .await
    .expect("create");
    assert_eq!(answer["item"]["finish_by"], FINISH);
    assert!(answer["item"]["id"].is_string());
    assert!(answer["item"]["revision"].is_u64());

    let read = handle_unscoped_workgraph_tools_call(
        &service,
        "workgraph_get",
        &json!({"id": answer["item"]["id"]}),
    )
    .await
    .expect("get");
    assert_eq!(read["item"]["id"], answer["item"]["id"]);
    assert_eq!(read["item"]["revision"], answer["item"]["revision"]);
    assert_eq!(read["item"]["finish_by"], FINISH);

    assert_eq!(stored(&service).await.len(), 1, "one item, created once");
    assert_eq!(created_events(store.as_ref()).await, 1);
}

#[tokio::test]
async fn memory_a_tool_create_answers_the_committed_item_with_its_target() {
    a_tool_create_answers_the_committed_item_with_its_target(Arc::new(MemoryWorkGraphStore::new()))
        .await;
}

#[tokio::test]
async fn sqlite_a_tool_create_answers_the_committed_item_with_its_target() {
    let (_directory, store) = sqlite_store();
    a_tool_create_answers_the_committed_item_with_its_target(store).await;
}

/// SQLite holds the item and its target as ONE value: the item's row has one
/// JSON column, and the target is a key of that value beside the item's own
/// members. So is the item in the event of the same create. Read here from
/// the store's file with no code of this crate: one row, one event, each
/// with the target. No statement writes the item's value without it, which
/// is why no state exists in which the item is stored and its target is not.
#[tokio::test]
async fn sqlite_stores_the_item_and_its_target_as_one_row_value() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let path = directory.path().join("work.sqlite3");
    let store = Arc::new(meerkat_workgraph::SqliteWorkGraphStore::open(&path).expect("open"));
    let service = WorkGraphService::new(store.clone());
    let create: CreateWorkItemWithTargets =
        serde_json::from_value(json!({"title": "One row value", "finish_by": FINISH}))
            .expect("create arguments");
    let created = service
        .create_with_targets(create.request, create.targets)
        .await
        .expect("create");
    drop(service);
    drop(store);

    let connection = rusqlite::Connection::open(&path).expect("the store's file");
    let rows: Vec<String> = connection
        .prepare("SELECT item_json FROM workgraph_items")
        .expect("statement")
        .query_map([], |row| row.get(0))
        .expect("rows")
        .collect::<Result<_, _>>()
        .expect("row values");
    assert_eq!(rows.len(), 1, "one row for the one item");
    let row: Value = serde_json::from_str(&rows[0]).expect("row value");
    assert_eq!(row["id"], json!(created.item.id));
    assert_eq!(row["finish_by"], FINISH);

    let events: Vec<String> = connection
        .prepare("SELECT event_json FROM workgraph_events")
        .expect("statement")
        .query_map([], |row| row.get(0))
        .expect("rows")
        .collect::<Result<_, _>>()
        .expect("event values");
    assert_eq!(events.len(), 1, "one event for the one create");
    let event: Value = serde_json::from_str(&events[0]).expect("event value");
    assert_eq!(event["payload"]["item"]["id"], json!(created.item.id));
    assert_eq!(event["payload"]["item"]["finish_by"], FINISH);
}

/// While plain, keyed and goal creates with a target run, a reader on
/// another thread lists the items again and again: every item it ever sees
/// has its target. The memory store sets both under one write guard; SQLite
/// writes one row value.
async fn no_reader_sees_a_created_item_without_its_target(store: Arc<dyn WorkGraphStore>) {
    const CREATES: usize = 60;
    let service = Arc::new(WorkGraphService::new(store.clone()));
    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));

    let reader = {
        let service = service.clone();
        let done = done.clone();
        tokio::spawn(async move {
            let mut seen = 0usize;
            let mut reads = 0usize;
            loop {
                let finished = done.load(std::sync::atomic::Ordering::SeqCst);
                let views = stored(&service).await;
                reads += 1;
                for view in &views {
                    assert_eq!(
                        view.targets.finish_by,
                        Some(at(FINISH)),
                        "item {} was read without its target",
                        view.item.id
                    );
                }
                seen = seen.max(views.len());
                if finished {
                    return (seen, reads);
                }
                tokio::task::yield_now().await;
            }
        })
    };

    for index in 0..CREATES {
        let create: CreateWorkItemWithTargets = serde_json::from_value(
            json!({"title": format!("Concurrent create {index}"), "finish_by": FINISH}),
        )
        .expect("create arguments");
        match index % 3 {
            0 => {
                service
                    .create_with_targets(create.request, create.targets)
                    .await
                    .expect("create");
            }
            1 => {
                let outcome = service
                    .create_idempotent_with_targets(
                        WorkAdmissionKey::new(format!("concurrent-{index}")).expect("key"),
                        create.request,
                        create.targets,
                    )
                    .await
                    .expect("keyed create");
                assert!(matches!(outcome, WorkAdmissionOutcome::Created(_)));
            }
            _ => {
                let goal = goal_arguments(&format!("goal-owner-{index}"), Some(FINISH));
                service
                    .create_goal_with_targets(goal.request, goal.targets)
                    .await
                    .expect("goal create");
            }
        }
        tokio::task::yield_now().await;
    }
    done.store(true, std::sync::atomic::Ordering::SeqCst);
    let (seen, reads) = reader.await.expect("reader");
    assert_eq!(seen, CREATES, "the reader's last read saw every item");
    assert!(reads >= 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn memory_no_reader_sees_a_created_item_without_its_target() {
    no_reader_sees_a_created_item_without_its_target(Arc::new(MemoryWorkGraphStore::new())).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sqlite_no_reader_sees_a_created_item_without_its_target() {
    let (_directory, store) = sqlite_store();
    no_reader_sees_a_created_item_without_its_target(store).await;
}

// ---- a target gates nothing

/// An item whose target lies in the future is ready and claimable NOW, and
/// so is one whose target has passed; the item is not held, reordered or
/// closed by it. The dates that do gate are decided where they were decided
/// in the last release, and still gate with a target beside them: an item
/// with a `not_before` in the future is not ready whatever its target says.
async fn a_future_target_is_claimable_now_and_gating_dates_still_gate(
    store: Arc<dyn WorkGraphStore>,
) {
    let service = WorkGraphService::new(store.clone());
    for finish_by in ["2099-01-01T00:00:00Z", "2001-01-01T00:00:00Z"] {
        let create: CreateWorkItemWithTargets = serde_json::from_value(
            json!({"title": format!("Target {finish_by}"), "finish_by": finish_by}),
        )
        .expect("create arguments");
        let created = service
            .create_with_targets(create.request, create.targets)
            .await
            .expect("create");
        let ready = service
            .ready(ReadyWorkFilter::default())
            .await
            .expect("ready");
        assert!(
            ready.iter().any(|item| item.id == created.item.id),
            "ready now with the target {finish_by}"
        );
        let claimed = service
            .claim(ClaimWorkItemRequest {
                id: created.item.id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: created.item.revision,
                owner: WorkOwner::new(WorkOwnerKey::agent("claimant").expect("key")),
                lease_seconds: None,
                lease_expires_at: None,
            })
            .await
            .expect("claimed now");
        assert_eq!(claimed.status, WorkStatus::InProgress);
        let view = service.item_view(claimed).await.expect("view");
        assert_eq!(view.targets.finish_by, Some(at(finish_by)));
    }

    // The same two items without the target differ in one thing only.
    let gated_with: CreateWorkItemWithTargets = serde_json::from_value(json!({
        "title": "Held by not_before", "not_before": "2099-01-01T00:00:00Z",
        "finish_by": "2001-01-01T00:00:00Z"
    }))
    .expect("create arguments");
    let gated_with = service
        .create_with_targets(gated_with.request, gated_with.targets)
        .await
        .expect("create");
    let gated_without = service
        .create(
            serde_json::from_value(json!({
                "title": "Held by not_before", "not_before": "2099-01-01T00:00:00Z"
            }))
            .expect("released request"),
        )
        .await
        .expect("create");
    let ready = service
        .ready(ReadyWorkFilter::default())
        .await
        .expect("ready");
    assert!(!ready.iter().any(|item| item.id == gated_with.item.id));
    assert!(!ready.iter().any(|item| item.id == gated_without.id));
    let mut claims = Vec::new();
    for id in [gated_with.item.id.clone(), gated_without.id.clone()] {
        let revision = service
            .get(None, None, id.clone())
            .await
            .expect("item")
            .revision;
        let claim = service
            .claim(ClaimWorkItemRequest {
                id,
                realm_id: None,
                namespace: None,
                expected_revision: revision,
                owner: WorkOwner::new(WorkOwnerKey::agent("claimant").expect("key")),
                lease_seconds: None,
                lease_expires_at: None,
            })
            .await;
        claims.push(claim.map(|item| item.status).map_err(|err| err.to_string()));
    }
    assert_eq!(
        claims[0], claims[1],
        "a claim of an item held by not_before answers the same with a target or without"
    );
}

#[tokio::test]
async fn memory_a_future_target_is_claimable_now_and_gating_dates_still_gate() {
    a_future_target_is_claimable_now_and_gating_dates_still_gate(Arc::new(
        MemoryWorkGraphStore::new(),
    ))
    .await;
}

#[tokio::test]
async fn sqlite_a_future_target_is_claimable_now_and_gating_dates_still_gate() {
    let (_directory, store) = sqlite_store();
    a_future_target_is_claimable_now_and_gating_dates_still_gate(store).await;
}

// ---- the event of a write: who wrote it, and the item with its target

/// A write through a service bound to a caller records, in the one event of
/// that write, the caller beside the event and the item as its row holds
/// it, the target among its members. An update that sets a target and
/// changes the labels records the labels from before as well.
async fn an_event_records_its_writer_and_the_item_with_its_target(store: Arc<dyn WorkGraphStore>) {
    let caller = WorkOwnerKey::agent("writer").expect("key");
    let service = WorkGraphService::new(store.clone())
        .for_caller(caller.clone())
        .await
        .expect("a service bound to the caller");
    assert_eq!(service.caller(), Some(&caller));

    let create: CreateWorkItemWithTargets = serde_json::from_value(
        json!({"title": "Written by a caller", "labels": ["before"], "finish_by": FINISH}),
    )
    .expect("create arguments");
    let created = service
        .create_with_targets(create.request, create.targets)
        .await
        .expect("create");
    let update: UpdateWorkItemWithTargets = serde_json::from_value(json!({
        "id": created.item.id, "expected_revision": created.item.revision,
        "labels": ["after"], "finish_by": {"op": "set", "value": LATER}
    }))
    .expect("update arguments");
    let updated = service
        .update_with_targets(update.request, update.targets)
        .await
        .expect("update");
    assert_eq!(updated.targets.finish_by, Some(at(LATER)));

    let page = service
        .events_page_in_feed(
            WorkGraphEventFilter::default(),
            &WorkGraphFeedFilter::default(),
        )
        .await
        .expect("the event feed");
    let records: Vec<_> = page
        .events
        .iter()
        .filter(|record| record.event.item_id.as_ref() == Some(&created.item.id))
        .collect();
    assert_eq!(records.len(), 2, "one event for each write");

    assert_eq!(records[0].event.kind, WorkGraphEventKind::Created);
    assert_eq!(records[0].actor.as_ref(), Some(&caller));
    assert_eq!(records[0].event.payload["item"]["finish_by"], FINISH);
    assert_eq!(records[0].previous_labels, None);

    assert_eq!(records[1].actor.as_ref(), Some(&caller));
    assert_eq!(records[1].event.payload["item"]["finish_by"], LATER);
    assert_eq!(records[1].event.payload["item"]["labels"], json!(["after"]));
    assert_eq!(
        records[1].previous_labels,
        Some(std::collections::BTreeSet::from(["before".to_string()]))
    );
}

#[tokio::test]
async fn memory_an_event_records_its_writer_and_the_item_with_its_target() {
    an_event_records_its_writer_and_the_item_with_its_target(Arc::new(MemoryWorkGraphStore::new()))
        .await;
}

#[tokio::test]
async fn sqlite_an_event_records_its_writer_and_the_item_with_its_target() {
    let (_directory, store) = sqlite_store();
    an_event_records_its_writer_and_the_item_with_its_target(store).await;
}

// ---- a client of the last release against this release

/// A client of the last release reads an answer of this release through the
/// released item type. It reads past the target and loses nothing else:
/// what it read, written back, is the answer without the target.
///
/// The answer is printed as it was sent (the line that starts with
/// `ANSWER`), so that the released reader of another language can be run
/// against the same bytes.
#[tokio::test]
async fn a_client_of_the_last_release_reads_past_the_target_and_loses_nothing_else() {
    let service = WorkGraphService::new(Arc::new(MemoryWorkGraphStore::new()));
    let created = handle_unscoped_workgraph_tools_call(
        &service,
        "workgraph_create",
        &json!({
            "title": "Read by an older client",
            "description": "Every optional member is set.",
            "priority": "high",
            "labels": ["release", "docs"],
            "due_at": "2001-01-01T00:00:00Z",
            "not_before": "2001-01-02T00:00:00Z",
            "snoozed_until": "2001-01-03T00:00:00Z",
            "external_refs": [{"kind": "tracker", "id": "T-1", "url": "https://tracker.example/T-1"}],
            "evidence_refs": [{"kind": "note", "id": "note-1", "summary": "seen"}],
            "finish_by": FINISH,
        }),
    )
    .await
    .expect("create");
    let claimed = handle_unscoped_workgraph_tools_call(
        &service,
        "workgraph_claim",
        &json!({
            "id": created["item"]["id"],
            "expected_revision": created["item"]["revision"],
            "owner": WorkOwner::new(WorkOwnerKey::agent("claimant").expect("key")),
            "lease_seconds": 600,
        }),
    )
    .await
    .expect("claim");
    let answer = claimed["item"].clone();
    assert_eq!(answer["finish_by"], FINISH);
    assert_eq!(answer["status"], "in_progress");
    println!("ANSWER {answer}");

    let read_by_that_client: WorkItem =
        serde_json::from_value(answer.clone()).expect("the released item type reads the answer");
    let mut without_the_target = answer;
    assert!(
        without_the_target
            .as_object_mut()
            .expect("an object")
            .remove("finish_by")
            .is_some()
    );
    assert_eq!(
        serde_json::to_value(&read_by_that_client).expect("written back"),
        without_the_target,
        "nothing but the target is lost"
    );
}
