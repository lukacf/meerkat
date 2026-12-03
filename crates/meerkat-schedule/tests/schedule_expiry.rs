//! A schedule can carry an expiry.
//!
//! The expiry bounds the due times a schedule fires for, whatever its
//! trigger: an occurrence due at or before the expiry fires as its misfire
//! policy allows, and nothing due after the expiry ever fires. Past its
//! expiry the schedule plans nothing more and reads its end as a typed fact
//! beside its phase (`ended`, with the reason `expired` and the time), whose
//! values stay as they are.
//!
//! The row goes through the agent's own schedule tool for the write and the
//! read, and through the store's claim scan, which is what a schedule host
//! runs to find due work.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Duration, SubsecRound, Utc};
use meerkat_core::{ContentInput, SessionId};
use meerkat_schedule::{
    AcquireScheduleExecutorLeaseOutcome, AcquireScheduleExecutorLeaseRequest, ClaimDueRequest,
    CreateScheduleRequest, DeliveryDispatch, DeliveryReceipt, DeliveryReceiptStage,
    DeliveryTerminal, IntervalTriggerSpec, MemoryScheduleStore, MisfirePolicy, MissingTargetPolicy,
    Occurrence, OccurrencePhase, OverlapPolicy, RuntimeDeliveryOutcome, Schedule,
    ScheduleDeliveryIdentity, ScheduleDomainError, ScheduleDriver, ScheduleDriverConfig,
    ScheduleEndReason, ScheduleId, ScheduleService, ScheduleStore, ScheduleTargetDelivery,
    ScheduleTargetProbe, ScheduledSessionAction, SessionTargetBinding, TargetBinding,
    TargetProbeOutcome, TriggerSpec, handle_schedule_tools_call,
};
use serde_json::{Value, json};

