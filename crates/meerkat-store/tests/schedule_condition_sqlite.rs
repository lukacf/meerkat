//! A schedule's host-checked condition on the SQLite schedule store: the
//! skip of an occurrence whose condition is not met is one durable write,
//! the occurrence and its skip receipt, and the condition a schedule names
//! is stored with it.
//!
//! Real in every row: the SQLite store, the schedule service and the
//! driver. The host's conditions answer what the row states.

#![cfg(feature = "sqlite")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{Duration, Utc};
use meerkat_core::{ContentInput, SessionId};
use meerkat_schedule::{
    CreateScheduleRequest, DeliveryDispatch, DeliveryReceipt, DeliveryReceiptStage,
    DeliveryTerminal, IntervalTriggerSpec, MisfirePolicy, MissingTargetPolicy, Occurrence,
    OccurrencePhase, OverlapPolicy, RuntimeDeliveryOutcome, ScheduleConditionChange,
    ScheduleConditionHost, ScheduleConditionName, ScheduleConditionVerdict,
    ScheduleDefinitionOptions, ScheduleDeliveryIdentity, ScheduleDomainError, ScheduleDriver,
    ScheduleDriverConfig, ScheduleService, ScheduleStore, ScheduleTargetDelivery,
    ScheduleTargetProbe, ScheduledSessionAction, SessionTargetBinding, TargetBinding,
    TargetProbeOutcome, TriggerSpec,
};
use meerkat_store::SqliteScheduleStore;

const CONDITION: &str = "business-hours";

/// The host's one condition, answering the verdict the row gave it.
struct Conditions {
    verdict: ScheduleConditionVerdict,
}

#[async_trait]
impl ScheduleConditionHost for Conditions {
    fn is_registered(&self, name: &ScheduleConditionName) -> bool {
        name.as_str() == CONDITION
    }

    async fn check(
        &self,
        _name: &ScheduleConditionName,
        _occurrence: &Occurrence,
    ) -> ScheduleConditionVerdict {
        self.verdict
    }
}

struct ReadyProbe;

#[async_trait]
impl ScheduleTargetProbe for ReadyProbe {
    async fn probe_target(
        &self,
        _occurrence: &Occurrence,
    ) -> Result<TargetProbeOutcome, ScheduleDomainError> {
        Ok(TargetProbeOutcome::Ready)
    }
}

/// A delivery the target admits and completes at once, counted.
#[derive(Default)]
struct CountingDelivery {
    delivered: Mutex<u32>,
}

#[async_trait]
impl ScheduleTargetDelivery for CountingDelivery {
    async fn deliver_occurrence(
        &self,
        occurrence: &Occurrence,
        identity: &ScheduleDeliveryIdentity,
    ) -> Result<DeliveryDispatch, ScheduleDomainError> {
        *self.delivered.lock().expect("delivered lock") += 1;
        let mut receipt = DeliveryReceipt::new(
            occurrence.occurrence_id.clone(),
            occurrence.attempt_count,
            DeliveryReceiptStage::DispatchAccepted,
        );
        receipt.correlation_id = Some(identity.correlation_id.clone());
        receipt.runtime_outcome = Some(RuntimeDeliveryOutcome::AdmissionAccepted);
        Ok(DeliveryDispatch {
            receipt,
            correlation_id: Some(identity.correlation_id.clone()),
            materialized_session_id: None,
            completion: Box::pin(async { Ok(DeliveryTerminal::completed(None)) }),
        })
    }
}

/// An hourly schedule whose first occurrence is due now.
fn hourly_request() -> CreateScheduleRequest {
    CreateScheduleRequest {
        name: Some("conditional".into()),
        description: None,
        trigger: TriggerSpec::Interval(IntervalTriggerSpec {
            start_at_utc: Utc::now() - Duration::seconds(1),
            every_seconds: 3600,
            end_at_utc: None,
        }),
        target: TargetBinding::session(SessionTargetBinding::ExactSession {
            session_id: SessionId::new(),
            action: ScheduledSessionAction::Prompt {
                prompt: ContentInput::from("wake"),
                system_prompt: None,
                render_metadata: None,
                skill_refs: Vec::new(),
                additional_instructions: Vec::new(),
            },
        }),
        misfire_policy: MisfirePolicy::CatchUpWithin {
            window_seconds: 300,
        },
        overlap_policy: OverlapPolicy::AllowConcurrent,
        missing_target_policy: MissingTargetPolicy::MarkMisfired,
        labels: BTreeMap::new(),
        planning_horizon_days: Some(1),
        planning_horizon_occurrences: Some(2),
    }
}

