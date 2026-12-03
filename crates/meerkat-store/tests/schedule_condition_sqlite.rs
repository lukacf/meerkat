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
