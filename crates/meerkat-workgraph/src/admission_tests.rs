//! Exact keyed work item admission (`WorkGraphService::create_idempotent`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;

use crate::machines::work_item_admission::{WorkAdmissionReplayKind, WorkItemAdmissionPhase};
use crate::types::{ClaimWorkItemRequest, WorkItemFilter, WorkOwner, WorkOwnerKey, WorkOwnerKind};
use crate::{
    CloseWorkItemRequest, CreateWorkItemRequest, DisabledWorkGraphStore, ExternalWorkRef,
    MemoryWorkGraphStore, WorkAdmission, WorkAdmissionKey, WorkAdmissionOutcome,
    WorkGraphAdmissionFence, WorkGraphError, WorkGraphEventFilter, WorkGraphMachine,
    WorkGraphService, WorkGraphStore, WorkItem, WorkNamespace, WorkStatus,
};

fn request(title: &str) -> CreateWorkItemRequest {
    CreateWorkItemRequest {
        title: title.to_string(),
        ..Default::default()
    }
}

fn key(value: &str) -> WorkAdmissionKey {
    WorkAdmissionKey::new(value).expect("valid admission key")
}

fn created(outcome: WorkAdmissionOutcome) -> WorkItem {
    match outcome {
        WorkAdmissionOutcome::Created(item) => item,
        other => panic!("expected Created, got {other:?}"),
    }
}

fn replayed(outcome: WorkAdmissionOutcome) -> WorkItem {
    match outcome {
        WorkAdmissionOutcome::Replayed(item) => item,
        other => panic!("expected Replayed, got {other:?}"),
    }
}

async fn item_count(service: &WorkGraphService) -> usize {
    service
        .list(WorkItemFilter {
            include_terminal: true,
            ..Default::default()
        })
        .await
        .expect("list items")
        .len()
}

async fn event_count(store: &dyn WorkGraphStore) -> usize {
    store
        .list_events(WorkGraphEventFilter {
            all_namespaces: true,
            ..Default::default()
        })
        .await
        .expect("list events")
        .len()
}

#[test]
fn admission_key_must_be_canonical() {
    for bad in ["", " lead", "trail ", "line\nbreak", &"k".repeat(513)] {
        assert!(
            matches!(
                WorkAdmissionKey::new(bad),
                Err(WorkGraphError::InvalidInput(_))
            ),
            "accepted non-canonical key {bad:?}"
        );
    }
    assert_eq!(key("host-setup:abc").as_str(), "host-setup:abc");
    assert!(WorkAdmissionKey::new("k".repeat(512)).is_ok());
    let decoded: Result<WorkAdmissionKey, _> = serde_json::from_str("\" padded \"");
    assert!(
        decoded.is_err(),
        "deserialization must apply the same validation"
    );
}

#[tokio::test]
async fn new_key_creates_once_without_touching_the_lifecycle_state() {
    let store = Arc::new(MemoryWorkGraphStore::new());
    let service = WorkGraphService::new(store.clone());

    let item = created(
        service
            .create_idempotent(key("setup-1"), request("setup"))
            .await
            .expect("admit"),
    );

    assert_eq!(item.status, WorkStatus::Open);
    let unkeyed = service
        .create(request("setup"))
        .await
        .expect("plain create");
    assert_eq!(
        item.machine_state, unkeyed.machine_state,
        "admission identity is not lifecycle state"
    );
    assert_eq!(item_count(&service).await, 2);
    assert_eq!(event_count(store.as_ref()).await, 2);
}

#[test]
fn created_route_binds_admitted_or_unkeyed_identity() {
    let digest = format!("sha256:{}", "a".repeat(64));
    let (_, _, keyed) = WorkGraphMachine::create_item_with_admission(
        request("setup"),
        "default".into(),
        WorkNamespace::default(),
        chrono::Utc::now(),
        Some((&key("setup-1"), digest.as_str())),
    )
    .expect("keyed create");
    assert_eq!(keyed.lifecycle_phase, WorkItemAdmissionPhase::Admitted);
    assert_eq!(
        keyed.admission_key.as_ref().map(|k| k.0.as_str()),
        Some("setup-1")
    );
    assert_eq!(
        keyed.request_digest.as_ref().map(|d| d.0.as_str()),
        Some(digest.as_str())
    );

    let (_, _, unkeyed) = WorkGraphMachine::create_item_with_admission(
        request("setup"),
        "default".into(),
        WorkNamespace::default(),
        chrono::Utc::now(),
        None,
    )
    .expect("unkeyed create");
    assert_eq!(unkeyed.lifecycle_phase, WorkItemAdmissionPhase::Unkeyed);
    assert!(unkeyed.admission_key.is_none() && unkeyed.request_digest.is_none());
}

