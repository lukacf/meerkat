//! A failed read supplies no admission evidence. Exercise the same
//! adapter the driver calls, including successful negative lookups.
use super::*;

struct LookupHost {
    unavailable: AtomicBool,
    session: Option<SessionId>,
    deliveries: Mutex<Vec<ScheduleDeliveryIdentity>>,
}

impl LookupHost {
    fn new(session: Option<SessionId>) -> Self {
        Self {
            unavailable: AtomicBool::new(true),
            session,
            deliveries: Mutex::default(),
        }
    }

    fn lookup(&self) -> Result<Option<SessionId>, ScheduleDomainError> {
        if self.unavailable.load(Ordering::SeqCst) {
            return Err(ScheduleDomainError::ProbeFailed("store offline".into()));
        }
        Ok(self.session.clone())
    }
}

#[async_trait]
impl SurfaceScheduleSessionHost for LookupHost {
    async fn probe_session_target(
        &self,
        _binding: &SessionTargetBinding,
    ) -> Result<TargetProbeOutcome, ScheduleDomainError> {
        Ok(match self.lookup()? {
            Some(_) => TargetProbeOutcome::Ready,
            None => TargetProbeOutcome::Missing { detail: None },
        })
    }

    async fn probe_identity_target(
        &self,
        _binding: &IdentityTargetBinding,
    ) -> Result<TargetProbeOutcome, ScheduleDomainError> {
        Ok(TargetProbeOutcome::Ready)
    }

    async fn resolve_identity_target(
        &self,
        _binding: &IdentityTargetBinding,
    ) -> Result<Option<SessionId>, ScheduleDomainError> {
        self.lookup()
    }

    async fn materialize_session(
        &self,
        _occurrence: &Occurrence,
        _create: &SessionMaterializationSpec,
    ) -> Result<SessionId, ScheduleDomainError> {
        panic!("an unavailable lookup must not create a session")
    }

    async fn deliver_prompt(
        &self,
        session_id: &SessionId,
        occurrence: &Occurrence,
        identity: &ScheduleDeliveryIdentity,
        _dispatch: ScheduledPromptDispatch,
    ) -> Result<DeliveryDispatch, ScheduleDomainError> {
        assert_eq!(Some(session_id), self.session.as_ref());
        self.deliveries.lock().unwrap().push(identity.clone());
        Ok(immediate_completed_dispatch(
            occurrence,
            Some(identity.correlation_id.clone()),
        ))
    }

    async fn deliver_event(
        &self,
        _session_id: &SessionId,
        _occurrence: &Occurrence,
        _identity: &ScheduleDeliveryIdentity,
        _dispatch: ScheduledEventDispatch,
    ) -> Result<DeliveryDispatch, ScheduleDomainError> {
        panic!("the scheduled action is a prompt")
    }
}

fn adapter(service: ScheduleService, host: Arc<LookupHost>) -> SharedScheduleTargetAdapter {
    SharedScheduleTargetAdapter::new(service, host, Arc::new(NoopScheduleMobHost::new("unused")))
}

