//! A manual block can be lifted on the original item across SQLite restarts.
//! Its removal leaves the normal claim and readiness decisions in charge.
#![allow(clippy::expect_used)]

use std::sync::Arc;

use meerkat_workgraph::{
    AddEvidenceRequest, ClaimWorkItemRequest, CloseWorkItemRequest, CreateWorkItemRequest,
    LinkWorkItemsRequest, SqliteWorkGraphStore, WorkEdgeKind, WorkEvidenceRef, WorkGraphError,
    WorkGraphEventKind, WorkGraphService, WorkItem, WorkOwner, WorkOwnerKey, WorkStatus,
};

fn open(dir: &tempfile::TempDir) -> WorkGraphService {
    let store = SqliteWorkGraphStore::open(dir.path().join("work.sqlite3")).expect("open SQLite");
    WorkGraphService::new(Arc::new(store))
}

fn request(title: &str) -> CreateWorkItemRequest {
    CreateWorkItemRequest {
        title: title.into(),
        ..Default::default()
    }
}

fn claim(item: &WorkItem, principal: &str) -> ClaimWorkItemRequest {
    ClaimWorkItemRequest {
        id: item.id.clone(),
        realm_id: None,
        namespace: None,
        expected_revision: item.revision,
        owner: WorkOwner::new(WorkOwnerKey::principal(principal).expect("principal")),
        lease_seconds: Some(3600),
        lease_expires_at: None,
    }
}

async fn evidence(service: &WorkGraphService, item: &WorkItem, id: &str) -> WorkItem {
    service
        .add_evidence(AddEvidenceRequest {
            id: item.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: item.revision,
            evidence: WorkEvidenceRef::new("note", id),
        })
        .await
        .expect("append evidence")
}

async fn close(service: &WorkGraphService, item: &WorkItem, status: WorkStatus) -> WorkItem {
    service
        .close(CloseWorkItemRequest {
            id: item.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: item.revision,
            status,
        })
        .await
        .expect("close")
}

async fn reload(service: &WorkGraphService, item: &WorkItem) -> WorkItem {
    service
        .get(None, None, item.id.clone())
        .await
        .expect("read item")
}

async fn unblock(service: &WorkGraphService, item: &WorkItem) -> Result<WorkItem, WorkGraphError> {
    service
        .unblock(None, None, item.id.clone(), item.revision)
        .await
}

async fn assert_unclaimable(service: &WorkGraphService, item: &WorkItem) {
    let ready = service.ready(Default::default()).await.expect("ready");
    assert!(!ready.iter().any(|candidate| candidate.id == item.id));
    assert!(matches!(
        service.claim(claim(item, "next")).await,
        Err(WorkGraphError::InvalidTransition(_))
    ));
    assert_eq!(reload(service, item).await, *item);
}

#[tokio::test]
async fn persisted_manual_block_needs_explicit_recovery_before_a_new_claim() {
    let dir = tempfile::tempdir().expect("tempdir");
    // Write only the operations available before unblock existed.
    let parked = {
        let service = open(&dir);
        let item = service
            .create(request("Resume the same work"))
            .await
            .expect("create");
        let held = service
            .claim(claim(&item, "first"))
            .await
            .expect("first claim");
        let working = evidence(&service, &held, "started").await;
        assert_eq!(working.revision, 3);
        let blocked = service
            .block(None, None, working.id.clone(), working.revision)
            .await
            .expect("block");
        assert_eq!(blocked.revision, 4);
        assert_unclaimable(&service, &blocked).await;
        let pending = evidence(&service, &blocked, "waiting").await;
        evidence(&service, &pending, "inputs-arrived").await
    };
    let reopened = {
        let service = open(&dir);
        let item = reload(&service, &parked).await;
        assert_eq!(item, parked);
        assert_eq!((item.status, item.revision), (WorkStatus::Blocked, 6));
        assert!(item.owner.is_none() && item.claim.is_none());
        assert_eq!(item.machine_state.unresolved_blocker_count, 0);
        assert_unclaimable(&service, &item).await;
        assert!(matches!(
            service.unblock(None, None, item.id.clone(), 4).await,
            Err(WorkGraphError::StaleRevision {
                expected: 4,
                actual: 6,
                ..
            })
        ));
        let opened = unblock(&service, &item)
            .await
            .expect("lift the manual block");
        assert_eq!(opened.id, item.id);
        assert_eq!((opened.status, opened.revision), (WorkStatus::Open, 7));
        assert!(opened.owner.is_none() && opened.claim.is_none());
        assert_eq!(opened.evidence_refs, item.evidence_refs);
        assert!(matches!(
            unblock(&service, &item).await,
            Err(WorkGraphError::StaleRevision { .. })
        ));
        opened
    };
    let service = open(&dir);
    assert_eq!(reload(&service, &reopened).await, reopened);
    assert_eq!(
        service
            .ready(Default::default())
            .await
            .expect("ready")
            .as_slice(),
        std::slice::from_ref(&reopened)
    );
    let next = claim(&reopened, "next");
    let owner = next.owner.clone();
    let claimed = service.claim(next).await.expect("fresh claim");
    assert_eq!(
        (claimed.status, claimed.revision),
        (WorkStatus::InProgress, 8)
    );
    assert_eq!(
        claimed.claim.as_ref().expect("new claim").claim_revision,
        Some(8)
    );
    assert_eq!(claimed.owner, Some(owner));
    assert_eq!(claimed.evidence_refs, parked.evidence_refs);
    let events = service.events(Default::default()).await.expect("history");
    let mut lifts = events
        .iter()
        .filter(|event| event.kind == WorkGraphEventKind::Unblocked);
    let lift = lifts.next().expect("unblock event");
    assert!(
        lifts.next().is_none(),
        "a retry must not emit a second event"
    );
    assert_eq!(lift.item_id.as_ref(), Some(&parked.id));
    assert_eq!(lift.payload["item"]["revision"], 7);
    assert_eq!(lift.payload["item"]["status"], "open");
}