#[tokio::test]
async fn same_key_same_request_replays_without_writing() {
    let store = Arc::new(MemoryWorkGraphStore::new());
    let service = WorkGraphService::new(store.clone());
    let first = created(
        service
            .create_idempotent(key("setup-1"), request("setup"))
            .await
            .expect("admit"),
    );

    let again = replayed(
        service
            .create_idempotent(key("setup-1"), request("setup"))
            .await
            .expect("replay"),
    );

    assert_eq!(again, first);
    assert_eq!(item_count(&service).await, 1);
    assert_eq!(
        event_count(store.as_ref()).await,
        1,
        "a replay appends nothing"
    );
}

#[tokio::test]
async fn same_key_different_request_is_typed_conflict() {
    let store = Arc::new(MemoryWorkGraphStore::new());
    let service = WorkGraphService::new(store.clone());
    let first = created(
        service
            .create_idempotent(key("setup-1"), request("setup"))
            .await
            .expect("admit"),
    );

    let mut changed_refs = request("setup");
    changed_refs.external_refs.push(ExternalWorkRef {
        kind: "host".into(),
        id: "provenance".into(),
        url: None,
    });
    for changed in [request("different title"), changed_refs] {
        match service
            .create_idempotent(key("setup-1"), changed)
            .await
            .expect("classify")
        {
            WorkAdmissionOutcome::Conflict {
                admission_key,
                existing_item_id,
            } => {
                assert_eq!(admission_key.as_str(), "setup-1");
                assert_eq!(existing_item_id, first.id);
            }
            other => panic!("expected Conflict, got {other:?}"),
        }
    }
    let stored = service
        .get(None, None, first.id.clone())
        .await
        .expect("get item");
    assert_eq!(
        stored, first,
        "a conflict must not mutate the admitted item"
    );
    assert_eq!(item_count(&service).await, 1);
    assert_eq!(event_count(store.as_ref()).await, 1);
}

#[tokio::test]
async fn replay_returns_current_state_of_an_advanced_or_terminal_item() {
    let service = WorkGraphService::new(Arc::new(MemoryWorkGraphStore::new()));
    let first = created(
        service
            .create_idempotent(key("setup-1"), request("setup"))
            .await
            .expect("admit"),
    );
    let claimed = service
        .claim(ClaimWorkItemRequest {
            id: first.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: first.revision,
            owner: WorkOwner {
                key: WorkOwnerKey::new(WorkOwnerKind::Label, "worker").expect("owner"),
                display_name: None,
            },
            lease_seconds: None,
            lease_expires_at: None,
        })
        .await
        .expect("claim");
    let closed = service
        .close(CloseWorkItemRequest {
            id: claimed.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: claimed.revision,
            status: WorkStatus::Completed,
        })
        .await
        .expect("close");

    let again = replayed(
        service
            .create_idempotent(key("setup-1"), request("setup"))
            .await
            .expect("replay terminal"),
    );
    assert_eq!(again.id, first.id);
    assert_eq!(again.status, WorkStatus::Completed);
    assert_eq!(again.revision, closed.revision);
}

#[tokio::test]
async fn default_and_explicit_scope_digest_equal_and_namespaces_are_independent() {
    let store = Arc::new(MemoryWorkGraphStore::new());
    let service = WorkGraphService::new(store.clone());
    let first = created(
        service
            .create_idempotent(key("setup-1"), request("setup"))
            .await
            .expect("admit"),
    );
    let mut explicit = request("setup");
    explicit.realm_id = Some("default".into());
    explicit.namespace = Some(WorkNamespace::default());
    assert_eq!(
        replayed(
            service
                .create_idempotent(key("setup-1"), explicit)
                .await
                .expect("explicit replay")
        )
        .id,
        first.id
    );

    // The same key in another namespace (granted to another service over the
    // same store) is an independent admission.
    let other_service = WorkGraphService::with_scope(
        store,
        "default",
        WorkNamespace::new("other").expect("namespace"),
    );
    let other = created(
        other_service
            .create_idempotent(key("setup-1"), request("setup"))
            .await
            .expect("separate namespace admits"),
    );
    assert_ne!(other.id, first.id);
}

