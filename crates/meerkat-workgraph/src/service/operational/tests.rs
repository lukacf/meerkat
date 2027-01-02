#![allow(clippy::expect_used)]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use chrono::Duration;
use serde_json::json;

use super::*;
use crate::{
    ClaimWorkItemRequest, CloseWorkItemRequest, CreateWorkItemRequest, LinkWorkItemsRequest,
    MemoryWorkGraphStore, WorkAudience, WorkEdgeKind, WorkEvidenceRef, WorkExecutionAuthority,
    WorkExecutionObservation, WorkGraphAudienceGrant, WorkGraphStore, WorkOwner, WorkOwnerKey,
    WorkPriority,
};

fn request(title: &str) -> CreateWorkItemRequest {
    CreateWorkItemRequest {
        title: title.into(),
        ..Default::default()
    }
}

fn claim(item: &WorkItem, principal: &str, lease_seconds: Option<u64>) -> ClaimWorkItemRequest {
    let mut owner = WorkOwner::new(WorkOwnerKey::principal(principal).expect("principal"));
    owner.display_name = Some("Operator".into());
    ClaimWorkItemRequest {
        id: item.id.clone(),
        realm_id: None,
        namespace: None,
        expected_revision: item.revision,
        owner,
        lease_seconds,
        lease_expires_at: None,
    }
}

fn row<'a>(page: &'a WorkOperationalPage, item: &WorkItem) -> &'a WorkOperationalRow {
    page.rows
        .iter()
        .find(|row| row.work_ref.item_id == item.id)
        .expect("row")
}

#[tokio::test]
async fn claims_expire_independently_of_execution_and_display_names() {
    let store = Arc::new(MemoryWorkGraphStore::new());
    let service = WorkGraphService::new(store.clone());
    let legacy = service
        .create(CreateWorkItemRequest {
            evidence_refs: vec![WorkEvidenceRef::new("running", "acknowledged")],
            ..request("legacy")
        })
        .await
        .expect("create");
    let legacy = service
        .claim(claim(&legacy, "first", None))
        .await
        .expect("claim");
    let other = service.create(request("other")).await.expect("create");
    let other = service
        .claim(claim(&other, "second", Some(3600)))
        .await
        .expect("claim");
    let expired = service.create(request("expired")).await.expect("create");
    store
        .claim_item_atomically(
            &expired.realm_id,
            &expired.namespace,
            claim(&expired, "first", Some(60)),
            Utc::now() - Duration::minutes(5),
        )
        .await
        .expect("expired claim")
        .expect("admitted");
    let page = service
        .operational_page(Default::default(), None)
        .await
        .expect("page");
    assert_eq!(page.rows.len(), 3);
    for (item, expected) in [
        (&legacy, WorkClaimState::Indefinite),
        (&other, WorkClaimState::Leased),
    ] {
        let r = row(&page, item);
        assert_eq!(r.claim, expected);
        assert_eq!(r.state, WorkOperationalState::Unknown);
        assert!(r.running.is_none() && !r.ready);
    }
    let owners: BTreeSet<_> = page
        .snapshot
        .items
        .iter()
        .filter_map(|item| item.claim.as_ref().map(|c| &c.owner.key))
        .collect();
    assert_eq!(owners.len(), 2);
    assert_eq!(row(&page, &expired).claim, WorkClaimState::Expired);
    assert_eq!(row(&page, &expired).state, WorkOperationalState::Ready);
    let next = page.next_ready().expect("reclaim");
    assert_eq!(next.id, expired.id);
    assert_eq!(next.status, WorkStatus::InProgress);
    assert!(
        next.claim
            .as_ref()
            .expect("original claim retained")
            .expiry_observed_at
            .is_none()
    );
}

