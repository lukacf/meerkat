//! Recovery after Mob accepted a delivery but the launcher disappeared.

use super::*;
use crate::store::{
    MobExternalDeliveryRealizationCommit, MobExternalDeliveryRealizerCompletionCommit,
};
use crate::{InMemoryMobEventStore, MobEventStore, MobRunStore, SqliteMobStores};
use meerkat::{WorkCompletionPolicy, WorkGraphStore};
use std::sync::Arc;

enum LedgerRead {
    Stored,
    Unavailable,
    DifferentAction,
}

struct Host {
    graph: meerkat::WorkGraphService,
    ledger: Arc<dyn MobEventStore>,
    lose_abandon_reply: bool,
    pending_at_abandon: Option<(Arc<dyn MobRunStore>, Box<MobRun>)>,
    read: LedgerRead,
    run: Option<MobRun>,
    custody: Arc<tokio::sync::Mutex<()>>,
}

#[async_trait]
impl WorkGraphFlowHost for Host {
    fn workgraph_execution_bridge(&self) -> Option<meerkat::WorkExecutionBridge> {
        Some(self.graph.execution_bridge())
    }

    async fn acquire_workgraph_flow_custody(
        &self,
        _: &WorkExecutionBindingId,
    ) -> WorkGraphFlowCustodyGuard {
        WorkGraphFlowCustodyGuard::new(self.custody.clone().lock_owned().await)
    }

    async fn workgraph_flow_status(
        &self,
        _: &WorkGraphFlowObservationAuthority,
    ) -> Result<Option<MobRun>, MobError> {
        Ok(self.run.clone())
    }

    async fn workgraph_flow_load_external_delivery(
        &self,
        observation: &WorkGraphFlowObservationAuthority,
        key: &str,
    ) -> Result<Option<MobExternalDeliveryRecord>, MobError> {
        let mut record = self
            .ledger
            .load_external_delivery(observation.mob_id(), key)
            .await?;
        match self.read {
            LedgerRead::Stored => {}
            LedgerRead::Unavailable => return Err(MobError::Internal("ledger offline".into())),
            LedgerRead::DifferentAction => {
                record.as_mut().expect("delivery").intent.action_digest =
                    format!("sha256:{}", "b".repeat(64));
            }
        }
        Ok(record)
    }

    async fn workgraph_flow_abandon_external_delivery(
        &self,
        _: &WorkGraphFlowExecutionAuthority,
        intent: &MobExternalDeliveryIntent,
        terminal: &MobExternalDeliveryTerminal,
    ) -> Result<MobExternalDeliveryAbandonOutcome, MobError> {
        if let Some((runs, pending)) = &self.pending_at_abandon {
            // The launcher writes after the bridge checked absence and
            // before the delivery store serializes abandonment.
            assert!(runs.get_run(&pending.run_id).await?.is_none());
            runs.create_run(pending.as_ref().clone()).await?;
        }
        let outcome = self
            .ledger
            .abandon_external_delivery(intent, terminal)
            .await?;
        if self.lose_abandon_reply {
            assert_eq!(outcome, MobExternalDeliveryAbandonOutcome::Abandoned);
            return Err(MobError::Internal("lost abandonment reply".into()));
        }
        Ok(outcome)
    }

    async fn admit_workgraph_flow(
        &self,
        _: &MobId,
        _: &FlowId,
    ) -> Result<WorkGraphFlowAdmission, MobError> {
        panic!("unexpected new admission")
    }

    async fn admit_workgraph_flow_caller(
        &self,
        _: &MobId,
    ) -> Result<WorkExecutionAuthority, MobError> {
        Ok(WorkExecutionAuthority::TargetOwner)
    }

    async fn workgraph_flow_config(
        &self,
        _: &WorkGraphFlowExecutionAuthority,
    ) -> Result<FlowRunConfig, MobError> {
        panic!("unexpected launch preparation")
    }

    async fn workgraph_flow_begin_external_delivery(
        &self,
        _: &WorkGraphFlowExecutionAuthority,
        _: &MobExternalDeliveryIntent,
    ) -> Result<MobExternalDeliveryBeginOutcome, MobError> {
        panic!("unexpected second begin")
    }