#[tokio::test]
async fn unkeyed_items_and_keyed_items_coexist() {
    let service = WorkGraphService::new(Arc::new(MemoryWorkGraphStore::new()));
    let plain = service
        .create(request("setup"))
        .await
        .expect("plain create");
    let keyed = created(
        service
            .create_idempotent(key("setup-1"), request("setup"))
            .await
            .expect("keyed create"),
    );
    assert_ne!(plain.id, keyed.id);
    // An unkeyed item is never an admission replay or conflict.
    let (_, _, unkeyed) = WorkGraphMachine::create_item_with_admission(
        request("setup"),
        "default".into(),
        WorkNamespace::default(),
        chrono::Utc::now(),
        None,
    )
    .expect("unkeyed create");
    assert_eq!(
        WorkGraphMachine::classify_admission_replay(
            &plain.id,
            &unkeyed,
            &key("setup-1"),
            "sha256:digest",
        )
        .expect("classify"),
        WorkAdmissionReplayKind::KeyMismatch
    );
    // An admission that was never bound (Absent) is a key mismatch too: the
    // classify input is total in every phase, never a guard rejection.
    assert_eq!(
        WorkGraphMachine::classify_admission_replay(
            &plain.id,
            crate::machines::work_item_admission::WorkItemAdmissionMachineAuthority::new().state(),
            &key("setup-1"),
            "sha256:digest",
        )
        .expect("classify absent"),
        WorkAdmissionReplayKind::KeyMismatch
    );
}

#[tokio::test]
async fn concurrent_same_key_memory_admission_creates_exactly_once() {
    let service = WorkGraphService::new(Arc::new(MemoryWorkGraphStore::new()));
    let mut tasks = tokio::task::JoinSet::new();
    for _ in 0..16 {
        let service = service.clone();
        tasks.spawn(async move {
            service
                .create_idempotent(key("setup-1"), request("setup"))
                .await
        });
    }
    let mut created_ids = Vec::new();
    let mut replay_ids = Vec::new();
    while let Some(joined) = tasks.join_next().await {
        match joined.expect("join").expect("admit") {
            WorkAdmissionOutcome::Created(item) => created_ids.push(item.id),
            WorkAdmissionOutcome::Replayed(item) => replay_ids.push(item.id),
            other => panic!("unexpected {other:?}"),
        }
    }
    assert_eq!(created_ids.len(), 1);
    assert_eq!(replay_ids.len(), 15);
    assert!(replay_ids.iter().all(|id| id == &created_ids[0]));
    assert_eq!(item_count(&service).await, 1);
}

/// How a test fence answers one admission.
#[derive(Clone, Copy)]
enum FenceMode {
    /// Current: run the operation and report its result.
    Current,
    /// Revoked: refuse without running the operation.
    Revoked,
    /// Faulty: report success without running the operation.
    SkipsOperation,
    /// Faulty: run the operation, then fail anyway.
    FailsAfterOperation,
}

struct RecordingFence {
    mode: FenceMode,
    seen: std::sync::Mutex<Vec<(String, WorkNamespace, WorkAdmission)>>,
}

impl RecordingFence {
    fn new(mode: FenceMode) -> Arc<Self> {
        Arc::new(Self {
            mode,
            seen: std::sync::Mutex::new(Vec::new()),
        })
    }

    fn seen(&self) -> Vec<(String, WorkNamespace, WorkAdmission)> {
        self.seen.lock().expect("fence record").clone()
    }
}

impl WorkGraphAdmissionFence for RecordingFence {
    fn execute_if_current(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        admission: &WorkAdmission,
        operation: Box<dyn FnOnce() -> Result<(), WorkGraphError> + '_>,
    ) -> Result<(), WorkGraphError> {
        self.seen.lock().expect("fence record").push((
            realm_id.to_string(),
            namespace.clone(),
            admission.clone(),
        ));
        match self.mode {
            FenceMode::Current => operation(),
            FenceMode::Revoked => Err(WorkGraphError::Conflict(
                "host authority is no longer current".to_string(),
            )),
            FenceMode::SkipsOperation => Ok(()),
            FenceMode::FailsAfterOperation => {
                let _ = operation();
                Err(WorkGraphError::Conflict("late fence failure".to_string()))
            }
        }
    }
}

#[tokio::test]
async fn fenced_admission_runs_inside_the_fence_with_the_exact_identity() {
    let store = Arc::new(MemoryWorkGraphStore::new());
    let service = WorkGraphService::new(store.clone());
    let exact = service
        .admission_identity(key("setup-1"), request("setup"))
        .expect("identity");
    let fence = RecordingFence::new(FenceMode::Current);

    let first = created(
        service
            .create_idempotent_with_fence(key("setup-1"), request("setup"), fence.clone())
            .await
            .expect("fenced admit"),
    );
    let again = replayed(
        service
            .create_idempotent_with_fence(key("setup-1"), request("setup"), fence.clone())
            .await
            .expect("fenced replay"),
    );
    assert_eq!(again, first);
    match service
        .create_idempotent_with_fence(key("setup-1"), request("changed"), fence.clone())
        .await
        .expect("fenced classify")
    {
        WorkAdmissionOutcome::Conflict {
            existing_item_id, ..
        } => assert_eq!(existing_item_id, first.id),
        other => panic!("expected Conflict, got {other:?}"),
    }

    let seen = fence.seen();
    assert_eq!(seen.len(), 3, "every admission, replay included, is fenced");
    assert_eq!(seen[0].0, first.realm_id);
    assert_eq!(seen[0].1, first.namespace);
    assert_eq!(seen[0].2, exact);
    assert_eq!(seen[1].2, exact);
    assert_ne!(
        seen[2].2.request_digest, exact.request_digest,
        "the fence sees the identity of the request it authorizes"
    );
    assert_eq!(item_count(&service).await, 1);
    assert_eq!(event_count(store.as_ref()).await, 1);
}

