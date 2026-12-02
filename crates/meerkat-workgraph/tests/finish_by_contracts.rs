#![allow(clippy::expect_used, clippy::panic)]

//! A work item's finish-by target: item data that gates nothing, carried
//! beside the released item and request types.

mod finish_by_support;

use std::sync::Arc;

use chrono::{DateTime, Utc};
use meerkat_workgraph::{
    ClaimWorkItemRequest, CreateWorkItemRequest, CreateWorkItemWithTargets, GoalCreateRequest,
    GoalCreateWithTargets, MemoryWorkGraphStore, ReadyWorkFilter, UpdateWorkItemRequest,
    UpdateWorkItemWithTargets, WorkFinishByUpdate, WorkGraphError, WorkGraphEventFilter,
    WorkGraphService, WorkGraphStore, WorkGraphToolErrorCode, WorkItem, WorkItemFilter, WorkItemId,
    WorkItemRef, WorkItemTargets, WorkItemTargetsUpdate, WorkItemView, WorkNamespace, WorkOwner,
    WorkOwnerKey, WorkStatus, handle_unscoped_workgraph_tools_call,
};
use serde_json::{Value, json};

const FINISH: &str = "2030-01-02T03:04:05Z";
const LATER: &str = "2030-01-03T03:04:05Z";

fn at(text: &str) -> DateTime<Utc> {
    text.parse().expect("time")
}

fn with(mut base: Value, extra: Value) -> Value {
    base.as_object_mut()
        .expect("object")
        .extend(extra.as_object().expect("extra object").clone());
    base
}

fn create_carrier(extra: Value) -> CreateWorkItemWithTargets {
    serde_json::from_value(with(json!({"title": "Finish-by contract"}), extra))
        .expect("create arguments")
}

fn update_carrier(item: &WorkItem, extra: Value) -> UpdateWorkItemWithTargets {
    serde_json::from_value(with(
        json!({"id": item.id, "expected_revision": item.revision}),
        extra,
    ))
    .expect("update arguments")
}

async fn create(service: &WorkGraphService, extra: Value) -> WorkItemView {
    let create = create_carrier(extra);
    service
        .create_with_targets(create.request, create.targets)
        .await
        .expect("create")
}

async fn update(
    service: &WorkGraphService,
    item: &WorkItem,
    extra: Value,
) -> Result<WorkItemView, WorkGraphError> {
    let update = update_carrier(item, extra);
    service
        .update_with_targets(update.request, update.targets)
        .await
}

async fn events(store: &dyn WorkGraphStore) -> Value {
    serde_json::to_value(
        store
            .list_events(WorkGraphEventFilter::default())
            .await
            .expect("events"),
    )
    .expect("events")
}

async fn target_of(service: &WorkGraphService, id: &WorkItemId) -> Option<DateTime<Utc>> {
    service
        .get_view(None, None, id.clone())
        .await
        .expect("item with its targets")
        .targets
        .finish_by
}