#[tokio::test]
async fn missing_and_unreadable_targets_give_distinct_redelivery_answers() {
    for target in [
        identity_create_request("domain:security").target,
        materialize_on_demand_target(),
    ] {
        let service = ScheduleService::new(Arc::new(meerkat_schedule::MemoryScheduleStore::new()));
        let host = Arc::new(LookupHost::new(None));
        let adapter = adapter(service, host.clone());
        let mut occurrence = sample_occurrence();
        occurrence.target_snapshot = target;
        let key = ScheduleDeliveryIdentity::for_occurrence(&occurrence);
        for mode in [ExistingDelivery::Admitted, ExistingDelivery::UnprovenLate] {
            assert!(matches!(
                adapter
                    .deliver_existing_occurrence(&occurrence, &key, mode)
                    .await,
                Err(ScheduleDomainError::DeliveryRepairDeferred { .. })
            ));
        }
        host.unavailable.store(false, Ordering::SeqCst);
        assert!(matches!(
            adapter
                .deliver_existing_occurrence(&occurrence, &key, ExistingDelivery::UnprovenLate)
                .await,
            Ok(ExistingDeliveryAnswer::NotAdmittedPastDeadline)
        ));
        let ExistingDeliveryAnswer::Dispatch(dispatch) = adapter
            .deliver_existing_occurrence(&occurrence, &key, ExistingDelivery::Admitted)
            .await
            .unwrap()
        else {
            panic!("a missing admitted input must fail delivery");
        };
        assert_eq!(
            dispatch.completion.await.unwrap().delivery_failure_reason,
            Some(DeliveryFailureReason::RuntimeRejected)
        );
        assert!(host.deliveries.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn unreadable_binding_neither_materializes_nor_rules_out_a_prior_admission() {
    let service = ScheduleService::new(Arc::new(BusyExecutorLeaseStore {
        holder: BusyLeaseHolder::AnotherExecutor,
        lease_requests: AtomicUsize::new(0),
    }));
    let host = Arc::new(LookupHost::new(None));
    host.unavailable.store(false, Ordering::SeqCst);
    let adapter = adapter(service, host);
    let mut occurrence = sample_occurrence();
    occurrence.target_snapshot = materialize_on_demand_target();
    let key = ScheduleDeliveryIdentity::for_occurrence(&occurrence);
    assert!(matches!(
        adapter.deliver_occurrence(&occurrence, &key).await,
        Err(ScheduleDomainError::DeliveryRepairDeferred { .. })
    ));
    assert!(matches!(
        adapter
            .deliver_existing_occurrence(&occurrence, &key, ExistingDelivery::UnprovenLate)
            .await,
        Err(ScheduleDomainError::DeliveryRepairDeferred { .. })
    ));
}

#[tokio::test]
async fn unavailable_runtime_key_defers_then_recovers_predecessor_binding() {
    let runtime = Arc::new(MeerkatMachine::ephemeral());
    let session = SessionId::new();
    let mut occurrence = exact_session_occurrence(&session, 0);
    let key = ScheduleDeliveryIdentity::for_occurrence(&occurrence);
    occurrence.attempt_count = 3;
    // With neither a registration nor a store, the runtime cannot read the key.
    assert!(matches!(
        schedule_runtime_delivery_idempotency_key(
            &runtime,
            &session,
            &occurrence,
            &key.idempotency_key
        )
        .await,
        Err(ScheduleDomainError::DeliveryRepairDeferred { .. })
    ));
    runtime.register_session(session.clone()).await.unwrap();
    let host = OwnSessionHost {
        runtime: runtime.clone(),
        present: Some(session.clone()),
        probes: Arc::default(),
        materialize_calls: Arc::default(),
    };
    let predecessor = ScheduleDeliveryIdentity {
        idempotency_key: format!("{}:attempt:1", key.idempotency_key),
        correlation_id: key.correlation_id.clone(),
    };
    let original = host
        .deliver_prompt(
            &session,
            &occurrence,
            &predecessor,
            unbound_prompt_dispatch(),
        )
        .await
        .unwrap();
    assert_eq!(
        original.receipt.runtime_outcome,
        Some(meerkat_schedule::RuntimeDeliveryOutcome::AdmissionAccepted)
    );
    assert_eq!(
        schedule_runtime_delivery_idempotency_key(
            &runtime,
            &session,
            &occurrence,
            &key.idempotency_key
        )
        .await
        .unwrap(),
        predecessor.idempotency_key
    );
    assert!(
        runtime
            .input_state_by_idempotency_key(&session, &key.idempotency_key)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test(start_paused = true)]
async fn driver_keeps_dispatch_open_until_identity_lookup_recovers() {
    let store: Arc<dyn ScheduleStore> = Arc::new(meerkat_schedule::MemoryScheduleStore::new());
    let service = ScheduleService::new(store.clone());
    let host = Arc::new(LookupHost::new(Some(SessionId::new())));
    let adapter = Arc::new(adapter(service.clone(), host.clone()));
    let mut request = identity_create_request("domain:security");
    request.trigger = meerkat_schedule::TriggerSpec::Once {
        due_at_utc: chrono::Utc::now() - ChronoDuration::seconds(1),
    };
    let schedule = service.create(request).await.unwrap();
    let driver = host_runnable_driver(service.clone(), store, adapter);
    driver.tick_once().await.unwrap();
    let pending = service
        .list_occurrences(&schedule.schedule_id)
        .await
        .unwrap()
        .remove(0);
    assert_eq!(pending.phase, OccurrencePhase::Dispatching);
    assert!(host.deliveries.lock().unwrap().is_empty());
    host.unavailable.store(false, Ordering::SeqCst);
    tokio::time::sleep(Duration::from_secs(1)).await;
    let completed =
        wait_for_occurrence_phase(&service, &schedule.schedule_id, OccurrencePhase::Completed)
            .await;
    assert_eq!(completed.attempt_count, pending.attempt_count);
    assert_eq!(
        host.deliveries.lock().unwrap().as_slice(),
        &[ScheduleDeliveryIdentity::for_occurrence(&pending)]
    );
}

#[tokio::test]
async fn unreadable_mandate_blocks_delivery_without_claiming_a_refusal() {
    let service = ScheduleService::new(Arc::new(BusyExecutorLeaseStore {
        holder: BusyLeaseHolder::AnotherExecutor,
        lease_requests: AtomicUsize::new(0),
    }));
    let session = SessionId::new();
    let occurrence = exact_session_occurrence(&session, 0);
    let key = ScheduleDeliveryIdentity::for_occurrence(&occurrence);
    let host = Arc::new(LookupHost::new(Some(session)));
    host.unavailable.store(false, Ordering::SeqCst);
    let adapter = adapter(service, host.clone())
        .with_session_agent_binding(Arc::new(FixedAgentBinding(mandate_agent("agent-a"))));
    assert!(matches!(
        adapter.deliver_occurrence(&occurrence, &key).await,
        Err(ScheduleDomainError::DeliveryRepairDeferred { .. })
    ));
    assert!(matches!(
        adapter
            .deliver_existing_occurrence(&occurrence, &key, ExistingDelivery::Admitted)
            .await,
        Err(ScheduleDomainError::DeliveryRepairDeferred { .. })
    ));
    assert!(host.deliveries.lock().unwrap().is_empty());
}

#[test]
fn session_read_faults_defer_without_reclassifying_session_refusals() {
    use meerkat_core::{AgentError, SessionStoreError, service::SessionError};
    use meerkat_runtime::RuntimeStoreError;

    for error in [
        SessionError::Store(Box::new(RuntimeStoreError::Unavailable("offline".into()))),
        SessionError::Store(Box::new(SessionStoreError::Io(std::io::Error::other(
            "offline",
        )))),
        SessionError::Agent(AgentError::InternalError("catalog offline".into())),
    ] {
        assert!(matches!(
            schedule_session_read_error(error),
            ScheduleDomainError::DeliveryRepairDeferred { .. }
        ));
    }
    assert!(matches!(
        schedule_session_read_error(SessionError::NotFound {
            id: SessionId::new()
        }),
        ScheduleDomainError::InvalidSchedule(_)
    ));
    for error in [
        SessionError::Store(Box::new(RuntimeStoreError::Corrupt(
            "invalid record".into(),
        ))),
        SessionError::Store(Box::new(SessionStoreError::Corrupted(SessionId::new()))),
        SessionError::DurableTailHeldForRecovery {
            id: SessionId::new(),
        },
        SessionError::ServedElsewhere {
            id: SessionId::new(),
        },
        SessionError::restore_rejected(meerkat_core::service::SessionRestoreRecord::Metadata),
    ] {
        assert!(matches!(
            schedule_session_read_error(error),
            ScheduleDomainError::Internal(_)
        ));
    }
}

/// The driver still holds its dispatch-start snapshot when the reply is
/// lost. A new adapter over the same store now projects another resident.
#[tokio::test]
async fn resident_replacement_recovers_only_the_original_admission() {
    use meerkat_schedule::{AdmissionEvidence, OccurrenceLifecycleInput, RuntimeDeliveryOutcome};

    let runtime = Arc::new(MeerkatMachine::ephemeral());
    let a = SessionId::new();
    let b = SessionId::new();
    runtime.register_session(a.clone()).await.unwrap();
    runtime.register_session(b.clone()).await.unwrap();
    let store: Arc<dyn ScheduleStore> = Arc::new(meerkat_schedule::MemoryScheduleStore::new());
    let resident = |session: Option<&SessionId>| {
        SharedScheduleTargetAdapter::new(
            ScheduleService::new(store.clone()),
            Arc::new(OwnSessionHost {
                runtime: runtime.clone(),
                present: session.cloned(),
                probes: Arc::default(),
                materialize_calls: Arc::default(),
            }),
            Arc::new(NoopScheduleMobHost::new("unused")),
        )
    };
    let member = mob_member_schedule_identity(&meerkat_core::MobMemberBinding {
        mob_id: "crew".into(),
        role: "worker".into(),
        member: "scout".into(),
    });
    let create = meerkat_schedule::Schedule::apply(
        None,
        meerkat_schedule::ScheduleLifecycleInput::Create(identity_create_request(&member)),
    )
    .unwrap();
    let schedule = create.schedule().clone();
    let _created = store
        .commit_schedule_write(create.into_authorized_write())
        .await
        .unwrap();
    let due = store.get_store_time_utc().await.unwrap();
    let plan = Occurrence::planned_write_from_schedule(
        &schedule,
        meerkat_schedule::OccurrenceOrdinal(0),
        due,
    )
    .unwrap();
    let pending = store.commit_occurrence_write(plan).await.unwrap();
    let key = ScheduleDeliveryIdentity::for_occurrence(pending.successor());
    let dispatch = |pending: Occurrence, at, evidence| {
        let mut claim = pending
            .claim_standing_for(
                "owner".into(),
                at,
                at + ChronoDuration::seconds(60),
                uuid::Uuid::now_v7(),
                evidence,
                None,
            )
            .unwrap();
        if evidence == AdmissionEvidence::Started {
            // The resident has disappeared at reclaim. MissingTargetPolicy
            // cannot speak for the original session's durable admission.
            let probe = claim
                .occurrence()
                .clone()
                .apply(OccurrenceLifecycleInput::ResolveTargetProbe {
                    outcome: meerkat_schedule::OccurrenceTargetProbeOutcome::Missing,
                    redelivery: Some(ExistingDelivery::UnprovenLate),
                    detail: Some("member moved".into()),
                    at_utc: at,
                })
                .unwrap();
            assert_eq!(probe.occurrence().phase, OccurrencePhase::Claimed);
            claim.absorb_followup(probe).unwrap();
        }
        let start = claim
            .occurrence()
            .clone()
            .apply(OccurrenceLifecycleInput::DispatchStarted {
                correlation_id: Some(key.correlation_id.clone()),
                at_utc: at,
            })
            .unwrap();
        claim.absorb_followup(start).unwrap();
        claim.into_authorized_write()
    };
    let started = store
        .commit_occurrence_write(dispatch(
            pending.successor().clone(),
            due,
            AdmissionEvidence::None,
        ))
        .await
        .unwrap();
    let original = resident(Some(&a))
        .deliver_occurrence(started.successor(), &key)
        .await
        .unwrap();
    assert_eq!(
        original.receipt.runtime_outcome,
        Some(RuntimeDeliveryOutcome::AdmissionAccepted)
    );
    drop(original);
    let replacement = resident(Some(&b));
    let recovered = replacement
        .deliver_occurrence(started.successor(), &key)
        .await
        .unwrap();
    assert_eq!(
        recovered.receipt.runtime_outcome,
        Some(RuntimeDeliveryOutcome::AdmissionDeduplicated)
    );

    // Lose the reply again, let the lease expire past the deadline and
    // reclaim using only the earlier dispatch-start evidence.
    let bound = store
        .get_occurrence(&started.successor().occurrence_id)
        .await
        .unwrap()
        .unwrap();
    assert!(bound.has_resident_session());
    let expired_at = bound.lease_expires_at_utc.unwrap();
    let release = bound
        .apply(OccurrenceLifecycleInput::LeaseExpired { at_utc: expired_at })
        .unwrap()
        .into_authorized_write();
    let expired = store.commit_occurrence_write(release).await.unwrap();
    let late = store
        .commit_occurrence_write(dispatch(
            expired.successor().clone(),
            expired_at,
            AdmissionEvidence::Started,
        ))
        .await
        .unwrap();
    let absent = resident(None);
    for adapter in [&absent, &replacement] {
        let answer = adapter
            .deliver_existing_occurrence(late.successor(), &key, ExistingDelivery::UnprovenLate)
            .await
            .unwrap();
        let ExistingDeliveryAnswer::Dispatch(dispatch) = answer else {
            panic!("the replacement cannot prove the original session did not admit");
        };
        assert_eq!(
            dispatch.receipt.runtime_outcome,
            Some(RuntimeDeliveryOutcome::AdmissionDeduplicated)
        );
    }
    assert!(
        runtime
            .input_state_by_idempotency_key(&b, &key.idempotency_key)
            .await
            .unwrap()
            .is_none()
    );

    // A cold host without a readable original ledger cannot establish a negative.
    let cold = Arc::new(MeerkatMachine::ephemeral());
    cold.register_session(a.clone()).await.unwrap();
    assert!(matches!(
        recover_resident_runtime_admission(&cold, &a, late.successor(), &key).await,
        Err(ScheduleDomainError::DeliveryRepairDeferred { .. })
    ));
}