#[tokio::test]
async fn revoked_fence_writes_nothing_and_discloses_no_replay() {
    let store = Arc::new(MemoryWorkGraphStore::new());
    let service = WorkGraphService::new(store.clone());
    let revoked = RecordingFence::new(FenceMode::Revoked);

    let refused = service
        .create_idempotent_with_fence(key("setup-1"), request("setup"), revoked.clone())
        .await;
    assert!(
        matches!(refused, Err(WorkGraphError::Conflict(_))),
        "the fence refusal is returned: {refused:?}"
    );
    assert_eq!(item_count(&service).await, 0);
    assert_eq!(event_count(store.as_ref()).await, 0);
    assert_eq!(
        service
            .observe_admission(key("setup-1"), request("setup"))
            .await
            .expect("observe"),
        None,
        "a refused admission leaves no identity behind"
    );

    created(
        service
            .create_idempotent(key("setup-1"), request("setup"))
            .await
            .expect("admit"),
    );
    let refused_replay = service
        .create_idempotent_with_fence(key("setup-1"), request("setup"), revoked.clone())
        .await;
    assert!(
        matches!(refused_replay, Err(WorkGraphError::Conflict(_))),
        "a revoked fence must not disclose the existing item: {refused_replay:?}"
    );
    assert_eq!(revoked.seen().len(), 2);
    assert_eq!(item_count(&service).await, 1);
    assert_eq!(event_count(store.as_ref()).await, 1);
}

#[tokio::test]
async fn fence_reporting_success_without_running_the_commit_is_an_error() {
    let store = Arc::new(MemoryWorkGraphStore::new());
    let service = WorkGraphService::new(store.clone());
    let result = service
        .create_idempotent_with_fence(
            key("setup-1"),
            request("setup"),
            RecordingFence::new(FenceMode::SkipsOperation),
        )
        .await;
    assert!(
        matches!(result, Err(WorkGraphError::Store(_))),
        "unexpected {result:?}"
    );
    assert_eq!(item_count(&service).await, 0);
    assert_eq!(event_count(store.as_ref()).await, 0);
}

#[tokio::test]
async fn late_fence_failure_cannot_rewrite_a_committed_admission() {
    let store = Arc::new(MemoryWorkGraphStore::new());
    let service = WorkGraphService::new(store.clone());
    let item = created(
        service
            .create_idempotent_with_fence(
                key("setup-1"),
                request("setup"),
                RecordingFence::new(FenceMode::FailsAfterOperation),
            )
            .await
            .expect("the committed target result is preserved"),
    );
    assert_eq!(
        service
            .observe_admission(key("setup-1"), request("setup"))
            .await
            .expect("observe"),
        Some(WorkAdmissionOutcome::Replayed(item))
    );
    assert_eq!(event_count(store.as_ref()).await, 1);
}

#[tokio::test]
async fn store_without_fence_support_refuses_before_entering_the_fence() {
    let (item, event, admission) = WorkGraphMachine::create_item_with_admission(
        request("setup"),
        "default".into(),
        WorkNamespace::default(),
        chrono::Utc::now(),
        Some((
            &key("setup-1"),
            format!("sha256:{}", "a".repeat(64)).as_str(),
        )),
    )
    .expect("keyed create");
    let fence = RecordingFence::new(FenceMode::Current);
    let result = DisabledWorkGraphStore
        .insert_item_admitted_with_fence(item, event, admission, fence.clone())
        .await;
    assert!(
        matches!(result, Err(WorkGraphError::UnsupportedBackend(_))),
        "unexpected {result:?}"
    );
    assert!(fence.seen().is_empty());
    let observed = DisabledWorkGraphStore
        .observe_item_admission("default", &WorkNamespace::default(), &key("setup-1"))
        .await;
    assert!(matches!(
        observed,
        Err(WorkGraphError::UnsupportedBackend(_))
    ));
}