/// On the SQLite store an occurrence whose condition is not met ends
/// skipped in one durable write: a second handle on the same database file
/// reads the occurrence skipped, with its typed reason and no failure
/// class, and its one skip receipt; the schedule's condition is stored with
/// the schedule; and nothing was delivered.
#[tokio::test]
async fn the_sqlite_store_writes_a_condition_skip_with_its_receipt() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("schedules.sqlite3");
    let store: Arc<dyn ScheduleStore> =
        Arc::new(SqliteScheduleStore::open(&path).expect("open store"));
    let service = ScheduleService::new(Arc::clone(&store));
    let host: Arc<dyn ScheduleConditionHost> = Arc::new(Conditions {
        verdict: ScheduleConditionVerdict::NotMet,
    });
    service.attach_condition_host(&host);
    let schedule = service
        .create_with_options(
            hourly_request(),
            &ScheduleDefinitionOptions::default().with_condition(ScheduleConditionChange::Set(
                ScheduleConditionName::new(CONDITION),
            )),
        )
        .await
        .expect("the schedule is created with its condition");
    let delivery = Arc::new(CountingDelivery::default());
    let driver = ScheduleDriver::new(
        service.clone(),
        Arc::clone(&store),
        Arc::new(ReadyProbe),
        delivery.clone(),
        "condition-driver",
        ScheduleDriverConfig {
            claim_limit: 8,
            lease_duration: Duration::seconds(30),
        },
    );

    driver
        .tick_once()
        .await
        .expect("the tick ends the occurrence");

    // Read through a second handle: what is asserted was written.
    let reopened: Arc<dyn ScheduleStore> =
        Arc::new(SqliteScheduleStore::open(&path).expect("open the store again"));
    let stored_schedule = reopened
        .get_schedule(&schedule.schedule_id)
        .await
        .expect("read the schedule")
        .expect("the schedule is stored");
    assert_eq!(
        stored_schedule
            .condition()
            .map(ScheduleConditionName::as_str),
        Some(CONDITION),
        "the condition is stored with the schedule"
    );
    let mut occurrences = ScheduleService::new(Arc::clone(&reopened))
        .list_occurrences(&schedule.schedule_id)
        .await
        .expect("list occurrences");
    occurrences.sort_by_key(|occurrence| occurrence.due_at_utc);
    let skipped = occurrences.remove(0);
    assert_eq!(skipped.phase, OccurrencePhase::Skipped);
    assert!(skipped.condition_not_met(), "the typed reason is stored");
    assert_eq!(skipped.failure_class, None);
    let receipts = reopened
        .list_receipts(&skipped.occurrence_id)
        .await
        .expect("list receipts");
    assert_eq!(
        receipts
            .iter()
            .map(|receipt| (receipt.stage, receipt.failure_class))
            .collect::<Vec<_>>(),
        vec![(DeliveryReceiptStage::Skipped, None)],
        "the skip's one receipt is stored with it"
    );
    assert_eq!(
        *delivery.delivered.lock().expect("delivered lock"),
        0,
        "nothing was delivered"
    );
    assert!(
        occurrences
            .iter()
            .any(|occurrence| occurrence.phase == OccurrencePhase::Pending),
        "the schedule's next occurrence stays planned"
    );
}

// Commit the competing write from inside the driver's awaited callback.
// This orders the mutation after the initial schedule read and before the
// occurrence write, without sleeps or lease expiry.
#[derive(Clone, Copy, Debug)]
enum Change {
    Pause,
    PauseForTarget,
    Delete,
    Revise,
}

struct ChangeDuringCheck {
    service: ScheduleService,
    change: Change,
    verdict: ScheduleConditionVerdict,
}

impl ChangeDuringCheck {
    async fn change_schedule(&self, occurrence: &Occurrence) {
        let id = &occurrence.schedule_id;
        match self.change {
            Change::Pause => self.service.pause(id).await.expect("pause"),
            Change::PauseForTarget => self.service.pause_for_target(id).await.expect("pause").0,
            Change::Delete => self.service.delete(id).await.expect("delete"),
            Change::Revise => self
                .service
                .update(
                    id,
                    meerkat_schedule::UpdateScheduleRequest {
                        expected_revision: Some(occurrence.schedule_revision),
                        trigger: Some(TriggerSpec::Once {
                            due_at_utc: Utc::now() + Duration::hours(2),
                        }),
                        ..Default::default()
                    },
                )
                .await
                .expect("revise"),
        };
    }
}