#[tokio::test]
async fn visible_constraints_and_machine_readiness_survive_a_filtered_page() {
    let service = WorkGraphService::new(Arc::new(MemoryWorkGraphStore::new()));
    let blocker = service.create(request("dependency")).await.expect("create");
    let parent = service.create(request("parent")).await.expect("create");
    let blocked = service
        .create(CreateWorkItemRequest {
            labels: BTreeSet::from(["subset".into()]),
            ..request("dependent")
        })
        .await
        .expect("create");
    let parked = service
        .create(CreateWorkItemRequest {
            status: Some(WorkStatus::Blocked),
            ..request("manual")
        })
        .await
        .expect("create");
    let first = service
        .create(CreateWorkItemRequest {
            priority: WorkPriority::High,
            ..request("priority")
        })
        .await
        .expect("create");
    for (to, kind) in [
        (&blocked, WorkEdgeKind::Blocks),
        (&parent, WorkEdgeKind::Parent),
    ] {
        service
            .link(LinkWorkItemsRequest {
                realm_id: None,
                namespace: None,
                kind,
                from_id: blocker.id.clone(),
                to_id: to.id.clone(),
            })
            .await
            .expect("link");
    }
    let page = service
        .operational_page(Default::default(), None)
        .await
        .expect("page");
    assert_eq!(page.next_ready(), Some(&first));
    assert_eq!(
        row(&page, &blocked).waiting_on,
        vec![WorkWaitReason::UnresolvedBlocker(blocker.id.clone())]
    );
    assert_eq!(
        row(&page, &parent).waiting_on,
        vec![WorkWaitReason::ChildJoin]
    );
    assert_eq!(
        row(&page, &parked).waiting_on,
        vec![WorkWaitReason::Blocked]
    );
    for item in [&parent, &blocked, &parked] {
        assert_eq!(row(&page, item).state, WorkOperationalState::Waiting);
    }
    let subset = service
        .operational_page(
            WorkGraphSnapshotFilter {
                labels: vec!["subset".into()],
                ..Default::default()
            },
            None,
        )
        .await
        .expect("filtered");
    assert_eq!(subset.rows.len(), 1);
    assert_eq!(row(&subset, &blocked).state, WorkOperationalState::Unknown);
    assert!(row(&subset, &blocked).waiting_on.is_empty());
    assert!(subset.next_ready().is_none());
    let blocker = service.get(None, None, blocker.id).await.expect("blocker");
    service
        .close(CloseWorkItemRequest {
            realm_id: None,
            namespace: None,
            id: blocker.id.clone(),
            expected_revision: blocker.revision,
            status: WorkStatus::Completed,
        })
        .await
        .expect("close");
    let history = service
        .operational_page(
            WorkGraphSnapshotFilter {
                include_terminal: true,
                ..Default::default()
            },
            None,
        )
        .await
        .expect("history");
    assert_eq!(
        row(&history, &blocker).state,
        WorkOperationalState::Terminal
    );
    for item in [&parent, &blocked] {
        assert_eq!(row(&history, item).state, WorkOperationalState::Ready);
        assert!(row(&history, item).waiting_on.is_empty());
    }
}

async fn bind(
    service: &WorkGraphService,
    item: &WorkItem,
    previous: Option<WorkExecutionBindingId>,
) -> WorkExecutionBinding {
    let binding_id = WorkExecutionBindingId::generated();
    let target = WorkExecutionTarget::mob_flow(
        "team",
        "process",
        format!("sha256:{}", "a".repeat(64)),
        uuid::Uuid::now_v7().to_string(),
        WorkExecutionAuthority::TargetOwner,
        json!({"source": "input"}),
    )
    .expect("target");
    let (machine_state, _) =
        WorkExecutionMachine::bind(&binding_id, target.run_id()).expect("bind");
    let binding = WorkExecutionBinding {
        binding_id,
        target,
        work_ref: WorkItemRef {
            realm_id: item.realm_id.clone(),
            namespace: item.namespace.clone(),
            item_id: item.id.clone(),
        },
        idempotency_key: uuid::Uuid::now_v7().to_string(),
        correlation_id: uuid::Uuid::now_v7().to_string(),
        supersedes: previous,
        machine_state,
        created_at: Utc::now(),
    };
    service
        .bind_execution(binding, item.revision)
        .await
        .expect("commit")
        .binding
}

async fn advance(
    service: &WorkGraphService,
    binding: &WorkExecutionBinding,
    step: WorkExecutionObservation,
) -> WorkExecutionBinding {
    service
        .observe_execution(
            None,
            None,
            binding.binding_id.clone(),
            binding.machine_state.revision,
            step,
        )
        .await
        .expect("observation")
        .binding
}

#[derive(Default)]
struct Runtime {
    calls: AtomicUsize,
    prior: Option<WorkExecutionBinding>,
    queued: bool,
    inaccessible: bool,
    cached: bool,
    finish_during_read: Option<WorkGraphService>,
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl WorkRuntimeReader for Runtime {
    async fn observe(&self, binding: &WorkExecutionBinding) -> Option<WorkRuntimeObservation> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        if self.inaccessible {
            return None;
        }
        let source = self.prior.as_ref().unwrap_or(binding);
        let mut result = WorkRunObservation::from_mob_flow(
            source,
            "team",
            "process",
            source.target.run_id(),
            Some(&format!("sha256:{}", "a".repeat(64))),
            &json!({"source":"input"}),
        );
        if self.cached {
            result.as_mut()?.observed_at -= Duration::days(1);
        }
        if let Some(service) = &self.finish_during_read {
            advance(service, binding, WorkExecutionObservation::FlowCompleted).await;
        }
        Some(if self.queued {
            WorkRuntimeObservation::Queued(result?)
        } else {
            WorkRuntimeObservation::Running(result?)
        })
    }
}