    async fn workgraph_flow_complete_external_delivery(
        &self,
        _: &WorkGraphFlowExecutionAuthority,
        _: &MobExternalDeliveryIntent,
        _: &MobExternalDeliveryTerminal,
    ) -> Result<(), MobError> {
        panic!("unexpected completion")
    }

    async fn workgraph_flow_complete_external_flow_realization(
        &self,
        _: &WorkGraphFlowExecutionAuthority,
        _: &MobExternalDeliveryIntent,
        _: &MobRun,
    ) -> Result<(), MobError> {
        panic!("unexpected realization")
    }

    async fn workgraph_flow_run_with_external_identity(
        &self,
        _: &WorkGraphFlowExecutionAuthority,
        _: serde_json::Value,
        _: &MobExternalDeliveryIntent,
    ) -> Result<MobExternalFlowLaunchOutcome, MobError> {
        panic!("uncertain launch must not be dispatched again")
    }
}

impl Host {
    async fn reconcile(
        &self,
        id: &WorkExecutionBindingId,
    ) -> Result<WorkGraphFlowReconcileResult, WorkGraphFlowBridgeError> {
        WorkGraphFlowBridge::new(self)
            .reconcile_workgraph_flow(None, None, id.clone())
            .await
    }

    async fn binding(&self, id: &WorkExecutionBindingId) -> WorkExecutionBinding {
        self.graph
            .execution_binding(None, None, id.clone())
            .await
            .unwrap()
    }

    fn new(graph: Arc<dyn WorkGraphStore>, ledger: Arc<dyn MobEventStore>) -> Self {
        Self {
            graph: meerkat::WorkGraphService::new(graph),
            ledger,
            lose_abandon_reply: false,
            pending_at_abandon: None,
            read: LedgerRead::Stored,
            run: None,
            custody: Arc::default(),
        }
    }

    fn memory() -> Self {
        Self::new(
            Arc::new(meerkat::MemoryWorkGraphStore::new()),
            Arc::new(InMemoryMobEventStore::default()),
        )
    }

    async fn create(&self, completion_policy: WorkCompletionPolicy) -> WorkItem {
        // Only goals can require host confirmation. Create the attention
        // binding through the real service before claiming and reopening.
        if completion_policy == WorkCompletionPolicy::HostConfirmed {
            return self
                .graph
                .create_goal(meerkat::GoalCreateRequest {
                    realm_id: None,
                    namespace: None,
                    title: "Interrupted flow".into(),
                    description: None,
                    target: meerkat::GoalAttentionTarget::Owner {
                        owner_key: meerkat::WorkOwnerKey::agent("coordinator").unwrap(),
                    },
                    mode: meerkat::WorkAttentionMode::Pursue,
                    completion_policy,
                    failed_child_join_policy: Default::default(),
                    cancelled_child_join_policy: Default::default(),
                    priority: Default::default(),
                    labels: Default::default(),
                    due_at: None,
                    not_before: None,
                    snoozed_until: None,
                    external_refs: Vec::new(),
                    evidence_refs: Vec::new(),
                    status: None,
                    delegated_authority: Default::default(),
                    projection_policy: Default::default(),
                })
                .await
                .unwrap()
                .item;
        }
        self.graph
            .create(meerkat::CreateWorkItemRequest {
                title: "Interrupted flow".into(),
                completion_policy,
                ..Default::default()
            })
            .await
            .unwrap()
    }

    async fn bind(&self, item: WorkItem) -> WorkExecutionBinding {
        self.bind_to(
            item,
            &MobId::from("team"),
            format!("sha256:{}", "a".repeat(64)),
        )
        .await
    }

