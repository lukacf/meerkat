//! The spent one-off, read through the agent tools.
//!
//! A schedule whose trigger can yield no further due time, and whose every
//! occurrence of its current revision is terminal, reads as ended with the
//! reason `spent` in `meerkat_schedule_get` and `meerkat_schedule_list`. Its
//! phase stays `active`: the fact is carried beside the phase. Each row runs
//! a real `ScheduleDriver` over the in-memory store and reads the schedule
//! only through the tools' JSON.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};
use meerkat_core::{ContentInput, SessionId};
use meerkat_schedule::{
    CreateScheduleRequest, DeliveryDispatch, DeliveryReceipt, DeliveryReceiptStage,
    DeliveryTerminal, IntervalTriggerSpec, MemoryScheduleStore, MisfirePolicy, MissingTargetPolicy,
    Occurrence, OccurrencePhase, OverlapPolicy, RuntimeDeliveryOutcome, ScheduleDeliveryIdentity,
    ScheduleDomainError, ScheduleDriver, ScheduleDriverConfig, ScheduleId, ScheduleService,
    ScheduleStore, ScheduleTargetDelivery, ScheduleTargetProbe, ScheduledSessionAction,
    SessionTargetBinding, TargetBinding, TargetProbeOutcome, TriggerSpec, UpdateScheduleRequest,
    handle_schedule_tools_call,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;

/// A target that takes every delivery.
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

/// A delivery the target admits and completes at once.
struct CompletingDelivery;

#[async_trait]
impl ScheduleTargetDelivery for CompletingDelivery {
    async fn deliver_occurrence(
        &self,
        occurrence: &Occurrence,
        identity: &ScheduleDeliveryIdentity,
    ) -> Result<DeliveryDispatch, ScheduleDomainError> {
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

/// A delivery the target admits at once and completes only when released.
struct HeldDelivery {
    release: Arc<tokio::sync::Notify>,
}

#[async_trait]
impl ScheduleTargetDelivery for HeldDelivery {
    async fn deliver_occurrence(
        &self,
        occurrence: &Occurrence,
        identity: &ScheduleDeliveryIdentity,
    ) -> Result<DeliveryDispatch, ScheduleDomainError> {
        let mut receipt = DeliveryReceipt::new(
            occurrence.occurrence_id.clone(),
            occurrence.attempt_count,
            DeliveryReceiptStage::DispatchAccepted,
        );
        receipt.correlation_id = Some(identity.correlation_id.clone());
        receipt.runtime_outcome = Some(RuntimeDeliveryOutcome::AdmissionAccepted);
        let release = self.release.clone();
        Ok(DeliveryDispatch {
            receipt,
            correlation_id: Some(identity.correlation_id.clone()),
            materialized_session_id: None,
            completion: Box::pin(async move {
                release.notified().await;
                Ok(DeliveryTerminal::completed(None))
            }),
        })
    }
}

struct Host {
    service: ScheduleService,
    driver: ScheduleDriver,
}

fn host() -> Host {
    host_delivering(Arc::new(CompletingDelivery))
}

fn host_delivering(delivery: Arc<dyn ScheduleTargetDelivery>) -> Host {
    let store = Arc::new(MemoryScheduleStore::default()) as Arc<dyn ScheduleStore>;
    let service = ScheduleService::new(store.clone());
    let driver = ScheduleDriver::new(
        service.clone(),
        store,
        Arc::new(ReadyProbe),
        delivery,
        "spent-one-off-driver",
        ScheduleDriverConfig::default(),
    );
    Host { service, driver }
}

fn prompt_target() -> TargetBinding {
    TargetBinding::session(SessionTargetBinding::ExactSession {
        session_id: SessionId::new(),
        action: ScheduledSessionAction::Prompt {
            prompt: ContentInput::from("spent one-off prompt"),
            system_prompt: None,
            render_metadata: None,
            skill_refs: Vec::new(),
            additional_instructions: Vec::new(),
        },
    })
}

fn request(name: &str, trigger: TriggerSpec) -> CreateScheduleRequest {
    CreateScheduleRequest {
        name: Some(name.to_string()),
        description: None,
        trigger,
        target: prompt_target(),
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

async fn tool(host: &Host, name: &str, arguments: Value) -> Value {
    handle_schedule_tools_call(&host.service, name, &arguments)
        .await
        .unwrap_or_else(|error| panic!("{name} failed: {error:?}"))
}

/// Create a schedule through `meerkat_schedule_create` and answer its id.
async fn create(host: &Host, request: CreateScheduleRequest) -> String {
    let arguments = serde_json::to_value(request).expect("a create request is JSON");
    let created = tool(host, "meerkat_schedule_create", arguments).await;
    created["schedule_id"]
        .as_str()
        .expect("meerkat_schedule_create answers the schedule id")
        .to_string()
}

async fn get(host: &Host, schedule_id: &str) -> Value {
    tool(
        host,
        "meerkat_schedule_get",
        json!({ "schedule_id": schedule_id }),
    )
    .await
}

/// The schedule's row in `meerkat_schedule_list`.
async fn listed(host: &Host, schedule_id: &str) -> Value {
    let page = tool(host, "meerkat_schedule_list", json!({})).await;
    page["schedules"]
        .as_array()
        .expect("meerkat_schedule_list answers its rows")
        .iter()
        .find(|row| row["schedule_id"] == schedule_id)
        .cloned()
        .unwrap_or_else(|| panic!("meerkat_schedule_list has no row for {schedule_id}: {page}"))
}

async fn occurrences(host: &Host, schedule_id: &str) -> Vec<Occurrence> {
    let schedule_id = ScheduleId::parse(schedule_id).expect("the tool answered a schedule id");
    host.service
        .list_occurrences(&schedule_id)
        .await
        .expect("the schedule's occurrences are listed")
}

/// One tick claims and delivers the schedule's due occurrence; then the
/// delivery's completion is recorded. No tick runs while the occurrence is in
/// flight.
async fn fire_the_due_occurrence(host: &Host, schedule_id: &str) {
    let report = host.driver.tick_once().await.expect("the tick runs");
    assert_eq!(
        report.claimed_occurrences, 1,
        "the due occurrence is claimed"
    );
    wait_until_completed(host, schedule_id).await;
}

/// The delivered occurrence's completion is recorded.
async fn wait_until_completed(host: &Host, schedule_id: &str) {
    for _ in 0..500 {
        if occurrences(host, schedule_id)
            .await
            .iter()
            .any(|occurrence| occurrence.phase == OccurrencePhase::Completed)
        {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!(
        "the delivered occurrence did not complete: {:?}",
        occurrences(host, schedule_id)
            .await
            .iter()
            .map(|occurrence| occurrence.phase)
            .collect::<Vec<_>>()
    );
}

/// The driver ticks a bounded number of times, stopping once the schedule
/// reads as ended; the answer is `meerkat_schedule_get`'s reply after them.
async fn tick_until_ended(host: &Host, schedule_id: &str) -> Value {
    for _ in 0..5 {
        host.driver.tick_once().await.expect("the tick runs");
        let detail = get(host, schedule_id).await;
        if detail.get("ended").is_some() {
            return detail;
        }
    }
    get(host, schedule_id).await
}

/// `ended` of a tool reply says `spent` and when.
fn assert_spent(tool_name: &str, reply: &Value) {
    let ended = reply.get("ended").unwrap_or_else(|| {
        panic!("{tool_name} shows no `ended` on a one-off whose only occurrence completed: {reply}")
    });
    assert_eq!(
        ended["reason"], "spent",
        "{tool_name} says why it ended: {reply}"
    );
    let at_utc = ended["at_utc"]
        .as_str()
        .unwrap_or_else(|| panic!("{tool_name} says when it ended: {reply}"));
    DateTime::parse_from_rfc3339(at_utc)
        .unwrap_or_else(|error| panic!("{tool_name} ended.at_utc is a time ({error}): {reply}"));
    assert_eq!(
        reply["phase"], "active",
        "{tool_name} keeps the phase: the end is a fact beside it: {reply}"
    );
}

/// A `Once` schedule that came due a second ago, fired and completed.
async fn spent_one_off(host: &Host) -> String {
    let schedule_id = create(
        host,
        request(
            "spent one-off",
            TriggerSpec::Once {
                due_at_utc: Utc::now() - Duration::seconds(1),
            },
        ),
    )
    .await;
    fire_the_due_occurrence(host, &schedule_id).await;
    schedule_id
}

#[tokio::test]
async fn a_one_off_whose_occurrence_completed_reads_as_ended_spent() {
    let host = host();
    let schedule_id = spent_one_off(&host).await;

    let detail = tick_until_ended(&host, &schedule_id).await;
    assert_spent("meerkat_schedule_get", &detail);
    let row = listed(&host, &schedule_id).await;
    assert_spent("meerkat_schedule_list", &row);
    assert_eq!(
        row["ended"], detail["ended"],
        "the list row and the detail carry the same end"
    );

    // Further ticks plan nothing and change nothing.
    for _ in 0..3 {
        let report = host.driver.tick_once().await.expect("the tick runs");
        assert_eq!(
            report.planned_occurrences, 0,
            "a spent schedule plans nothing"
        );
        assert_eq!(report.claimed_occurrences, 0, "nothing is left to claim");
        assert_eq!(report.fault_count(), 0, "the tick is clean");
    }
    assert_eq!(
        get(&host, &schedule_id).await,
        detail,
        "ticks leave a spent schedule as it is"
    );
    assert_eq!(
        occurrences(&host, &schedule_id).await.len(),
        1,
        "a spent schedule keeps its one occurrence"
    );
    assert_nothing_left_to_do(&host).await;
}

/// The store has no time at which anything is due: no refill, no occurrence.
async fn assert_nothing_left_to_do(host: &Host) {
    let action = host
        .service
        .store()
        .next_action_time_utc()
        .await
        .expect("the store answers its next action time");
    assert_eq!(
        action.next_action_at_utc, None,
        "a spent schedule asks for no further visit"
    );
}

#[tokio::test]
async fn a_pause_and_a_resume_keep_the_end_of_a_spent_one_off() {
    let host = host();
    let schedule_id = spent_one_off(&host).await;
    let spent = tick_until_ended(&host, &schedule_id).await;
    assert_spent("meerkat_schedule_get", &spent);

    tool(
        &host,
        "meerkat_schedule_pause",
        json!({ "schedule_id": schedule_id }),
    )
    .await;
    let paused = get(&host, &schedule_id).await;
    assert_eq!(paused["phase"], "paused");
    assert_eq!(
        paused["ended"], spent["ended"],
        "a pause leaves the end as it is"
    );
    assert_eq!(listed(&host, &schedule_id).await["ended"], spent["ended"]);

    tool(
        &host,
        "meerkat_schedule_resume",
        json!({ "schedule_id": schedule_id }),
    )
    .await;
    for _ in 0..3 {
        let report = host.driver.tick_once().await.expect("the tick runs");
        assert_eq!(
            report.planned_occurrences, 0,
            "a spent schedule plans nothing"
        );
        assert_eq!(report.claimed_occurrences, 0, "nothing is left to claim");
        assert_eq!(report.fault_count(), 0, "the tick is clean");
    }
    let resumed = get(&host, &schedule_id).await;
    assert_spent("meerkat_schedule_get", &resumed);
    assert_eq!(
        resumed["ended"], spent["ended"],
        "a resume leaves the end as it is"
    );
    assert_eq!(
        occurrences(&host, &schedule_id).await.len(),
        1,
        "a resumed spent schedule plans no occurrence"
    );
    assert_nothing_left_to_do(&host).await;
}

#[tokio::test]
async fn a_one_off_whose_occurrence_is_still_in_flight_is_not_ended_until_it_completes() {
    let release = Arc::new(tokio::sync::Notify::new());
    let host = host_delivering(Arc::new(HeldDelivery {
        release: release.clone(),
    }));
    let schedule_id = create(
        &host,
        request(
            "one-off in flight",
            TriggerSpec::Once {
                due_at_utc: Utc::now() - Duration::seconds(1),
            },
        ),
    )
    .await;
    let parsed_id = ScheduleId::parse(&schedule_id).expect("the tool answered a schedule id");
    let report = host.driver.tick_once().await.expect("the tick runs");
    assert_eq!(
        report.claimed_occurrences, 1,
        "the due occurrence is claimed"
    );

    // The trigger is used up, but its occurrence is on its way: neither the
    // driver's refill nor a refill asked for by name ends the schedule.
    for _ in 0..3 {
        let report = host.driver.tick_once().await.expect("the tick runs");
        assert_eq!(report.planned_occurrences, 0);
        assert_eq!(report.fault_count(), 0, "the tick is clean");
    }
    host.service
        .refill_horizon(&parsed_id)
        .await
        .expect("the refill runs");
    let detail = get(&host, &schedule_id).await;
    assert!(
        detail.get("ended").is_none(),
        "a one-off whose occurrence is in flight is not ended: {detail}"
    );
    assert!(
        listed(&host, &schedule_id).await.get("ended").is_none(),
        "a one-off whose occurrence is in flight is not ended"
    );

    release.notify_one();
    wait_until_completed(&host, &schedule_id).await;
    // The planner's next look finds every occurrence terminal.
    host.service
        .refill_horizon(&parsed_id)
        .await
        .expect("the refill runs");
    assert_spent("meerkat_schedule_get", &get(&host, &schedule_id).await);
    assert_spent("meerkat_schedule_list", &listed(&host, &schedule_id).await);
}

#[tokio::test]
async fn a_one_off_due_a_day_ahead_is_not_ended() {
    let host = host();
    let schedule_id = create(
        &host,
        request(
            "one-off tomorrow",
            TriggerSpec::Once {
                due_at_utc: Utc::now() + Duration::days(1),
            },
        ),
    )
    .await;
    for _ in 0..3 {
        host.driver.tick_once().await.expect("the tick runs");
    }
    let detail = get(&host, &schedule_id).await;
    assert!(
        detail.get("ended").is_none(),
        "a one-off that has not fired is not ended: {detail}"
    );
    let row = listed(&host, &schedule_id).await;
    assert!(
        row.get("ended").is_none(),
        "a one-off that has not fired is not ended: {row}"
    );
    assert_eq!(detail["phase"], "active");
    assert_eq!(
        occurrences(&host, &schedule_id)
            .await
            .iter()
            .map(|occurrence| occurrence.phase)
            .collect::<Vec<_>>(),
        vec![OccurrencePhase::Pending],
        "its occurrence still waits for its time"
    );
}

#[tokio::test]
async fn an_interval_schedule_whose_first_occurrence_completed_is_not_ended() {
    let host = host();
    let schedule_id = create(
        &host,
        request(
            "hourly",
            TriggerSpec::Interval(IntervalTriggerSpec {
                start_at_utc: Utc::now() - Duration::seconds(1),
                every_seconds: 3600,
                end_at_utc: None,
            }),
        ),
    )
    .await;
    fire_the_due_occurrence(&host, &schedule_id).await;
    for _ in 0..3 {
        host.driver.tick_once().await.expect("the tick runs");
    }
    let detail = get(&host, &schedule_id).await;
    assert!(
        detail.get("ended").is_none(),
        "a schedule with a next due time is not ended: {detail}"
    );
    let row = listed(&host, &schedule_id).await;
    assert!(
        row.get("ended").is_none(),
        "a schedule with a next due time is not ended: {row}"
    );
    assert!(
        occurrences(&host, &schedule_id)
            .await
            .iter()
            .any(|occurrence| occurrence.phase == OccurrencePhase::Pending),
        "its next occurrence is planned"
    );
}

#[tokio::test]
async fn an_update_to_a_new_future_one_off_clears_the_end() {
    let host = host();
    let schedule_id = spent_one_off(&host).await;
    let spent = tick_until_ended(&host, &schedule_id).await;
    assert_spent("meerkat_schedule_get", &spent);

    let update = UpdateScheduleRequest {
        trigger: Some(TriggerSpec::Once {
            due_at_utc: Utc::now() + Duration::days(1),
        }),
        ..UpdateScheduleRequest::default()
    };
    let mut arguments = serde_json::to_value(update).expect("an update request is JSON");
    arguments["schedule_id"] = json!(schedule_id);
    tool(&host, "meerkat_schedule_update", arguments).await;

    let detail = get(&host, &schedule_id).await;
    assert!(
        detail.get("ended").is_none(),
        "a redefinition gives the schedule a new trigger: {detail}"
    );
    assert_eq!(detail["phase"], "active");
    let row = listed(&host, &schedule_id).await;
    assert!(
        row.get("ended").is_none(),
        "a redefinition gives the schedule a new trigger: {row}"
    );
    for _ in 0..3 {
        host.driver.tick_once().await.expect("the tick runs");
    }
    assert!(
        get(&host, &schedule_id).await.get("ended").is_none(),
        "the redefined one-off waits for its new time"
    );
    assert!(
        occurrences(&host, &schedule_id)
            .await
            .iter()
            .any(|occurrence| occurrence.phase == OccurrencePhase::Pending),
        "the new one-off's occurrence is planned"
    );
}
