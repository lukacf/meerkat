//! Latest wins among overdue occurrences, as a choice of the schedule's
//! definition beside its misfire policy.
//!
//! After an outage several occurrences of one schedule and revision can be
//! overdue at once and all still inside the catch-up window. Under
//! `catch_up_within` each one fires, as before. With `"overdue":
//! "latest_only"` beside that policy only the newest due one fires: every
//! older one that is still pending and was never claimed ends superseded and
//! names the occurrence that replaced it. This is supersession by a later
//! due time, not by an age bound: lateness past the window is still a
//! misfire. The misfire policy itself is the released type, unchanged: the
//! choice is held by the schedule authority and read through an accessor.
//!
//! The rows write the schedule through the agent's own schedule tool, run
//! the store's claim scan (what a schedule host runs to find due work) and
//! read the occurrences back through the tool. A schedule that is created
//! under the choice plans from the newest due time that has passed, so the
//! stale occurrences of a scene are committed as a planner would have
//! committed them before an outage. The outage itself, through a schedule
//! host's ticks, is a row of the driver.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::sync::Arc;

use chrono::{DateTime, Duration, SubsecRound, Utc};
use meerkat_core::{ContentInput, SessionId};
use meerkat_schedule::{
    AcquireScheduleExecutorLeaseOutcome, AcquireScheduleExecutorLeaseRequest, AdmissionEvidence,
    ClaimDueRequest, CreateScheduleRequest, IntervalTriggerSpec, MemoryScheduleStore,
    MisfirePolicy, MissingTargetPolicy, Occurrence, OccurrenceLifecycleInput, OccurrenceOrdinal,
    OccurrencePhase, OverdueCatchUp, OverlapPolicy, Schedule, ScheduleDefinitionOptions,
    ScheduleId, ScheduleService, ScheduledSessionAction, SessionTargetBinding, TargetBinding,
    TriggerSpec, UpdateScheduleRequest, handle_schedule_tools_call,
};
use serde_json::{Value, json};

/// The create request of a schedule every ten seconds whose first due time
/// is `first_due_utc`, with a horizon of four.
fn every_ten_seconds_request(first_due_utc: DateTime<Utc>) -> CreateScheduleRequest {
    CreateScheduleRequest {
        name: Some("overdue".into()),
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
        misfire_policy: MisfirePolicy::Skip,
        overlap_policy: OverlapPolicy::AllowConcurrent,
        missing_target_policy: MissingTargetPolicy::MarkMisfired,
        labels: BTreeMap::new(),
        planning_horizon_days: Some(1),
        planning_horizon_occurrences: Some(4),
    }
}

/// The same schedule as a call of the create tool. The misfire policy is
/// given as the tool takes it.
fn every_ten_seconds(first_due_utc: DateTime<Utc>, misfire_policy: Value) -> Value {
    let mut call = serde_json::to_value(every_ten_seconds_request(first_due_utc))
        .expect("the request encodes");
    call["misfire_policy"] = misfire_policy;
    call
}

/// The catch-up policy, as released.
fn catch_up(window_seconds: u64) -> Value {
    json!({ "type": "catch_up_within", "window_seconds": window_seconds })
}

/// The call, naming the newest only beside its misfire policy.
fn latest_only(mut call: Value) -> Value {
    call["overdue"] = json!("latest_only");
    call
}

async fn tool(service: &ScheduleService, name: &str, arguments: Value) -> Value {
    handle_schedule_tools_call(service, name, &arguments)
        .await
        .unwrap_or_else(|error| panic!("{name} was refused: {error:?}"))
}

fn schedule_id_of(created: &Value) -> ScheduleId {
    serde_json::from_value(created["schedule_id"].clone())
        .expect("the tool answers the schedule's id")
}

/// Commit occurrences of the schedule for `dues`, as its planner would have
/// before an outage.
async fn planned_before_an_outage(
    service: &ScheduleService,
    created: &Value,
    dues: &[DateTime<Utc>],
) {
    let schedule = service
        .get(&schedule_id_of(created))
        .await
        .expect("the schedule reads");
    for (index, due_at_utc) in dues.iter().enumerate() {
        let ordinal = OccurrenceOrdinal(1000 + u64::try_from(index).expect("a small index"));
        let write = Occurrence::planned_write_from_schedule(&schedule, ordinal, *due_at_utc)
            .expect("the occurrence authority plans the occurrence");
        let _commit = service
            .store()
            .commit_occurrence_write(write)
            .await
            .expect("the store commits the planned occurrence");
    }
}