#[tokio::test]
async fn queued_requires_a_fresh_current_task_and_never_counts_as_active_or_next() {
    let service = WorkGraphService::new(Arc::new(MemoryWorkGraphStore::new()));
    let item = service.create(request("queued")).await.expect("create");
    let bound = bind(&service, &item, None).await;
    let queued = Runtime {
        queued: true,
        ..Default::default()
    };
    let inspect = |reader| service.operational_page(Default::default(), Some(reader));
    let before = inspect(&queued).await.expect("no launch");
    assert!(row(&before, &item).queued.is_none());
    assert_eq!(queued.calls.load(Ordering::Relaxed), 0);
    let accepted = advance(&service, &bound, WorkExecutionObservation::FlowRunning).await;
    let page = inspect(&queued).await.expect("queued");
    let current = row(&page, &item);
    assert!(current.ready);
    assert_eq!(current.state, WorkOperationalState::Queued);
    assert_eq!(
        current.queued.as_ref().expect("sample").binding_id,
        accepted.binding_id
    );
    assert!(current.running.is_none());
    assert_eq!(queued.calls.load(Ordering::Relaxed), 1);
    assert_eq!(page.active().count(), 0);
    assert!(page.next_ready().is_none());

    // Neither launch acceptance nor a stale response identifies a live state.
    let item = service
        .claim(claim(&item, "owner", None))
        .await
        .expect("claim");
    for sample in [
        Runtime {
            queued: true,
            cached: true,
            ..Default::default()
        },
        Runtime {
            queued: true,
            prior: Some(bound),
            ..Default::default()
        },
        Runtime {
            queued: true,
            inaccessible: true,
            ..Default::default()
        },
        Runtime {
            queued: true,
            finish_during_read: Some(service.clone()),
            ..Default::default()
        },
    ] {
        let page = service
            .operational_page(Default::default(), Some(&sample))
            .await
            .expect("no fresh sample");
        let neutral = row(&page, &item);
        assert_eq!(neutral.state, WorkOperationalState::Unknown);
        assert!(neutral.running.is_none() && neutral.queued.is_none());
        assert_eq!(sample.calls.load(Ordering::Relaxed), 1);
    }
}

#[tokio::test]
async fn only_fresh_current_runtime_evidence_overlays_readiness() {
    let service = WorkGraphService::new(Arc::new(MemoryWorkGraphStore::new()));
    let item = service.create(request("run")).await.expect("create");
    let bound = bind(&service, &item, None).await;
    let runtime = Runtime::default();
    let inspect = |reader| service.operational_page(Default::default(), Some(reader));
    let page = inspect(&runtime).await.expect("launch requested");
    assert!(row(&page, &item).running.is_none());
    assert_eq!(runtime.calls.load(Ordering::Relaxed), 0);
    let running = advance(&service, &bound, WorkExecutionObservation::FlowRunning).await;
    let digest = format!("sha256:{}", "a".repeat(64));
    let run = running.target.run_id();
    let matches = |mob, flow, id, digest, params| {
        WorkRunObservation::from_mob_flow(&running, mob, flow, id, digest, params)
    };
    let input = json!({"source":"input"});
    assert!(matches("other", "process", run, Some(&digest), &input).is_none());
    assert!(matches("team", "other", run, Some(&digest), &input).is_none());
    assert!(matches("team", "process", "other", Some(&digest), &input).is_none());
    assert!(matches("team", "process", run, None, &input).is_none());
    assert!(matches("team", "process", run, Some("different"), &input).is_none());
    assert!(matches("team", "process", run, Some(&digest), &json!(null)).is_none());
    let denied = Runtime {
        inaccessible: true,
        ..Default::default()
    };
    let page = inspect(&denied).await.expect("unavailable");
    assert!(row(&page, &item).running.is_none());
    let stale = Runtime {
        cached: true,
        ..Default::default()
    };
    let page = inspect(&stale).await.expect("stale observation");
    assert!(row(&page, &item).running.is_none());
    let page = inspect(&runtime).await.expect("running");
    let current = row(&page, &item);
    assert!(current.ready);
    assert_eq!(current.state, WorkOperationalState::Executing);
    assert!(current.queued.is_none());
    assert_eq!(current.claim, WorkClaimState::Unclaimed);
    assert_eq!(
        current.running.as_ref().expect("sample").binding_id,
        running.binding_id
    );
    assert!(page.next_ready().is_none());
    let failed = advance(
        &service,
        &running,
        WorkExecutionObservation::FlowFailed { detail: None },
    )
    .await;
    let failed = advance(
        &service,
        &failed,
        WorkExecutionObservation::FlowFailureEvidenceProjected,
    )
    .await;
    let retry = bind(&service, &item, Some(failed.binding_id)).await;
    advance(&service, &retry, WorkExecutionObservation::FlowRunning).await;
    let prior = Runtime {
        prior: Some(running),
        ..Default::default()
    };
    let page = inspect(&prior).await.expect("superseded");
    assert_eq!(prior.calls.load(Ordering::Relaxed), 1);
    assert!(row(&page, &item).running.is_none());
    let race = Runtime {
        finish_during_read: Some(service.clone()),
        ..Default::default()
    };
    let page = inspect(&race).await.expect("completed before recheck");
    assert_eq!(race.calls.load(Ordering::Relaxed), 1);
    assert!(row(&page, &item).running.is_none());
}