#[tokio::test]
async fn observation_classifies_without_writing() {
    let store = Arc::new(MemoryWorkGraphStore::new());
    let service = WorkGraphService::new(store.clone());
    assert_eq!(
        service
            .observe_admission(key("setup-1"), request("setup"))
            .await
            .expect("observe absent"),
        None
    );
    let item = created(
        service
            .create_idempotent(key("setup-1"), request("setup"))
            .await
            .expect("admit"),
    );
    assert_eq!(
        service
            .observe_admission(key("setup-1"), request("setup"))
            .await
            .expect("observe replay"),
        Some(WorkAdmissionOutcome::Replayed(item.clone()))
    );
    assert_eq!(
        service
            .observe_admission(key("setup-1"), request("changed"))
            .await
            .expect("observe conflict"),
        Some(WorkAdmissionOutcome::Conflict {
            admission_key: key("setup-1"),
            existing_item_id: item.id,
        })
    );
    assert_eq!(item_count(&service).await, 1);
    assert_eq!(event_count(store.as_ref()).await, 1);
}

#[cfg(not(target_arch = "wasm32"))]
mod sqlite {
    use super::*;
    use crate::SqliteWorkGraphStore;

    fn open_service(path: &std::path::Path) -> (Arc<SqliteWorkGraphStore>, WorkGraphService) {
        let store = Arc::new(SqliteWorkGraphStore::open(path).expect("open sqlite store"));
        let service =
            WorkGraphService::with_scope(store.clone(), "realm", WorkNamespace::default());
        (store, service)
    }

    #[tokio::test]
    async fn revoked_fence_rolls_back_and_fenced_admission_survives_restart() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("workgraph.sqlite3");
        {
            let (_store, service) = open_service(&path);
            let refused = service
                .create_idempotent_with_fence(
                    key("setup-1"),
                    request("setup"),
                    RecordingFence::new(FenceMode::Revoked),
                )
                .await;
            assert!(matches!(refused, Err(WorkGraphError::Conflict(_))));
        }
        assert_eq!(row_count(&path, "workgraph_items"), 0);
        assert_eq!(row_count(&path, "workgraph_item_admissions"), 0);

        let fence = RecordingFence::new(FenceMode::Current);
        let first = {
            let (_store, service) = open_service(&path);
            created(
                service
                    .create_idempotent_with_fence(key("setup-1"), request("setup"), fence.clone())
                    .await
                    .expect("fenced admit"),
            )
        };
        assert_eq!(fence.seen().len(), 1);

