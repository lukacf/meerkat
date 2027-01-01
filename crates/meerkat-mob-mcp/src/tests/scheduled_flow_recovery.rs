//! Exercise the production Mob actor, Flow, SQLite stores and schedule driver.
//! The session fixture supplies only the worker's response.
use super::*;
use meerkat::surface::{SharedScheduleTargetAdapter, SurfaceScheduleMobHost as _};
use meerkat_mob::{
    FlowId, MobExternalDeliveryPhase, MobExternalDeliveryTerminal, MobRunStatus, RunId,
};
use meerkat_schedule::{
    AcquireScheduleExecutorLeaseOutcome, AcquireScheduleExecutorLeaseRequest, ClaimDueRequest,
    CreateScheduleRequest, DeliveryReceiptStage, ExistingDelivery, ExistingDeliveryAnswer,
    FlowParams, MisfirePolicy, MissingTargetPolicy, MobTargetBinding, Occurrence,
    OccurrenceLifecycleInput, OccurrencePhase, OverlapPolicy, RenewOccurrenceLeaseOutcome,
    RenewOccurrenceLeaseRequest, RuntimeDeliveryOutcome, ScheduleDeliveryIdentity,
    ScheduleDomainError, ScheduleDriver, ScheduleDriverConfig, ScheduleService, ScheduleStore,
    TargetBinding, TriggerSpec,
};
use meerkat_sqlite::Connection;
use std::sync::atomic::{AtomicUsize, Ordering};

fn open_state(root: &std::path::Path, svc: Arc<MockSessionSvc>) -> Arc<MobMcpState> {
    Arc::new(
        MobMcpState::new(svc, meerkat_mob::MobControlPrincipal::Owner)
            .expect("runtime")
            .with_persistent_storage_root(Some(root.to_path_buf())),
    )
}

// The fixture parks keep-alive turns until notified. Let these workers
// return normally before stopping the actor. The runtime owns completion
// and shutdown still has to succeed without a synthetic cancellation.
async fn finish_workers(svc: &MockSessionSvc) {
    let parked = std::mem::take(&mut *svc.keep_alive_notifiers.write().await);
    for notifier in parked.values() {
        notifier.notify_one();
    }
    tokio::time::timeout(HANG_GUARD, async {
        for session in parked.keys() {
            while svc.runtime_adapter.current_run(session).await.is_some() {
                tokio::time::sleep(LOOK_INTERVAL).await;
            }
        }
    })
    .await
    .expect("worker turns finished");
}

async fn create_mob(state: &Arc<MobMcpState>, name: &str, output: &str) -> MobId {
    let dispatcher = MobMcpDispatcher::new(state.clone());
    let mut definition = flow_enabled_definition(name);
    definition["flows"]["demo"]["steps"]["start"]["output_format"] = json!(output);
    let created = call_tool(&dispatcher, "mob_create", json!({"definition": definition})).await;
    let mob = created["mob_id"].as_str().expect("mob id");
    call_tool(
        &dispatcher,
        "mob_spawn_member",
        json!({"mob_id": mob, "specs":[{"profile":"worker", "agent_identity":"w1"}]}),
    )
    .await;
    MobId::from(mob)
}

async fn count_provisioning(state: &MobMcpState, mob: &MobId, count: Arc<AtomicUsize>) {
    state
        .handle_for(mob)
        .await
        .expect("handle")
        .install_flow_target_provisioner(Arc::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Ok(()) })
        }));
}

fn schedule_store(path: &std::path::Path) -> Arc<dyn ScheduleStore> {
    Arc::new(meerkat_store::SqliteScheduleStore::open(path).expect("schedule store"))
}