/// One claim scan under a firing lease of the store, as a schedule host runs it.
async fn claim_scan(service: &ScheduleService) {
    claim_scan_with_limit(service, 64).await;
}

/// The same scan with a claim limit. An end for a later occurrence is no
/// claim, so the limit does not count it.
async fn claim_scan_with_limit(service: &ScheduleService, limit: usize) {
    let store = service.store();
    let lease = match store
        .acquire_executor_lease(AcquireScheduleExecutorLeaseRequest {
            owner_id: "latest-wins-row".into(),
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
                limit,
                lease_duration: Duration::seconds(60),
            },
        )
        .await
        .expect("the claim scan runs");
    store
        .release_executor_lease(lease)
        .await
        .expect("the firing lease is given back");
}

/// The schedule's occurrences due at or before `until_utc`, as the tool
/// answers them whole, in due order.
async fn rows_until(
    service: &ScheduleService,
    created: &Value,
    until_utc: DateTime<Utc>,
) -> Vec<Value> {
    let answer = tool(
        service,
        "meerkat_schedule_occurrences",
        json!({
            "schedule_id": created["schedule_id"],
            "due_before_utc": until_utc,
            "view": "full",
        }),
    )
    .await;
    answer["occurrences"]
        .as_array()
        .expect("the tool answers a list of occurrences")
        .clone()
}

fn phases(rows: &[Value]) -> Vec<&str> {
    rows.iter()
        .map(|row| row["phase"].as_str().expect("an occurrence has a phase"))
        .collect()
}

/// The scene: the schedule's due times run every ten seconds from fifty
/// seconds ago to now. Returns the first of them and the newest that has
/// passed.
fn scene() -> (DateTime<Utc>, DateTime<Utc>) {
    let newest_passed_utc = Utc::now().trunc_subsecs(0);
    (newest_passed_utc - Duration::seconds(50), newest_passed_utc)
}

#[tokio::test]
async fn the_newest_overdue_occurrence_fires_and_the_older_pending_ones_end_superseded_by_it() {
    let (first_due_utc, newest_passed_utc) = scene();
    let stale: Vec<DateTime<Utc>> = (0..4)
        .map(|step| first_due_utc + Duration::seconds(10 * step))
        .collect();

    // CONTROL: the catch-up policy without the choice plans the passed due
    // times in order and fires for each one it planned.
    let control = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
    let created = tool(
        &control,
        "meerkat_schedule_create",
        every_ten_seconds(first_due_utc, catch_up(3600)),
    )
    .await;
    assert!(
        created.get("overdue").is_none(),
        "a schedule that fires each overdue occurrence answers as it always did"
    );
    claim_scan(&control).await;
    let fired = rows_until(&control, &created, newest_passed_utc).await;
    assert_eq!(
        phases(&fired),
        ["claimed"; 4],
        "control: without the choice the scan claims each overdue occurrence it planned"
    );

    // THE ROW: the same schedule, catching up for the latest only.
    let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
    let created = tool(
        &service,
        "meerkat_schedule_create",
        latest_only(every_ten_seconds(first_due_utc, catch_up(3600))),
    )
    .await;
    assert_eq!(
        created["overdue"],
        json!("latest_only"),
        "create answers the choice it was given"
    );
    assert_eq!(
        created["misfire_policy"],
        catch_up(3600),
        "and the misfire policy as released: the choice is beside it, not in it"
    );
    // Planning starts at the newest due time that has passed: the five
    // older due times of the scene are never planned.
    let planned = rows_until(&service, &created, newest_passed_utc).await;
    assert_eq!(
        planned
            .iter()
            .map(|row| row["due_at_utc"].clone())
            .collect::<Vec<_>>(),
        [json!(newest_passed_utc)],
        "a schedule created under the choice plans the newest passed due time and no older one"
    );
    assert!(
        planned[0]["missed_due_times"].is_null(),
        "a schedule's first plan stands for no missed due time: the schedule did not exist before"
    );

    planned_before_an_outage(&service, &created, &stale).await;
    claim_scan(&service).await;

    let rows = rows_until(&service, &created, newest_passed_utc).await;
    assert_eq!(
        phases(&rows),
        [
            "superseded",
            "superseded",
            "superseded",
            "superseded",
            "claimed"
        ],
        "each stale occurrence ends superseded and the newest fires"
    );
    let newest = &rows[4];
    for older in &rows[..4] {
        assert_eq!(
            older["superseded_by_occurrence"], newest["occurrence_id"],
            "a stale occurrence names the newest as what replaced it"
        );
        // It also records the revision it ended under, its own, so that a
        // reader that does not know the member above reads a well-formed
        // superseded occurrence.
        assert_eq!(older["superseded_by_revision"], created["revision"]);
        assert_eq!(older["attempt_count"], json!(0));
    }
    assert!(newest["superseded_by_occurrence"].is_null());
    assert_eq!(
        newest["missed_due_times"],
        json!(4),
        "the fired occurrence says how many due times its wake replaces: the four that ended for it"
    );
    for older in &rows[..4] {
        assert!(
            older["missed_due_times"].is_null(),
            "an occurrence that ended for a later one stands for none itself here"
        );
    }
}

