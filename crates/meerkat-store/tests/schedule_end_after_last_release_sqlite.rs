//! A spent schedule after a host of the last release wrote it, on the SQLite
//! schedule store.
//!
//! The last release does not know a schedule's end: it reads the stored
//! schedule past the two end members and writes the schedule back without
//! them, and its own writes of a used-up one-off leave the schedule no
//! refill time. The row states what this release reads on the way back.
//!
//! Real in every row: the SQLite store, the schedule service and the driver.
//! The last release's write is put into the database file as that release
//! leaves it: the stored schedule without the two end members.

#![cfg(feature = "sqlite")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use async_trait::async_trait;
use chrono::{Duration, Utc};
use meerkat_core::{ContentInput, SessionId};
use meerkat_schedule::{
    CreateScheduleRequest, DeliveryDispatch, DeliveryReceipt, DeliveryReceiptStage,
    DeliveryTerminal, MisfirePolicy, MissingTargetPolicy, Occurrence, OccurrencePhase,
    OverlapPolicy, RuntimeDeliveryOutcome, Schedule, ScheduleDeliveryIdentity, ScheduleDomainError,
    ScheduleDriver, ScheduleDriverConfig, ScheduleEndReason, ScheduleId, SchedulePhase,
    ScheduleService, ScheduleStore, ScheduleTargetDelivery, ScheduleTargetProbe,
    ScheduledSessionAction, SessionTargetBinding, TargetBinding, TargetProbeOutcome, TriggerSpec,
    handle_schedule_tools_call,
};
use meerkat_store::SqliteScheduleStore;
use rusqlite::types::Value as SqlValue;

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
    delivered: AtomicU32,
}