// Commit the same dispatch start and lease renewal as a driver, then leave
// the acceptance unrecorded. The successor driver must recover by key.
async fn start(store: &Arc<dyn ScheduleStore>, mob: &MobId) -> (Occurrence, MobTargetBinding) {
    let binding = MobTargetBinding::Flow {
        mob_id: mob.to_string(),
        flow_id: "demo".into(),
        params: FlowParams::parse(r#"{"ticket":"A"}"#).expect("params"),
    };
    ScheduleService::new(store.clone())
        .create(CreateScheduleRequest {
            name: Some("scheduled-flow".into()),
            description: None,
            trigger: TriggerSpec::Once {
                due_at_utc: chrono::Utc::now() - chrono::Duration::milliseconds(50),
            },
            target: TargetBinding::Mob(Box::new(binding.clone())),
            misfire_policy: MisfirePolicy::CatchUpWithin { window_seconds: 1 },
            overlap_policy: OverlapPolicy::SkipIfRunning,
            missing_target_policy: MissingTargetPolicy::MarkMisfired,
            labels: Default::default(),
            planning_horizon_days: Some(1),
            planning_horizon_occurrences: Some(1),
        })
        .await
        .expect("schedule");
    let owner = "first-owner";
    let AcquireScheduleExecutorLeaseOutcome::Acquired(lease) = store
        .acquire_executor_lease(AcquireScheduleExecutorLeaseRequest {
            owner_id: owner.into(),
            lease_duration: chrono::Duration::minutes(1),
        })
        .await
        .expect("executor lease")
    else {
        panic!("executor busy")
    };
    let claimed = store
        .claim_due_occurrences(
            &lease,
            ClaimDueRequest {
                owner_id: owner.into(),
                limit: 1,
                lease_duration: chrono::Duration::milliseconds(800),
            },
        )
        .await
        .expect("claim");
    let occurrence = claimed.transitions[0].successor();
    let identity = ScheduleDeliveryIdentity::for_occurrence(occurrence);
    let started = store
        .transition_occurrence_with_receipt_if_current(
            &occurrence.occurrence_id,
            occurrence.attempt_count,
            occurrence.claim_token(),
            OccurrenceLifecycleInput::DispatchStarted {
                correlation_id: Some(identity.correlation_id),
                at_utc: claimed.store_now_utc,
            },
            None,
        )
        .await
        .expect("dispatch start")
        .expect("current token");
    let occurrence = started.successor();
    let renewed = store
        .renew_occurrence_lease_if_current(RenewOccurrenceLeaseRequest {
            occurrence_id: occurrence.occurrence_id.clone(),
            expected_attempt: occurrence.attempt_count,
            claim_token: occurrence.claim_token().expect("claim"),
            expected_owner_id: owner.into(),
            lease_duration: chrono::Duration::seconds(1),
        })
        .await
        .expect("renewal");
    let RenewOccurrenceLeaseOutcome::Renewed(commit) = renewed.outcome else {
        panic!("stale lease")
    };
    store.release_executor_lease(lease).await.expect("release");
    (commit.successor().clone(), binding)
}

#[tokio::test]
async fn scheduled_flow_without_run_does_not_retry_provisioning_or_manufacture_a_failure() {
    let root = tempfile::tempdir().expect("root");
    let svc = Arc::new(MockSessionSvc::new());
    let state = open_state(root.path(), svc.clone());
    let mob = create_mob(&state, row_id!("flow-early"), "text").await;
    let calls = Arc::new(AtomicUsize::new(0));
    count_provisioning(&state, &mob, calls.clone()).await;
    let store = schedule_store(&root.path().join("schedule.db"));
    let (occurrence, binding) = start(&store, &mob).await;
    let key = ScheduleDeliveryIdentity::for_occurrence(&occurrence);
    let host = MobMcpScheduleHost::new(state.clone());
    let handle = state.handle_for(&mob).await.expect("handle");

    assert!(matches!(
        host.deliver_existing_mob_target(&occurrence, &key, &binding, ExistingDelivery::Admitted)
            .await,
        Err(ScheduleDomainError::DeliveryRepairDeferred { .. })
    ));
    assert!(matches!(
        host.deliver_existing_mob_target(
            &occurrence,
            &key,
            &binding,
            ExistingDelivery::UnprovenLate
        )
        .await,
        Ok(ExistingDeliveryAnswer::NotAdmittedPastDeadline)
    ));
    assert!(
        handle
            .load_external_delivery(&key.idempotency_key)
            .await
            .expect("read")
            .is_none()
    );

    drop(
        host.deliver_mob_target(&occurrence, &key, &binding)
            .await
            .expect("Begin"),
    );
    let ExistingDeliveryAnswer::Dispatch(replay) = host
        .deliver_existing_mob_target(&occurrence, &key, &binding, ExistingDelivery::UnprovenLate)
        .await
        .expect("existing admission")
    else {
        panic!("lost Begin")
    };
    assert!(matches!(
        replay.completion.await,
        Err(ScheduleDomainError::DeliveryRepairDeferred { .. })
    ));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert!(handle.list_runs(None).await.expect("runs").is_empty());
    assert!(matches!(
        handle
            .load_external_delivery(&key.idempotency_key)
            .await
            .expect("read")
            .expect("Begin")
            .phase,
        MobExternalDeliveryPhase::Begun { .. }
    ));
    finish_workers(&svc).await;
    handle.shutdown().await.expect("shutdown");
}

async fn lost_acceptance(name: &str, output: &str, expected: MobRunStatus, phase: OccurrencePhase) {
    let root = tempfile::tempdir().expect("root");
    let schedules = root.path().join("schedule.db");
    let svc = Arc::new(MockSessionSvc::new());
    let state = open_state(root.path(), svc.clone());
    let mob = create_mob(&state, name, output).await;
    let path = state
        .persistent_mob_store_path(&mob)
        .expect("persistent Mob");
    let calls = Arc::new(AtomicUsize::new(0));
    count_provisioning(&state, &mob, calls.clone()).await;
    let store = schedule_store(&schedules);
    let (first, binding) = start(&store, &mob).await;
    let key = ScheduleDeliveryIdentity::for_occurrence(&first);
    let run_id = RunId::for_work_execution(&mob, &FlowId::from("demo"), &key.idempotency_key);

    // Lose the acceptance and deny just the external terminal write. The run
    // and repair records still commit through the actor's actual SQLite store.
    Connection::open(&path)
        .expect("store")
        .execute_batch(
            "CREATE TRIGGER deny_terminal BEFORE UPDATE ON mob_external_deliveries
         WHEN json_extract(CAST(NEW.record_json AS TEXT), '$.phase.phase') = 'terminal'
         BEGIN SELECT RAISE(ABORT, 'terminal unavailable'); END;",
        )
        .expect("block terminal");
    {
        let host = MobMcpScheduleHost::new(state.clone());
        let dispatch = host
            .deliver_mob_target(&first, &key, &binding)
            .await
            .expect("dispatch");
        assert_eq!(
            dispatch.receipt.runtime_outcome,
            Some(RuntimeDeliveryOutcome::AdmissionAccepted)
        );
        let handle = state.handle_for(&mob).await.expect("handle");
        tokio::time::timeout(HANG_GUARD, async {
            tokio::select! {
                result = dispatch.completion => panic!("unexpected terminal before crash {result:?}"),
                () = async {
                    loop {
                        let record = handle.load_external_delivery(&key.idempotency_key).await.expect("read").expect("Begin");
                        if matches!(record.phase, MobExternalDeliveryPhase::Begun { repair } if repair.attempt > 0) {
                            break;
                        }
                        tokio::time::sleep(LOOK_INTERVAL).await;
                    }
                } => {}
            }
        }).await.expect("terminal repair");
        let run = handle
            .flow_status(run_id.clone())
            .await
            .expect("status")
            .expect("run");
        assert_eq!(run.status, expected);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        finish_workers(&svc).await;
        handle.shutdown().await.expect("retire predecessor");
    }
    drop(state);
    drop(store);
    Connection::open(&path)
        .expect("store")
        .execute_batch("DROP TRIGGER deny_terminal")
        .expect("allow terminal");
    let restored = open_state(root.path(), svc.clone());
    count_provisioning(&restored, &mob, calls.clone()).await;
    let host = Arc::new(MobMcpScheduleHost::new(restored.clone()));
    let store = schedule_store(&schedules);
    let service = ScheduleService::new(store.clone());
    let adapter = Arc::new(SharedScheduleTargetAdapter::new(
        service.clone(),
        Arc::new(NoSessionWakeHost),
        host.clone(),
    ));
    let deadline = first
        .lease_expires_at_utc
        .expect("lease")
        .max(first.due_at_utc + chrono::Duration::seconds(1));
    if let Ok(delay) = (deadline + chrono::Duration::milliseconds(20) - chrono::Utc::now()).to_std()
    {
        tokio::time::sleep(delay).await;
    }

    // The right run id alone is insufficient. A read fault, different
    // activation or role-bound launch cannot settle a role-wide delivery.
    let handle = restored.handle_for(&mob).await.expect("restored handle");
    let original: Vec<u8> = Connection::open(&path)
        .expect("store")
        .query_row(
            "SELECT run_json FROM mob_runs WHERE run_id=?1",
            [run_id.to_string()],
            |row| row.get(0),
        )
        .expect("stored run");
    let mut changed: serde_json::Value = serde_json::from_slice(&original).expect("run");
    let mut bound = changed.clone();
    changed["activation_params"] = json!({"ticket":"B"});
    bound["role_targets"] = json!({"worker":["w1"]});
    for evidence in [
        vec![0],
        serde_json::to_vec(&changed).expect("other activation"),
        serde_json::to_vec(&bound).expect("other role binding"),
    ] {
        Connection::open(&path)
            .expect("store")
            .execute(
                "UPDATE mob_runs SET run_json=?1 WHERE run_id=?2",
                (&evidence, run_id.to_string()),
            )
            .expect("withhold exact run");
        let ExistingDeliveryAnswer::Dispatch(unresolved) = host
            .deliver_existing_mob_target(&first, &key, &binding, ExistingDelivery::UnprovenLate)
            .await
            .expect("Begin found")
        else {
            panic!("lost Begin")
        };
        assert!(matches!(
            unresolved.completion.await,
            Err(ScheduleDomainError::DeliveryRepairDeferred { .. })
        ));
        assert!(matches!(
            handle
                .load_external_delivery(&key.idempotency_key)
                .await
                .expect("read")
                .expect("Begin")
                .phase,
            MobExternalDeliveryPhase::Begun { .. }
        ));
    }
    Connection::open(&path)
        .expect("store")
        .execute(
            "UPDATE mob_runs SET run_json=?1 WHERE run_id=?2",
            (&original, run_id.to_string()),
        )
        .expect("restore exact run");

    let driver = ScheduleDriver::new(
        service,
        store.clone(),
        adapter.clone(),
        adapter,
        "recovered-owner",
        ScheduleDriverConfig {
            claim_limit: 1,
            lease_duration: chrono::Duration::seconds(30),
        },
    );
    driver.tick_once().await.expect("reclaim beyond deadline");
    let settled = tokio::time::timeout(HANG_GUARD, async {
        loop {
            let current = store
                .get_occurrence(&first.occurrence_id)
                .await
                .expect("read")
                .expect("occurrence");
            if matches!(
                current.phase,
                OccurrencePhase::Completed
                    | OccurrencePhase::DeliveryFailed
                    | OccurrencePhase::Misfired
                    | OccurrencePhase::Skipped
            ) {
                break current;
            }
            tokio::time::sleep(LOOK_INTERVAL).await;
        }
    })
    .await
    .expect("replayed terminal");
    assert_eq!(settled.phase, phase);
    assert_eq!(settled.attempt_count, 2);
    assert_eq!(
        ScheduleDeliveryIdentity::for_occurrence(&settled).idempotency_key,
        key.idempotency_key
    );
    let receipts = store
        .list_receipts(&first.occurrence_id)
        .await
        .expect("receipts");
    let admissions: Vec<_> = receipts
        .iter()
        .filter(|r| r.stage == DeliveryReceiptStage::DispatchAccepted)
        .map(|r| (r.attempt, r.runtime_outcome.clone()))
        .collect();
    assert_eq!(
        admissions,
        vec![(2, Some(RuntimeDeliveryOutcome::AdmissionDeduplicated))]
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let runs = handle.list_runs(None).await.expect("runs");
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].run_id, run_id);
    let record = handle
        .load_external_delivery(&key.idempotency_key)
        .await
        .expect("read")
        .expect("terminal");
    match record.phase {
        MobExternalDeliveryPhase::Terminal {
            terminal: MobExternalDeliveryTerminal::Completed,
        } => assert_eq!(expected, MobRunStatus::Completed),
        MobExternalDeliveryPhase::Terminal {
            terminal: MobExternalDeliveryTerminal::Failed { detail, .. },
        } => {
            assert_eq!(expected, MobRunStatus::Failed);
            assert!(detail.contains("mob flow terminated as Failed"), "{detail}");
        }
        other => panic!("no Flow terminal {other:?}"),
    }
    finish_workers(&svc).await;
    handle.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn scheduled_flow_recovers_the_original_success_after_restart_and_deadline() {
    lost_acceptance(
        row_id!("flow-success"),
        "text",
        MobRunStatus::Completed,
        OccurrencePhase::Completed,
    )
    .await;
}

#[tokio::test]
async fn scheduled_flow_recovers_the_original_failure_after_restart_and_deadline() {
    lost_acceptance(
        row_id!("flow-failure"),
        "json",
        MobRunStatus::Failed,
        OccurrencePhase::DeliveryFailed,
    )
    .await;
}