        // A fresh process view observes and replays the fenced admission.
        let (_store, service) = open_service(&path);
        assert_eq!(
            service
                .observe_admission(key("setup-1"), request("setup"))
                .await
                .expect("observe"),
            Some(WorkAdmissionOutcome::Replayed(first.clone()))
        );
        let again = replayed(
            service
                .create_idempotent_with_fence(key("setup-1"), request("setup"), fence.clone())
                .await
                .expect("fenced replay"),
        );
        assert_eq!(again, first);
        assert_eq!(row_count(&path, "workgraph_items"), 1);
        assert_eq!(row_count(&path, "workgraph_item_admissions"), 1);
    }

    #[tokio::test]
    async fn replay_and_conflict_survive_restart() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("workgraph.sqlite3");
        let first = {
            let (_store, service) = open_service(&path);
            created(
                service
                    .create_idempotent(key("setup-1"), request("setup"))
                    .await
                    .expect("admit"),
            )
        };

        // A fresh process view of the same file.
        let (store, service) = open_service(&path);
        let again = replayed(
            service
                .create_idempotent(key("setup-1"), request("setup"))
                .await
                .expect("replay after restart"),
        );
        assert_eq!(again, first);
        match service
            .create_idempotent(key("setup-1"), request("changed"))
            .await
            .expect("classify after restart")
        {
            WorkAdmissionOutcome::Conflict {
                existing_item_id, ..
            } => assert_eq!(existing_item_id, first.id),
            other => panic!("expected Conflict, got {other:?}"),
        }
        assert_eq!(item_count(&service).await, 1);
        assert_eq!(event_count(store.as_ref()).await, 1);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_same_key_admission_across_connections_creates_exactly_once() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("workgraph.sqlite3");
        // Initialize the file once, then race independent store instances
        // (independent SQLite connections) on the same key.
        drop(open_service(&path));
        let mut tasks = tokio::task::JoinSet::new();
        for _ in 0..8 {
            let path = path.clone();
            tasks.spawn(async move {
                let (_store, service) = open_service(&path);
                service
                    .create_idempotent(key("setup-1"), request("setup"))
                    .await
            });
        }
        let mut created_ids = Vec::new();
        let mut replay_ids = Vec::new();
        while let Some(joined) = tasks.join_next().await {
            match joined.expect("join").expect("admit") {
                WorkAdmissionOutcome::Created(item) => created_ids.push(item.id),
                WorkAdmissionOutcome::Replayed(item) => replay_ids.push(item.id),
                other => panic!("unexpected {other:?}"),
            }
        }
        assert_eq!(created_ids.len(), 1, "exactly one admission creates");
        assert_eq!(replay_ids.len(), 7);
        assert!(replay_ids.iter().all(|id| id == &created_ids[0]));
        let (_store, service) = open_service(&path);
        assert_eq!(item_count(&service).await, 1);
    }

    fn row_count(path: &std::path::Path, table: &str) -> i64 {
        let conn =
            rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .expect("inspect");
        conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
            row.get(0)
        })
        .expect("count")
    }

    /// A crash between writing the item and writing its admission identity
    /// (simulated by aborting either insert inside the store transaction)
    /// leaves neither: no item without its identity, no identity without its
    /// item, no event. After the fault clears, the same admission succeeds.
    #[tokio::test]
    async fn crash_between_item_and_identity_writes_leaves_neither() {
        for (table, trigger) in [
            ("workgraph_item_admissions", "abort_identity_insert"),
            ("workgraph_items", "abort_item_insert"),
        ] {
            let dir = tempfile::tempdir().expect("tempdir");
            let path = dir.path().join("workgraph.sqlite3");
            drop(open_service(&path));
            rusqlite::Connection::open(&path)
                .expect("fault injector")
                .execute_batch(&format!(
                    "CREATE TRIGGER {trigger} BEFORE INSERT ON {table}
                     BEGIN SELECT RAISE(ABORT, 'injected crash'); END;"
                ))
                .expect("install fault");

            let (_store, service) = open_service(&path);
            let failed = service
                .create_idempotent(key("setup-1"), request("setup"))
                .await;
            assert!(
                failed.is_err(),
                "the injected fault on {table} must fail the admission"
            );
            assert_eq!(
                row_count(&path, "workgraph_items"),
                0,
                "no item without identity"
            );
            assert_eq!(
                row_count(&path, "workgraph_item_admissions"),
                0,
                "no identity without item"
            );
            assert_eq!(row_count(&path, "workgraph_events"), 0, "no Created event");

            rusqlite::Connection::open(&path)
                .expect("fault remover")
                .execute_batch(&format!("DROP TRIGGER {trigger};"))
                .expect("remove fault");
            created(
                service
                    .create_idempotent(key("setup-1"), request("setup"))
                    .await
                    .expect("admission after the fault clears"),
            );
            assert_eq!(row_count(&path, "workgraph_items"), 1);
            assert_eq!(row_count(&path, "workgraph_item_admissions"), 1);
        }
    }

    /// A file stamped workgraph v4 by an unreleased build that used the
    /// number for its own `workgraph_admissions` table is refused with a
    /// typed mismatch naming the missing table, on open and on every later
    /// operation, and is never treated as current.
    #[tokio::test]
    async fn foreign_v4_catalog_is_a_typed_schema_mismatch_never_current() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("workgraph.sqlite3");
        let (store, service) = open_service(&path);
        {
            let conn = rusqlite::Connection::open(&path).expect("raw");
            conn.execute_batch(
                "DROP TABLE workgraph_item_admissions;
                 CREATE TABLE workgraph_admissions (
                     realm_id TEXT NOT NULL,
                     namespace TEXT NOT NULL,
                     admission_key TEXT NOT NULL,
                     item_id TEXT NOT NULL,
                     payload_digest TEXT NOT NULL,
                     PRIMARY KEY (realm_id, namespace, admission_key),
                     UNIQUE (realm_id, namespace, item_id)
                 );",
            )
            .expect("forge private v4 catalog");
        }
        let assert_mismatch = |error: WorkGraphError| match error {
            WorkGraphError::SchemaMismatch {
                version,
                missing_objects,
                unexpected_objects,
                changed_objects,
            } => {
                assert_eq!(version, 4);
                assert_eq!(
                    missing_objects,
                    vec!["table:workgraph_item_admissions".to_string()]
                );
                // The private table is not a workgraph-owned name, so it is
                // a foreign co-tenant, not an "unexpected" owned object.
                assert!(unexpected_objects.is_empty(), "{unexpected_objects:?}");
                assert!(changed_objects.is_empty(), "{changed_objects:?}");
            }
            other => panic!("expected a typed schema mismatch, got {other:?}"),
        };
        // An already-open handle refuses the next operation.
        assert_mismatch(
            service
                .create_idempotent(key("setup-1"), request("setup"))
                .await
                .expect_err("operation on a foreign v4 catalog"),
        );
        drop((store, service));
        // A fresh open refuses the file.
        assert_mismatch(
            SqliteWorkGraphStore::open(&path)
                .err()
                .expect("open of a foreign v4 catalog"),
        );
    }

    /// The expected table with different columns is a typed mismatch naming
    /// the changed table.
    #[tokio::test]
    async fn current_admission_table_with_other_columns_is_a_typed_schema_mismatch() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("workgraph.sqlite3");
        drop(open_service(&path));
        {
            let conn = rusqlite::Connection::open(&path).expect("raw");
            conn.execute_batch(
                "DROP TABLE workgraph_item_admissions;
                 CREATE TABLE workgraph_item_admissions (
                     realm_id TEXT NOT NULL,
                     namespace TEXT NOT NULL,
                     admission_key TEXT NOT NULL,
                     item_id TEXT NOT NULL,
                     PRIMARY KEY (realm_id, namespace, admission_key)
                 );",
            )
            .expect("forge column drift");
        }
        match SqliteWorkGraphStore::open(&path).err().expect("refused") {
            WorkGraphError::SchemaMismatch {
                version: 4,
                missing_objects,
                changed_objects,
                ..
            } => {
                assert!(missing_objects.is_empty(), "{missing_objects:?}");
                assert_eq!(
                    changed_objects,
                    vec!["table:workgraph_item_admissions".to_string()]
                );
            }
            other => panic!("expected a typed schema mismatch, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn released_v3_file_migrates_to_the_admission_index_on_open() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("workgraph.sqlite3");
        {
            let mut conn = rusqlite::Connection::open(&path).expect("seed");
            let tx = conn.transaction().expect("transaction");
            crate::store::build_released_0_8_16_workgraph_schema_for_tests(&tx)
                .expect("released v3 schema");
            tx.execute_batch(
                "CREATE TABLE meerkat_schema (domain TEXT PRIMARY KEY, version INTEGER NOT NULL);",
            )
            .expect("ledger");
            tx.execute(
                "INSERT INTO meerkat_schema VALUES (?1, 3)",
                [crate::WORKGRAPH_DOMAIN.name],
            )
            .expect("version");
            tx.commit().expect("commit");
        }

        let (_store, service) = open_service(&path);
        let item = created(
            service
                .create_idempotent(key("setup-1"), request("setup"))
                .await
                .expect("admit on migrated file"),
        );
        let conn = rusqlite::Connection::open_with_flags(
            &path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .expect("inspect");
        assert_eq!(
            meerkat_sqlite::domain_version(&conn, crate::WORKGRAPH_DOMAIN.name).expect("ledger"),
            Some(crate::WORKGRAPH_DOMAIN.supported_version())
        );
        let indexed: String = conn
            .query_row(
                "SELECT item_id FROM workgraph_item_admissions WHERE admission_key = 'setup-1'",
                [],
                |row| row.get(0),
            )
            .expect("admission row");
        assert_eq!(indexed, item.id.as_str());
    }

    /// The ledger of the file at `path`: every schema domain stamped there
    /// and its version, by domain name.
    fn ledger_rows(path: &std::path::Path) -> Vec<(String, i64)> {
        let conn =
            rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .expect("inspect");
        let mut stmt = conn
            .prepare("SELECT domain, version FROM meerkat_schema ORDER BY domain")
            .expect("ledger query");
        stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .expect("ledger rows")
            .collect::<Result<Vec<_>, _>>()
            .expect("ledger row")
    }

    /// Waits are not a migration of the WorkGraph domain. A file at the
    /// released WorkGraph schema (version 4, the one an earlier release
    /// reads) stays exactly there when this build opens it and admits items;
    /// its first wait adds the waits' own domain beside it, and the wait
    /// works: it is owed after the item's close.
    #[tokio::test]
    async fn a_released_file_stays_at_its_version_until_its_first_wait() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("workgraph.sqlite3");
        // The WorkGraph domain has no migration past the released schema, so
        // a file this build creates is a released file.
        drop(open_service(&path));
        let released = vec![("workgraph".to_string(), 4)];
        assert_eq!(ledger_rows(&path), released);

        let (_store, service) = open_service(&path);
        let item = created(
            service
                .create_idempotent(key("setup-1"), request("setup"))
                .await
                .expect("admit on the released file"),
        );
        assert_eq!(
            ledger_rows(&path),
            released,
            "opening the file and admitting an item moves no version and adds no domain"
        );

        let request: crate::OpenWorkWaitRequest = serde_json::from_value(serde_json::json!({
            "id": item.id,
            "until": "closed",
            "deadline_at": chrono::Utc::now() + chrono::Duration::hours(1),
            "waiter": { "kind": "owner", "owner_key": { "kind": "label", "id": "waiter" } },
        }))
        .expect("wait request");
        let wait = service
            .open_wait(request)
            .await
            .expect("first wait on the released file");
        assert_eq!(
            ledger_rows(&path),
            vec![
                ("workgraph".to_string(), 4),
                ("workgraph-waits".to_string(), 1)
            ],
            "the first wait adds its own domain and leaves the WorkGraph domain alone"
        );

        let close: crate::types::CloseWorkItemRequest = serde_json::from_value(serde_json::json!({
            "id": item.id,
            "expected_revision": item.revision,
            "status": "cancelled",
        }))
        .expect("close request");
        service.close(close).await.expect("close");
        let owed = service
            .undelivered_wait_wakes(None, None, 4)
            .await
            .expect("owed wakes");
        assert_eq!(owed.len(), 1, "{owed:?}");
        assert_eq!(owed[0].wait_id, wait.wait_id);
    }
}