#[async_trait]
impl ScheduleTargetDelivery for CountingDelivery {
    async fn deliver_occurrence(
        &self,
        occurrence: &Occurrence,
        identity: &ScheduleDeliveryIdentity,
    ) -> Result<DeliveryDispatch, ScheduleDomainError> {
        self.delivered.fetch_add(1, Ordering::SeqCst);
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

/// A one-off that came due a second ago.
fn one_off_request() -> CreateScheduleRequest {
    CreateScheduleRequest {
        name: Some("one-off".into()),
        description: None,
        trigger: TriggerSpec::Once {
            due_at_utc: Utc::now() - Duration::seconds(1),
        },
        target: TargetBinding::session(SessionTargetBinding::ExactSession {
            session_id: SessionId::new(),
            action: ScheduledSessionAction::Prompt {
                prompt: ContentInput::from("the one-off's prompt"),
                system_prompt: None,
                render_metadata: None,
                skill_refs: Vec::new(),
                additional_instructions: Vec::new(),
            },
        }),
        misfire_policy: MisfirePolicy::CatchUpWithin {
            window_seconds: 3600,
        },
        overlap_policy: OverlapPolicy::AllowConcurrent,
        missing_target_policy: MissingTargetPolicy::MarkMisfired,
        labels: BTreeMap::new(),
        planning_horizon_days: Some(2),
        planning_horizon_occurrences: Some(1),
    }
}

async fn stored(store: &Arc<dyn ScheduleStore>, schedule_id: &ScheduleId) -> Schedule {
    store
        .get_schedule(schedule_id)
        .await
        .expect("the store reads the schedule")
        .expect("the schedule is stored")
}

async fn occurrences(service: &ScheduleService, schedule_id: &ScheduleId) -> Vec<Occurrence> {
    service
        .list_occurrences(schedule_id)
        .await
        .expect("the schedule's occurrences are listed")
}

/// The driver ticks a bounded number of times, stopping once the stored
/// schedule reads as ended.
async fn tick_until_ended(
    driver: &ScheduleDriver,
    store: &Arc<dyn ScheduleStore>,
    schedule_id: &ScheduleId,
) -> Schedule {
    for _ in 0..5 {
        driver.tick_once().await.expect("the tick runs");
        let schedule = stored(store, schedule_id).await;
        if schedule.ended().is_some() {
            return schedule;
        }
    }
    stored(store, schedule_id).await
}

/// The schedule's stored JSON and its refill time, read from the database
/// file beside the store.
fn stored_row(path: &Path, schedule_id: &ScheduleId) -> (SqlValue, serde_json::Value, Option<i64>) {
    let conn = rusqlite::Connection::open(path).expect("open the database file");
    let (raw, refill): (SqlValue, Option<i64>) = conn
        .query_row(
            "SELECT schedule_json, next_refill_at_ms FROM schedule_schedules WHERE schedule_id = ?1",
            [schedule_id.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("the schedule's row");
    let json = match &raw {
        SqlValue::Blob(bytes) => serde_json::from_slice(bytes),
        SqlValue::Text(text) => serde_json::from_str(text),
        other => panic!("the schedule's JSON is stored as bytes or text: {other:?}"),
    }
    .expect("the stored schedule is JSON");
    (raw, json, refill)
}

/// Write the schedule as a host of the last release leaves it: the stored
/// schedule without the two end members it does not know, in the storage
/// class the store wrote, and no other column changed.
fn write_as_the_last_release_leaves_it(path: &Path, schedule_id: &ScheduleId) {
    let (raw, mut json, _) = stored_row(path, schedule_id);
    let machine = json["machine_state"]
        .as_object_mut()
        .expect("the machine state is an object");
    assert!(
        machine.remove("ended_reason").is_some() && machine.remove("ended_at_utc_ms").is_some(),
        "the ended schedule was stored with both end members"
    );
    let rewritten = match raw {
        SqlValue::Blob(_) => SqlValue::Blob(serde_json::to_vec(&json).expect("JSON")),
        _ => SqlValue::Text(serde_json::to_string(&json).expect("JSON")),
    };
    let conn = rusqlite::Connection::open(path).expect("open the database file");
    let written = conn
        .execute(
            "UPDATE schedule_schedules SET schedule_json = ?1 WHERE schedule_id = ?2",
            rusqlite::params![rewritten, schedule_id.to_string()],
        )
        .expect("the schedule's row is written");
    assert_eq!(written, 1, "one schedule row is written");
}

/// A one-off fired, completed and read as ended, spent. A host of the last
/// release then wrote the schedule, so the two end members are gone and the
/// schedule has no refill time. On the way back this release:
/// - reads the schedule (it loads), Active at its revision and not ended,
///   as the last release read it, and the schedule tool's read shows no
///   `ended`;
/// - fires nothing again: ticks plan and claim nothing, the one occurrence
///   stays Completed and the target was delivered to once;
/// - is offered no visit of the schedule, so it goes on reading as not
///   ended until the schedule is written again;
/// - ends it as spent again, once, on the refill of the visit that a write
///   of this release which plans the schedule (a pause and a resume) offers
///   it, at a time not before the first end, and still fires nothing.
#[tokio::test]
async fn a_spent_one_off_the_last_release_wrote_reads_not_ended_and_fires_nothing_again() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("schedules.sqlite3");
    let store: Arc<dyn ScheduleStore> =
        Arc::new(SqliteScheduleStore::open(&path).expect("open store"));
    let service = ScheduleService::new(Arc::clone(&store));
    let delivery = Arc::new(CountingDelivery::default());
    let driver = ScheduleDriver::new(
        service.clone(),
        Arc::clone(&store),
        Arc::new(ReadyProbe),
        Arc::clone(&delivery) as Arc<dyn ScheduleTargetDelivery>,
        "return-forward-driver",
        ScheduleDriverConfig::default(),
    );

    let schedule_id = service
        .create(one_off_request())
        .await
        .expect("the one-off is created")
        .schedule_id;
    let report = driver.tick_once().await.expect("the tick runs");
    assert_eq!(
        report.claimed_occurrences, 1,
        "the due occurrence is claimed"
    );
    for _ in 0..500 {
        if occurrences(&service, &schedule_id)
            .await
            .iter()
            .any(|occurrence| occurrence.phase == OccurrencePhase::Completed)
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let spent = tick_until_ended(&driver, &store, &schedule_id).await;
    let first_end = spent.ended().expect("the fired one-off reads as ended");
    assert_eq!(first_end.reason, ScheduleEndReason::Spent);
    let (_, _, refill_when_spent) = stored_row(&path, &schedule_id);
    assert_eq!(
        refill_when_spent, None,
        "a spent schedule asks for no visit"
    );

    write_as_the_last_release_leaves_it(&path, &schedule_id);

    // The way back: the schedule loads and reads as the last release read it.
    let back = stored(&store, &schedule_id).await;
    assert_eq!(
        back.ended(),
        None,
        "without the end members it is not ended"
    );
    assert_eq!(back.phase, SchedulePhase::Active);
    assert_eq!(back.revision, spent.revision);
    let detail = handle_schedule_tools_call(
        &service,
        "meerkat_schedule_get",
        &serde_json::json!({ "schedule_id": schedule_id.to_string() }),
    )
    .await
    .expect("the schedule tool reads the schedule");
    assert!(
        detail.get("ended").is_none(),
        "the read shows no end: {detail}"
    );
    assert_eq!(detail["phase"], "active");

    // Nothing fires again, and nothing asks for a visit of the schedule.
    for _ in 0..3 {
        let report = driver.tick_once().await.expect("the tick runs");
        assert_eq!(report.planned_occurrences, 0, "nothing is planned again");
        assert_eq!(report.claimed_occurrences, 0, "nothing is claimed again");
        assert_eq!(report.fault_count(), 0, "the tick is clean");
    }
    assert_eq!(delivery.delivered.load(Ordering::SeqCst), 1);
    let kept = occurrences(&service, &schedule_id).await;
    assert_eq!(kept.len(), 1, "the one-off keeps its one occurrence");
    assert_eq!(kept[0].phase, OccurrencePhase::Completed);
    let (_, _, refill_on_the_way_back) = stored_row(&path, &schedule_id);
    assert_eq!(
        refill_on_the_way_back, None,
        "the schedule the last release wrote has no refill time"
    );
    assert_eq!(
        store
            .next_action_time_utc()
            .await
            .expect("the store answers its next action time")
            .next_action_at_utc,
        None,
        "the store offers no visit of the schedule"
    );
    assert_eq!(
        stored(&store, &schedule_id).await.ended(),
        None,
        "unvisited, the schedule goes on reading as not ended"
    );

    // A write of this release that plans the schedule (a pause and a
    // resume) offers it a visit again: the planner's recheck of a used-up
    // trigger, some seconds ahead. The refill of that visit, made here
    // without waiting for its time, ends the schedule as spent once more.
    service.pause(&schedule_id).await.expect("pause");
    service.resume(&schedule_id).await.expect("resume");
    let (_, _, refill_after_resume) = stored_row(&path, &schedule_id);
    assert!(
        refill_after_resume.is_some(),
        "the resume offers the used-up schedule a visit"
    );
    assert_eq!(
        stored(&store, &schedule_id).await.ended(),
        None,
        "the resume itself ends nothing"
    );
    let planned = service
        .refill_horizon(&schedule_id)
        .await
        .expect("the refill of the offered visit runs");
    assert!(planned.is_empty(), "the refill plans nothing");
    let again = stored(&store, &schedule_id).await;
    let second_end = again
        .ended()
        .expect("the refill after the resume ends the used-up one-off again");
    assert_eq!(second_end.reason, ScheduleEndReason::Spent);
    assert!(
        second_end.at_utc >= first_end.at_utc,
        "the end is recorded when it is found again: {second_end:?} after {first_end:?}"
    );
    assert_eq!(again.phase, SchedulePhase::Active);
    assert_eq!(delivery.delivered.load(Ordering::SeqCst), 1);
    assert_eq!(occurrences(&service, &schedule_id).await.len(), 1);
}