/// The last event recorded for `id` carries the item as its row holds it.
async fn last_event_target(store: &dyn WorkGraphStore, id: &WorkItemId) -> Value {
    store
        .list_events(WorkGraphEventFilter::default())
        .await
        .expect("events")
        .into_iter()
        .rev()
        .find(|event| event.item_id.as_ref() == Some(id) && event.payload.get("item").is_some())
        .expect("an event that carries the item")
        .payload["item"]["finish_by"]
        .clone()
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

// ---- the wire: one object, the released members and the target side by side

#[test]
fn the_create_arguments_hold_the_released_request_and_the_target_side_by_side() {
    let arguments = json!({"title": "Side by side", "priority": "high", "finish_by": FINISH});
    let create: CreateWorkItemWithTargets =
        serde_json::from_value(arguments.clone()).expect("create arguments");
    assert_eq!(create.request.title, "Side by side");
    assert_eq!(create.targets.finish_by, Some(at(FINISH)));
    let written = serde_json::to_value(&create).expect("written");
    assert_eq!(written["title"], arguments["title"]);
    assert_eq!(written["priority"], arguments["priority"]);
    assert_eq!(written["finish_by"], arguments["finish_by"]);
    // The released request beside it holds no such member.
    assert!(
        serde_json::to_value(&create.request)
            .expect("released request")
            .get("finish_by")
            .is_none()
    );
    // No target: the arguments are exactly the released request's.
    let plain = create_carrier(json!({}));
    assert!(plain.targets.is_none());
    assert_eq!(
        serde_json::to_value(&plain).expect("written"),
        serde_json::to_value(&plain.request).expect("released request")
    );
}

/// Stated limit: a host of the last release reads a request body through the
/// released request types, which are unchanged here. They read past the
/// target, so that host drops it without a word.
#[test]
fn a_released_request_reads_past_the_target_and_drops_it() {
    let create: CreateWorkItemRequest =
        serde_json::from_value(json!({"title": "Older host", "finish_by": FINISH}))
            .expect("the released create request reads the body");
    assert!(
        serde_json::to_value(create)
            .expect("request")
            .get("finish_by")
            .is_none()
    );
    let update: UpdateWorkItemRequest = serde_json::from_value(json!({
        "id": "work_item", "expected_revision": 0,
        "finish_by": {"op": "set", "value": FINISH}
    }))
    .expect("the released update request reads the body");
    assert!(
        serde_json::to_value(update)
            .expect("request")
            .get("finish_by")
            .is_none()
    );
    let goal: GoalCreateRequest = serde_json::from_value(json!({
        "title": "Older host goal",
        "target": {"kind": "owner", "owner_key": WorkOwnerKey::agent("owner").expect("owner")},
        "finish_by": FINISH
    }))
    .expect("the released goal request reads the body");
    assert!(
        serde_json::to_value(goal)
            .expect("request")
            .get("finish_by")
            .is_none()
    );
}

#[test]
fn update_arguments_keep_on_absent_and_null_and_set_or_clear_by_a_tagged_operation() {
    let item_id = json!({"id": "work_item", "expected_revision": 3});
    let read = |extra: Value| {
        serde_json::from_value::<UpdateWorkItemWithTargets>(with(item_id.clone(), extra))
    };
    assert!(read(json!({})).expect("absent").targets.is_keep());
    assert!(
        read(json!({"finish_by": null}))
            .expect("null")
            .targets
            .is_keep()
    );
    assert_eq!(
        read(json!({"finish_by": {"op": "set", "value": FINISH}}))
            .expect("set")
            .targets,
        WorkItemTargetsUpdate::with_finish_by(WorkFinishByUpdate::Set(at(FINISH)))
    );
    assert_eq!(
        read(json!({"finish_by": {"op": "clear"}}))
            .expect("clear")
            .targets,
        WorkItemTargetsUpdate::with_finish_by(WorkFinishByUpdate::Clear)
    );
    for operation in [
        json!({"op": "set"}),
        json!({"op": "set", "value": null}),
        json!({"op": "clear", "value": null}),
        json!({"op": "clear", "value": FINISH}),
        json!({"op": "unknown"}),
        json!(FINISH),
    ] {
        assert!(
            read(json!({"finish_by": operation.clone()})).is_err(),
            "{operation} must be refused"
        );
    }
}

#[test]
fn an_item_is_answered_as_one_object_with_its_target_beside_its_released_members() {
    let (item, _) = meerkat_workgraph::WorkGraphMachine::create_item(
        serde_json::from_value(json!({"title": "Answered"})).expect("request"),
        "test-realm".to_string(),
        WorkNamespace::default(),
        at("2026-11-18T08:00:00Z"),
    )
    .expect("create");
    let released = serde_json::to_value(&item).expect("released item");
    // No target: the answer is the released item, member for member.
    let plain = WorkItemView::without_targets(item.clone());
    assert_eq!(serde_json::to_value(&plain).expect("view"), released);
    // A target: the same object and one more member.
    let view = WorkItemView::new(item.clone(), WorkItemTargets::with_finish_by(at(FINISH)));
    let answered = serde_json::to_value(&view).expect("view");
    assert_eq!(answered["finish_by"], FINISH);
    let mut without = answered.clone();
    without.as_object_mut().expect("object").remove("finish_by");
    assert_eq!(without, released);
    // It reads back whole, and the released item reads the same object.
    let read: WorkItemView = serde_json::from_value(answered.clone()).expect("read view");
    assert_eq!(read, view);
    let read_released: WorkItem = serde_json::from_value(answered).expect("released reader");
    assert_eq!(read_released, item);
}

#[test]
fn clear_decoder_matches_the_advertised_no_content_schema() {
    let tools = meerkat_workgraph::workgraph_tools_list();
    let update_tool = tools
        .iter()
        .find(|tool| tool["name"] == "workgraph_update")
        .expect("update tool");
    let clear = update_tool["inputSchema"]["properties"]["finish_by"]["oneOf"]
        .as_array()
        .expect("variants")
        .iter()
        .find(|variant| variant["properties"]["op"]["const"] == "clear")
        .expect("clear schema");
    assert_eq!(clear["additionalProperties"], false);
    assert_eq!(
        clear["properties"].as_object().expect("properties").len(),
        1
    );
    assert!(serde_json::from_value::<WorkFinishByUpdate>(json!({"op": "clear"})).is_ok());
    assert!(
        serde_json::from_value::<WorkFinishByUpdate>(json!({"op": "clear", "value": null}))
            .is_err()
    );
}

#[cfg(feature = "schema")]
#[test]
fn derived_finish_by_schema_and_decoder_agree_on_clear_content() {
    let schema = serde_json::to_value(schemars::schema_for!(WorkFinishByUpdate)).expect("schema");
    let clear = schema["oneOf"]
        .as_array()
        .expect("variants")
        .iter()
        .find(|variant| variant["properties"]["op"]["const"] == "clear")
        .expect("clear variant");
    assert_eq!(clear["additionalProperties"], false);
    assert!(clear["properties"].get("value").is_none());
    assert!(
        serde_json::from_value::<WorkFinishByUpdate>(json!({"op": "clear", "value": null}))
            .is_err()
    );
}

#[test]
fn finish_by_tool_schema_normalization_preserves_tagged_operations() {
    fn complete_containers(schema: &Value) {
        match schema {
            Value::Object(fields) => {
                if fields.get("type").and_then(Value::as_str) == Some("object") {
                    assert!(fields.contains_key("properties"));
                }
                if fields.get("type").and_then(Value::as_str) == Some("array") {
                    assert!(fields.contains_key("items"));
                }
                for value in fields.values() {
                    complete_containers(value);
                }
            }
            Value::Array(values) => {
                for value in values {
                    complete_containers(value);
                }
            }
            _ => {}
        }
    }
    let tools = meerkat_workgraph::workgraph_tools_list();
    let tool = tools
        .iter()
        .find(|tool| tool["name"] == "workgraph_update")
        .expect("update");
    complete_containers(&tool["inputSchema"]);
    let normalized = meerkat_core::schema::MeerkatSchema::new(tool["inputSchema"].clone())
        .expect("native schema");
    assert_eq!(
        normalized.as_value()["properties"]["finish_by"],
        tool["inputSchema"]["properties"]["finish_by"]
    );
}

// ---- both built-in stores

/// A target is item data: the item is ready and claimable now, and the dates
/// that gate still gate with a target beside them.
async fn a_target_gates_nothing(store: Arc<dyn WorkGraphStore>) {
    let service = WorkGraphService::new(store.clone());
    let created = create(&service, json!({"finish_by": FINISH})).await;
    assert_eq!(created.targets.finish_by, Some(at(FINISH)));
    assert_eq!(
        last_event_target(store.as_ref(), &created.item.id).await,
        FINISH
    );
    let ready = service
        .ready(ReadyWorkFilter::default())
        .await
        .expect("ready");
    assert!(ready.iter().any(|item| item.id == created.item.id));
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
        .expect("claim now");
    assert_eq!(claimed.status, WorkStatus::InProgress);
    assert_eq!(target_of(&service, &claimed.id).await, Some(at(FINISH)));

    let gated = create(
        &service,
        json!({"not_before": "2099-01-01T00:00:00Z", "finish_by": "2020-01-01T00:00:00Z"}),
    )
    .await;
    let ready = service
        .ready(ReadyWorkFilter::default())
        .await
        .expect("ready");
    assert!(!ready.iter().any(|item| item.id == gated.item.id));
}

#[tokio::test]
async fn memory_a_target_gates_nothing() {
    a_target_gates_nothing(Arc::new(MemoryWorkGraphStore::new())).await;
}

#[tokio::test]
async fn sqlite_a_target_gates_nothing() {
    let (_directory, store) = sqlite_store();
    a_target_gates_nothing(store).await;
}

/// Absent and null keep the target, a tagged operation sets or clears it,
/// each in one write with the item under its revision check. A stale
/// revision writes neither the item nor the target nor an event.
async fn update_keeps_sets_and_clears_in_one_write(store: Arc<dyn WorkGraphStore>) -> WorkItemView {
    let service = WorkGraphService::new(store.clone());
    let created = create(&service, json!({"finish_by": FINISH})).await;
    let first = created.item.revision;

    let kept = update(&service, &created.item, json!({"title": "Keep absent"}))
        .await
        .expect("absent keeps");
    assert_eq!(kept.targets.finish_by, Some(at(FINISH)));
    let kept = update(&service, &kept.item, json!({"finish_by": null}))
        .await
        .expect("null keeps");
    assert_eq!(kept.targets.finish_by, Some(at(FINISH)));
    assert_eq!(kept.item.revision, first + 2);

    let before = events(store.as_ref()).await;
    let stale = update_carrier(&kept.item, json!({"finish_by": {"op": "clear"}}));
    let mut stale_request = stale.request;
    stale_request.expected_revision = kept.item.revision + 1;
    let refused = service
        .update_with_targets(stale_request, stale.targets)
        .await;
    assert!(matches!(refused, Err(WorkGraphError::StaleRevision { .. })));
    assert_eq!(events(store.as_ref()).await, before);
    assert_eq!(target_of(&service, &kept.item.id).await, Some(at(FINISH)));

    let set = update(
        &service,
        &kept.item,
        json!({"finish_by": {"op": "set", "value": LATER}}),
    )
    .await
    .expect("set");
    assert_eq!(set.targets.finish_by, Some(at(LATER)));
    assert_eq!(set.item.revision, first + 3);
    assert_eq!(target_of(&service, &set.item.id).await, Some(at(LATER)));
    assert_eq!(last_event_target(store.as_ref(), &set.item.id).await, LATER);

    let cleared = update(&service, &set.item, json!({"finish_by": {"op": "clear"}}))
        .await
        .expect("clear");
    assert_eq!(cleared.targets.finish_by, None);
    assert_eq!(cleared.item.revision, first + 4);
    assert_eq!(target_of(&service, &cleared.item.id).await, None);
    assert!(
        last_event_target(store.as_ref(), &cleared.item.id)
            .await
            .is_null()
    );

    update(
        &service,
        &cleared.item,
        json!({"finish_by": {"op": "set", "value": FINISH}}),
    )
    .await
    .expect("set again")
}

#[tokio::test]
async fn memory_update_keeps_sets_and_clears_in_one_write() {
    update_keeps_sets_and_clears_in_one_write(Arc::new(MemoryWorkGraphStore::new())).await;
}

#[tokio::test]
async fn sqlite_update_survives_projection_rebuild_and_reopen() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let path = directory.path().join("work.sqlite3");
    let store = Arc::new(meerkat_workgraph::SqliteWorkGraphStore::open(&path).expect("open"));
    let last = update_keeps_sets_and_clears_in_one_write(store.clone()).await;
    store
        .rebuild_projection_from_events()
        .expect("rebuild from the events");
    let service = WorkGraphService::new(store.clone());
    assert_eq!(
        service
            .get_view(None, None, last.item.id.clone())
            .await
            .expect("rebuilt"),
        last
    );
    drop(service);
    drop(store);
    let reopened = WorkGraphService::new(Arc::new(
        meerkat_workgraph::SqliteWorkGraphStore::open(path).expect("reopen"),
    ));
    assert_eq!(
        reopened
            .get_view(None, None, last.item.id.clone())
            .await
            .expect("reopened"),
        last
    );
}