#[test]
fn half_present_admission_identity_is_a_typed_refusal_not_a_guard_failure() {
    use crate::machines::workgraph_lifecycle as wg_dsl;
    let key = || Some(wg_dsl::WorkAdmissionKeyRef::from("unpaired-1"));
    let digest = || Some(wg_dsl::WorkAdmissionDigestRef::from("sha256:digest"));
    let create_open =
        |admission_key, admission_request_digest| wg_dsl::WorkGraphLifecycleInput::CreateOpen {
            due_at_utc_ms: None,
            not_before_utc_ms: None,
            snoozed_until_utc_ms: None,
            completion_policy: wg_dsl::WorkCompletionPolicy::default(),
            completion_supervisor_owner_key: None,
            completion_reviewer_quorum_threshold: None,
            unresolved_blocker_count: 0,
            failed_child_join_policy: wg_dsl::FailedChildJoinPolicy::default(),
            cancelled_child_join_policy: wg_dsl::CancelledChildJoinPolicy::default(),
            admission_key,
            admission_request_digest,
        };
    let create_blocked =
        |admission_key, admission_request_digest| wg_dsl::WorkGraphLifecycleInput::CreateBlocked {
            due_at_utc_ms: None,
            not_before_utc_ms: None,
            snoozed_until_utc_ms: None,
            completion_policy: wg_dsl::WorkCompletionPolicy::default(),
            completion_supervisor_owner_key: None,
            completion_reviewer_quorum_threshold: None,
            unresolved_blocker_count: 1,
            failed_child_join_policy: wg_dsl::FailedChildJoinPolicy::default(),
            cancelled_child_join_policy: wg_dsl::CancelledChildJoinPolicy::default(),
            admission_key,
            admission_request_digest,
        };
    for (input, key_present) in [
        (create_open(key(), None), true),
        (create_open(None, digest()), false),
        (create_blocked(key(), None), true),
        (create_blocked(None, digest()), false),
    ] {
        match crate::machine::apply_new_item_dsl_created(input) {
            Err(WorkGraphError::UnpairedAdmissionIdentity {
                admission_key_present,
                request_digest_present,
            }) => {
                assert_eq!(admission_key_present, key_present);
                assert_eq!(request_digest_present, !key_present);
            }
            other => panic!("half-present identity must be a typed refusal: {other:?}"),
        }
    }
    // Paired and absent identities still create.
    for input in [
        create_open(key(), digest()),
        create_open(None, None),
        create_blocked(key(), digest()),
        create_blocked(None, None),
    ] {
        crate::machine::apply_new_item_dsl_created(input)
            .expect("paired or absent identity creates");
    }
}