#[async_trait]
impl ScheduleConditionHost for ChangeDuringCheck {
    fn is_registered(&self, name: &ScheduleConditionName) -> bool {
        name.as_str() == CONDITION
    }

    async fn check(
        &self,
        _name: &ScheduleConditionName,
        occurrence: &Occurrence,
    ) -> ScheduleConditionVerdict {
        if occurrence.attempt_count > 1 {
            return ScheduleConditionVerdict::Met;
        }
        self.change_schedule(occurrence).await;
        self.verdict
    }
}

#[async_trait]
impl ScheduleTargetProbe for ChangeDuringCheck {
    async fn probe_target(
        &self,
        occurrence: &Occurrence,
    ) -> Result<TargetProbeOutcome, ScheduleDomainError> {
        if occurrence.attempt_count > 1 {
            return Ok(TargetProbeOutcome::Ready);
        }
        self.change_schedule(occurrence).await;
        Ok(TargetProbeOutcome::Missing { detail: None })
    }
}

async fn check_pre_dispatch_races(sqlite: bool) {
    for change in [
        Change::Pause,
        Change::PauseForTarget,
        Change::Delete,
        Change::Revise,
    ] {
        for verdict in [
            Some(ScheduleConditionVerdict::Met),
            Some(ScheduleConditionVerdict::NotMet),
            None,
        ] {
            let dir = tempfile::tempdir().expect("tempdir");
            let path = dir.path().join("schedules.sqlite3");
            let store: Arc<dyn ScheduleStore> = if sqlite {
                Arc::new(SqliteScheduleStore::open(&path).expect("open store"))
            } else {
                Arc::new(meerkat_schedule::MemoryScheduleStore::new())
            };
            let service = ScheduleService::new(store.clone());
            let writer = if sqlite {
                ScheduleService::new(Arc::new(
                    SqliteScheduleStore::open(&path).expect("second connection"),
                ))
            } else {
                ScheduleService::new(store.clone())
            };
            let callback = Arc::new(ChangeDuringCheck {
                service: writer,
                change,
                verdict: verdict.unwrap_or(ScheduleConditionVerdict::Met),
            });
            let host: Arc<dyn ScheduleConditionHost> = callback.clone();
            service.attach_condition_host(&host);
            callback.service.attach_condition_host(&host);
            let mut options = ScheduleDefinitionOptions::default();
            let probe: Arc<dyn ScheduleTargetProbe> = if verdict.is_some() {
                options = options.with_condition(ScheduleConditionChange::Set(
                    ScheduleConditionName::new(CONDITION),
                ));
                Arc::new(ReadyProbe)
            } else {
                callback
            };
            let schedule = service
                .create_with_options(hourly_request(), &options)
                .await
                .expect("create");
            let first = service
                .list_occurrences(&schedule.schedule_id)
                .await
                .expect("occurrences")
                .into_iter()
                .min_by_key(|row| row.due_at_utc)
                .expect("first occurrence");
            let delivery = Arc::new(CountingDelivery::default());
            let driver = ScheduleDriver::new(
                service.clone(),
                store.clone(),
                probe,
                delivery.clone(),
                "condition-driver",
                ScheduleDriverConfig {
                    claim_limit: 8,
                    lease_duration: Duration::seconds(30),
                },
            );
            let report = driver
                .tick_once()
                .await
                .expect("a competing mutation is benign");
            assert_eq!(report.fault_count(), 0);
            assert_eq!(report.claimed_occurrences, 1);
            assert_eq!(report.terminalized_occurrences, 0);
            assert_eq!(
                *delivery.delivered.lock().expect("delivery count"),
                0,
                "{change:?}, {verdict:?}"
            );
            let row = store
                .get_occurrence(&first.occurrence_id)
                .await
                .expect("read")
                .expect("original");
            assert!(!row.condition_not_met());
            let stage = match change {
                Change::Pause | Change::PauseForTarget => {
                    assert_eq!(row.phase, OccurrencePhase::Pending);
                    assert!(row.claim_token().is_none());
                    DeliveryReceiptStage::LeaseExpired
                }
                Change::Delete | Change::Revise => {
                    assert_eq!(row.phase, OccurrencePhase::Superseded);
                    assert!(row.superseded_by_revision.is_some());
                    DeliveryReceiptStage::Superseded
                }
            };
            let receipts = store
                .list_receipts(&first.occurrence_id)
                .await
                .expect("receipts");
            assert_eq!(
                receipts
                    .iter()
                    .map(|receipt| receipt.stage)
                    .collect::<Vec<_>>(),
                [stage]
            );
            if matches!(change, Change::Pause | Change::PauseForTarget) {
                service.resume(&schedule.schedule_id).await.expect("resume");
                let resumed = driver.tick_once().await.expect("resume tick");
                assert_eq!(resumed.claimed_occurrences, 1);
                assert_eq!(resumed.fault_count(), 0);
                assert_eq!(*delivery.delivered.lock().expect("delivery count"), 1);
                let retried = store
                    .get_occurrence(&first.occurrence_id)
                    .await
                    .expect("read")
                    .expect("same occurrence");
                assert_eq!(retried.attempt_count, 2);
                assert!(!retried.condition_not_met());
                assert!(matches!(
                    retried.phase,
                    OccurrencePhase::AwaitingCompletion | OccurrencePhase::Completed
                ));
            }
        }
    }
}

