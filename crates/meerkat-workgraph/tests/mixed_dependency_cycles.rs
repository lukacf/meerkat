//! A Parent edge points from child to parent, just as Blocks points from
//! prerequisite to dependent. The two kinds can form one dependency cycle.
#![allow(clippy::expect_used)]

use std::sync::Arc;

use meerkat_workgraph::{
    CreateWorkItemRequest, LinkWorkItemsRequest, MemoryWorkGraphStore, SqliteWorkGraphStore,
    WorkEdgeKind::{self, Blocks, DerivedFrom, Parent, Related, Supersedes},
    WorkGraphError, WorkGraphService, WorkItemId,
};

fn services() -> (tempfile::TempDir, [WorkGraphService; 2]) {
    let dir = tempfile::tempdir().expect("tempdir");
    let sqlite = SqliteWorkGraphStore::open(dir.path().join("work.sqlite3")).expect("open SQLite");
    (
        dir,
        [
            WorkGraphService::new(Arc::new(MemoryWorkGraphStore::new())),
            WorkGraphService::new(Arc::new(sqlite)),
        ],
    )
}

async fn create(service: &WorkGraphService, title: &str) -> WorkItemId {
    service
        .create(CreateWorkItemRequest {
            title: title.into(),
            ..Default::default()
        })
        .await
        .expect("create work item")
        .id
}

fn edge(from: &WorkItemId, kind: WorkEdgeKind, to: &WorkItemId) -> LinkWorkItemsRequest {
    LinkWorkItemsRequest {
        realm_id: None,
        namespace: None,
        kind,
        from_id: from.clone(),
        to_id: to.clone(),
    }
}

async fn refused(service: &WorkGraphService, closing: LinkWorkItemsRequest) {
    let before = service.snapshot(Default::default()).await.expect("before");
    let result = service.link(closing).await;
    assert!(
        matches!(result, Err(WorkGraphError::InvalidTransition(_))),
        "{result:?}"
    );
    let after = service.snapshot(Default::default()).await.expect("after");
    assert_eq!(after.edges, before.edges);
    assert_eq!(after.event_high_water_mark, before.event_high_water_mark);
    assert_eq!(after.ready_item_ids, before.ready_item_ids);
}

#[tokio::test]
async fn a_blocker_cannot_also_wait_for_its_dependent_as_a_child_in_either_order() {
    let (_dir, stores) = services();
    for service in stores {
        for (first, second) in [(Blocks, Parent), (Parent, Blocks)] {
            let a = create(&service, "A").await;
            let b = create(&service, "B").await;
            service
                .link(edge(&a, first, &b))
                .await
                .expect("first dependency");
            refused(&service, edge(&b, second, &a)).await;
            // Both roles on the same directed pair still leave A free to run.
            service
                .link(edge(&a, second, &b))
                .await
                .expect("same direction");
            let ready = service.ready(Default::default()).await.expect("ready");
            assert!(ready.iter().any(|item| item.id == a));
            assert!(!ready.iter().any(|item| item.id == b));
        }
    }
}

#[tokio::test]
async fn neither_dependency_kind_can_close_a_three_hop_mixed_path() {
    let (_dir, stores) = services();
    for service in stores {
        let a = create(&service, "A").await;
        let b = create(&service, "B").await;
        let c = create(&service, "C").await;
        let d = create(&service, "D").await;
        service
            .link(edge(&a, Blocks, &b))
            .await
            .expect("A blocks B");
        service
            .link(edge(&b, Parent, &c))
            .await
            .expect("B is a child of C");
        service
            .link(edge(&c, Blocks, &d))
            .await
            .expect("C blocks D");
        for kind in [Blocks, Parent] {
            refused(&service, edge(&c, kind, &a)).await;
            refused(&service, edge(&d, kind, &a)).await;
        }
    }
}

#[tokio::test]
async fn non_dependency_edges_neither_close_nor_connect_dependency_paths() {
    let (_dir, stores) = services();
    for service in stores {
        for kind in [Related, DerivedFrom, Supersedes] {
            let a = create(&service, "A").await;
            let b = create(&service, "B").await;
            let c = create(&service, "C").await;
            service
                .link(edge(&a, Blocks, &b))
                .await
                .expect("A blocks B");
            service
                .link(edge(&b, kind, &a))
                .await
                .expect("a reverse reference is allowed");
            service
                .link(edge(&b, kind, &c))
                .await
                .expect("reference to C");
            service
                .link(edge(&c, Parent, &a))
                .await
                .expect("B does not gate C");
            let ready = service.ready(Default::default()).await.expect("ready");
            assert!(ready.iter().any(|item| item.id == c));
        }
    }
}
