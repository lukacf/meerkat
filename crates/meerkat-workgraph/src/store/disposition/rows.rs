//! The same safety rows run against both implementations.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use super::*;
use crate::{
    AttentionDelegatedAuthority, AttentionProjectionPolicy, CreateWorkItemRequest, ExternalWorkRef,
    LinkWorkItemsRequest, WorkAttentionMode, WorkAttentionTarget, WorkAudience, WorkDispositionPin,
    WorkEvidenceRef, WorkGraphCommitOrigin, WorkGraphService, WorkGraphSnapshotFilter, WorkItemRef,
    WorkOwner,
};
use WorkDispositionAction::{Cancel, Consolidate, Supersede};

fn operator(store: Arc<dyn WorkGraphStore>, name: &str) -> WorkGraphService {
    WorkGraphService::new(store).with_commit_origin(WorkGraphCommitOrigin::Operator {
        principal: name.into(),
    })
}

async fn create(service: &WorkGraphService, title: &str) -> WorkItem {
    service
        .create(CreateWorkItemRequest {
            title: title.into(),
            evidence_refs: vec![WorkEvidenceRef::new("test", title)],
            external_refs: vec![ExternalWorkRef {
                kind: "issue".into(),
                id: title.into(),
                url: None,
            }],
            ..Default::default()
        })
        .await
        .unwrap()
}

async fn read(service: &WorkGraphService, item: &WorkItem) -> WorkItem {
    service.get(None, None, item.id.clone()).await.unwrap()
}

fn pin(item: &WorkItem) -> WorkDispositionPin {
    WorkDispositionPin::new(item.id.clone(), item.revision)
}

fn group(
    key: &str,
    action: WorkDispositionAction,
    items: &[&WorkItem],
    retained: Option<&WorkItem>,
) -> WorkDispositionRequest {
    WorkDispositionRequest::new(
        WorkAdmissionKey::new(key).unwrap(),
        action,
        items.iter().map(|item| pin(item)).collect(),
        retained.map(pin),
        "duplicates of issue 42".into(),
    )
}

async fn events(service: &WorkGraphService) -> Vec<WorkGraphEvent> {
    service
        .events(WorkGraphEventFilter::default())
        .await
        .unwrap()
}

async fn claim(service: &WorkGraphService, item: &WorkItem, principal: &str) -> WorkItem {
    service
        .claim(ClaimWorkItemRequest {
            id: item.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: item.revision,
            owner: WorkOwner::new(WorkOwnerKey::principal(principal).unwrap()),
            lease_seconds: None,
            lease_expires_at: None,
        })
        .await
        .unwrap()
}

async fn bind_attention(
    store: &Arc<dyn WorkGraphStore>,
    a: &WorkItem,
    target: WorkAttentionTarget,
) {
    let attention = WorkAttentionBinding {
        binding_id: WorkAttentionBindingId::generated(),
        work_ref: WorkItemRef {
            realm_id: a.realm_id.clone(),
            namespace: a.namespace.clone(),
            item_id: a.id.clone(),
        },
        target,
        mode: WorkAttentionMode::Pursue,
        status: WorkAttentionStatus::Active,
        machine_state: Default::default(),
        delegated_authority: AttentionDelegatedAuthority::AddEvidence,
        projection_policy: AttentionProjectionPolicy::default(),
        created_at: a.created_at,
        updated_at: a.created_at,
    };
    store
        .insert_attention_for_existing_item(
            attention.clone(),
            a.revision,
            attention_transition_event(&attention, a.created_at),
        )
        .await
        .unwrap();
}