#[tokio::test]
async fn memory_pre_dispatch_races_preserve_pause_and_supersession() {
    check_pre_dispatch_races(false).await;
}

#[tokio::test]
async fn sqlite_pre_dispatch_races_preserve_pause_and_supersession() {
    check_pre_dispatch_races(true).await;
}

// An occurrence CAS alone still matches after a pause. Neither a single
// prepared write nor any part of a batch may commit the old verdict.
#[tokio::test]
async fn pre_dispatch_races_reject_prepared_writes_after_pause() {
    use meerkat_schedule::{
        AdmissionEvidence, MemoryScheduleStore, OccurrenceLifecycleInput, OccurrenceOrdinal,
        ScheduleStoreError,
    };
    let dir = tempfile::tempdir().expect("tempdir");
    for store in [
        Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>,
        Arc::new(SqliteScheduleStore::open(dir.path().join("raw.sqlite3")).expect("open")),
    ] {
        let service = ScheduleService::new(store.clone());
        let schedule = service.create(hourly_request()).await.expect("schedule");
        let id = &schedule.schedule_id;
        let pending = service
            .list_occurrences(id)
            .await
            .expect("rows")
            .into_iter()
            .min_by_key(|row| row.due_at_utc)
            .expect("first");
        let now = store.get_store_time_utc().await.expect("time");
        let mut claim = pending
            .clone()
            .apply(OccurrenceLifecycleInput::Claim {
                owner_id: "raw".into(),
                claim_token: uuid::Uuid::now_v7(),
                at_utc: now,
                lease_expires_at_utc: now + Duration::minutes(1),
                admission_evidence: AdmissionEvidence::None,
            })
            .expect("claim");
        let claimed = claim.occurrence().clone();
        let start = claimed
            .clone()
            .apply(OccurrenceLifecycleInput::DispatchStarted {
                correlation_id: Some("stable".into()),
                at_utc: now,
            })
            .expect("dispatch");
        let skip = claimed.clone().skip_for_condition(None, now).expect("skip");
        let claim_only = claim.clone().into_authorized_write();
        claim.absorb_followup(start.clone()).expect("fold dispatch");
        service.pause(id).await.expect("pause");
        assert!(matches!(
            store
                .commit_occurrence_write(claim.into_authorized_write())
                .await,
            Err(ScheduleStoreError::Concurrency(_))
        ));
        service.resume(id).await.expect("resume");
        let _claimed = store
            .commit_occurrence_write(claim_only)
            .await
            .expect("store claim");
        service.pause(id).await.expect("pause again");
        for prepared in [start.clone(), skip] {
            assert!(matches!(
                store
                    .commit_occurrence_write(prepared.clone().into_authorized_write())
                    .await,
                Err(ScheduleStoreError::Concurrency(_))
            ));
            let companion = Occurrence::planned_write_from_schedule(
                &schedule,
                OccurrenceOrdinal(20),
                pending.due_at_utc + Duration::hours(20),
            )
            .expect("batch companion");
            let other_id = companion.occurrence_id().clone();
            assert!(matches!(
                store
                    .commit_occurrence_writes(vec![companion, prepared.into_authorized_write()])
                    .await,
                Err(ScheduleStoreError::Concurrency(_))
            ));
            assert!(
                store
                    .get_occurrence(&other_id)
                    .await
                    .expect("companion")
                    .is_none()
            );
            assert_eq!(
                store
                    .get_occurrence(&pending.occurrence_id)
                    .await
                    .expect("claim")
                    .as_ref(),
                Some(&claimed)
            );
        }
        service.resume(id).await.expect("resume again");
        let committed = store
            .commit_occurrence_write(start.into_authorized_write())
            .await
            .expect("active owner");
        assert_eq!(committed.successor().phase, OccurrencePhase::Dispatching);
    }
}