/// The number of due times a wake replaces is the occurrence authority's to
/// admit, with the first claim: it refuses zero, a number below what the
/// occurrence already stands for, a number on an occurrence that was claimed
/// before, and a number on an occurrence of a schedule that fires each. A
/// claim without a number is the released claim and leaves the count as it
/// is. (How a store counts, also over occurrences that ended for one that
/// itself ended for a later one, is a row of the schedule host's ticks.)
#[tokio::test]
async fn the_count_of_what_a_wake_replaces_is_admitted_with_the_first_claim_only() {
    let (_, newest_passed_utc) = scene();
    let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
    let created = tool(
        &service,
        "meerkat_schedule_create",
        latest_only(every_ten_seconds(
            newest_passed_utc + Duration::seconds(3600),
            catch_up(3600),
        )),
    )
    .await;
    let schedule = service
        .get(&schedule_id_of(&created))
        .await
        .expect("the schedule reads");
    let claim = |occurrence: &Occurrence, replaced: Option<u64>| {
        occurrence.clone().claim_standing_for(
            "row".into(),
            Utc::now(),
            Utc::now() + Duration::seconds(60),
            uuid::Uuid::now_v7(),
            AdmissionEvidence::None,
            replaced,
        )
    };
    let fresh = Occurrence::planned_standing_for(
        &schedule,
        OccurrenceOrdinal(1003),
        newest_passed_utc - Duration::seconds(5),
        Some(3),
    )
    .expect("the occurrence authority plans the occurrence");
    assert!(claim(&fresh, Some(0)).is_err(), "zero is refused");
    assert!(
        claim(&fresh, Some(2)).is_err(),
        "a count below what the occurrence stands for is refused"
    );
    let claimed = claim(&fresh, Some(5)).expect("a first claim admits the count");
    assert_eq!(claimed.occurrence().missed_due_times(), Some(5));
    let kept = claim(&fresh, None).expect("a claim without a count is a claim");
    assert_eq!(kept.occurrence().missed_due_times(), Some(3));
    // Claimed, given back before its dispatch could start, and claimed
    // again: the second claim is not the first, and takes no count.
    let given_back = claimed
        .occurrence()
        .clone()
        .apply(OccurrenceLifecycleInput::ReleaseClaimBeforeDispatch {
            admission_evidence: AdmissionEvidence::None,
            at_utc: Utc::now(),
        })
        .expect("the claim is given back")
        .occurrence()
        .clone();
    assert_eq!(given_back.phase, OccurrencePhase::Pending);
    assert!(
        claim(&given_back, Some(9)).is_err(),
        "a count on an occurrence that was claimed before is refused"
    );
    let again = claim(&given_back, None).expect("a second claim without a count is a claim");
    assert_eq!(
        again.occurrence().missed_due_times(),
        Some(5),
        "the count the first claim admitted stays"
    );

    let plain = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
    let plain_created = tool(
        &plain,
        "meerkat_schedule_create",
        every_ten_seconds(newest_passed_utc - Duration::seconds(10), catch_up(3600)),
    )
    .await;
    let each = stored_until(&plain, &plain_created, newest_passed_utc).await;
    assert!(
        claim(&each[0], Some(1)).is_err(),
        "a count is refused where the schedule fires each overdue occurrence"
    );
    claim_scan(&plain).await;
    let fired = rows_until(&plain, &plain_created, newest_passed_utc).await;
    assert!(
        fired.iter().all(|row| row["missed_due_times"].is_null()),
        "an occurrence of a schedule that fires each carries no count"
    );
}