/// Four due times, ten seconds apart, all already past and all inside the
/// catch-up window, so that a claim scan claims every one it may.
fn four_due_already(first_due_utc: DateTime<Utc>) -> CreateScheduleRequest {
    CreateScheduleRequest {
        name: Some("expiring".into()),
        description: None,
        trigger: TriggerSpec::Interval(IntervalTriggerSpec {
            start_at_utc: first_due_utc,
            every_seconds: 10,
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
            window_seconds: 3600,
        },
        overlap_policy: OverlapPolicy::AllowConcurrent,
        missing_target_policy: MissingTargetPolicy::MarkMisfired,
        labels: BTreeMap::new(),
        planning_horizon_days: Some(1),
        planning_horizon_occurrences: Some(4),
    }
}

async fn tool(service: &ScheduleService, name: &str, arguments: Value) -> Value {
    handle_schedule_tools_call(service, name, &arguments)
        .await
        .unwrap_or_else(|error| panic!("{name} was refused: {error:?}"))
}

/// One claim scan under a firing lease of the store, as a schedule host runs it.
async fn claim_scan(service: &ScheduleService) {
    let store = service.store();
    let lease = match store
        .acquire_executor_lease(AcquireScheduleExecutorLeaseRequest {
            owner_id: "expiry-row".into(),
            lease_duration: Duration::seconds(60),
        })
        .await
        .expect("the store answers the lease request")
    {
        AcquireScheduleExecutorLeaseOutcome::Acquired(lease) => lease,
        AcquireScheduleExecutorLeaseOutcome::Busy { .. } => panic!("the firing lease is taken"),
    };
    store
        .claim_due_occurrences(
            &lease,
            ClaimDueRequest {
                owner_id: lease.owner_id().to_string(),
                limit: 64,
                lease_duration: Duration::seconds(60),
            },
        )
        .await
        .expect("the claim scan runs");
}

/// The schedule's occurrences due at or before `until_utc`, in due order.
async fn due_until(
    service: &ScheduleService,
    schedule_id: &ScheduleId,
    until_utc: DateTime<Utc>,
) -> Vec<Occurrence> {
    let mut occurrences: Vec<Occurrence> = service
        .list_occurrences(schedule_id)
        .await
        .expect("the occurrences read")
        .into_iter()
        .filter(|occurrence| occurrence.due_at_utc <= until_utc)
        .collect();
    occurrences.sort_by_key(|occurrence| occurrence.due_at_utc);
    occurrences
}

fn schedule_id_of(answer: &Value) -> ScheduleId {
    serde_json::from_value(answer["schedule_id"].clone())
        .expect("the tool answers the schedule's id")
}

#[tokio::test]
async fn a_schedule_past_its_expiry_fires_nothing_and_ends_typed() {
    let now_utc = Utc::now().trunc_subsecs(0);
    let first_due_utc = now_utc - Duration::seconds(50);
    let last_due_utc = first_due_utc + Duration::seconds(30);
    // Between the second and the third due time, and already past.
    let expires_at_utc = first_due_utc + Duration::seconds(15);

    // CONTROL: the same schedule without an expiry fires for all four due times.
    let control = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
    let created = tool(
        &control,
        "meerkat_schedule_create",
        serde_json::to_value(four_due_already(first_due_utc)).expect("the request encodes"),
    )
    .await;
    let control_id = schedule_id_of(&created);
    claim_scan(&control).await;
    let claimed: Vec<_> = due_until(&control, &control_id, last_due_utc)
        .await
        .into_iter()
        .map(|occurrence| occurrence.phase)
        .collect();
    assert_eq!(
        claimed,
        vec![OccurrencePhase::Claimed; 4],
        "control: without an expiry the scan claims the four due occurrences"
    );

    // THE ROW: the same schedule with an expiry between its second and third due time.
    let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
    let mut request =
        serde_json::to_value(four_due_already(first_due_utc)).expect("the request encodes");
    request["expires_at_utc"] = json!(expires_at_utc);
    let created = tool(&service, "meerkat_schedule_create", request).await;
    let schedule_id = schedule_id_of(&created);
    let by_id = json!({ "schedule_id": created["schedule_id"] });

    let mut red: Vec<String> = Vec::new();
    let answered = |answer: &Value| -> Option<DateTime<Utc>> {
        serde_json::from_value(answer["expires_at_utc"].clone()).ok()
    };
    if answered(&created) != Some(expires_at_utc) {
        red.push(format!(
            "create answers expires_at_utc {} and not the expiry it was given",
            created["expires_at_utc"]
        ));
    }
    let read = tool(&service, "meerkat_schedule_get", by_id.clone()).await;
    if answered(&read) != Some(expires_at_utc) {
        red.push(format!(
            "get answers expires_at_utc {} and not the schedule's expiry",
            read["expires_at_utc"]
        ));
    }

    claim_scan(&service).await;
    let after_scan = due_until(&service, &schedule_id, last_due_utc).await;
    let fired_before: Vec<_> = after_scan
        .iter()
        .filter(|occurrence| occurrence.due_at_utc <= expires_at_utc)
        .map(|occurrence| occurrence.phase)
        .collect();
    assert_eq!(
        fired_before,
        vec![OccurrencePhase::Claimed; 2],
        "the two occurrences due before the expiry fire as before"
    );
    let live_after: Vec<_> = after_scan
        .iter()
        .filter(|occurrence| occurrence.due_at_utc > expires_at_utc)
        .filter(|occurrence| {
            matches!(
                occurrence.phase,
                OccurrencePhase::Pending
                    | OccurrencePhase::Claimed
                    | OccurrencePhase::Dispatching
                    | OccurrencePhase::AwaitingCompletion
                    | OccurrencePhase::Completed
            )
        })
        .map(|occurrence| format!("{:?} due {}", occurrence.phase, occurrence.due_at_utc))
        .collect();
    if !live_after.is_empty() {
        red.push(format!(
            "{} occurrence(s) due after the expiry can fire or fired: {live_after:?}",
            live_after.len()
        ));
    }

    // A refill past the expiry plans nothing and the schedule reads its typed end.
    let planned = service
        .refill_horizon(&schedule_id)
        .await
        .expect("the refill runs");
    if !planned.is_empty() {
        red.push(format!(
            "a refill past the expiry planned {} more occurrence(s)",
            planned.len()
        ));
    }
    let ended = tool(&service, "meerkat_schedule_get", by_id).await;
    let ended_at_utc: Option<DateTime<Utc>> =
        serde_json::from_value(ended["ended"]["at_utc"].clone()).ok();
    if ended["ended"]["reason"] != json!("expired")
        || ended_at_utc.is_none_or(|at_utc| at_utc < expires_at_utc)
    {
        red.push(format!(
            "past its expiry the schedule reads ended {} and not the reason expired with the time it ended",
            ended["ended"]
        ));
    }
    // The end is a fact beside the phase: the phase's values are as before.
    assert_eq!(
        ended["phase"],
        json!("active"),
        "an expired schedule keeps its phase"
    );

    assert!(
        red.is_empty(),
        "a schedule's expiry is not kept: {}",
        red.join("; ")
    );
}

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

/// An expiry that is still ahead, through a schedule host's ticks. The
/// schedule is due every second and expires two and a half seconds after its
/// first due time. Its host ticks until well past the expiry: every due time
/// at or before the expiry fires, none after it is ever planned, and the
/// schedule then reads its end, `expired`, at a time at or after the expiry,
/// with its phase unchanged. Nothing visits it again.
#[tokio::test]
async fn a_schedule_fires_up_to_its_expiry_and_then_ends_expired() {
    let store = Arc::new(MemoryScheduleStore::default()) as Arc<dyn ScheduleStore>;
    let service = ScheduleService::new(store.clone());
    let driver = ScheduleDriver::new(
        service.clone(),
        store.clone(),
        Arc::new(ReadyProbe),
        Arc::new(CompletingDelivery),
        "expiry-row-driver",
        ScheduleDriverConfig::default(),
    );
    let first_due_utc = (Utc::now() + Duration::milliseconds(1200)).trunc_subsecs(3);
    let expires_at_utc = first_due_utc + Duration::milliseconds(2500);
    let mut request = serde_json::to_value(CreateScheduleRequest {
        trigger: TriggerSpec::Interval(IntervalTriggerSpec {
            start_at_utc: first_due_utc,
            every_seconds: 1,
            end_at_utc: None,
        }),
        ..four_due_already(first_due_utc)
    })
    .expect("the request encodes");
    request["expires_at_utc"] = json!(expires_at_utc);
    let created = tool(&service, "meerkat_schedule_create", request).await;
    let schedule_id = schedule_id_of(&created);
    assert!(
        created["ended"].is_null(),
        "a schedule whose expiry is ahead has not ended"
    );

    // Tick every 200 ms until one and a half seconds past the expiry.
    while Utc::now() < expires_at_utc + Duration::milliseconds(1500) {
        driver.tick_once().await.expect("the tick runs");
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }

    let all = due_until(&service, &schedule_id, Utc::now() + Duration::days(1)).await;
    let dues: Vec<DateTime<Utc>> = all.iter().map(|occurrence| occurrence.due_at_utc).collect();
    assert_eq!(
        dues,
        [
            first_due_utc,
            first_due_utc + Duration::seconds(1),
            first_due_utc + Duration::seconds(2),
        ],
        "the three due times at or before the expiry are planned, and none after it"
    );
    assert!(
        all.iter().all(|occurrence| occurrence.attempt_count == 1),
        "each of them fired once: {:?}",
        all.iter()
            .map(|occurrence| (
                occurrence.due_at_utc,
                occurrence.phase,
                occurrence.attempt_count
            ))
            .collect::<Vec<_>>()
    );

    let schedule: Schedule = service.get(&schedule_id).await.expect("the schedule reads");
    let ended = schedule
        .ended()
        .expect("past its expiry the schedule has ended");
    assert_eq!(ended.reason, ScheduleEndReason::Expired);
    assert!(ended.at_utc >= expires_at_utc);
    assert_eq!(schedule.expires_at_utc(), Some(expires_at_utc));
    let read = tool(
        &service,
        "meerkat_schedule_get",
        json!({ "schedule_id": created["schedule_id"] }),
    )
    .await;
    assert_eq!(read["ended"]["reason"], json!("expired"));
    assert_eq!(read["phase"], json!("active"));
    let listed = tool(&service, "meerkat_schedule_list", json!({})).await;
    assert_eq!(listed["schedules"][0]["ended"]["reason"], json!("expired"));
    assert_eq!(
        listed["schedules"][0]["expires_at_utc"],
        json!(expires_at_utc)
    );

    // The ended schedule asks for no further visit.
    assert!(
        store
            .read_due_refill_candidates(32)
            .await
            .expect("the refill candidates read")
            .candidates
            .is_empty(),
        "an expired schedule is not offered for planning again"
    );
}

/// An update sets, moves and removes the expiry, typed. Each change is a new
/// revision: the pending occurrences of the old revision are superseded and
/// the schedule is planned again inside the new bound. Leaving the member
/// out keeps the expiry, and a value that is no time is refused, not dropped.
#[tokio::test]
async fn an_update_sets_moves_and_removes_the_expiry() {
    let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
    let first_due_utc = (Utc::now() + Duration::seconds(100)).trunc_subsecs(0);
    let created = tool(
        &service,
        "meerkat_schedule_create",
        serde_json::to_value(four_due_already(first_due_utc)).expect("the request encodes"),
    )
    .await;
    let schedule_id = schedule_id_of(&created);
    assert!(created["expires_at_utc"].is_null());
    let pending_dues = |occurrences: Vec<Occurrence>| -> Vec<DateTime<Utc>> {
        occurrences
            .into_iter()
            .filter(|occurrence| occurrence.phase == OccurrencePhase::Pending)
            .map(|occurrence| occurrence.due_at_utc)
            .collect()
    };
    let far_utc = Utc::now() + Duration::days(1);
    assert_eq!(
        pending_dues(due_until(&service, &schedule_id, far_utc).await).len(),
        4,
        "without an expiry the whole horizon of four is planned"
    );

    // SET: between the second and the third due time.
    let expires_at_utc = first_due_utc + Duration::seconds(15);
    let set = tool(
        &service,
        "meerkat_schedule_update",
        json!({ "schedule_id": created["schedule_id"], "expires_at_utc": expires_at_utc }),
    )
    .await;
    assert_eq!(set["expires_at_utc"], json!(expires_at_utc));
    assert_ne!(
        set["revision"], created["revision"],
        "setting the expiry is a new revision"
    );
    assert_eq!(
        pending_dues(due_until(&service, &schedule_id, far_utc).await),
        [first_due_utc, first_due_utc + Duration::seconds(10)],
        "only the due times at or before the expiry are pending"
    );

    // KEEP: an update that leaves the member out keeps the expiry and, with
    // nothing else changed, the revision.
    let kept = tool(
        &service,
        "meerkat_schedule_update",
        json!({ "schedule_id": created["schedule_id"], "name": "renamed" }),
    )
    .await;
    assert_eq!(kept["expires_at_utc"], json!(expires_at_utc));
    assert_eq!(kept["revision"], set["revision"]);

    // MOVE: past the third due time.
    let moved_utc = first_due_utc + Duration::seconds(25);
    let moved = tool(
        &service,
        "meerkat_schedule_update",
        json!({ "schedule_id": created["schedule_id"], "expires_at_utc": moved_utc }),
    )
    .await;
    assert_eq!(moved["expires_at_utc"], json!(moved_utc));
    assert_eq!(
        pending_dues(due_until(&service, &schedule_id, far_utc).await).len(),
        3
    );

    // REFUSED: a value that is no time changes nothing.
    let refused = handle_schedule_tools_call(
        &service,
        "meerkat_schedule_update",
        &json!({ "schedule_id": created["schedule_id"], "expires_at_utc": "tomorrow" }),
    )
    .await
    .expect_err("an expiry that is no time is refused");
    assert!(
        format!("{refused:?}").contains("expires_at_utc"),
        "{refused:?}"
    );
    let after_refusal = tool(
        &service,
        "meerkat_schedule_get",
        json!({ "schedule_id": created["schedule_id"] }),
    )
    .await;
    assert_eq!(after_refusal["expires_at_utc"], json!(moved_utc));
    assert_eq!(after_refusal["revision"], moved["revision"]);

    // REMOVE: null.
    let removed = tool(
        &service,
        "meerkat_schedule_update",
        json!({ "schedule_id": created["schedule_id"], "expires_at_utc": null }),
    )
    .await;
    assert!(removed["expires_at_utc"].is_null());
    assert_ne!(removed["revision"], moved["revision"]);
    assert_eq!(
        pending_dues(due_until(&service, &schedule_id, far_utc).await).len(),
        4,
        "without the expiry the whole horizon is planned again"
    );
}

/// What is stored stays readable by a release that does not know the expiry:
/// with the new members dropped from the stored machine state, a schedule
/// that carries an expiry, and one that has ended as expired, read as
/// schedules that do not expire and have not ended. That reader fires such a
/// schedule past its expiry, as it would any schedule.
#[tokio::test]
async fn a_stored_schedule_reads_whole_without_the_expiry_members() {
    let now_utc = Utc::now().trunc_subsecs(0);
    let first_due_utc = now_utc - Duration::seconds(50);
    let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
    let mut request =
        serde_json::to_value(four_due_already(first_due_utc)).expect("the request encodes");
    request["expires_at_utc"] = json!(first_due_utc + Duration::seconds(15));
    let created = tool(&service, "meerkat_schedule_create", request).await;
    let schedule_id = schedule_id_of(&created);
    let without_the_expiry = |schedule: &Schedule| -> Schedule {
        let mut stored = serde_json::to_value(schedule).expect("a schedule encodes");
        let machine = stored["machine_state"]
            .as_object_mut()
            .expect("a stored schedule holds its machine state");
        machine.remove("expires_at_utc_ms");
        machine.remove("ended_reason");
        machine.remove("ended_at_utc_ms");
        serde_json::from_value(stored).expect("the schedule reads without the new members")
    };

    let carrying = service.get(&schedule_id).await.expect("the schedule reads");
    let stored = serde_json::to_value(&carrying).expect("a schedule encodes");
    assert!(stored["machine_state"]["expires_at_utc_ms"].is_u64());
    assert!(
        stored.get("expires_at_utc").is_none(),
        "the schedule document gains no member of its own"
    );
    let read = without_the_expiry(&carrying);
    assert_eq!(read.expires_at_utc(), None);
    assert_eq!(read.ended(), None);

    claim_scan(&service).await;
    let _planned = service
        .refill_horizon(&schedule_id)
        .await
        .expect("the refill runs");
    let ended = service.get(&schedule_id).await.expect("the schedule reads");
    assert_eq!(
        ended.ended().map(|ended| ended.reason),
        Some(ScheduleEndReason::Expired)
    );
    let read = without_the_expiry(&ended);
    assert_eq!(read.ended(), None);
    assert_eq!(read.phase, ended.phase);
    assert_eq!(read.revision, ended.revision);

    // A schedule without an expiry stores no such member at all.
    let plain = tool(
        &service,
        "meerkat_schedule_create",
        serde_json::to_value(four_due_already(first_due_utc)).expect("the request encodes"),
    )
    .await;
    let plain = service
        .get(&schedule_id_of(&plain))
        .await
        .expect("the schedule reads");
    let stored = serde_json::to_value(&plain).expect("a schedule encodes");
    assert!(stored["machine_state"].get("expires_at_utc_ms").is_none());
}

/// What a rewrite by an earlier release loses. A release that does not know
/// the expiry and the overdue choice reads a stored schedule into the
/// members it knows and writes those back; it rewrites a schedule whenever
/// it plans it. The members 0.9.19 holds in a schedule's machine state are
/// listed here as that release declares them (its stored mirror of the
/// machine state). Such a rewrite loses exactly the expiry and the choice.
/// The rewritten document reads here as the same schedule in every other
/// member: one that does not expire and fires each overdue occurrence.
#[tokio::test]
async fn a_rewrite_by_an_earlier_release_loses_the_expiry_and_the_choice_and_nothing_else() {
    const MACHINE_STATE_MEMBERS_OF_0_9_19: [&str; 16] = [
        "machine",
        "schema_version",
        "schedule_id",
        "lifecycle_phase",
        "revision",
        "trigger_key",
        "target_binding_key",
        "misfire_policy",
        "overlap_policy",
        "missing_target_policy",
        "planning_horizon_days",
        "planning_horizon_occurrences",
        "planning_cursor_utc_ms",
        "next_occurrence_ordinal",
        "superseded_ack_ids",
        "paused_for_target",
    ];
    let now_utc = Utc::now().trunc_subsecs(0);
    let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
    let mut request = serde_json::to_value(four_due_already(now_utc + Duration::seconds(50)))
        .expect("the request encodes");
    request["misfire_policy"] = json!({ "type": "catch_up_within", "window_seconds": 3600 });
    request["expires_at_utc"] = json!(now_utc + Duration::days(2));
    request["overdue"] = json!("latest_only");
    let created = tool(&service, "meerkat_schedule_create", request).await;
    let stored_schedule = service
        .get(&schedule_id_of(&created))
        .await
        .expect("the schedule reads");
    assert!(stored_schedule.expires_at_utc().is_some());
    assert!(stored_schedule.overdue().is_latest_only());
    let stored = serde_json::to_value(&stored_schedule).expect("a schedule encodes");
    // The stored document, for a run of the same rewrite by the released
    // code itself.
    println!("STORED_SCHEDULE_JSON={stored}");

    // The rewrite: the machine state reduced to the members 0.9.19 holds.
    // The schedule document has no member of its own beyond the released
    // ones, so nothing else is touched.
    let mut rewritten = stored.clone();
    let machine = rewritten["machine_state"]
        .as_object_mut()
        .expect("a stored schedule holds its machine state");
    let mut lost: Vec<String> = machine
        .keys()
        .filter(|member| !MACHINE_STATE_MEMBERS_OF_0_9_19.contains(&member.as_str()))
        .cloned()
        .collect();
    lost.sort();
    machine.retain(|member, _| MACHINE_STATE_MEMBERS_OF_0_9_19.contains(&member.as_str()));
    assert_eq!(
        lost,
        ["expires_at_utc_ms", "overdue_latest_only"],
        "the rewrite loses the expiry and the choice, and nothing else"
    );

    // The rewritten document reads here, and what it reads is the stored
    // schedule without those two facts: every other member is the same.
    let read: Schedule = serde_json::from_value(rewritten).expect("the rewritten schedule reads");
    assert_eq!(read.expires_at_utc(), None);
    assert!(!read.overdue().is_latest_only());
    assert_eq!(read.ended(), None);
    let mut expected = stored;
    let machine = expected["machine_state"]
        .as_object_mut()
        .expect("a stored schedule holds its machine state");
    for member in &lost {
        machine.remove(member);
    }
    assert_eq!(
        serde_json::to_value(&read).expect("a schedule encodes"),
        expected,
        "the schedule is otherwise intact"
    );
}