    async fn bind_to(&self, item: WorkItem, mob: &MobId, digest: String) -> WorkExecutionBinding {
        let id = WorkExecutionBindingId::new("execution_recovery").unwrap();
        let run = RunId::for_work_execution(mob, &FlowId::from("demo"), id.as_str());
        let target = WorkExecutionTarget::mob_flow(
            mob.as_str(),
            "demo",
            digest,
            run.to_string(),
            WorkExecutionAuthority::TargetOwner,
            serde_json::json!({}),
        )
        .unwrap();
        let (machine_state, _) = WorkExecutionMachine::bind(&id, target.run_id()).unwrap();
        let binding = WorkExecutionBinding {
            binding_id: id.clone(),
            work_ref: WorkItemRef {
                realm_id: item.realm_id,
                namespace: item.namespace,
                item_id: item.id,
            },
            target,
            idempotency_key: "first".into(),
            correlation_id: Uuid::new_v4().to_string(),
            supersedes: None,
            machine_state,
            created_at: chrono::Utc::now(),
        };
        let intent = delivery_intent(&binding).unwrap();
        let bound = self
            .graph
            .execution_bridge()
            .bind_execution(binding, item.revision)
            .await
            .unwrap();
        self.ledger.begin_external_delivery(&intent).await.unwrap();
        bound.binding
    }

    async fn uncertain() -> (Self, WorkExecutionBinding) {
        let host = Self::memory();
        let item = host.create(WorkCompletionPolicy::SelfAttest).await;
        let id = host.bind(item).await.binding_id;
        let uncertain = host.observe_uncertain(&id).await;
        (host, uncertain)
    }

    async fn observe_uncertain(&self, id: &WorkExecutionBindingId) -> WorkExecutionBinding {
        assert!(matches!(
            self.reconcile(id).await,
            Err(WorkGraphFlowBridgeError::AmbiguousLaunch { .. })
        ));
        let uncertain = self.binding(id).await;
        assert!(matches!(
            WorkExecutionMachine::recover_effect(&uncertain).unwrap(),
            WorkExecutionLifecycleEffect::FlowLaunchUncertain { .. }
        ));
        uncertain
    }
}

#[tokio::test]
async fn ordinary_reconciliation_recovers_an_abandonment_whose_reply_was_lost() {
    let (mut host, binding) = Host::uncertain().await;
    let id = &binding.binding_id;
    host.lose_abandon_reply = true;
    let lost = WorkGraphFlowBridge::new(&host)
        .abandon_uncertain_workgraph_flow_for_caller(AbandonUncertainWorkGraphFlowRequest {
            binding_id: id.clone(),
            realm_id: None,
            namespace: None,
            expected_binding_revision: binding.machine_state.revision,
            detail: "operator stopped launch".into(),
        })
        .await;
    assert!(
        matches!(lost, Err(WorkGraphFlowBridgeError::Mob(MobError::Internal(detail))) if detail == "lost abandonment reply")
    );
    assert_eq!(host.binding(id).await, binding);

    host.read = LedgerRead::Unavailable;
    assert!(
        matches!(host.reconcile(id).await, Err(WorkGraphFlowBridgeError::Mob(MobError::Internal(detail))) if detail == "ledger offline")
    );
    assert_eq!(host.binding(id).await, binding);
    host.read = LedgerRead::DifferentAction;
    assert!(matches!(
        host.reconcile(id).await,
        Err(WorkGraphFlowBridgeError::InvalidBinding(_))
    ));
    assert_eq!(host.binding(id).await, binding);
    assert!(
        host.graph
            .execution_evidence(None, None, id.clone())
            .await
            .unwrap()
            .is_none()
    );

    host.read = LedgerRead::Stored;
    let record = host
        .ledger
        .load_external_delivery(&MobId::from("team"), id.as_str())
        .await
        .unwrap()
        .unwrap();
    let MobExternalDeliveryPhase::Terminal {
        terminal: MobExternalDeliveryTerminal::Failed { detail, .. },
    } = record.phase
    else {
        panic!("missing committed failure")
    };
    for _ in 0..2 {
        assert!(matches!(host.reconcile(id).await,
            Err(WorkGraphFlowBridgeError::LaunchFailed { binding_id, detail: reason })
            if &binding_id == id && reason == detail));
    }
    let settled = host.binding(id).await;
    assert!(matches!(
        WorkExecutionMachine::recover_effect(&settled).unwrap(),
        WorkExecutionLifecycleEffect::LaunchFailed { .. }
    ));
    let item = host
        .graph
        .get(None, None, binding.work_ref.item_id.clone())
        .await
        .unwrap();
    assert_eq!(item.status, WorkStatus::Open);
    assert_eq!(item.evidence_refs.len(), 1);
    let evidence = &item.evidence_refs[0];
    assert_eq!(evidence.execution_binding_id.as_ref(), Some(id));
    assert_eq!(evidence.kind, "mob_flow_launch_failed");
    assert_eq!(evidence.summary.as_ref(), Some(&detail));
}