/// Drop every member this change adds from a stored document, as a reader
/// that does not know them does.
fn without_the_new_members(mut stored: Value) -> Value {
    if let Some(occurrence) = stored.as_object_mut() {
        occurrence.remove("superseded_by_occurrence");
        occurrence.remove("missed_due_times");
    }
    if let Some(machine) = stored["machine_state"].as_object_mut() {
        machine.remove("overdue_latest_only");
        machine.remove("superseded_by_occurrence");
        machine.remove("missed_due_times");
    }
    stored
}

async fn stored_until(
    service: &ScheduleService,
    created: &Value,
    until_utc: DateTime<Utc>,
) -> Vec<Occurrence> {
    let mut occurrences: Vec<Occurrence> = service
        .list_occurrences(&schedule_id_of(created))
        .await
        .expect("the occurrences read")
        .into_iter()
        .filter(|occurrence| occurrence.due_at_utc <= until_utc)
        .collect();
    occurrences.sort_by_key(|occurrence| occurrence.due_at_utc);
    occurrences
}

/// What is stored stays readable by a release that does not know the choice:
/// with the new members dropped, a pending occurrence planned under latest
/// only reads as one planned under plain catch-up, and an occurrence that
/// ended for a later one reads as a well-formed superseded occurrence that
/// records a revision. The stored misfire policy and the policy key the
/// machine holds are the released policy's, which is why the first reading
/// holds. An occurrence of a schedule that fires each stores none of the new
/// members.
#[tokio::test]
async fn stored_occurrences_read_whole_without_the_new_members() {
    let (first_due_utc, newest_passed_utc) = scene();
    let plain = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
    let plain_created = tool(
        &plain,
        "meerkat_schedule_create",
        every_ten_seconds(first_due_utc, catch_up(3600)),
    )
    .await;
    let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
    let created = tool(
        &service,
        "meerkat_schedule_create",
        latest_only(every_ten_seconds(first_due_utc, catch_up(3600))),
    )
    .await;
    planned_before_an_outage(
        &service,
        &created,
        &[first_due_utc, first_due_utc + Duration::seconds(10)],
    )
    .await;

    // An occurrence of a schedule that fires each stores none of the new members.
    let plain_stored =
        serde_json::to_value(&stored_until(&plain, &plain_created, newest_passed_utc).await[0])
            .expect("an occurrence encodes");
    for member in [
        "overdue_latest_only",
        "superseded_by_occurrence",
        "missed_due_times",
    ] {
        assert!(
            plain_stored["machine_state"].get(member).is_none(),
            "an occurrence of a schedule that fires each stores no {member}"
        );
    }
    // Pending, planned under the choice: the stored policy and the machine's
    // policy key are the plain policy's.
    let plain_key = plain_stored["machine_state"]["misfire_policy_key"].clone();
    let pending = stored_until(&service, &created, newest_passed_utc).await;
    assert_eq!(
        pending.len(),
        3,
        "two stale occurrences and the newest passed one"
    );
    for occurrence in &pending {
        let stored = serde_json::to_value(occurrence).expect("an occurrence encodes");
        assert_eq!(stored["machine_state"]["overdue_latest_only"], json!(true));
        assert_eq!(
            stored["machine_state"]["misfire_policy_key"], plain_key,
            "the machine's policy key is the released policy's"
        );
        assert_eq!(
            stored["misfire_policy"],
            catch_up(3600),
            "the stored policy is the released policy's"
        );
        assert_eq!(occurrence.overdue(), OverdueCatchUp::LatestOnly);
        let read: Occurrence = serde_json::from_value(without_the_new_members(stored))
            .expect("a pending occurrence reads without the new members");
        assert_eq!(
            read.overdue(),
            OverdueCatchUp::Each,
            "without the member the occurrence reads as one of plain catch-up"
        );
        assert!(matches!(read.classify_terminality(), Ok(false)));
    }

    // Ended for a later one: superseded, with a revision, and terminal for that reader.
    claim_scan(&service).await;
    let ended = stored_until(&service, &created, newest_passed_utc).await;
    for occurrence in &ended[..2] {
        let stored = serde_json::to_value(occurrence).expect("an occurrence encodes");
        let read: Occurrence = serde_json::from_value(without_the_new_members(stored))
            .expect("an occurrence that ended for a later one reads without the new members");
        assert_eq!(read.phase, OccurrencePhase::Superseded);
        assert_eq!(read.superseded_by_revision, Some(read.schedule_revision));
        assert_eq!(read.superseded_by_occurrence(), None);
        assert!(matches!(read.classify_terminality(), Ok(true)));
    }

    // An occurrence that stands for due times that were never planned
    // carries their count in its machine state, where the occurrence reads
    // it from; the occurrence document gains no member of its own. A reader
    // that does not know the member reads the occurrence whole.
    let schedule = service
        .get(&schedule_id_of(&created))
        .await
        .expect("the schedule reads");
    let standing = Occurrence::planned_standing_for(
        &schedule,
        OccurrenceOrdinal(2000),
        newest_passed_utc + Duration::seconds(600),
        Some(3),
    )
    .expect("the occurrence authority admits the count under latest only");
    assert_eq!(standing.missed_due_times(), Some(3));
    let stored = serde_json::to_value(&standing).expect("an occurrence encodes");
    assert_eq!(stored["machine_state"]["missed_due_times"], json!(3));
    assert!(stored.get("missed_due_times").is_none());
    let reread: Occurrence =
        serde_json::from_value(stored.clone()).expect("the stored occurrence reads");
    assert_eq!(reread.missed_due_times(), Some(3));
    let read: Occurrence = serde_json::from_value(without_the_new_members(stored))
        .expect("an occurrence that stands for missed due times reads without the new members");
    assert_eq!(read.missed_due_times(), None);
    assert!(matches!(read.classify_terminality(), Ok(false)));
    // An occurrence that stands for none writes no member at all.
    let ordinary = serde_json::to_value(&pending[0]).expect("an occurrence encodes");
    assert!(ordinary["machine_state"].get("missed_due_times").is_none());

    // The count is the occurrence authority's to admit: it refuses zero,
    // and a count on an occurrence whose schedule fires each overdue one.
    assert!(
        Occurrence::planned_standing_for(
            &schedule,
            OccurrenceOrdinal(2001),
            newest_passed_utc + Duration::seconds(610),
            Some(0),
        )
        .is_err(),
        "a count of zero is refused: none is said by leaving the member out"
    );
    let plain_schedule = plain
        .get(&schedule_id_of(&plain_created))
        .await
        .expect("the schedule reads");
    assert!(
        Occurrence::planned_standing_for(
            &plain_schedule,
            OccurrenceOrdinal(2002),
            newest_passed_utc + Duration::seconds(620),
            Some(2),
        )
        .is_err(),
        "a count is refused where the schedule does not catch up for the latest only"
    );
}

