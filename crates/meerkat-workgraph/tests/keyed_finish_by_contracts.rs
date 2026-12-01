#![allow(clippy::expect_used, clippy::panic)]

//! A keyed create that carries a finish-by target: the target is part of the
//! admitted request.

use std::sync::Arc;

use meerkat_workgraph::{
    CreateWorkItemWithTargets, MemoryWorkGraphStore, WorkAdmissionKey, WorkAdmissionOutcome,
    WorkGraphEvent, WorkGraphEventKind, WorkGraphService, WorkGraphStore, WorkItemFilter,
    WorkItemView,
};

const FINISH: &str = "2030-01-02T03:04:05Z";
const DIFFERENT_FINISH: &str = "2030-01-03T03:04:05Z";

#[derive(Debug, PartialEq)]
struct Snapshot {
    items: Vec<WorkItemView>,
    events: Vec<WorkGraphEvent>,
}

async fn snapshot(store: Arc<dyn WorkGraphStore>) -> Snapshot {
    let service = WorkGraphService::new(store.clone());
    let mut items = service
        .item_views(
            store
                .list_items(WorkItemFilter {
                    include_terminal: true,
                    ..Default::default()
                })
                .await
                .expect("all stored items"),
        )
        .await
        .expect("items with their targets");
    items.sort_by_key(|view| {
        (
            view.item.realm_id.clone(),
            view.item.namespace.clone(),
            view.item.id.clone(),
        )
    });
    Snapshot {
        items,
        events: store
            .list_events(Default::default())
            .await
            .expect("all events"),
    }
}

fn request(finish: Option<&str>) -> CreateWorkItemWithTargets {
    let mut value = serde_json::json!({"title": "A keyed finish-by target"});
    if let Some(finish) = finish {
        value["finish_by"] = serde_json::json!(finish);
    }
    serde_json::from_value(value).expect("public create arguments")
}

type Admitted = (WorkAdmissionKey, CreateWorkItemWithTargets, WorkItemView);

async fn admit(
    service: &WorkGraphService,
    key: &WorkAdmissionKey,
    request: &CreateWorkItemWithTargets,
) -> WorkAdmissionOutcome {
    service
        .create_idempotent_with_targets(
            key.clone(),
            request.request.clone(),
            request.targets.clone(),
        )
        .await
        .expect("admission")
}

async fn seed(store: Arc<dyn WorkGraphStore>) -> Vec<Admitted> {
    let service = WorkGraphService::new(store.clone());
    let mut admitted = Vec::new();
    for (key, finish) in [("with-finish", Some(FINISH)), ("without-finish", None)] {
        let key = WorkAdmissionKey::new(key).expect("canonical key");
        let request = request(finish);
        let result = admit(&service, &key, &request).await;
        let WorkAdmissionOutcome::Created(item) = result else {
            panic!("a fresh key must create exactly one item: {result:?}");
        };
        let view = service.item_view(item).await.expect("item with targets");
        assert_eq!(view.targets, request.targets);
        let events = store
            .list_events(Default::default())
            .await
            .expect("created events");
        let event = events
            .iter()
            .find(|event| event.item_id.as_ref() == Some(&view.item.id))
            .expect("this item's Created event");
        assert_eq!(event.kind, WorkGraphEventKind::Created);
        let event_item: WorkItemView =
            serde_json::from_value(event.payload["item"].clone()).expect("stored event item");
        assert_eq!(
            event_item, view,
            "admission and event carry the same finish-by data"
        );
        admitted.push((key, request, view));
    }
    assert_eq!(snapshot(store.clone()).await.events.len(), 2);
    admitted
}

async fn check_replay_and_conflicts(store: Arc<dyn WorkGraphStore>, admitted: &[Admitted]) {
    let service = WorkGraphService::new(store.clone());
    for (key, original, view) in admitted {
        let before = snapshot(store.clone()).await;
        let replay = admit(&service, key, original).await;
        assert_eq!(replay, WorkAdmissionOutcome::Replayed(view.item.clone()));
        assert_eq!(
            snapshot(store.clone()).await,
            before,
            "equal request writes nothing"
        );

        // The request differs ONLY in finish_by. For an existing value these
        // are change and removal; for an absent value this is an addition.
        let alternatives = if original.targets.finish_by.is_some() {
            vec![request(Some(DIFFERENT_FINISH)), request(None)]
        } else {
            vec![request(Some(FINISH))]
        };
        for different in alternatives {
            let outcome = admit(&service, key, &different).await;
            assert_eq!(
                outcome,
                WorkAdmissionOutcome::Conflict {
                    admission_key: key.clone(),
                    existing_item_id: view.item.id.clone(),
                }
            );
            assert_eq!(
                snapshot(store.clone()).await,
                before,
                "a changed, added or removed finish-by target changes neither item nor event log"
            );
        }
        assert_eq!(
            admit(&service, key, original).await,
            WorkAdmissionOutcome::Replayed(view.item.clone())
        );
        assert_eq!(snapshot(store.clone()).await, before);
    }
    // A keyed create without a target is the released keyed create: the same
    // key and request admitted through it replay the same item.
    let (key, original, view) = admitted
        .iter()
        .find(|(_, request, _)| request.targets.is_none())
        .expect("the admission without a target");
    assert_eq!(
        service
            .create_idempotent(key.clone(), original.request.clone())
            .await
            .expect("released keyed create"),
        WorkAdmissionOutcome::Replayed(view.item.clone())
    );
}

#[tokio::test]
async fn memory_keyed_finish_by_replays_equal_and_refuses_changed_added_removed_without_writes() {
    let store: Arc<dyn WorkGraphStore> = Arc::new(MemoryWorkGraphStore::new());
    let admitted = seed(store.clone()).await;
    check_replay_and_conflicts(store, &admitted).await;
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn sqlite_keyed_finish_by_identity_survives_rebuild_and_reopen() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let path = directory.path().join("work.sqlite");
    let sqlite = Arc::new(meerkat_workgraph::SqliteWorkGraphStore::open(&path).expect("open"));
    let store: Arc<dyn WorkGraphStore> = sqlite.clone();
    let admitted = seed(store.clone()).await;
    check_replay_and_conflicts(store.clone(), &admitted).await;
    let expected = snapshot(store.clone()).await;
    sqlite
        .rebuild_projection_from_events()
        .expect("rebuild from actual admission events");
    assert_eq!(snapshot(store.clone()).await, expected);
    check_replay_and_conflicts(store.clone(), &admitted).await;
    drop(store);
    drop(sqlite);
    let reopened: Arc<dyn WorkGraphStore> =
        Arc::new(meerkat_workgraph::SqliteWorkGraphStore::open(&path).expect("reopen"));
    assert_eq!(snapshot(reopened.clone()).await, expected);
    check_replay_and_conflicts(reopened, &admitted).await;
}