/// Guard: a keyed create whose evidence refs withdraw nothing encodes, and so
/// digests, exactly as it did before evidence refs could carry `withdraws`,
/// so a key admitted by an earlier release still replays instead of
/// conflicting. The encoding and the digest are pinned byte for byte.
#[test]
fn keyed_create_digest_is_unchanged_for_evidence_without_withdrawals() {
    let service = WorkGraphService::new(Arc::new(MemoryWorkGraphStore::new()));
    let mut keyed = request("digest guard");
    keyed.realm_id = Some(service.default_realm_id().to_string());
    keyed.namespace = Some(service.default_namespace().clone());
    keyed.evidence_refs = serde_json::from_value(serde_json::json!([
        { "kind": "note", "id": "e1", "label": "first", "summary": "first finding" }
    ]))
    .expect("evidence refs from their wire form");
    assert_eq!(
        serde_json::to_string(&keyed).expect("encode the request"),
        concat!(
            r#"{"realm_id":"default","namespace":"default","title":"digest guard","#,
            r#""priority":"medium","completion_policy":{"kind":"self_attest"},"#,
            r#""failed_child_join_policy":"require_success","#,
            r#""cancelled_child_join_policy":"require_success","#,
            r#""evidence_refs":[{"kind":"note","id":"e1","label":"first","#,
            r#""summary":"first finding"}]}"#,
        )
    );
    let identity = service
        .admission_identity(key("digest-guard"), keyed)
        .expect("admission identity");
    assert_eq!(
        identity.request_digest,
        "sha256:444f53aedddbf7abce9cce6e3780dd30b9550d502f8f48da31b53ceb59588fae"
    );
}