#[tokio::test]
async fn an_uncertain_launch_waits_for_the_exact_run_after_delivery_completed() {
    let (mut host, binding) = Host::uncertain().await;
    let id = &binding.binding_id;
    let intent = delivery_intent(&binding).unwrap();
    let (mob, flow, run_id, params) = binding_target(&binding).unwrap();
    let claim = MobExternalDeliveryRealizationCommit::new(intent.clone(), run_id.clone()).unwrap();
    host.ledger
        .claim_external_delivery_realization(&claim)
        .await
        .unwrap();
    assert!(matches!(
        host.reconcile(id).await,
        Err(WorkGraphFlowBridgeError::AmbiguousLaunch { .. })
    ));
    assert_eq!(host.binding(id).await, binding);

    let completion =
        MobExternalDeliveryRealizerCompletionCommit::new(intent, run_id.clone()).unwrap();
    host.ledger
        .complete_external_delivery_realization(&completion)
        .await
        .unwrap();
    assert!(matches!(
        host.reconcile(id).await,
        Err(WorkGraphFlowBridgeError::AmbiguousLaunch { .. })
    ));
    assert_eq!(host.binding(id).await, binding);

    let mut run = MobRun::pending_with_run_id(RunId::new(), mob, flow, Default::default(), params);
    run.status = MobRunStatus::Running;
    let WorkExecutionTarget::MobFlow {
        flow_config_digest, ..
    } = &binding.target;
    run.flow_definition_digest = Some(flow_config_digest.clone());
    host.run = Some(run.clone());
    assert!(matches!(
        host.reconcile(id).await,
        Err(WorkGraphFlowBridgeError::InvalidBinding(_))
    ));
    assert_eq!(host.binding(id).await, binding);

    run.run_id = run_id.clone();
    host.run = Some(run);
    let recovered = host.reconcile(id).await.unwrap();
    assert_eq!(recovered.run.unwrap().run_id, run_id);
    assert!(!recovered.evidence_projected);
    assert!(matches!(
        WorkExecutionMachine::recover_effect(&recovered.binding).unwrap(),
        WorkExecutionLifecycleEffect::FlowLaunchAccepted { .. }
    ));
}