#[tokio::test]
async fn runtime_receives_no_hidden_attempts() {
    let service =
        WorkGraphService::new(Arc::new(MemoryWorkGraphStore::opted_into_named_audiences()));
    let audience = WorkAudience::new("team").expect("audience");
    let host = service
        .clone()
        .with_audience_grant(WorkGraphAudienceGrant::host().assigning([audience.clone()]));
    let item = host
        .create_with_audience(request("hidden"), audience)
        .await
        .expect("create");
    let bound = bind(&host, &item, None).await;
    advance(&host, &bound, WorkExecutionObservation::FlowRunning).await;
    let visible = service.create(request("visible")).await.expect("create");
    let runtime = Runtime::default();
    let page = service
        .operational_page(Default::default(), Some(&runtime))
        .await
        .expect("page");
    assert_eq!(runtime.calls.load(Ordering::Relaxed), 0);
    assert_eq!(page.snapshot.items, vec![visible]);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn durable_constraints_reopen_without_assuming_continued_execution() {
    let dir = tempfile::tempdir().expect("dir");
    let open = || {
        WorkGraphService::new(Arc::new(
            crate::SqliteWorkGraphStore::open(dir.path().join("graph.db")).expect("open"),
        ))
    };
    let service = open();
    let later = Utc::now() + Duration::days(1);
    let deferred = service
        .create(CreateWorkItemRequest {
            due_at: Some(later),
            not_before: Some(later + Duration::hours(1)),
            snoozed_until: Some(later + Duration::hours(2)),
            ..request("later")
        })
        .await
        .expect("create");
    let item = service.create(request("running")).await.expect("create");
    let item = service
        .claim(claim(&item, "owner", None))
        .await
        .expect("claim");
    let bound = bind(&service, &item, None).await;
    advance(&service, &bound, WorkExecutionObservation::FlowRunning).await;
    let before = service
        .operational_page(Default::default(), Some(&Runtime::default()))
        .await
        .expect("before");
    assert_eq!(row(&before, &item).state, WorkOperationalState::Executing);
    assert_eq!(
        row(&before, &deferred).state,
        WorkOperationalState::Deferred
    );
    assert_eq!(row(&before, &deferred).waiting_on.len(), 3);
    drop(service);
    let reopened = open();
    let after = reopened
        .operational_page(Default::default(), None)
        .await
        .expect("reopened");
    assert_eq!(row(&after, &deferred), row(&before, &deferred));
    assert_eq!(row(&after, &item).state, WorkOperationalState::Unknown);
    assert_eq!(row(&after, &item).claim, WorkClaimState::Indefinite);
    assert_eq!(
        after.snapshot.event_high_water_mark,
        before.snapshot.event_high_water_mark
    );
}

#[tokio::test]
async fn bounded_defaults_only_apply_to_new_unspecified_claims() {
    let store = Arc::new(MemoryWorkGraphStore::new());
    let service = WorkGraphService::new(store.clone());
    let original = service.create(request("existing")).await.expect("create");
    let original = service
        .claim(claim(&original, "legacy", None))
        .await
        .expect("claim");
    assert_eq!(service.default_claim_lease_seconds(), None);
    assert_eq!(service.work_staleness_seconds(), None);
    for seconds in [0, crate::MAX_WORK_CLAIM_LEASE_SECONDS + 1, u64::MAX] {
        assert!(
            service
                .clone()
                .with_default_claim_lease_seconds(seconds)
                .is_err()
        );
        assert!(
            service
                .clone()
                .with_work_staleness_seconds(seconds)
                .is_err()
        );
    }
    let policy = service
        .with_default_claim_lease_seconds(60)
        .expect("lease")
        .with_work_staleness_seconds(crate::MAX_WORK_CLAIM_LEASE_SECONDS)
        .expect("staleness");
    let service = WorkGraphService::new(store)
        .with_operational_policy_of(&policy)
        .for_caller(WorkOwnerKey::principal("caller").expect("owner"))
        .await
        .expect("caller");
    assert_eq!(service.default_claim_lease_seconds(), Some(60));
    assert_eq!(
        service.work_staleness_seconds(),
        Some(crate::MAX_WORK_CLAIM_LEASE_SECONDS)
    );
    assert_eq!(
        service
            .get(None, None, original.id.clone())
            .await
            .expect("legacy"),
        original
    );
    for (seconds, span) in [(None, 60), (Some(7), 7), (Some(180), 180)] {
        let item = service.create(request("relative")).await.expect("create");
        let claimed = service
            .claim(claim(&item, "caller", seconds))
            .await
            .expect("claim");
        let c = claimed.claim.expect("claimed");
        assert_eq!(
            c.lease_expires_at,
            Some(c.claimed_at + Duration::seconds(span))
        );
    }
    let finish = Utc::now() + Duration::days(1);
    let created = service
        .create_with_targets(
            request("absolute"),
            crate::WorkItemTargets::with_finish_by(finish),
        )
        .await
        .expect("create");
    let mut explicit = claim(&created.item, "caller", Some(42));
    explicit.lease_expires_at = Some(finish);
    assert!(service.claim(explicit.clone()).await.is_err());
    explicit.lease_seconds = None;
    let claimed = service.claim(explicit).await.expect("explicit");
    assert_eq!(
        claimed.claim.as_ref().expect("claimed").lease_expires_at,
        Some(finish)
    );
    let (snapshot, rows) = service
        .operational_snapshot_views(Default::default(), None)
        .await
        .expect("snapshot");
    assert_eq!(snapshot.items.len(), rows.len());
    for (item, operation) in snapshot.items.iter().zip(rows) {
        assert_eq!(item.item.id, operation.work_ref.item_id);
        assert_eq!(item.item.revision, operation.revision);
        if item.item.id == claimed.id {
            assert_eq!(item.targets.finish_by, Some(finish));
            assert_eq!(operation.claim, WorkClaimState::Leased);
            assert_eq!(operation.stale, Some(false));
        }
    }
}

struct Members(BTreeMap<String, WorkOwnerKey>);

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl crate::AttentionTargetRealmResolver for Members {
    async fn member_owner_key_for_session(
        &self,
        id: &meerkat_core::SessionId,
    ) -> Result<Option<WorkOwnerKey>, WorkGraphError> {
        Ok(self.0.get(&id.to_string()).cloned())
    }
}

async fn append(
    service: &WorkGraphService,
    item: &WorkItem,
    evidence: WorkEvidenceRef,
) -> WorkItem {
    service
        .add_evidence(crate::AddEvidenceRequest {
            id: item.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: item.revision,
            evidence,
        })
        .await
        .expect("add evidence")
}

async fn aged_claim(
    service: &WorkGraphService,
    key: WorkOwnerKey,
    seconds: Option<u64>,
) -> WorkItem {
    let at = Utc::now() - Duration::hours(2);
    let (created, event) = WorkGraphMachine::create_item(
        request("queue"),
        service.namespace_grant().realm_id.clone(),
        crate::WorkNamespace::default(),
        at - Duration::seconds(1),
    )
    .expect("create");
    let item = service
        .store()
        .insert_item(created, event)
        .await
        .expect("insert");
    let mut req = claim(&item, "owner", seconds);
    req.owner.key = key;
    service
        .store()
        .claim_item_atomically(&item.realm_id, &item.namespace, req, at)
        .await
        .expect("claim")
        .expect("admitted")
}

#[tokio::test]
async fn a_large_queue_preserves_holders_and_groups_only_resolved_sessions_for_display() {
    let service = WorkGraphService::with_scope(
        Arc::new(MemoryWorkGraphStore::new()),
        "mob.team",
        crate::WorkNamespace::default(),
    )
    .with_work_staleness_seconds(3600)
    .expect("interval");
    let mut keys = vec![
        WorkOwnerKey::principal("one").expect("one"),
        WorkOwnerKey::principal("two").expect("two"),
    ];
    let mut aliases = BTreeMap::new();
    for index in 0..5 {
        let member = WorkOwnerKey::mob_agent("team", &format!("member-{index}")).expect("member");
        let session = meerkat_core::SessionId::new().to_string();
        aliases.insert(session.clone(), member.clone());
        keys.push(member);
        keys.push(WorkOwnerKey::session(session).expect("session"));
    }
    let mut claims = Vec::new();
    for index in 0..138 {
        let seconds = match index {
            0..58 => None,
            58..60 => Some(60),
            _ => Some(86400),
        };
        claims.push(aged_claim(&service, keys[index % keys.len()].clone(), seconds).await);
    }
    let latest = append(
        &service,
        &claims[59],
        WorkEvidenceRef::new("finding", "result"),
    )
    .await;
    let filter = WorkGraphSnapshotFilter {
        limit: Some(200),
        ..Default::default()
    };
    let holders = |page: &WorkOperationalPage| {
        page.rows
            .iter()
            .filter_map(|r| r.display_holder.clone())
            .collect::<BTreeSet<_>>()
    };
    let unresolved = service
        .operational_page(filter.clone(), None)
        .await
        .expect("unresolved");
    assert_eq!(holders(&unresolved).len(), 12);
    let service = service.with_attention_realm_resolver(Arc::new(Members(aliases)));
    let page = service.operational_page(filter, None).await.expect("page");
    assert_eq!(page.rows.len(), 138);
    assert_eq!(
        page.rows
            .iter()
            .filter(|r| r.claim == WorkClaimState::Indefinite)
            .count(),
        58
    );
    assert_eq!(
        page.rows
            .iter()
            .filter(|r| r.claim == WorkClaimState::Expired)
            .count(),
        2
    );
    assert_eq!(holders(&page).len(), 7);
    for principal in &keys[..2] {
        assert!(holders(&page).contains(principal));
    }
    assert_eq!(page.snapshot.items, unresolved.snapshot.items);
    assert_eq!(page.active().count(), 0);
    assert_eq!(page.stale().count(), 137);
    assert_eq!(page.next_ready(), Some(&latest));
    assert_eq!(
        row(&page, &latest).last_progress_at,
        Some(latest.updated_at)
    );
    assert_eq!(row(&page, &latest).stale, Some(false));
}

#[tokio::test]
async fn display_aliases_cannot_introduce_an_absent_member_or_cross_realms() {
    for (mob, visible) in [("other", true), ("team", false)] {
        let id = meerkat_core::SessionId::new().to_string();
        let key = WorkOwnerKey::session(id.clone()).expect("session");
        let member = WorkOwnerKey::mob_agent(mob, "member").expect("member");
        let service = WorkGraphService::with_scope(
            Arc::new(MemoryWorkGraphStore::new()),
            "mob.team",
            crate::WorkNamespace::default(),
        )
        .with_attention_realm_resolver(Arc::new(Members(BTreeMap::from([(id, member.clone())]))));
        let item = aged_claim(&service, key.clone(), None).await;
        if visible {
            aged_claim(&service, member, None).await;
        }
        let page = service
            .operational_page(Default::default(), None)
            .await
            .expect("page");
        assert_eq!(row(&page, &item).display_holder.as_ref(), Some(&key));
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn durable_progress_ignores_housekeeping_duplicates_and_withdrawals() {
    let dir = tempfile::tempdir().expect("dir");
    let open = || {
        WorkGraphService::new(Arc::new(
            crate::SqliteWorkGraphStore::open(dir.path().join("graph.db")).expect("open"),
        ))
        .with_work_staleness_seconds(3600)
        .expect("interval")
    };
    let service = open();
    let item = aged_claim(
        &service,
        WorkOwnerKey::principal("owner").expect("owner"),
        None,
    )
    .await;
    let updated = service
        .update(crate::UpdateWorkItemRequest {
            id: item.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: item.revision,
            title: Some("renamed".into()),
            description: Some("acknowledgement".into()),
            labels: None,
            priority: None,
            completion_policy: None,
            due_at: None,
            not_before: None,
            snoozed_until: None,
            external_refs: vec![],
        })
        .await
        .expect("update");
    let before = service
        .operational_page(Default::default(), None)
        .await
        .expect("before");
    assert_eq!(row(&before, &item).stale, Some(true));
    assert!(row(&before, &item).last_progress_at.is_none());
    let first = append(
        &service,
        &updated,
        WorkEvidenceRef::new("finding", "result"),
    )
    .await;
    let duplicate = append(&service, &first, WorkEvidenceRef::new("finding", "result")).await;
    drop(service);
    let service = open();
    let page = service
        .operational_page(Default::default(), None)
        .await
        .expect("after restart");
    assert_eq!(row(&page, &item).last_progress_at, Some(first.updated_at));
    assert_eq!(row(&page, &item).stale, Some(false));
    append(
        &service,
        &duplicate,
        WorkEvidenceRef::new("change", "withdraw").with_withdraws(["result"]),
    )
    .await;
    let page = service
        .operational_page(Default::default(), None)
        .await
        .expect("withdrawn");
    assert_eq!(row(&page, &item).last_progress_at, None);
    assert_eq!(row(&page, &item).stale, Some(true));
}

#[tokio::test]
async fn an_evidence_timestamp_hidden_when_written_stays_unknown_on_a_now_visible_item() {
    let service =
        WorkGraphService::new(Arc::new(MemoryWorkGraphStore::opted_into_named_audiences()))
            .with_work_staleness_seconds(3600)
            .expect("interval");
    let audience = WorkAudience::new("team").expect("audience");
    let host = service
        .clone()
        .with_audience_grant(WorkGraphAudienceGrant::host().assigning([audience.clone()]));
    let item = host
        .create_with_audience(request("restricted"), audience)
        .await
        .expect("create");
    let item = host
        .claim(claim(&item, "member", None))
        .await
        .expect("claim");
    let item = append(&host, &item, WorkEvidenceRef::new("finding", "proof")).await;
    host.set_audience(None, None, item.id.clone(), item.revision, None)
        .await
        .expect("move");
    let privileged = host
        .operational_page(Default::default(), None)
        .await
        .expect("host");
    assert_eq!(
        row(&privileged, &item).last_progress_at,
        Some(item.updated_at)
    );
    let public = service
        .operational_page(Default::default(), None)
        .await
        .expect("reader");
    assert_eq!(row(&public, &item).last_progress_at, None);
    assert_eq!(row(&public, &item).stale, None);
}

#[tokio::test]
async fn ready_unclaimed_items_are_ranked_by_visible_evidence_without_staleness() {
    let service = WorkGraphService::new(Arc::new(MemoryWorkGraphStore::new()))
        .with_work_staleness_seconds(60)
        .expect("interval");
    let _older = service.create(request("older")).await.expect("older");
    let item = service.create(request("recent")).await.expect("newer");
    let updated = append(&service, &item, WorkEvidenceRef::new("finding", "proof")).await;
    let page = service
        .operational_page(Default::default(), None)
        .await
        .expect("ready");
    assert_eq!(row(&page, &item).last_progress_at, Some(updated.updated_at));
    assert_eq!(row(&page, &item).stale, None);
    assert_eq!(page.next_ready(), Some(&updated));
}

#[tokio::test]
async fn an_expiry_witness_does_not_erase_progress_or_reset_its_clock() {
    let service = WorkGraphService::new(Arc::new(MemoryWorkGraphStore::new()))
        .with_work_staleness_seconds(3600)
        .expect("interval");
    let item = aged_claim(
        &service,
        WorkOwnerKey::principal("holder").expect("owner"),
        Some(600),
    )
    .await;
    let observed = item.claim.as_ref().expect("claim").claimed_at + Duration::seconds(30);
    let evidence = WorkEvidenceRef::new("finding", "proof");
    let (changed, event) = WorkGraphMachine::add_evidence(
        item.clone(),
        crate::AddEvidenceRequest {
            id: item.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: item.revision,
            evidence: evidence.clone(),
        },
        observed,
    )
    .expect("early progress");
    let changed = service
        .store()
        .update_item_cas(changed, item.revision, event)
        .await
        .expect("commit");
    let later = append(&service, &changed, evidence).await;
    assert!(
        later
            .claim
            .as_ref()
            .expect("claim")
            .expiry_observed_at
            .is_some()
    );
    let page = service
        .operational_page(Default::default(), None)
        .await
        .expect("after expiry");
    assert_eq!(row(&page, &item).last_progress_at, Some(observed));
    assert_eq!(row(&page, &item).stale, Some(true));
}

#[tokio::test]
async fn a_new_claim_carries_the_evidence_without_crediting_prior_progress() {
    let service = WorkGraphService::new(Arc::new(MemoryWorkGraphStore::new()))
        .with_work_staleness_seconds(3600)
        .expect("interval");
    let first = aged_claim(
        &service,
        WorkOwnerKey::principal("holder").expect("owner"),
        None,
    )
    .await;
    let first = append(&service, &first, WorkEvidenceRef::new("finding", "prior")).await;
    let released = service
        .release(crate::ReleaseWorkItemRequest {
            id: first.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: first.revision,
        })
        .await
        .expect("release");
    let ready = service
        .operational_page(Default::default(), None)
        .await
        .expect("released");
    assert_eq!(
        row(&ready, &released).last_progress_at,
        Some(first.updated_at)
    );
    assert_eq!(row(&ready, &released).stale, None);
    let again = service
        .claim(claim(&released, "holder", None))
        .await
        .expect("reclaim");
    let page = service
        .operational_page(Default::default(), None)
        .await
        .expect("page");
    assert_eq!(again.evidence_refs, first.evidence_refs);
    assert_eq!(row(&page, &again).last_progress_at, None);
    assert_eq!(row(&page, &again).stale, Some(false));
    assert_eq!(row(&page, &again).state, WorkOperationalState::Unknown);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn wait_instructions_survive_sqlite_reopen_and_event_rebuild() {
    use crate::{SqliteWorkGraphStore, UpdateWorkItemWithTargets, WorkItemTargets, WorkWaitNote};
    let dir = tempfile::tempdir().expect("directory");
    let path = dir.path().join("wait.sqlite");
    let store = || Arc::new(SqliteWorkGraphStore::open(&path).expect("open"));
    let note = WorkWaitNote::new("  Await corrected inputs ", "Attach a validated package")
        .expect("valid");
    assert!(WorkWaitNote::new(" ", "after checks").is_err());
    assert!(WorkWaitNote::new("test", &"x".repeat(513)).is_err());
    let deadline = Utc::now() + Duration::days(3);
    let deadline = DateTime::from_timestamp_millis(deadline.timestamp_millis()).expect("time");
    let (id, rev) = {
        let service = WorkGraphService::new(store());
        let view = service
            .create_with_targets(
                request("reconcile"),
                WorkItemTargets::with_finish_by(deadline),
            )
            .await
            .expect("create");
        let id = view.item.id;
        let rev = view.item.revision;
        let blocked = service
            .block_with_note(None, None, id.clone(), rev, note.clone())
            .await
            .expect("block");
        assert_eq!(blocked.item.revision, rev + 1);
        assert_eq!(blocked.targets.finish_by, Some(deadline));
        assert_eq!(
            blocked.targets.wait_note.as_ref().expect("note").reason(),
            "Await corrected inputs"
        );
        assert!(
            service
                .block_with_note(None, None, id.clone(), rev, note.clone())
                .await
                .is_err()
        );
        (id, blocked.item.revision)
    };
    for replay in [false, true] {
        let store = store();
        if replay {
            store.rebuild_projection_from_events().expect("rebuild");
        }
        let service = WorkGraphService::new(store);
        let (page, rows) = service
            .operational_snapshot_views(Default::default(), None)
            .await
            .expect("inspect");
        assert_eq!(page.items[0].item.revision, rev);
        assert_eq!(page.items[0].targets.wait_note.as_ref(), Some(&note));
        assert_eq!(page.items[0].targets.finish_by, Some(deadline));
        assert_eq!(rows[0].state, WorkOperationalState::Waiting);
    }
    let service = WorkGraphService::new(store());
    let patch: UpdateWorkItemWithTargets =
        serde_json::from_value(json!({"id":id,"expected_revision":rev,"wait_note":{"op":"clear"}}))
            .expect("clear");
    let updated = service
        .update_with_targets(patch.request, patch.targets)
        .await
        .expect("write");
    assert!(updated.targets.wait_note.is_none());
    assert_eq!(updated.targets.finish_by, Some(deadline));
    assert_eq!(updated.item.status, WorkStatus::Blocked);
}

#[tokio::test]
async fn working_page_counts_only_visible_history_before_the_cut() {
    let service =
        WorkGraphService::new(Arc::new(MemoryWorkGraphStore::opted_into_named_audiences()));
    let audience = WorkAudience::new("team").expect("audience");
    let host = service
        .clone()
        .with_audience_grant(WorkGraphAudienceGrant::host().assigning([audience.clone()]));
    for (name, status) in [
        ("hidden", WorkStatus::Failed),
        ("done", WorkStatus::Completed),
        ("stopped", WorkStatus::Cancelled),
        ("error", WorkStatus::Failed),
    ] {
        let item = if name == "hidden" {
            host.create_with_audience(request(name), audience.clone())
                .await
        } else {
            host.create(request(name)).await
        }
        .expect("create");
        host.close(CloseWorkItemRequest {
            realm_id: None,
            namespace: None,
            id: item.id,
            expected_revision: item.revision,
            status,
        })
        .await
        .expect("close");
    }
    service.create(request("a")).await.expect("first");
    service.create(request("b")).await.expect("second");
    let first = WorkGraphSnapshotFilter {
        limit: Some(1),
        ..Default::default()
    };
    for (reader, total, failed) in [(&service, 3, 1), (&host, 4, 2)] {
        let page = reader
            .operational_snapshot_with_counts(first.clone(), None)
            .await
            .expect("page");
        assert_eq!(page.rows.len(), 1);
        assert_eq!(page.snapshot.total_items, Some(2));
        let counts = page.finished_counts.expect("counts");
        assert_eq!(json!(counts), json!({"total": total, "failed":failed}));
        let cursor = page.snapshot.next_cursor.expect("cursor");
        let next = reader
            .operational_snapshot_with_counts(
                WorkGraphSnapshotFilter {
                    cursor: Some(cursor),
                    ..first.clone()
                },
                None,
            )
            .await
            .expect("continuation");
        assert_eq!(next.finished_counts, Some(counts));
        for (statuses, expected) in [(vec![], total + 2), (vec![WorkStatus::Failed], failed)] {
            let check = reader
                .operational_snapshot_with_counts(
                    WorkGraphSnapshotFilter {
                        include_terminal: true,
                        limit: Some(0),
                        statuses,
                        ..Default::default()
                    },
                    None,
                )
                .await
                .expect("legacy count");
            assert_eq!(check.snapshot.total_items, Some(expected));
            assert!(check.finished_counts.is_none());
        }
    }
}

#[tokio::test]
async fn changed_walk_and_filtered_pages_omit_counts() {
    let service = WorkGraphService::new(Arc::new(MemoryWorkGraphStore::new()));
    service.create(request("one")).await.expect("one");
    service.create(request("two")).await.expect("two");
    let first = service
        .operational_snapshot_with_counts(
            WorkGraphSnapshotFilter {
                limit: Some(1),
                ..Default::default()
            },
            None,
        )
        .await
        .expect("first");
    assert_eq!(
        first.finished_counts,
        Some(WorkFinishedCounts {
            total: 0,
            failed: 0
        })
    );
    let cursor = first.snapshot.next_cursor.expect("cursor");
    service.create(request("three")).await.expect("three");
    for filter in [
        WorkGraphSnapshotFilter {
            cursor: Some(cursor),
            ..Default::default()
        },
        WorkGraphSnapshotFilter {
            labels: vec!["work".into()],
            ..Default::default()
        },
        WorkGraphSnapshotFilter {
            statuses: vec![WorkStatus::Open],
            ..Default::default()
        },
        WorkGraphSnapshotFilter {
            include_terminal: true,
            ..Default::default()
        },
        WorkGraphSnapshotFilter {
            limit: Some(0),
            ..Default::default()
        },
    ] {
        let page = service
            .operational_snapshot_with_counts(filter, None)
            .await
            .expect("filtered");
        assert!(page.finished_counts.is_none());
    }
}