/// The choice is a member of the definition beside the misfire policy, and
/// the schedule authority admits the newest only beside a policy that catches
/// up. A write that names it beside a policy that cannot carry it is refused,
/// typed, and nothing is stored: it is not dropped on the way in. An update
/// that names no choice keeps the one the schedule has, and gives it up with
/// a policy that cannot carry it.
#[tokio::test]
async fn the_newest_only_is_refused_beside_a_policy_that_cannot_carry_it() {
    let (first_due_utc, _) = scene();
    let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
    let refused = handle_schedule_tools_call(
        &service,
        "meerkat_schedule_create",
        &latest_only(every_ten_seconds(first_due_utc, json!({ "type": "skip" }))),
    )
    .await
    .expect_err("the newest only beside the skip policy is refused");
    assert!(
        format!("{refused:?}")
            .contains("overdue latest_only applies only beside the catch_up_within misfire policy"),
        "the refusal says what the member belongs beside: {refused:?}"
    );
    let listed = tool(&service, "meerkat_schedule_list", json!({})).await;
    assert_eq!(
        listed["schedules"],
        json!([]),
        "nothing is stored for a refused write"
    );

    // On an update too: the schedule keeps what it has.
    let created = tool(
        &service,
        "meerkat_schedule_create",
        latest_only(every_ten_seconds(first_due_utc, catch_up(3600))),
    )
    .await;
    let refused = handle_schedule_tools_call(
        &service,
        "meerkat_schedule_update",
        &json!({
            "schedule_id": created["schedule_id"],
            "misfire_policy": { "type": "skip" },
            "overdue": "latest_only",
        }),
    )
    .await
    .expect_err("an update to the skip policy that names the newest only is refused");
    assert!(format!("{refused:?}").contains("overdue latest_only applies only beside"));
    let get = json!({ "schedule_id": created["schedule_id"] });
    let unchanged = tool(&service, "meerkat_schedule_get", get.clone()).await;
    assert_eq!(unchanged["misfire_policy"], catch_up(3600));
    assert_eq!(unchanged["overdue"], json!("latest_only"));
    assert_eq!(unchanged["revision"], created["revision"]);

    // A value that is not one of the two is refused, not dropped.
    for not_a_choice in [json!("newest"), json!(true), json!(3)] {
        let refused = handle_schedule_tools_call(
            &service,
            "meerkat_schedule_update",
            &json!({ "schedule_id": created["schedule_id"], "overdue": not_a_choice }),
        )
        .await
        .expect_err("a value that names no choice is refused");
        assert!(
            format!("{refused:?}").contains("overdue is"),
            "the refusal names the member: {refused:?}"
        );
    }

    // An update that names no choice keeps it: the window changes, the
    // newest only stays.
    let kept = tool(
        &service,
        "meerkat_schedule_update",
        json!({ "schedule_id": created["schedule_id"], "misfire_policy": catch_up(600) }),
    )
    .await;
    assert_eq!(kept["misfire_policy"], catch_up(600));
    assert_eq!(kept["overdue"], json!("latest_only"));

    // An update to a policy that cannot carry it, naming no choice, gives
    // the newest only up with the policy change.
    let given_up = tool(
        &service,
        "meerkat_schedule_update",
        json!({ "schedule_id": created["schedule_id"], "misfire_policy": { "type": "skip" } }),
    )
    .await;
    assert_eq!(given_up["misfire_policy"], json!({ "type": "skip" }));
    assert!(given_up.get("overdue").is_none());
    let read = tool(&service, "meerkat_schedule_get", get.clone()).await;
    assert!(read.get("overdue").is_none());

    // Naming "each" is a change of its own, and a redefinition.
    let again = tool(
        &service,
        "meerkat_schedule_update",
        json!({
            "schedule_id": created["schedule_id"],
            "misfire_policy": catch_up(600),
            "overdue": "latest_only",
        }),
    )
    .await;
    assert_eq!(again["overdue"], json!("latest_only"));
    let each = tool(
        &service,
        "meerkat_schedule_update",
        json!({ "schedule_id": created["schedule_id"], "overdue": "each" }),
    )
    .await;
    assert!(each.get("overdue").is_none());
    assert_eq!(each["misfire_policy"], catch_up(600));
    assert_ne!(
        each["revision"], again["revision"],
        "a change of the choice is a redefinition"
    );

    // The misfire policy is the released type: it reads the forms it always
    // read and holds no member of the choice.
    assert_eq!(
        serde_json::from_value::<MisfirePolicy>(json!({ "type": "skip" })).ok(),
        Some(MisfirePolicy::Skip)
    );
    assert_eq!(
        serde_json::from_value::<MisfirePolicy>(catch_up(5)).ok(),
        Some(MisfirePolicy::CatchUpWithin { window_seconds: 5 })
    );
    assert_eq!(
        serde_json::to_value(MisfirePolicy::CatchUpWithin { window_seconds: 5 })
            .expect("a policy encodes"),
        catch_up(5)
    );
}