#[tokio::test]
async fn acknowledged_replayed_and_recovered_abandonment_publish_identical_receipt_evidence() {
    enum Reply {
        Acknowledged,
        ReplayExplicitly,
        Reconcile,
    }

    for raw in ["operator stopped launch".to_owned(), "é".repeat(2048)] {
        let mut evidence = Vec::new();
        for reply in [
            Reply::Acknowledged,
            Reply::ReplayExplicitly,
            Reply::Reconcile,
        ] {
            let (mut host, binding) = Host::uncertain().await;
            let id = &binding.binding_id;
            let request = AbandonUncertainWorkGraphFlowRequest {
                binding_id: id.clone(),
                realm_id: None,
                namespace: None,
                expected_binding_revision: binding.machine_state.revision,
                detail: raw.clone(),
            };
            if !matches!(reply, Reply::Acknowledged) {
                host.lose_abandon_reply = true;
                assert!(matches!(
                    WorkGraphFlowBridge::new(&host)
                        .abandon_uncertain_workgraph_flow_for_caller(request.clone())
                        .await,
                    Err(WorkGraphFlowBridgeError::Mob(MobError::Internal(detail)))
                        if detail == "lost abandonment reply"
                ));
                host.lose_abandon_reply = false;
                assert_eq!(host.binding(id).await, binding);
            }
            if !matches!(reply, Reply::Reconcile) {
                let result = WorkGraphFlowBridge::new(&host)
                    .abandon_uncertain_workgraph_flow_for_caller(request)
                    .await
                    .unwrap();
                assert!(result.evidence_projected);
            }
            let intent = delivery_intent(&binding).unwrap();
            let record = host
                .ledger
                .load_external_delivery(&intent.mob_id, id.as_str())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(record.intent, intent);
            let MobExternalDeliveryPhase::Terminal {
                terminal: MobExternalDeliveryTerminal::Failed { detail, .. },
            } = record.phase
            else {
                panic!("expected a committed launch failure")
            };
            assert_ne!(detail, raw);
            assert!(detail.len() <= meerkat_core::panic_payload::PANIC_PAYLOAD_DETAIL_MAX_BYTES);
            if raw.len() == 4096 {
                assert!(detail.ends_with('…'));
            }
            for _ in 0..2 {
                assert!(matches!(host.reconcile(id).await,
                    Err(WorkGraphFlowBridgeError::LaunchFailed { detail: reason, .. })
                    if reason == detail));
            }
            assert_eq!(
                host.binding(id)
                    .await
                    .machine_state
                    .last_failure_detail
                    .as_ref(),
                Some(&detail)
            );
            let item = host
                .graph
                .get(None, None, binding.work_ref.item_id)
                .await
                .unwrap();
            assert_eq!(item.evidence_refs.len(), 1);
            let receipt = &item.evidence_refs[0];
            assert_eq!(receipt.execution_binding_id.as_ref(), Some(id));
            assert_eq!(receipt.summary.as_ref(), Some(&detail));
            evidence.push(receipt.clone());
        }
        assert_eq!(evidence[0], evidence[1]);
        assert_eq!(evidence[0], evidence[2]);
    }
}