async fn assert_unblock_refused(service: &WorkGraphService, current: &WorkItem) {
    let before = service.events(Default::default()).await.expect("history");
    assert!(matches!(
        unblock(service, current).await,
        Err(WorkGraphError::InvalidTransition(_))
    ));
    assert_eq!(reload(service, current).await, *current);
    assert_eq!(
        service.events(Default::default()).await.expect("history"),
        before
    );
}

#[tokio::test]
async fn unblock_refuses_other_phases_without_writing() {
    let dir = tempfile::tempdir().expect("tempdir");
    let service = open(&dir);
    for status in [
        WorkStatus::Completed,
        WorkStatus::Cancelled,
        WorkStatus::Failed,
    ] {
        let item = service
            .create(request("Finish once"))
            .await
            .expect("create");
        assert_unblock_refused(&service, &item).await;
        let held = service.claim(claim(&item, "first")).await.expect("claim");
        assert_unblock_refused(&service, &held).await;
        let closed = close(&service, &held, status).await;
        assert_unblock_refused(&service, &closed).await;
    }
}

#[tokio::test]
async fn lifting_a_manual_block_preserves_each_time_gate() {
    let dir = tempfile::tempdir().expect("tempdir");
    let service = open(&dir);
    let future = Some("2100-01-01T00:00:00Z".parse().expect("timestamp"));
    for (due_at, not_before, snoozed_until) in [
        (future, None, None),
        (None, future, None),
        (None, None, future),
    ] {
        let blocked = service
            .create(CreateWorkItemRequest {
                status: Some(WorkStatus::Blocked),
                due_at,
                not_before,
                snoozed_until,
                ..request("Deferred from creation")
            })
            .await
            .expect("create blocked");
        let item = unblock(&service, &blocked).await.expect("unblock");
        assert_eq!(item.status, WorkStatus::Open);
        assert_eq!(
            (item.due_at, item.not_before, item.snoozed_until),
            (due_at, not_before, snoozed_until)
        );
        assert_unclaimable(&service, &item).await;
    }
}

#[tokio::test]
async fn lifting_a_manual_block_preserves_dependencies_and_child_joins() {
    let dir = tempfile::tempdir().expect("tempdir");
    let service = open(&dir);
    for kind in [WorkEdgeKind::Blocks, WorkEdgeKind::Parent] {
        let prerequisite = service
            .create(request("Prerequisite"))
            .await
            .expect("create");
        let blocked = service
            .create(CreateWorkItemRequest {
                status: Some(WorkStatus::Blocked),
                ..request("Dependent")
            })
            .await
            .expect("create blocked");
        service
            .link(LinkWorkItemsRequest {
                realm_id: None,
                namespace: None,
                kind,
                from_id: prerequisite.id.clone(),
                to_id: blocked.id.clone(),
            })
            .await
            .expect("link");
        let linked = reload(&service, &blocked).await;
        let item = unblock(&service, &linked).await.expect("unblock");
        assert_eq!(item.status, WorkStatus::Open);
        assert_eq!(
            item.machine_state.unresolved_blocker_count,
            linked.machine_state.unresolved_blocker_count
        );
        assert_unclaimable(&service, &item).await;
        close(&service, &prerequisite, WorkStatus::Completed).await;
        let ready = reload(&service, &item).await;
        let claimed = service
            .claim(claim(&ready, "next"))
            .await
            .expect("claim after completion");
        assert_eq!(claimed.status, WorkStatus::InProgress);
    }
}