async fn group_and_retry(store: Arc<dyn WorkGraphStore>) {
    let service = operator(store.clone(), "ops");
    let held = create(&service, "retained").await;
    let a = create(&service, "a").await;
    let b = create(&service, "b").await;
    let request = group("links", Consolidate, &[&a, &b], Some(&held));
    let links = service.dispose_group(request.clone()).await.unwrap();
    assert!(
        links
            .items
            .iter()
            .all(|row| row.revision == row.expected_revision)
    );
    assert_eq!(read(&service, &a).await, a);
    assert_eq!(read(&service, &b).await, b);
    assert_eq!(read(&service, &held).await, held);
    let before = events(&service).await;
    assert_eq!(service.dispose_group(request.clone()).await.unwrap(), links);
    let mut conflict = request.clone();
    conflict.items.reverse();
    assert!(matches!(
        service.dispose_group(conflict).await,
        Err(WorkGraphError::Conflict(_))
    ));
    let mut conflict = request.clone();
    conflict.reason.push('!');
    assert!(matches!(
        service.dispose_group(conflict).await,
        Err(WorkGraphError::Conflict(_))
    ));
    assert_eq!(events(&service).await, before);

    bind_attention(
        &store,
        &a,
        WorkAttentionTarget::LoweredOwner {
            owner_key: WorkOwnerKey::principal("dev").unwrap(),
        },
    )
    .await;
    let replace = group("new", Supersede, &[&a, &b], Some(&held));
    let receipt = service.dispose_group(replace.clone()).await.unwrap();
    for (row, original) in receipt.items.iter().zip([&a, &b]) {
        let item = read(&service, original).await;
        assert_eq!(row.id, original.id);
        assert_eq!(row.revision, original.revision + 1);
        assert_eq!(item.revision, row.revision);
        assert_eq!(item.status, WorkStatus::Cancelled);
        assert_eq!(item.evidence_refs, original.evidence_refs);
        assert_eq!(item.external_refs, original.external_refs);
    }
    assert_eq!(read(&service, &held).await, held);
    let snapshot = service
        .snapshot(WorkGraphSnapshotFilter {
            include_terminal: true,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(snapshot.attention[0].status, WorkAttentionStatus::Stopped);
    assert_eq!(snapshot.edges.len(), 4);
    for kind in [WorkEdgeKind::Related, WorkEdgeKind::Supersedes] {
        for item in [&a, &b] {
            assert!(
                snapshot.edges.iter().any(|edge| edge.kind == kind
                    && edge.from_id == held.id
                    && edge.to_id == item.id)
            );
        }
    }
    let after = events(&service).await;
    assert!(
        !serde_json::to_string(&after)
            .unwrap()
            .contains(&receipt.reason)
    );
    assert_eq!(
        service.dispose_group(replace.clone()).await.unwrap(),
        receipt
    );
    assert_eq!(events(&service).await, after);
    assert!(matches!(
        service.dispose_group(request).await,
        Err(WorkGraphError::StaleRevision { .. })
    ));
    claim(&service, &held, "ops").await;
    assert!(matches!(
        service.dispose_group(replace.clone()).await,
        Err(WorkGraphError::StaleRevision { .. })
    ));
    assert_eq!(
        service
            .disposition_receipt(None, replace.key.clone())
            .await
            .unwrap(),
        Some(receipt)
    );
    assert_eq!(
        operator(store, "other")
            .disposition_receipt(None, replace.key)
            .await
            .unwrap(),
        None
    );
}

async fn atomic_refusal(store: Arc<dyn WorkGraphStore>) {
    let service = operator(store.clone(), "ops");
    let a = create(&service, "a").await;
    let b = create(&service, "b").await;
    let held = create(&service, "retained").await;
    let request = group("commit", Supersede, &[&a, &b], Some(&held));
    let before = events(&service).await;
    for i in [1, 2] {
        let mut stale = request.clone();
        if i == 1 {
            stale.items[1].expected_revision += 1;
        } else {
            stale.retained.as_mut().unwrap().expected_revision += 1;
        }
        assert!(matches!(
            service.dispose_group(stale).await,
            Err(WorkGraphError::StaleRevision { .. })
        ));
    }
    assert!(
        WorkGraphService::new(store.clone())
            .dispose_group(request.clone())
            .await
            .is_err()
    );
    let mismatch = service
        .for_caller(WorkOwnerKey::principal("other").unwrap())
        .await
        .unwrap();
    assert!(mismatch.dispose_group(request.clone()).await.is_err());
    assert_eq!(events(&service).await, before);

    // A dependency can arrive without changing either item's revision.
    service
        .link(LinkWorkItemsRequest {
            realm_id: None,
            namespace: None,
            kind: WorkEdgeKind::Blocks,
            from_id: b.id.clone(),
            to_id: held.id.clone(),
        })
        .await
        .unwrap();
    let before = events(&service).await;
    assert!(matches!(
        service.dispose_group(request.clone()).await,
        Err(WorkGraphError::Conflict(_))
    ));
    assert_eq!(events(&service).await, before);
    assert_eq!(read(&service, &a).await, a);
    assert_eq!(read(&service, &b).await, b);
    let held = claim(&service, &create(&service, "claimed").await, "other").await;
    let before = events(&service).await;
    assert!(matches!(
        service
            .dispose_group(group("commit", Cancel, &[&a, &held], None))
            .await,
        Err(WorkGraphError::Conflict(_))
    ));
    assert_eq!(events(&service).await, before);
    assert_eq!(read(&service, &held).await, held);
    assert_eq!(read(&service, &a).await, a);
    assert_eq!(
        service
            .disposition_receipt(None, request.key)
            .await
            .unwrap(),
        None
    );
}

async fn visibility(store: Arc<dyn WorkGraphStore>) {
    store.opt_into_named_audiences().await.unwrap();
    let audience = WorkAudience::new("private").unwrap();
    let outsider = operator(store, "ops")
        .for_caller(WorkOwnerKey::principal("ops").unwrap())
        .await
        .unwrap();
    let inside = outsider.clone().with_audience_grant(
        WorkGraphAudienceGrant::member_of([audience.clone()]).assigning([audience.clone()]),
    );
    let a = create(&inside, "a").await;
    let held = inside
        .create_with_audience(
            CreateWorkItemRequest {
                title: "private".into(),
                ..Default::default()
            },
            audience,
        )
        .await
        .unwrap();
    let request = group("same", Consolidate, &[&a], Some(&held));
    assert!(matches!(
        outsider.dispose_group(request.clone()).await,
        Err(WorkGraphError::NotFound { .. })
    ));
    let receipt = inside.dispose_group(request.clone()).await.unwrap();
    assert!(outsider.recent_dispositions(None).await.unwrap().is_empty());
    assert_eq!(
        inside.recent_dispositions(None).await.unwrap(),
        vec![receipt.clone()]
    );
    let hidden_source = group(
        "hidden",
        Consolidate,
        &[&held],
        Some(&create(&inside, "visible").await),
    );
    inside.dispose_group(hidden_source).await.unwrap();
    assert!(outsider.recent_dispositions(None).await.unwrap().is_empty());
    assert_eq!(
        inside
            .disposition_receipt(None, request.key.clone())
            .await
            .unwrap(),
        Some(receipt)
    );
    assert_eq!(
        outsider
            .disposition_receipt(None, request.key.clone())
            .await
            .unwrap(),
        None
    );
    assert!(matches!(
        outsider.dispose_group(request).await,
        Err(WorkGraphError::NotFound { .. })
    ));
    assert!(
        !serde_json::to_string(&events(&outsider).await)
            .unwrap()
            .contains(held.id.as_str())
    );
}

async fn recent_operator_history(store: Arc<dyn WorkGraphStore>) {
    let own = operator(store.clone(), "ops");
    let other = operator(store.clone(), "observer");
    assert!(
        WorkGraphService::new(store)
            .recent_dispositions(None)
            .await
            .is_err()
    );
    assert!(own.recent_dispositions(None).await.unwrap().is_empty());
    let retained = create(&own, "target").await;
    let mut records = Vec::new();
    for i in (0..HISTORY_LIMIT + 2).rev() {
        let source = create(&own, &format!("source {i}")).await;
        let request = group(
            &format!("key-{i}"),
            Consolidate,
            &[&source],
            Some(&retained),
        );
        let receipt = own.dispose_group(request.clone()).await.unwrap();
        records.push((request, receipt));
    }
    // A retry and an unrelated operator's new group cannot move this window.
    own.dispose_group(records[0].0.clone()).await.unwrap();
    assert!(other.recent_dispositions(None).await.unwrap().is_empty());
    let source = create(&other, "other").await;
    other
        .dispose_group(group("key-0", Cancel, &[&source], None))
        .await
        .unwrap();
    let before = events(&own).await;
    let expected = records
        .iter()
        .rev()
        .take(HISTORY_LIMIT)
        .map(|(_, r)| r.clone())
        .collect::<Vec<_>>();
    assert_eq!(own.recent_dispositions(None).await.unwrap(), expected);
    assert_eq!(other.recent_dispositions(None).await.unwrap().len(), 1);
    assert!(
        own.recent_dispositions(Some(WorkNamespace::new("another").unwrap()))
            .await
            .is_err()
    );
    assert_eq!(
        own.disposition_receipt(None, records[0].0.key.clone())
            .await
            .unwrap(),
        Some(records[0].1.clone())
    );
    assert_eq!(events(&own).await, before);
}

macro_rules! rows {
    ($($row:ident),*) => {$(
        mod $row {
            use super::*;
            #[tokio::test]
            async fn memory() { super::$row(Arc::new(MemoryWorkGraphStore::default())).await; }
            #[cfg(not(target_arch = "wasm32"))]
            #[tokio::test]
            async fn sqlite() {
                let dir = tempfile::tempdir().unwrap();
                super::$row(Arc::new(SqliteWorkGraphStore::open(dir.path().join("graph.sqlite")).unwrap())).await;
            }
        }
    )*}
}
rows!(
    group_and_retry,
    atomic_refusal,
    recent_operator_history,
    visibility,
    live_commitments,
    competing_links,
    notify_once,
    operator_mark
);

#[test]
fn invalid_or_ambiguous_requests_are_refused() {
    let body = serde_json::json!({
        "key":"request","action":"cancel","items":[{"id":"one","expected_revision":1}],"reason":"closing duplicates"
    });
    let mut given_actor = body.clone();
    given_actor["actor"] = "ops".into();
    assert!(serde_json::from_value::<WorkDispositionRequest>(given_actor).is_err());
    let mut input: WorkDispositionRequest = serde_json::from_value(body).unwrap();
    assert!(input.validate().is_ok());
    let pin = input.items[0].clone();
    input.retained = Some(pin.clone());
    assert!(input.validate().is_err());
    input.action = Supersede;
    assert!(input.validate().is_err());
    input.retained = None;
    assert!(input.validate().is_err());
    input.action = Cancel;
    for reason in ["   ", "no\nlines", &"é".repeat(257)] {
        input.reason = reason.into();
        assert!(input.validate().is_err());
    }
    input.reason = "closing".into();
    input.items = vec![pin.clone(), pin];
    assert!(input.validate().is_err());
    input.items.clear();
    assert!(input.validate().is_err());
    for i in 0..33 {
        input.items.push(WorkDispositionPin::new(
            WorkItemId::new(i.to_string()).unwrap(),
            1,
        ));
    }
    assert!(input.validate().is_err());
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn sqlite_rollback_retry_race_reopen_and_rebuild() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("graph.sqlite");
    let open = || Arc::new(SqliteWorkGraphStore::open(&path).unwrap());
    let service = operator(open(), "ops");
    let a = create(&service, "a").await;
    let b = create(&service, "b").await;
    let request = group("commit", Cancel, &[&a, &b], None);
    let before = events(&service).await;
    let connection = Connection::open(&path).unwrap();
    assert_eq!(
        service
            .disposition_receipt(None, request.key.clone())
            .await
            .unwrap(),
        None
    );
    let version = || {
        connection
            .query_row(
                "SELECT version FROM meerkat_schema WHERE domain='workgraph-dispositions'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .optional()
            .unwrap()
    };
    assert_eq!(version(), None);
    let mut stale = request.clone();
    stale.items[1].expected_revision += 1;
    assert!(matches!(
        service.dispose_group(stale).await,
        Err(WorkGraphError::StaleRevision { .. })
    ));
    assert_eq!(version(), Some(1));
    // The receipt is inserted last, after the two item writes and their events.
    connection
        .execute_batch(
            "CREATE TRIGGER fault BEFORE INSERT ON workgraph_dispositions
         BEGIN SELECT RAISE(ABORT, 'injected receipt failure'); END;",
        )
        .unwrap();
    let err = service.dispose_group(request.clone()).await.unwrap_err();
    assert!(
        err.to_string().contains("injected receipt failure"),
        "{err}"
    );
    assert_eq!(events(&service).await, before);
    assert_eq!(read(&service, &a).await, a);
    assert_eq!(read(&service, &b).await, b);
    assert_eq!(
        service
            .disposition_receipt(None, request.key.clone())
            .await
            .unwrap(),
        None
    );
    connection.execute_batch("DROP TRIGGER fault;").unwrap();
    let other = operator(open(), "ops");
    let (first, second) = tokio::join!(
        service.dispose_group(request.clone()),
        other.dispose_group(request.clone())
    );
    let receipt = first.unwrap();
    assert_eq!(receipt, second.unwrap());
    let after = events(&service).await;
    assert_eq!(after.len(), before.len() + 2);
    drop(other);
    drop(service);
    drop(connection);
    let store = open();
    store.rebuild_projection_from_events().unwrap();
    let reopened = operator(store, "ops");
    assert_eq!(
        reopened.recent_dispositions(None).await.unwrap(),
        vec![receipt.clone()]
    );
    assert_eq!(
        reopened
            .disposition_receipt(None, request.key.clone())
            .await
            .unwrap(),
        Some(receipt.clone())
    );
    assert_eq!(reopened.dispose_group(request).await.unwrap(), receipt);
    assert_eq!(read(&reopened, &a).await.status, WorkStatus::Cancelled);
    assert_eq!(read(&reopened, &b).await.evidence_refs, b.evidence_refs);
    assert_eq!(events(&reopened).await, after);

    // Future schema versions are not this reader's to interpret or overwrite.
    Connection::open(&path)
        .unwrap()
        .execute(
            "UPDATE meerkat_schema SET version=999 WHERE domain='workgraph-dispositions'",
            [],
        )
        .unwrap();
    assert!(
        reopened
            .disposition_receipt(None, receipt.key)
            .await
            .is_err()
    );
    let c = create(&reopened, "c").await;
    assert!(
        reopened
            .dispose_group(group("future", Cancel, &[&c], None))
            .await
            .is_err()
    );
    assert_eq!(read(&reopened, &c).await, c);
}

async fn live_commitments(store: Arc<dyn WorkGraphStore>) {
    use crate::{
        WorkExecutionAuthority, WorkExecutionMachine, WorkExecutionTarget, WorkOrderSubject,
    };
    let service = WorkGraphService::with_scope(store.clone(), "realm-a", WorkNamespace::default())
        .with_commit_origin(WorkGraphCommitOrigin::Operator {
            principal: "ops".into(),
        });
    let ordered = create(&service, "ordered").await;
    let running = create(&service, "running").await;
    let clean = create(&service, "free").await;
    let order = crate::order_store_tests::offered(
        "order",
        "offer",
        WorkOrderSubject::item(ordered.id.clone(), ordered.revision),
        1,
    );
    let offer = crate::order_store_tests::offer_step(&order);
    assert!(matches!(
        store.commit_order_step(offer).await.unwrap(),
        WorkOrderStepOutcome::Committed(_)
    ));
    let binding_id = WorkExecutionBindingId::generated();
    let target = WorkExecutionTarget::mob_flow(
        "mob",
        "flow",
        format!("sha256:{}", "c".repeat(64)),
        uuid::Uuid::now_v7().to_string(),
        WorkExecutionAuthority::TargetOwner,
        serde_json::json!({}),
    )
    .unwrap();
    let (machine_state, _) = WorkExecutionMachine::bind(&binding_id, target.run_id()).unwrap();
    service
        .bind_execution(
            WorkExecutionBinding {
                binding_id,
                work_ref: WorkItemRef {
                    realm_id: running.realm_id.clone(),
                    namespace: running.namespace.clone(),
                    item_id: running.id.clone(),
                },
                target,
                idempotency_key: "example".into(),
                correlation_id: uuid::Uuid::now_v7().to_string(),
                supersedes: None,
                machine_state,
                created_at: Utc::now(),
            },
            running.revision,
        )
        .await
        .unwrap();
    let before = events(&service).await;
    for item in [&ordered, &running] {
        assert!(matches!(
            service
                .dispose_group(group("attempt", Cancel, &[&clean, item], None))
                .await,
            Err(WorkGraphError::Conflict(_))
        ));
        assert_eq!(read(&service, item).await, *item);
    }
    assert_eq!(read(&service, &clean).await, clean);
    assert_eq!(events(&service).await, before);
    // A link-only grouping leaves all commitments in place.
    service
        .dispose_group(group(
            "links",
            Consolidate,
            &[&running, &ordered],
            Some(&clean),
        ))
        .await
        .unwrap();
    assert_eq!(read(&service, &ordered).await, ordered);
    assert_eq!(read(&service, &running).await, running);
}

async fn competing_links(store: Arc<dyn WorkGraphStore>) {
    let service = operator(store, "ops");
    let old = create(&service, "old").await;
    let new = create(&service, "new").await;
    let third = create(&service, "third").await;
    service
        .link(LinkWorkItemsRequest {
            realm_id: None,
            namespace: None,
            kind: WorkEdgeKind::Supersedes,
            from_id: new.id.clone(),
            to_id: old.id.clone(),
        })
        .await
        .unwrap();
    let before = events(&service).await;
    for (source, retained) in [(&old, &third), (&new, &old)] {
        assert!(matches!(
            service
                .dispose_group(group("new", Supersede, &[source], Some(retained)))
                .await,
            Err(WorkGraphError::Conflict(_))
        ));
    }
    assert_eq!(events(&service).await, before);
    assert_eq!(read(&service, &old).await, old);
    assert_eq!(read(&service, &new).await, new);
}

async fn notify_once(store: Arc<dyn WorkGraphStore>) {
    use crate::{WorkGraphCommitNotice, WorkGraphCommitObserver};
    #[derive(Default)]
    struct Notices(std::sync::Mutex<Vec<WorkGraphCommitNotice>>);
    impl WorkGraphCommitObserver for Notices {
        fn committed(&self, notice: WorkGraphCommitNotice) {
            self.0.lock().unwrap().push(notice);
        }
    }
    let service = operator(store, "ops");
    let a = create(&service, "a").await;
    let b = create(&service, "b").await;
    let notices = Arc::new(Notices::default());
    let service = service.with_commit_observer(notices.clone());
    let request = group("last", Cancel, &[&a, &b], None);
    let receipt = service.dispose_group(request.clone()).await.unwrap();
    assert_eq!(service.dispose_group(request).await.unwrap(), receipt);
    let ledger = events(&service).await;
    let final_count = ledger
        .iter()
        .flat_map(|event| &event.facts)
        .filter(|fact| matches!(fact, WorkGraphFact::NamespaceTerminal { .. }))
        .count();
    assert_eq!(final_count, 1);
    let notices = notices.0.lock().unwrap();
    assert_eq!(notices.len(), 2);
    for (notice, result) in notices.iter().zip(receipt.items) {
        assert_eq!(notice.item_id(), &result.id);
        assert_eq!(notice.item_revision(), Some(result.revision));
        assert!(
            matches!(notice.origin(),WorkGraphCommitOrigin::Operator{principal} if principal=="ops")
        );
    }
}

async fn operator_mark(store: Arc<dyn WorkGraphStore>) {
    use meerkat_core::SessionId;
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct Resolver(AtomicUsize);
    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl crate::AttentionTargetRealmResolver for Resolver {
        async fn member_owner_key_for_session(
            &self,
            _: &SessionId,
        ) -> Result<Option<WorkOwnerKey>, WorkGraphError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(None)
        }
    }
    store.opt_into_named_audiences().await.unwrap();
    let resolver = Arc::new(Resolver(AtomicUsize::new(0)));
    let principal = WorkOwnerKey::principal("ops").unwrap();
    let service = operator(store.clone(), "ops").with_attention_realm_resolver(resolver.clone());
    let bound = service.for_caller(principal.clone()).await.unwrap();
    let audience = WorkAudience::new("restricted").unwrap();
    let hidden = service
        .clone()
        .with_audience_grant(WorkGraphAudienceGrant::host().assigning([audience.clone()]))
        .create_with_audience(
            CreateWorkItemRequest {
                title: "restricted".into(),
                ..Default::default()
            },
            audience,
        )
        .await
        .unwrap();
    bind_attention(
        &store,
        &hidden,
        WorkAttentionTarget::Session {
            session_id: SessionId::new(),
        },
    )
    .await;
    assert!(matches!(
        bound
            .dispose_group(group("hidden", Cancel, &[&hidden], None))
            .await,
        Err(WorkGraphError::NotFound { .. })
    ));
    let session_id = SessionId::new();
    let in_session = service
        .for_caller_in_session(principal.clone(), &session_id)
        .await
        .unwrap();
    for (writer, title) in [(bound, "operator"), (in_session, "session")] {
        let item = create(&writer, title).await;
        bind_attention(
            &store,
            &item,
            WorkAttentionTarget::Session {
                session_id: session_id.clone(),
            },
        )
        .await;
        let receipt = writer
            .dispose_group(group(title, Cancel, &[&item], None))
            .await
            .unwrap();
        assert_eq!(receipt.actor, principal);
    }
    assert_eq!(resolver.0.load(Ordering::SeqCst), 0);
}