#[tokio::test]
async fn requested_launch_uses_the_stored_failure_without_a_bridge_error_prefix() {
    let host = Host::memory();
    let binding = host
        .bind(host.create(WorkCompletionPolicy::SelfAttest).await)
        .await;
    let intent = delivery_intent(&binding).unwrap();
    let terminal = MobExternalDeliveryTerminal::failed(&MobError::Internal("é".repeat(2048)));
    host.ledger
        .complete_external_delivery(&intent, &terminal)
        .await
        .unwrap();
    let MobExternalDeliveryTerminal::Failed { detail, .. } = terminal else {
        panic!("expected a failure")
    };
    assert!(matches!(host.reconcile(&binding.binding_id).await,
        Err(WorkGraphFlowBridgeError::LaunchFailed { detail: reason, .. }) if reason == detail));
    let evidence = host
        .graph
        .execution_evidence(None, None, binding.binding_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(evidence.summary, Some(detail));
}

#[tokio::test]
async fn sqlite_recovery_after_claim_replacement_preserves_evidence_and_current_closure_policy() {
    use meerkat::{ClaimWorkItemRequest, WorkGraphEventKind, WorkOwner, WorkOwnerKey};
    for (policy, independent_close) in [
        (WorkCompletionPolicy::SelfAttest, false),
        (WorkCompletionPolicy::HostConfirmed, false),
        (WorkCompletionPolicy::SelfAttest, true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let open = || {
            let graph = Arc::new(
                meerkat::SqliteWorkGraphStore::open(dir.path().join("work.sqlite")).unwrap(),
            );
            let mob = SqliteMobStores::open(dir.path().join("mob.sqlite")).unwrap();
            let host = Host::new(graph.clone(), Arc::new(mob.event_store()));
            (host, graph, mob.run_store())
        };
        let a = WorkOwner::new(WorkOwnerKey::principal("alpha").unwrap());
        let b = WorkOwner::new(WorkOwnerKey::agent("beta").unwrap());
        let (projecting, run_id, evidence, expiry) = {
            let (mut host, _, runs) = open();
            let item = host.create(policy.clone()).await;
            let claimed = host
                .graph
                .claim(ClaimWorkItemRequest {
                    id: item.id,
                    realm_id: None,
                    namespace: None,
                    expected_revision: item.revision,
                    owner: a.clone(),
                    lease_seconds: Some(60),
                    lease_expires_at: None,
                })
                .await
                .unwrap();
            let expiry = claimed.claim.as_ref().unwrap().lease_expires_at.unwrap();
            let bound = host.bind(claimed).await;
            let intent = delivery_intent(&bound).unwrap();
            let (mob, flow, run_id, params) = binding_target(&bound).unwrap();
            let mut run = MobRun::authority_backed_for_steps(
                run_id.clone(),
                mob,
                flow,
                [crate::ids::StepId::from("step")],
                MobRunStatus::Completed,
                params,
            )
            .unwrap();
            let WorkExecutionTarget::MobFlow {
                flow_config_digest, ..
            } = &bound.target;
            run.flow_definition_digest = Some(flow_config_digest.clone());
            runs.create_run(run).await.unwrap();
            host.ledger
                .claim_external_delivery_realization(
                    &MobExternalDeliveryRealizationCommit::new(intent.clone(), run_id.clone())
                        .unwrap(),
                )
                .await
                .unwrap();
            host.ledger
                .complete_external_delivery_realization(
                    &MobExternalDeliveryRealizerCompletionCommit::new(intent, run_id.clone())
                        .unwrap(),
                )
                .await
                .unwrap();

            host.run = runs.get_run(&run_id).await.unwrap();
            let run = WorkGraphFlowBridge::new(&host)
                .flow_run_for_binding(&bound)
                .await
                .unwrap();
            let bridge = host.graph.execution_bridge();
            let projecting = observe_flow_run(&bridge, bound, &run).await.unwrap();
            project_flow_evidence(
                &bridge,
                &projecting,
                &run,
                WorkExecutionEvidenceKind::Completed,
            )
            .await
            .unwrap();
            let item = host
                .graph
                .get(None, None, projecting.work_ref.item_id.clone())
                .await
                .unwrap();
            assert_eq!(item.claim.unwrap().owner, a);
            assert_eq!(item.evidence_refs.len(), 1);
            assert_eq!(
                item.evidence_refs[0].execution_binding_id.as_ref(),
                Some(&projecting.binding_id)
            );
            // Drop all handles after the evidence commit and before feedback.
            (projecting, run_id, item.evidence_refs, expiry)
        };

        let (mut host, store, runs) = open();
        host.run = runs.get_run(&run_id).await.unwrap();
        let id = &projecting.binding_id;
        assert_eq!(host.binding(id).await, projecting);
        let item = host
            .graph
            .get(None, None, projecting.work_ref.item_id.clone())
            .await
            .unwrap();
        // The store accepts an explicit observation time. Exercise the
        // generated lease-expiry boundary without waiting on a wall clock.
        let replaced = store
            .claim_item_atomically(
                &item.realm_id,
                &item.namespace,
                ClaimWorkItemRequest {
                    id: item.id,
                    realm_id: None,
                    namespace: None,
                    expected_revision: item.revision,
                    owner: b.clone(),
                    lease_seconds: None,
                    lease_expires_at: None,
                },
                expiry,
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(replaced.claim.as_ref().unwrap().owner, b);
        if independent_close {
            host.graph
                .close(CloseWorkItemRequest {
                    id: replaced.id.clone(),
                    realm_id: None,
                    namespace: None,
                    expected_revision: replaced.revision,
                    status: WorkStatus::Completed,
                })
                .await
                .unwrap();
        }
        let result = host.reconcile(id).await.unwrap();
        assert_eq!(result.binding.binding_id, *id);
        assert_eq!(result.run.unwrap().run_id, run_id);
        assert_eq!(result.item.completion_policy, policy);
        assert_eq!(result.item.evidence_refs, evidence);
        assert!(result.evidence_projected);
        let effect = WorkExecutionMachine::recover_effect(&result.binding).unwrap();
        if policy == WorkCompletionPolicy::HostConfirmed {
            assert!(matches!(
                effect,
                WorkExecutionLifecycleEffect::EvidenceProjected { .. }
            ));
            assert_eq!(result.item, replaced);
            assert!(!result.work_item_closed);
        } else {
            assert!(matches!(
                effect,
                WorkExecutionLifecycleEffect::WorkClosed { .. }
            ));
            assert_eq!(result.item.status, WorkStatus::Completed);
            assert_eq!(result.item.revision, replaced.revision + 1);
            assert!(result.item.claim.is_none());
            assert!(result.work_item_closed);
        }
        let again = host.reconcile(id).await.unwrap();
        assert_eq!(again.item, result.item);
        let events = host.graph.events(Default::default()).await.unwrap();
        let closes = events
            .iter()
            .filter(|event| event.kind == WorkGraphEventKind::Closed)
            .count();
        assert_eq!(closes, usize::from(result.work_item_closed));
    }
}

/// The original caller lost the terminal reply. A later observer can
/// settle the obligation only from a matching run and exact delivery.
async fn recover_failure_with_persisted_run(
    host: &mut Host,
    uncertain: &WorkExecutionBinding,
    run: MobRun,
) {
    let id = &uncertain.binding_id;
    let intent = delivery_intent(uncertain).unwrap();
    let record = host
        .ledger
        .load_external_delivery(&intent.mob_id, id.as_str())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(record.intent, intent);
    let MobExternalDeliveryPhase::Terminal {
        terminal: MobExternalDeliveryTerminal::Failed { detail, .. },
    } = record.phase
    else {
        panic!("the owner must have committed the launch failure")
    };
    assert_eq!(host.binding(id).await, *uncertain);
    let mut foreign = run.clone();
    foreign.run_id = RunId::new();
    let mut wrong_digest = run.clone();
    wrong_digest.flow_definition_digest = None;
    let mut wrong_params = run.clone();
    wrong_params.activation_params = serde_json::json!({"other": true});
    for mismatch in [foreign, wrong_digest, wrong_params] {
        host.run = Some(mismatch);
        assert!(matches!(
            host.reconcile(id).await,
            Err(WorkGraphFlowBridgeError::InvalidBinding(_))
        ));
        assert_eq!(host.binding(id).await, *uncertain);
    }
    host.run = Some(run);
    host.read = LedgerRead::Unavailable;
    assert!(matches!(host.reconcile(id).await,
        Err(WorkGraphFlowBridgeError::Mob(MobError::Internal(reason))) if reason == "ledger offline"));
    host.read = LedgerRead::DifferentAction;
    assert!(matches!(
        host.reconcile(id).await,
        Err(WorkGraphFlowBridgeError::InvalidBinding(_))
    ));
    assert_eq!(host.binding(id).await, *uncertain);
    assert!(
        host.graph
            .execution_evidence(None, None, id.clone())
            .await
            .unwrap()
            .is_none()
    );

    host.read = LedgerRead::Stored;
    for _ in 0..2 {
        assert!(matches!(host.reconcile(id).await,
            Err(WorkGraphFlowBridgeError::LaunchFailed { binding_id, detail: reason })
            if &binding_id == id && reason == detail));
        let settled = host.binding(id).await;
        assert_eq!(
            settled.machine_state.revision,
            uncertain.machine_state.revision + 2
        );
        assert!(
            matches!(WorkExecutionMachine::recover_effect(&settled).unwrap(),
            WorkExecutionLifecycleEffect::LaunchFailed { detail: reason, .. } if reason == detail)
        );
        let item = host
            .graph
            .get(None, None, uncertain.work_ref.item_id.clone())
            .await
            .unwrap();
        assert_eq!(item.status, WorkStatus::Open);
        assert_eq!(item.evidence_refs.len(), 1);
        let evidence = &item.evidence_refs[0];
        assert_eq!(evidence.id, uncertain.evidence_id());
        assert_eq!(evidence.execution_binding_id.as_ref(), Some(id));
        assert_eq!(evidence.kind, "mob_flow_launch_failed");
        assert_eq!(evidence.summary.as_ref(), Some(&detail));
    }
}

#[tokio::test]
async fn sqlite_uncertain_launch_recovers_lost_abandonment_with_a_pending_run() {
    let dir = tempfile::tempdir().unwrap();
    let open = || {
        let graph = meerkat::SqliteWorkGraphStore::open(dir.path().join("work.sqlite")).unwrap();
        let mob = SqliteMobStores::open(dir.path().join("mob.sqlite")).unwrap();
        (
            Host::new(Arc::new(graph), Arc::new(mob.event_store())),
            mob.run_store(),
        )
    };
    let (uncertain, run_id) = {
        let (mut host, runs) = open();
        let item = host.create(WorkCompletionPolicy::SelfAttest).await;
        let id = host.bind(item).await.binding_id;
        let uncertain = host.observe_uncertain(&id).await;

        // The launcher is still live between Begin and the realization fence.
        let (mob, flow, run_id, params) = binding_target(&uncertain).unwrap();
        let mut pending = MobRun::authority_backed_for_steps(
            run_id.clone(),
            mob,
            flow,
            [crate::ids::StepId::from("step")],
            MobRunStatus::Pending,
            params,
        )
        .unwrap();
        let WorkExecutionTarget::MobFlow {
            flow_config_digest, ..
        } = &uncertain.target;
        pending.flow_definition_digest = Some(flow_config_digest.clone());
        host.pending_at_abandon = Some((Arc::new(runs), Box::new(pending)));
        host.lose_abandon_reply = true;
        let result = WorkGraphFlowBridge::new(&host)
            .abandon_uncertain_workgraph_flow_for_caller(AbandonUncertainWorkGraphFlowRequest {
                realm_id: None,
                namespace: None,
                binding_id: id,
                expected_binding_revision: uncertain.machine_state.revision,
                detail: "operator stopped launch".into(),
            })
            .await;
        assert!(
            matches!(result, Err(WorkGraphFlowBridgeError::Mob(MobError::Internal(reason)))
            if reason == "lost abandonment reply")
        );
        (uncertain, run_id)
    };
    let (mut host, runs) = open();
    let pending = runs.get_run(&run_id).await.unwrap().unwrap();
    assert_eq!(pending.status, MobRunStatus::Pending);
    recover_failure_with_persisted_run(&mut host, &uncertain, pending).await;
    assert_eq!(
        runs.get_run(&run_id).await.unwrap().unwrap().status,
        MobRunStatus::Pending
    );
}

/// The runtime fixture injects a realization claim failure in the actor
/// after the deterministic run was persisted but before any step dispatch.
pub(crate) async fn recover_actor_compensation(
    handle: &crate::MobHandle,
    ledger: Arc<dyn MobEventStore>,
    runs: Arc<dyn MobRunStore>,
) {
    let mut host = Host::new(Arc::new(meerkat::MemoryWorkGraphStore::new()), ledger);
    let item = host.create(WorkCompletionPolicy::SelfAttest).await;
    let config = FlowRunConfig::from_definition(FlowId::from("demo"), handle.definition()).unwrap();
    let bound = host
        .bind_to(
            item,
            &handle.definition().id,
            config.definition_digest().unwrap(),
        )
        .await;
    let uncertain = host.observe_uncertain(&bound.binding_id).await;
    let intent = delivery_intent(&uncertain).unwrap();
    let (_, flow, run_id, params) = binding_target(&uncertain).unwrap();
    // Lose the launch reply before the WorkExecution feedback commit.
    assert!(matches!(
        handle
            .run_flow_with_external_delivery(flow, params, &intent)
            .await
            .unwrap(),
        MobExternalFlowLaunchOutcome::ExistingTerminal(MobExternalDeliveryTerminal::Failed { .. })
    ));
    let failed = runs.get_run(&run_id).await.unwrap().unwrap();
    assert_eq!(failed.status, MobRunStatus::Failed);
    recover_failure_with_persisted_run(&mut host, &uncertain, failed).await;
}