/// The stored document of a schedule, with the members that differ between
/// any two creates set to fixed values: the schedule's id, in the document
/// and in its machine state, and the two clock reads; and with the ids of
/// the occurrences an update superseded (each create plans occurrences
/// under ids of its own) reduced to their number.
fn stored_with_a_fixed_identity(schedule: &Schedule) -> String {
    let mut stored = serde_json::to_value(schedule).expect("a schedule encodes");
    for member in ["schedule_id", "created_at_utc", "updated_at_utc"] {
        assert!(
            stored.get(member).is_some(),
            "a stored schedule holds {member}"
        );
        stored[member] = json!("fixed");
    }
    assert!(stored["machine_state"].get("schedule_id").is_some());
    stored["machine_state"]["schedule_id"] = json!("fixed");
    for holder in ["/superseded_ack_ids", "/machine_state/superseded_ack_ids"] {
        if let Some(acks) = stored.pointer_mut(holder) {
            *acks = json!(acks.as_array().map(Vec::len));
        }
    }
    serde_json::to_string(&stored).expect("a document encodes")
}

/// The released entries and the entries that take the options, given the
/// default options, write the same schedule byte for byte (the id and the
/// clock reads of each create aside), on a create and on an update, and what
/// they write holds none of the members the options carry.
#[tokio::test]
async fn the_released_entries_and_the_default_options_write_the_same_schedule() {
    let (first_due_utc, _) = scene();
    let request = every_ten_seconds_request(first_due_utc + Duration::seconds(3600));
    let released = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
    let with_options = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));

    let by_released = released
        .create(request.clone())
        .await
        .expect("the released entry creates");
    let by_options = with_options
        .create_with_options(request, &ScheduleDefinitionOptions::default())
        .await
        .expect("the entry with options creates");
    let stored = stored_with_a_fixed_identity(&by_released);
    assert_eq!(stored, stored_with_a_fixed_identity(&by_options));
    for member in ["overdue_latest_only", "expires_at_utc_ms"] {
        assert!(
            !stored.contains(member),
            "a schedule written without the options holds no {member}: {stored}"
        );
    }
    assert_eq!(by_released.overdue(), OverdueCatchUp::Each);
    assert_eq!(by_released.expires_at_utc(), None);

    let update = UpdateScheduleRequest {
        misfire_policy: Some(MisfirePolicy::CatchUpWithin {
            window_seconds: 120,
        }),
        ..UpdateScheduleRequest::default()
    };
    let by_released = released
        .update(&by_released.schedule_id, update.clone())
        .await
        .expect("the released entry updates");
    let by_options = with_options
        .update_with_options(
            &by_options.schedule_id,
            update,
            &ScheduleDefinitionOptions::default(),
        )
        .await
        .expect("the entry with options updates");
    let stored = stored_with_a_fixed_identity(&by_released);
    assert_eq!(stored, stored_with_a_fixed_identity(&by_options));
    assert!(!stored.contains("overdue_latest_only") && !stored.contains("expires_at_utc_ms"));
}