async fn tool(service: &WorkGraphService, name: &str, arguments: Value) -> Value {
    handle_unscoped_workgraph_tools_call(service, name, &arguments)
        .await
        .unwrap_or_else(|error| panic!("{name} refused: {error:?}"))
}

/// The build that wrote a target does not drop it: after every released
/// verb that rewrites the item, the row still holds the target, the verb's
/// own answer carries it, and so does the event the verb recorded.
async fn every_released_verb_keeps_the_target(store: Arc<dyn WorkGraphStore>) {
    let service = WorkGraphService::new(store.clone());
    let created = tool(
        &service,
        "workgraph_create",
        json!({"title": "Kept through every verb", "finish_by": FINISH}),
    )
    .await;
    assert_eq!(created["item"]["finish_by"], FINISH);
    let id: WorkItemId = serde_json::from_value(created["item"]["id"].clone()).expect("id");
    let mut revision = created["item"]["revision"].as_u64().expect("revision");

    // The verb's answer carries the target; its revision is the next one to
    // name.
    fn after(verb: &str, answer: &Value) -> u64 {
        assert_eq!(
            answer["item"]["finish_by"], FINISH,
            "the answer of {verb} carries the target"
        );
        answer["item"]["revision"].as_u64().expect("revision")
    }

    let answer = tool(
        &service,
        "workgraph_update",
        json!({"id": id, "expected_revision": revision, "title": "Renamed"}),
    )
    .await;
    revision = after("update", &answer);
    assert_eq!(last_event_target(store.as_ref(), &id).await, FINISH);

    let answer = tool(
        &service,
        "workgraph_add_evidence",
        json!({
            "id": id, "expected_revision": revision,
            "evidence": meerkat_workgraph::WorkEvidenceRef::new("note", "kept-1")
        }),
    )
    .await;
    revision = after("add_evidence", &answer);
    assert_eq!(last_event_target(store.as_ref(), &id).await, FINISH);

    let answer = tool(
        &service,
        "workgraph_claim",
        serde_json::to_value(ClaimWorkItemRequest {
            id: id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: revision,
            owner: WorkOwner::new(WorkOwnerKey::agent("claimant").expect("key")),
            lease_seconds: None,
            lease_expires_at: None,
        })
        .expect("claim arguments"),
    )
    .await;
    revision = after("claim", &answer);
    assert_eq!(last_event_target(store.as_ref(), &id).await, FINISH);

    let answer = tool(
        &service,
        "workgraph_release",
        json!({"id": id, "expected_revision": revision}),
    )
    .await;
    after("release", &answer);
    assert_eq!(last_event_target(store.as_ref(), &id).await, FINISH);

    // A link rewrites the items it makes dependent.
    let blocker = tool(
        &service,
        "workgraph_create",
        json!({"title": "Blocker", "finish_by": LATER}),
    )
    .await;
    let blocker_id: WorkItemId =
        serde_json::from_value(blocker["item"]["id"].clone()).expect("blocker id");
    tool(
        &service,
        "workgraph_link",
        json!({"kind": "blocks", "from_id": blocker_id, "to_id": id}),
    )
    .await;
    assert_eq!(target_of(&service, &id).await, Some(at(FINISH)));
    assert_eq!(target_of(&service, &blocker_id).await, Some(at(LATER)));
    revision = service
        .get(None, None, id.clone())
        .await
        .expect("linked item")
        .revision;

    let answer = tool(
        &service,
        "workgraph_block",
        json!({"id": id, "expected_revision": revision}),
    )
    .await;
    revision = after("block", &answer);
    assert_eq!(last_event_target(store.as_ref(), &id).await, FINISH);

    // Every read answers the item with its target.
    let got = tool(&service, "workgraph_get", json!({"id": id})).await;
    assert_eq!(got["item"]["finish_by"], FINISH);
    let listed = tool(&service, "workgraph_list", json!({})).await;
    let listed_item = listed["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["id"] == json!(id))
        .expect("listed item");
    assert_eq!(listed_item["finish_by"], FINISH);
    let snapshot = tool(&service, "workgraph_snapshot", json!({})).await;
    let snapshot_item = snapshot["snapshot"]["items"]
        .as_array()
        .expect("snapshot items")
        .iter()
        .find(|item| item["id"] == json!(id))
        .expect("snapshot item");
    assert_eq!(snapshot_item["finish_by"], FINISH);

    // A close is the item-and-attention write; the terminal row keeps it.
    let answer = tool(
        &service,
        "workgraph_close",
        json!({"id": id, "expected_revision": revision, "status": "cancelled"}),
    )
    .await;
    after("close", &answer);
    assert_eq!(answer["item"]["status"], "cancelled");
    assert_eq!(last_event_target(store.as_ref(), &id).await, FINISH);
    assert_eq!(target_of(&service, &id).await, Some(at(FINISH)));

    // A parent closed by its failed child's join is rewritten by the store's
    // own reconcile, with no request naming it.
    let parent = tool(
        &service,
        "workgraph_create",
        json!({
            "title": "Parent", "failed_child_join_policy": "propagate", "finish_by": FINISH
        }),
    )
    .await;
    let parent_id: WorkItemId =
        serde_json::from_value(parent["item"]["id"].clone()).expect("parent id");
    let child = tool(&service, "workgraph_create", json!({"title": "Child"})).await;
    let child_id: WorkItemId =
        serde_json::from_value(child["item"]["id"].clone()).expect("child id");
    tool(
        &service,
        "workgraph_link",
        json!({"kind": "parent", "from_id": child_id, "to_id": parent_id}),
    )
    .await;
    let child_revision = service
        .get(None, None, child_id.clone())
        .await
        .expect("child")
        .revision;
    tool(
        &service,
        "workgraph_close",
        json!({"id": child_id, "expected_revision": child_revision, "status": "failed"}),
    )
    .await;
    // A claim of the parent now meets the failed child: the store reconciles
    // the join and closes the parent in its own write.
    let parent_revision = service
        .get(None, None, parent_id.clone())
        .await
        .expect("parent")
        .revision;
    let answer = tool(
        &service,
        "workgraph_claim",
        serde_json::to_value(ClaimWorkItemRequest {
            id: parent_id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: parent_revision,
            owner: WorkOwner::new(WorkOwnerKey::agent("claimant").expect("key")),
            lease_seconds: None,
            lease_expires_at: None,
        })
        .expect("claim arguments"),
    )
    .await;
    after("the child join's reconcile", &answer);
    assert_eq!(answer["item"]["status"], "failed");
    let joined = service
        .get_view(None, None, parent_id.clone())
        .await
        .expect("parent after its child failed");
    assert_eq!(joined.item.status, WorkStatus::Failed);
    assert_eq!(joined.targets.finish_by, Some(at(FINISH)));
    assert_eq!(last_event_target(store.as_ref(), &parent_id).await, FINISH);
}

#[tokio::test]
async fn memory_every_released_verb_keeps_the_target() {
    every_released_verb_keeps_the_target(Arc::new(MemoryWorkGraphStore::new())).await;
}

#[tokio::test]
async fn sqlite_every_released_verb_keeps_the_target() {
    let (_directory, store) = sqlite_store();
    every_released_verb_keeps_the_target(store.clone()).await;
    // And the projection rebuilt from the recorded events holds every target
    // the rows held.
    let service = WorkGraphService::new(store.clone());
    let before = service
        .snapshot_views(Default::default())
        .await
        .expect("snapshot")
        .items;
    assert!(before.iter().any(|view| !view.targets.is_none()));
    store
        .rebuild_projection_from_events()
        .expect("rebuild from the events");
    let mut rebuilt = service
        .snapshot_views(Default::default())
        .await
        .expect("rebuilt snapshot")
        .items;
    let mut expected = before;
    expected.sort_by(|left, right| left.item.id.cmp(&right.item.id));
    rebuilt.sort_by(|left, right| left.item.id.cmp(&right.item.id));
    assert_eq!(rebuilt, expected);
}

/// An item in a terminal status takes no update, so its target can be
/// neither set nor cleared there, and nothing is written.
async fn a_terminal_item_refuses_a_set_and_a_clear_without_a_write(store: Arc<dyn WorkGraphStore>) {
    let service = WorkGraphService::new(store.clone());
    let created = create(&service, json!({"finish_by": FINISH})).await;
    let closed = service
        .close(
            serde_json::from_value(json!({
                "id": created.item.id, "expected_revision": created.item.revision,
                "status": "cancelled"
            }))
            .expect("close request"),
        )
        .await
        .expect("close");
    assert_eq!(closed.status, WorkStatus::Cancelled);
    let before = events(store.as_ref()).await;
    for operation in [json!({"op": "set", "value": LATER}), json!({"op": "clear"})] {
        let refused = update(&service, &closed, json!({"finish_by": operation})).await;
        assert!(refused.is_err(), "a terminal item takes no update");
        assert_eq!(events(store.as_ref()).await, before);
        let read = service
            .get_view(None, None, closed.id.clone())
            .await
            .expect("unchanged item");
        assert_eq!(read.item, closed);
        assert_eq!(read.targets.finish_by, Some(at(FINISH)));
    }
}

#[tokio::test]
async fn memory_a_terminal_item_refuses_a_set_and_a_clear_without_a_write() {
    a_terminal_item_refuses_a_set_and_a_clear_without_a_write(
        Arc::new(MemoryWorkGraphStore::new()),
    )
    .await;
}

#[tokio::test]
async fn sqlite_a_terminal_item_refuses_a_set_and_a_clear_without_a_write() {
    let (_directory, store) = sqlite_store();
    a_terminal_item_refuses_a_set_and_a_clear_without_a_write(store).await;
}

/// A goal's item takes its target in the goal's own write, and the target
/// changes neither the attention authority nor the binding.
async fn a_goal_takes_its_target_in_its_own_write(store: Arc<dyn WorkGraphStore>) {
    use meerkat_workgraph::{AttentionProjectionRequest, GoalAttentionTarget};
    let service = WorkGraphService::new(store.clone());
    let target = GoalAttentionTarget::Owner {
        owner_key: WorkOwnerKey::agent("finish-by-owner").expect("owner"),
    };
    let goal: GoalCreateWithTargets = serde_json::from_value(json!({
        "title": "Informational target", "target": target, "finish_by": FINISH
    }))
    .expect("goal arguments");
    let created = service
        .create_goal_with_targets(goal.request, goal.targets)
        .await
        .expect("goal");
    assert_eq!(created.item.targets.finish_by, Some(at(FINISH)));
    assert_eq!(
        serde_json::to_value(&created).expect("goal answer")["item"]["finish_by"],
        FINISH
    );
    assert_eq!(
        last_event_target(store.as_ref(), &created.item.item.id).await,
        FINISH
    );
    let projection_request = AttentionProjectionRequest {
        binding_id: created.attention.binding_id.clone(),
        realm_id: None,
        namespace: None,
    };
    let before = service
        .attention_projection(projection_request.clone())
        .await
        .expect("a future target is still projected")
        .projection;
    let cleared = update(
        &service,
        &created.item.item,
        json!({"finish_by": {"op": "clear"}}),
    )
    .await
    .expect("clear");
    let after = service
        .attention_projection(projection_request)
        .await
        .expect("still projected after the clear")
        .projection;
    assert_eq!(before.authority, after.authority);
    assert_eq!(before.binding_revision, after.binding_revision);
    assert_eq!(before.binding_id, after.binding_id);
    assert_eq!(after.item_revision, cleared.item.revision);
    assert_eq!(before.text.title, after.text.title);
    let status = service
        .goal_status_view(meerkat_workgraph::GoalStatusRequest {
            binding_id: created.attention.binding_id.clone(),
            realm_id: None,
            namespace: None,
        })
        .await
        .expect("goal status");
    assert_eq!(status.item.targets.finish_by, None);
}

#[tokio::test]
async fn memory_a_goal_takes_its_target_in_its_own_write() {
    a_goal_takes_its_target_in_its_own_write(Arc::new(MemoryWorkGraphStore::new())).await;
}

#[tokio::test]
async fn sqlite_a_goal_takes_its_target_in_its_own_write() {
    let (_directory, store) = sqlite_store();
    a_goal_takes_its_target_in_its_own_write(store).await;
}

#[tokio::test]
async fn a_target_does_not_reorder_ready_items() {
    let store = Arc::new(MemoryWorkGraphStore::new());
    let service = WorkGraphService::new(store.clone());
    let mut ids = Vec::new();
    for (priority, finish_by) in [
        ("medium", "2030-01-25T08:00:00Z"),
        ("medium", "2030-01-19T08:00:00Z"),
        ("high", "2030-01-30T08:00:00Z"),
    ] {
        let created = create(
            &service,
            json!({"priority": priority, "finish_by": finish_by}),
        )
        .await;
        ids.push(created.item.id);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let ready = service
        .ready(ReadyWorkFilter::default())
        .await
        .expect("ready");
    assert_eq!(
        ready.into_iter().map(|item| item.id).collect::<Vec<_>>(),
        vec![ids[2].clone(), ids[0].clone(), ids[1].clone()]
    );
}

#[tokio::test]
async fn malformed_finish_by_tool_updates_return_typed_errors_without_writes() {
    let store = Arc::new(MemoryWorkGraphStore::new());
    let service = WorkGraphService::new(store.clone());
    let created = create(&service, json!({"finish_by": FINISH})).await;
    let before = events(store.as_ref()).await;
    for operation in [
        json!({"op": "clear", "value": null}),
        json!({"op": "set", "value": "not-a-time"}),
        json!({"op": "set", "value": LATER, "extra": true}),
        json!({"op": "clear", "extra": true}),
    ] {
        let error = handle_unscoped_workgraph_tools_call(
            &service,
            "workgraph_update",
            &json!({
                "id": created.item.id, "expected_revision": created.item.revision,
                "finish_by": operation
            }),
        )
        .await
        .expect_err("malformed update");
        assert_eq!(error.code, WorkGraphToolErrorCode::InvalidArguments);
        assert!(!error.message.is_empty());
        assert_eq!(
            service
                .get_view(None, None, created.item.id.clone())
                .await
                .expect("unchanged item"),
            created
        );
        assert_eq!(events(store.as_ref()).await, before);
    }
}

// ---- one read: an item and its targets

/// The reads that answer an item with its targets.
#[derive(Clone, Copy, Debug)]
enum ViewRead {
    Get,
    GoalStatus,
    List,
    Ready,
    Snapshot,
}

/// A read answers an item and its targets from one store read, so no write
/// lands between the two. The held view lets a clear of the target land the
/// moment a read of targets alone is asked, which is where a view made by
/// two reads has its gap: the answer is the item as its write left it beside
/// the target that write gave it, and no second read was asked.
async fn a_read_answers_an_item_and_its_target_from_one_store_read(store: Arc<dyn WorkGraphStore>) {
    use meerkat_workgraph::{GoalAttentionTarget, GoalStatusRequest, WorkGraphSnapshotFilter};
    let writer = WorkGraphService::new(store.clone());
    for read in [
        ViewRead::Get,
        ViewRead::GoalStatus,
        ViewRead::List,
        ViewRead::Ready,
        ViewRead::Snapshot,
    ] {
        let (created, binding_id) = match read {
            ViewRead::GoalStatus => {
                let goal: GoalCreateWithTargets = serde_json::from_value(json!({
                    "title": "One read",
                    "target": GoalAttentionTarget::Owner {
                        owner_key: WorkOwnerKey::agent("one-read-owner").expect("owner"),
                    },
                    "finish_by": FINISH
                }))
                .expect("goal arguments");
                let goal = writer
                    .create_goal_with_targets(goal.request, goal.targets)
                    .await
                    .expect("goal");
                (goal.item, Some(goal.attention.binding_id))
            }
            _ => (create(&writer, json!({"finish_by": FINISH})).await, None),
        };
        assert_eq!(created.targets.finish_by, Some(at(FINISH)));

        let held = finish_by_support::HeldSecondRead::over(store.clone());
        let clear_store = store.clone();
        let clear_item = created.item.clone();
        held.land_between(Box::pin(async move {
            let writer = WorkGraphService::new(clear_store);
            update(&writer, &clear_item, json!({"finish_by": {"op": "clear"}}))
                .await
                .expect("the clear lands between the two reads");
        }))
        .await;
        let reader = WorkGraphService::new(held.clone());
        let id = created.item.id.clone();
        let of_page = |items: Vec<WorkItemView>| {
            items
                .into_iter()
                .find(|view| view.item.id == id)
                .unwrap_or_else(|| panic!("{read:?}: the item is on the page"))
        };
        let view = match read {
            ViewRead::Get => reader.get_view(None, None, id.clone()).await.expect("get"),
            ViewRead::GoalStatus => {
                reader
                    .goal_status_view(GoalStatusRequest {
                        binding_id: binding_id.expect("the goal's binding"),
                        realm_id: None,
                        namespace: None,
                    })
                    .await
                    .expect("goal status")
                    .item
            }
            ViewRead::List => of_page(
                reader
                    .list_page_views(WorkItemFilter::default())
                    .await
                    .expect("list")
                    .items,
            ),
            ViewRead::Ready => of_page(
                reader
                    .ready_page_views(ReadyWorkFilter::default())
                    .await
                    .expect("ready")
                    .items,
            ),
            ViewRead::Snapshot => of_page(
                reader
                    .snapshot_views(WorkGraphSnapshotFilter::default())
                    .await
                    .expect("snapshot")
                    .items,
            ),
        };
        assert_eq!(
            view, created,
            "{read:?}: the item as its write left it, beside the target that write gave it"
        );
        assert_eq!(
            held.second_reads(),
            0,
            "{read:?}: one store read answered the item and its targets"
        );
    }
}

#[tokio::test]
async fn memory_a_read_answers_an_item_and_its_target_from_one_store_read() {
    a_read_answers_an_item_and_its_target_from_one_store_read(
        Arc::new(MemoryWorkGraphStore::new()),
    )
    .await;
}

#[tokio::test]
async fn sqlite_a_read_answers_an_item_and_its_target_from_one_store_read() {
    let (_directory, store) = sqlite_store();
    a_read_answers_an_item_and_its_target_from_one_store_read(store).await;
}

/// Each item of a page is answered beside its own target, through the
/// service's order and its cut: the newest two of three items, one of them
/// without a target.
async fn each_item_of_a_page_is_answered_beside_its_own_target(store: Arc<dyn WorkGraphStore>) {
    use meerkat_workgraph::WorkGraphSnapshotFilter;
    let service = WorkGraphService::new(store.clone());
    let mut created = Vec::new();
    for extra in [
        json!({"title": "First", "finish_by": FINISH}),
        json!({"title": "Second"}),
        json!({"title": "Third", "finish_by": LATER}),
    ] {
        created.push(create(&service, extra).await);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let newest_two = vec![created[2].clone(), created[1].clone()];
    let listed = service
        .list_page_views(WorkItemFilter {
            limit: Some(2),
            ..Default::default()
        })
        .await
        .expect("list");
    assert_eq!(listed.items, newest_two);
    let snapshot = service
        .snapshot_views(WorkGraphSnapshotFilter {
            limit: Some(2),
            ..Default::default()
        })
        .await
        .expect("snapshot");
    assert_eq!(snapshot.items, newest_two);
    let ready = service
        .ready_page_views(ReadyWorkFilter::default())
        .await
        .expect("ready");
    assert_eq!(ready.items, created);
}

#[tokio::test]
async fn memory_each_item_of_a_page_is_answered_beside_its_own_target() {
    each_item_of_a_page_is_answered_beside_its_own_target(Arc::new(MemoryWorkGraphStore::new()))
        .await;
}

#[tokio::test]
async fn sqlite_each_item_of_a_page_is_answered_beside_its_own_target() {
    let (_directory, store) = sqlite_store();
    each_item_of_a_page_is_answered_beside_its_own_target(store).await;
}

// ---- an update that keeps every target answers from its own write

/// An update that names no target keeps the item's targets. Its answer is
/// the item with those targets as the write left them, taken from the one
/// write: no read of targets alone follows the commit, so a store that
/// cannot make that read does not answer a write that happened as a
/// failure.
async fn an_update_that_keeps_the_target_answers_from_its_own_write(
    store: Arc<dyn WorkGraphStore>,
) {
    let direct = WorkGraphService::new(store.clone());
    let created = create(&direct, json!({"finish_by": FINISH})).await;
    let held = finish_by_support::HeldSecondRead::over(store.clone());
    held.fail_second_reads();
    let service = WorkGraphService::new(held.clone());

    let renamed = update(&service, &created.item, json!({"title": "Renamed"})).await;
    // Whatever was answered, the write is committed.
    let stored = direct
        .get_view(None, None, created.item.id.clone())
        .await
        .expect("the item");
    assert_eq!(stored.item.title, "Renamed");
    assert_eq!(stored.item.revision, created.item.revision + 1);
    assert_eq!(stored.targets, created.targets, "a keep leaves the target");
    let renamed = renamed.expect("a committed update is not answered as a failure");
    assert_eq!(
        renamed, stored,
        "the answer is the item and its target as the write left them"
    );
    assert_eq!(held.second_reads(), 0, "no read of targets alone was asked");
}

#[tokio::test]
async fn memory_an_update_that_keeps_the_target_answers_from_its_own_write() {
    an_update_that_keeps_the_target_answers_from_its_own_write(Arc::new(
        MemoryWorkGraphStore::new(),
    ))
    .await;
}

#[tokio::test]
async fn sqlite_an_update_that_keeps_the_target_answers_from_its_own_write() {
    let (_directory, store) = sqlite_store();
    an_update_that_keeps_the_target_answers_from_its_own_write(store).await;
}

/// What an update of `item` with `extra`, which names no target, is refused
/// with: by the released update, and by the update with targets.
async fn refusals_of_an_update(
    service: &WorkGraphService,
    item: &WorkItem,
    extra: Value,
) -> (String, String) {
    let released = service
        .update(update_carrier(item, extra.clone()).request)
        .await
        .expect_err("the released update is refused");
    let kept = update(service, item, extra)
        .await
        .expect_err("the update that keeps the targets is refused");
    (format!("{released:?}"), format!("{kept:?}"))
}

/// An update that keeps every target is refused exactly as the released
/// update is, and writes as little: for a revision that is not the item's,
/// and for an item the store does not hold.
async fn a_keep_update_is_refused_as_the_released_update_is(store: Arc<dyn WorkGraphStore>) {
    let service = WorkGraphService::new(store.clone());
    let created = create(&service, json!({"finish_by": FINISH})).await;
    let before = events(store.as_ref()).await;

    let mut stale = created.item.clone();
    stale.revision += 7;
    let (released, kept) = refusals_of_an_update(&service, &stale, json!({"title": "Stale"})).await;
    assert_eq!(kept, released, "a revision that is not the item's");

    let elsewhere = create(
        &WorkGraphService::new(Arc::new(MemoryWorkGraphStore::new())),
        json!({}),
    )
    .await;
    let (released, kept) =
        refusals_of_an_update(&service, &elsewhere.item, json!({"title": "Missing"})).await;
    assert_eq!(kept, released, "an item the store does not hold");

    assert_eq!(
        events(store.as_ref()).await,
        before,
        "a refused update writes nothing"
    );
    assert_eq!(
        service
            .get_view(None, None, created.item.id.clone())
            .await
            .expect("the item"),
        created,
        "the item and its target are as they were"
    );
}

#[tokio::test]
async fn memory_a_keep_update_is_refused_as_the_released_update_is() {
    a_keep_update_is_refused_as_the_released_update_is(Arc::new(MemoryWorkGraphStore::new())).await;
}

#[tokio::test]
async fn sqlite_a_keep_update_is_refused_as_the_released_update_is() {
    let (_directory, store) = sqlite_store();
    a_keep_update_is_refused_as_the_released_update_is(store).await;
}

/// The store's own revision check answers an update that keeps every
/// target as it answers the released update. A write that lands after the
/// service read the item and before its own write reaches the store is met
/// there with a stale revision; the late update writes nothing, and the
/// item and its target are as the first write left them.
async fn a_keep_update_that_meets_a_write_is_refused_by_the_store(store: Arc<dyn WorkGraphStore>) {
    let direct = WorkGraphService::new(store.clone());
    for with_targets in [false, true] {
        let created = create(&direct, json!({"finish_by": FINISH})).await;
        let held = finish_by_support::HeldSecondRead::over(store.clone());
        let first = {
            let direct = direct.clone();
            let item = created.item.clone();
            Box::pin(async move {
                // The released update, whichever form the late one takes.
                direct
                    .update(update_carrier(&item, json!({"title": "Landed first"})).request)
                    .await
                    .expect("the write that lands first");
            })
        };
        held.land_before_update(first).await;
        let service = WorkGraphService::new(held.clone());

        let late = if with_targets {
            update(&service, &created.item, json!({"title": "Late"}))
                .await
                .map(|view| view.item)
        } else {
            service
                .update(update_carrier(&created.item, json!({"title": "Late"})).request)
                .await
        };
        let refused = late.expect_err("the store refuses the late update");
        assert!(
            matches!(
                refused,
                WorkGraphError::StaleRevision { expected, actual, .. }
                    if expected == created.item.revision && actual == created.item.revision + 1
            ),
            "with targets {with_targets}: {refused:?}"
        );
        let stored = direct
            .get_view(None, None, created.item.id.clone())
            .await
            .expect("the item");
        assert_eq!(
            stored.item.title, "Landed first",
            "with targets {with_targets}"
        );
        assert_eq!(stored.item.revision, created.item.revision + 1);
        assert_eq!(stored.targets, created.targets, "the target is kept");
        assert_eq!(held.second_reads(), 0, "with targets {with_targets}");
    }
}

#[tokio::test]
async fn memory_a_keep_update_that_meets_a_write_is_refused_by_the_store() {
    a_keep_update_that_meets_a_write_is_refused_by_the_store(Arc::new(MemoryWorkGraphStore::new()))
        .await;
}

#[tokio::test]
async fn sqlite_a_keep_update_that_meets_a_write_is_refused_by_the_store() {
    let (_directory, store) = sqlite_store();
    a_keep_update_that_meets_a_write_is_refused_by_the_store(store).await;
}

/// On a store that keeps no targets an update that names none is the
/// released update, answered with the item and no target: nothing is read
/// after the write, so a store that cannot read targets alone still
/// answers the write that happened.
#[tokio::test]
async fn a_keep_update_on_a_store_without_targets_reads_nothing_after_its_write() {
    let store = finish_by_support::host_store();
    let direct = WorkGraphService::new(store.clone());
    let plain = create(&direct, json!({})).await;
    let held = finish_by_support::HeldSecondRead::over(store.clone());
    held.fail_second_reads();
    let service = WorkGraphService::new(held.clone());

    let renamed = update(&service, &plain.item, json!({"title": "Renamed"})).await;
    let stored = direct
        .get(None, None, plain.item.id.clone())
        .await
        .expect("the item");
    assert_eq!(stored.title, "Renamed", "the update is committed");
    let renamed = renamed.expect("a committed update is not answered as a failure");
    assert_eq!(renamed.item, stored);
    assert!(renamed.targets.is_none());
    assert_eq!(held.second_reads(), 0, "no read of targets alone was asked");
}

// ---- a host's own store, written before targets existed

/// A store that keeps no targets answers a read with none and refuses a
/// create and an update that carry one with its unsupported-backend
/// refusal: it never accepts a target and drops it. Without a target the
/// same verbs work as they always did.
#[tokio::test]
async fn a_host_store_without_targets_reads_none_and_refuses_a_set() {
    let store = finish_by_support::host_store();
    assert!(!store.keeps_item_targets());
    let service = WorkGraphService::new(store.clone());

    let refused = create_carrier(json!({"finish_by": FINISH}));
    let refused = service
        .create_with_targets(refused.request, refused.targets)
        .await;
    assert!(matches!(
        refused,
        Err(WorkGraphError::UnsupportedBackend(_))
    ));
    assert!(
        service
            .list(WorkItemFilter {
                include_terminal: true,
                ..Default::default()
            })
            .await
            .expect("list")
            .is_empty(),
        "a refused create wrote no item"
    );
    assert_eq!(events(store.as_ref()).await, json!([]));

    let plain = create(&service, json!({})).await;
    assert!(plain.targets.is_none());
    assert_eq!(
        store
            .read_item_targets(&[WorkItemRef {
                realm_id: plain.item.realm_id.clone(),
                namespace: plain.item.namespace.clone(),
                item_id: plain.item.id.clone(),
            }])
            .await
            .expect("read"),
        vec![WorkItemTargets::none()]
    );
    let before = events(store.as_ref()).await;
    let refused = update(
        &service,
        &plain.item,
        json!({"finish_by": {"op": "set", "value": FINISH}}),
    )
    .await;
    assert!(matches!(
        refused,
        Err(WorkGraphError::UnsupportedBackend(_))
    ));
    assert_eq!(events(store.as_ref()).await, before);
    assert_eq!(
        service
            .get_view(None, None, plain.item.id.clone())
            .await
            .expect("unchanged item"),
        plain
    );
    // A keep is the released update and is taken.
    let renamed = update(&service, &plain.item, json!({"title": "Renamed"}))
        .await
        .expect("an update that names no target");
    assert!(renamed.targets.is_none());
    assert_eq!(renamed.item.title, "Renamed");
}

// ---- stated limit: a build of the last release that rewrites the item

/// `WorkItem` has the members it was released with, so reading a stored row
/// into `WorkItem` alone and writing it back is exactly what a build of the
/// last release does when it rewrites the item. The target is lost; the item
/// is otherwise intact.
#[tokio::test]
async fn a_rewrite_by_a_build_of_the_last_release_loses_the_target_and_nothing_else() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let path = directory.path().join("work.sqlite3");
    let store = Arc::new(meerkat_workgraph::SqliteWorkGraphStore::open(&path).expect("open"));
    let service = WorkGraphService::new(store.clone());
    let created = create(&service, json!({"finish_by": FINISH})).await;
    drop(service);
    drop(store);

    let connection = rusqlite::Connection::open(&path).expect("the store's file");
    let stored: String = connection
        .query_row(
            "SELECT item_json FROM workgraph_items WHERE item_id = ?1",
            [created.item.id.as_str()],
            |row| row.get(0),
        )
        .expect("the stored row");
    assert_eq!(
        serde_json::from_str::<Value>(&stored).expect("row")["finish_by"],
        FINISH
    );
    // The older build reads past the target ...
    let read_by_older_build: WorkItem =
        serde_json::from_str(&stored).expect("a build of the last release reads the row");
    assert_eq!(read_by_older_build, created.item);
    // ... and its rewrite of the row holds only what it read.
    let rewritten = serde_json::to_string(&read_by_older_build).expect("its rewrite");
    assert!(
        serde_json::from_str::<Value>(&rewritten)
            .expect("row")
            .get("finish_by")
            .is_none()
    );
    connection
        .execute(
            "UPDATE workgraph_items SET item_json = ?1 WHERE item_id = ?2",
            rusqlite::params![rewritten, created.item.id.as_str()],
        )
        .expect("the older build's write");
    drop(connection);

    let reopened = WorkGraphService::new(Arc::new(
        meerkat_workgraph::SqliteWorkGraphStore::open(&path).expect("reopen"),
    ));
    let after = reopened
        .get_view(None, None, created.item.id.clone())
        .await
        .expect("this build reads the older build's row");
    assert_eq!(after.targets.finish_by, None, "the stated limit");
    assert_eq!(after.item, created.item, "the item is otherwise intact");
}

/// The same limit through the event log: an update written by a build of the
/// last release records its item without the target, and a projection
/// rebuilt from the events keeps that loss.
#[tokio::test]
async fn an_update_event_of_the_last_release_drops_the_target_and_rebuild_keeps_the_loss() {
    let (_directory, store) = sqlite_store();
    let service = WorkGraphService::new(store.clone());
    let created = create(&service, json!({"finish_by": FINISH})).await;
    let request: UpdateWorkItemRequest = serde_json::from_value(json!({
        "id": created.item.id, "expected_revision": created.item.revision,
        "title": "Older build renames"
    }))
    .expect("request");
    let (updated, event) = meerkat_workgraph::WorkGraphMachine::update_item(
        created.item.clone(),
        request,
        at("2026-11-18T08:00:00Z"),
    )
    .expect("the older build's update");
    assert!(event.payload["item"].get("finish_by").is_none());
    // Written as the older build writes: the bare item into the row, the
    // event as the machine made it.
    let directory = tempfile::tempdir().expect("temporary directory");
    let older_path = directory.path().join("older.sqlite3");
    let older = Arc::new(meerkat_workgraph::SqliteWorkGraphStore::open(&older_path).expect("open"));
    let older_service = WorkGraphService::new(older.clone());
    let seeded = create(&older_service, json!({"finish_by": FINISH})).await;
    let connection = rusqlite::Connection::open(&older_path).expect("the store's file");
    let (updated_older, event_older) = meerkat_workgraph::WorkGraphMachine::update_item(
        seeded.item.clone(),
        serde_json::from_value(json!({
            "id": seeded.item.id, "expected_revision": seeded.item.revision,
            "title": "Older build renames"
        }))
        .expect("request"),
        at("2026-11-18T08:00:00Z"),
    )
    .expect("the older build's update");
    connection
        .execute(
            "INSERT INTO workgraph_events
                (realm_id, namespace, item_id, event_kind, at_utc, event_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            rusqlite::params![
                event_older.realm_id,
                event_older.namespace.as_str(),
                seeded.item.id.as_str(),
                "Updated",
                event_older.at.to_rfc3339(),
                serde_json::to_string(&event_older).expect("event"),
            ],
        )
        .expect("the older build's event");
    drop(connection);
    older
        .rebuild_projection_from_events()
        .expect("rebuild from the events");
    let rebuilt = older_service
        .get_view(None, None, seeded.item.id.clone())
        .await
        .expect("rebuilt");
    assert_eq!(rebuilt.targets.finish_by, None, "the stated limit");
    assert_eq!(rebuilt.item.title, "Older build renames");
    assert_eq!(rebuilt.item.revision, updated_older.revision);
    // This build's own update of the same item keeps the target.
    let kept = store
        .update_item_cas(updated, created.item.revision, event)
        .await
        .expect("this build's write of the same update");
    assert_eq!(target_of(&service, &kept.id).await, Some(at(FINISH)));
}