/// The window's edge. Latest wins is a choice among the occurrences that
/// are still inside the catch-up window: an occurrence that is older than
/// the window is a misfire, as before, and is not the one that replaces
/// another. Two stale occurrences older than a window of one minute end
/// misfired, two inside it end superseded for the newest, and the newest
/// fires.
#[tokio::test]
async fn an_occurrence_older_than_the_window_misfires_and_is_not_the_one() {
    let newest_passed_utc = Utc::now().trunc_subsecs(0);
    let first_due_utc = newest_passed_utc - Duration::seconds(150);
    let one_minute = catch_up(60);
    let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
    let created = tool(
        &service,
        "meerkat_schedule_create",
        latest_only(every_ten_seconds(first_due_utc, one_minute)),
    )
    .await;
    planned_before_an_outage(
        &service,
        &created,
        &[
            newest_passed_utc - Duration::seconds(150),
            newest_passed_utc - Duration::seconds(140),
            newest_passed_utc - Duration::seconds(20),
            newest_passed_utc - Duration::seconds(10),
        ],
    )
    .await;

    claim_scan(&service).await;

    let rows = rows_until(&service, &created, newest_passed_utc).await;
    assert_eq!(
        phases(&rows),
        [
            "misfired",
            "misfired",
            "superseded",
            "superseded",
            "claimed"
        ],
        "older than the window misfires, inside it the newest wins"
    );
    let newest = &rows[4];
    for outside in &rows[..2] {
        assert!(
            outside["superseded_by_occurrence"].is_null(),
            "an occurrence older than the window names no occurrence that replaced it"
        );
    }
    for inside in &rows[2..4] {
        assert_eq!(inside["superseded_by_occurrence"], newest["occurrence_id"]);
    }
}
