//! Latest wins among overdue occurrences, on the SQLite schedule store.
//!
//! The scene of the schedule crate's own row (`schedule_latest_wins`),
//! through the schedule tool and this store's claim scan: under `"overdue":
//! "latest_only"` the newest due occurrence fires and each stale pending one
//! ends superseded and names it. This store's scan reads its candidates in
//! pages and bounds its claims, and it reads the newest due occurrence of a
//! schedule revision with a query of its own. So the rows also run the scene
//! with a claim limit of one, with more stale occurrences than a page holds,
//! and with a newest row that does not decode.
//!
//! A scan leaves the occurrences of a latest-only schedule alone while that
//! schedule's planning is owed, and an occurrence the scan itself ends makes
//! it owed again. Rows that need more than one scan therefore run a schedule
//! driver's ticks, which plan and then scan, as a schedule host does.
#![cfg(feature = "sqlite")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Duration, SubsecRound, Utc};
use meerkat_core::{ContentInput, SessionId};
use meerkat_schedule::{
    AcquireScheduleExecutorLeaseOutcome, AcquireScheduleExecutorLeaseRequest, ClaimDueRequest,
    ClaimDueResult, CreateScheduleRequest, DeliveryDispatch, DeliveryReceipt, DeliveryReceiptStage,
    DeliveryTerminal, IntervalTriggerSpec, MisfirePolicy, MissingTargetPolicy, Occurrence,
    OccurrenceOrdinal, OccurrencePhase, OverlapPolicy, RuntimeDeliveryOutcome,
    ScheduleDeliveryIdentity, ScheduleDomainError, ScheduleDriver, ScheduleDriverConfig,
    ScheduleExecutorLease, ScheduleId, ScheduleService, ScheduleTargetDelivery,
    ScheduleTargetProbe, ScheduledSessionAction, SessionTargetBinding, TargetBinding,
    TargetProbeOutcome, TriggerSpec, handle_schedule_tools_call, next_due_after,
    occurrences_for_horizon,
};
use meerkat_store::SqliteScheduleStore;
use rusqlite::{Connection, params};
use serde_json::{Value, json};

/// A schedule every `every_seconds` whose first due time is `first_due_utc`,
/// with a horizon of four. The misfire policy is given as the tool takes it.
fn interval_schedule(
    first_due_utc: DateTime<Utc>,
    every_seconds: u64,
    misfire_policy: Value,
) -> Value {
    let request = CreateScheduleRequest {
        name: Some("overdue".into()),
        description: None,
        trigger: TriggerSpec::Interval(IntervalTriggerSpec {
            start_at_utc: first_due_utc,
            every_seconds,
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
    };
    let mut request = serde_json::to_value(request).expect("the request encodes");
    request["misfire_policy"] = misfire_policy;
    request
}

/// The catch-up policy with a window of one hour, as released.
fn catch_up() -> Value {
    json!({ "type": "catch_up_within", "window_seconds": 3600 })
}

/// The interval schedule under that policy, naming the newest only beside it.
fn latest_only_schedule(first_due_utc: DateTime<Utc>, every_seconds: u64) -> Value {
    let mut call = interval_schedule(first_due_utc, every_seconds, catch_up());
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

async fn firing_lease(service: &ScheduleService) -> ScheduleExecutorLease {
    match service
        .store()
        .acquire_executor_lease(AcquireScheduleExecutorLeaseRequest {
            owner_id: "latest-wins-row".into(),
            lease_duration: Duration::seconds(60),
        })
        .await
        .expect("the store answers the lease request")
    {
        AcquireScheduleExecutorLeaseOutcome::Acquired(lease) => lease,
        AcquireScheduleExecutorLeaseOutcome::Busy { .. } => panic!("the firing lease is taken"),
    }
}

/// One claim scan under the store's firing lease.
async fn claim_scan(
    service: &ScheduleService,
    lease: &ScheduleExecutorLease,
    limit: usize,
) -> ClaimDueResult {
    service
        .store()
        .claim_due_occurrences(
            lease,
            ClaimDueRequest {
                owner_id: lease.owner_id().to_string(),
                limit,
                lease_duration: Duration::seconds(60),
            },
        )
        .await
        .expect("the claim scan runs")
}

/// Scan until a scan commits nothing more, at most `most` times.
async fn scan_until_settled(service: &ScheduleService, limit: usize, most: usize) {
    let lease = firing_lease(service).await;
    for _ in 0..most {
        let scanned = claim_scan(service, &lease, limit).await;
        assert!(
            scanned.row_faults.is_empty(),
            "the scan faulted on a row: {:?}",
            scanned.row_faults
        );
        if scanned.transitions.is_empty() {
            return;
        }
    }
    panic!("limit {limit}: the scans do not settle within {most} scans");
}

/// The schedule's stored occurrences due at or before `until_utc`, in due order.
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

fn sqlite_service(dir: &tempfile::TempDir, name: &str) -> ScheduleService {
    let store = SqliteScheduleStore::open(dir.path().join(name)).expect("open store");
    ScheduleService::new(Arc::new(store))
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

/// A schedule driver over the service's store, as a schedule host runs one.
fn driver(service: &ScheduleService, claim_limit: usize) -> ScheduleDriver {
    ScheduleDriver::new(
        service.clone(),
        service.store(),
        Arc::new(ReadyProbe),
        Arc::new(CompletingDelivery),
        "latest-wins-driver",
        ScheduleDriverConfig {
            claim_limit,
            lease_duration: Duration::seconds(30),
        },
    )
}

/// Every stale occurrence ended for the newest and the newest alone fired.
fn assert_latest_won(occurrences: &[Occurrence], context: &str) {
    let (newest, stale) = occurrences.split_last().expect("the scene has occurrences");
    assert!(
        matches!(
            newest.phase,
            OccurrencePhase::Claimed
                | OccurrencePhase::Dispatching
                | OccurrencePhase::AwaitingCompletion
                | OccurrencePhase::Completed
        ),
        "{context}: the newest fires, it reads {:?}",
        newest.phase
    );
    assert_eq!(newest.attempt_count, 1);
    for older in stale {
        assert_eq!(
            older.phase,
            OccurrencePhase::Superseded,
            "{context}: a stale occurrence due {} ends superseded",
            older.due_at_utc
        );
        assert_eq!(
            older.superseded_by_occurrence().as_ref(),
            Some(&newest.occurrence_id),
            "{context}: a stale occurrence names the newest as what replaced it"
        );
        assert_eq!(older.superseded_by_revision, Some(older.schedule_revision));
        assert_eq!(
            older.attempt_count, 0,
            "{context}: a stale occurrence never fires"
        );
    }
}

#[tokio::test]
async fn the_sqlite_scan_fires_the_newest_overdue_occurrence_and_supersedes_the_older_ones_by_it() {
    let dir = tempfile::tempdir().expect("tempdir");
    let newest_passed_utc = Utc::now().trunc_subsecs(0);
    let first_due_utc = newest_passed_utc - Duration::seconds(50);
    let stale: Vec<DateTime<Utc>> = (0..4)
        .map(|step| first_due_utc + Duration::seconds(10 * step))
        .collect();

    // CONTROL: the catch-up policy without the choice fires for each
    // overdue occurrence it planned.
    let control = sqlite_service(&dir, "control.sqlite3");
    let created = tool(
        &control,
        "meerkat_schedule_create",
        interval_schedule(
            first_due_utc,
            10,
            json!({ "type": "catch_up_within", "window_seconds": 3600 }),
        ),
    )
    .await;
    scan_until_settled(&control, 64, 4).await;
    let fired: Vec<OccurrencePhase> = stored_until(&control, &created, newest_passed_utc)
        .await
        .into_iter()
        .map(|occurrence| occurrence.phase)
        .collect();
    assert_eq!(
        fired,
        vec![OccurrencePhase::Claimed; 4],
        "control: without the choice the scan claims each overdue occurrence"
    );

    // THE ROW, with a claim limit that covers the scene and with a limit of one.
    for limit in [64usize, 1] {
        let service = sqlite_service(&dir, &format!("latest-only-{limit}.sqlite3"));
        let created = tool(
            &service,
            "meerkat_schedule_create",
            latest_only_schedule(first_due_utc, 10),
        )
        .await;
        assert_eq!(created["overdue"], json!("latest_only"));
        assert_eq!(created["misfire_policy"], catch_up());
        planned_before_an_outage(&service, &created, &stale).await;
        scan_until_settled(&service, limit, 6).await;

        let occurrences = stored_until(&service, &created, newest_passed_utc).await;
        assert_eq!(
            occurrences.len(),
            5,
            "four stale occurrences and the newest passed one"
        );
        assert_latest_won(&occurrences, &format!("limit {limit}"));
        assert_eq!(
            occurrences[4].missed_due_times(),
            Some(4),
            "limit {limit}: the fired occurrence counts the four that ended for it"
        );
    }
}

/// More stale occurrences of one schedule revision than a page of the scan
/// holds, and a claim limit of one. The newest is beyond the first page, so
/// the scan's own read of the newest is what names it: every stale
/// occurrence ends for it, over as many ticks of a schedule driver as the
/// pages need, and exactly one occurrence fires.
#[tokio::test]
async fn the_sqlite_scan_ends_more_stale_occurrences_than_a_page_holds_for_the_one_newest() {
    let dir = tempfile::tempdir().expect("tempdir");
    let service = sqlite_service(&dir, "beyond-the-page.sqlite3");
    let newest_passed_utc = Utc::now().trunc_subsecs(0);
    let first_due_utc = newest_passed_utc - Duration::seconds(3000);
    let created = tool(
        &service,
        "meerkat_schedule_create",
        latest_only_schedule(first_due_utc, 20),
    )
    .await;
    // One hundred and fifty stale due times, twenty seconds apart and all
    // inside the catch-up window, before the newest passed one that the
    // create planned.
    let stale: Vec<DateTime<Utc>> = (0..150)
        .map(|step| first_due_utc + Duration::seconds(20 * step))
        .collect();
    planned_before_an_outage(&service, &created, &stale).await;

    let driver = driver(&service, 1);
    for _ in 0..12 {
        let report = driver.tick_once().await.expect("the tick runs");
        assert!(
            report.refill_faults.is_empty() && report.occurrence_row_faults.is_empty(),
            "the tick faulted: {report:?}"
        );
    }

    let occurrences = stored_until(&service, &created, newest_passed_utc).await;
    assert_eq!(
        occurrences.len(),
        151,
        "the stale occurrences and the newest passed one"
    );
    assert_latest_won(&occurrences, "beyond the page");
    assert_eq!(
        occurrences[150].missed_due_times(),
        Some(150),
        "the fired occurrence counts every stale one, on whichever page it ended"
    );
    let fired = occurrences
        .iter()
        .filter(|occurrence| occurrence.attempt_count > 0)
        .count();
    assert_eq!(fired, 1, "exactly one occurrence fires for the outage");
}

/// An outage through a schedule driver's ticks on this store. One occurrence
/// is planned ahead (a horizon of one), then nothing ticks for more than
/// three seconds: it is overdue and later due times have passed that were
/// never planned. The first tick plans the newest passed due time, ends the
/// stale occurrence for it and delivers it: one wake, for the newest, which
/// says how many due times it stands for.
#[tokio::test]
async fn after_an_outage_a_driver_on_the_sqlite_store_fires_only_the_newest_passed_due_time() {
    let dir = tempfile::tempdir().expect("tempdir");
    let service = sqlite_service(&dir, "outage.sqlite3");
    let mut request = latest_only_schedule(Utc::now() + Duration::seconds(1), 1);
    request["planning_horizon_occurrences"] = json!(1);
    let created = tool(&service, "meerkat_schedule_create", request).await;
    let schedule = service
        .get(&schedule_id_of(&created))
        .await
        .expect("the schedule reads");
    let driver = driver(&service, 8);

    tokio::time::sleep(std::time::Duration::from_millis(3200)).await;
    // Every due time at or before this clock read had passed when the tick began.
    let before_tick_utc = Utc::now();
    driver.tick_once().await.expect("the tick runs");

    let all = stored_until(&service, &created, Utc::now() + Duration::days(1)).await;
    let fired: Vec<&Occurrence> = all
        .iter()
        .filter(|occurrence| occurrence.attempt_count > 0)
        .collect();
    assert_eq!(
        fired.len(),
        1,
        "one wake for the outage, the occurrences read {:?}",
        all.iter()
            .map(|occurrence| (
                occurrence.due_at_utc,
                occurrence.phase,
                occurrence.attempt_count
            ))
            .collect::<Vec<_>>()
    );
    let newest = fired[0];
    let next_due_utc =
        next_due_after(&schedule.trigger, Some(newest.due_at_utc)).expect("the trigger reads");
    assert!(
        next_due_utc.is_none_or(|next| next > before_tick_utc),
        "the wake is for the newest due time that had passed, not for {} with {next_due_utc:?} passed too",
        newest.due_at_utc
    );
    let stale: Vec<&Occurrence> = all
        .iter()
        .filter(|occurrence| occurrence.due_at_utc < newest.due_at_utc)
        .collect();
    assert_eq!(
        stale.len(),
        1,
        "the occurrence planned before the outage is the only older one"
    );
    assert_eq!(stale[0].phase, OccurrencePhase::Superseded);
    assert_eq!(
        stale[0].superseded_by_occurrence().as_ref(),
        Some(&newest.occurrence_id)
    );
    assert_eq!(stale[0].attempt_count, 0);
    let skipped = occurrences_for_horizon(
        &schedule.trigger,
        Some(stale[0].due_at_utc),
        newest.due_at_utc - Duration::milliseconds(1),
        1024,
    )
    .expect("the trigger reads");
    assert!(!skipped.is_empty(), "the scene skips a due time");
    assert_eq!(
        newest.missed_due_times(),
        u64::try_from(skipped.len() + 1).ok(),
        "the newest occurrence carries the count of the due times its wake replaces: the stale one and the never planned {skipped:?}"
    );
}

/// The number a fired occurrence carries is every due time its wake
/// replaces: the due times before it that were never planned, each
/// occurrence that ended for it, and what each of those stood for in turn,
/// also when an occurrence that ended for it had itself been the newest of
/// an earlier tick.
///
/// The scene, all inside the catch-up window: A is stale and stands for
/// none; B is stale and stands for three due times that were never planned.
/// A first tick whose one claim goes to another schedule ends A for B, the
/// newest then, and leaves B pending. Then C is planned, newer, standing for
/// two that were never planned. The next tick ends B for C and fires C. C's
/// wake replaces B and what B stood for (1 + 3), A (1), and its own two:
/// seven. A and B keep what they stood for.
#[tokio::test]
async fn the_fired_occurrence_counts_what_ended_for_an_occurrence_that_ended_for_it() {
    let dir = tempfile::tempdir().expect("tempdir");
    let service = sqlite_service(&dir, "chain.sqlite3");
    let newest_passed_utc = Utc::now().trunc_subsecs(0);
    // Another schedule, which fires each: its oldest due occurrence is older
    // than the scene's and takes the first tick's one claim.
    let _other = tool(
        &service,
        "meerkat_schedule_create",
        interval_schedule(newest_passed_utc - Duration::seconds(45), 10, catch_up()),
    )
    .await;
    // The schedule of the row. Its own first due time is an hour ahead, so
    // every passed occurrence of the scene is one the row commits.
    let created = tool(
        &service,
        "meerkat_schedule_create",
        latest_only_schedule(newest_passed_utc + Duration::seconds(3600), 10),
    )
    .await;
    let schedule = service
        .get(&schedule_id_of(&created))
        .await
        .expect("the schedule reads");
    let commit = |ordinal: u64, seconds_ago: i64, stands_for: Option<u64>| {
        let write = Occurrence::planned_write_standing_for(
            &schedule,
            OccurrenceOrdinal(ordinal),
            newest_passed_utc - Duration::seconds(seconds_ago),
            stands_for,
        )
        .expect("the occurrence authority plans the occurrence");
        let store = service.store();
        async move {
            let _commit = store
                .commit_occurrence_write(write)
                .await
                .expect("the store commits the planned occurrence");
        }
    };
    commit(1000, 40, None).await;
    commit(1001, 30, Some(3)).await;

    let one_claim = driver(&service, 1);
    let report = one_claim.tick_once().await.expect("the first tick runs");
    assert!(
        report.refill_faults.is_empty() && report.occurrence_row_faults.is_empty(),
        "the first tick faulted: {report:?}"
    );
    let after_first = stored_until(&service, &created, newest_passed_utc).await;
    assert_eq!(
        after_first
            .iter()
            .map(|occurrence| occurrence.phase)
            .collect::<Vec<_>>(),
        [OccurrencePhase::Superseded, OccurrencePhase::Pending],
        "A ended for B (an end is no claim) and B, the newest, was not claimed"
    );
    assert_eq!(
        after_first[0].superseded_by_occurrence().as_ref(),
        Some(&after_first[1].occurrence_id)
    );
    assert_eq!(
        after_first[1].missed_due_times(),
        Some(3),
        "an occurrence that was not claimed holds what it was planned with"
    );
    one_claim
        .release_executor_lease()
        .await
        .expect("the first driver gives the firing lease back");

    commit(1002, 10, Some(2)).await;
    let report = driver(&service, 64)
        .tick_once()
        .await
        .expect("the second tick runs");
    assert!(
        report.refill_faults.is_empty() && report.occurrence_row_faults.is_empty(),
        "the second tick faulted: {report:?}"
    );

    let all = stored_until(&service, &created, newest_passed_utc).await;
    assert_eq!(all.len(), 3);
    let (a, b, c) = (&all[0], &all[1], &all[2]);
    assert_eq!(
        a.superseded_by_occurrence().as_ref(),
        Some(&b.occurrence_id)
    );
    assert_eq!(
        b.superseded_by_occurrence().as_ref(),
        Some(&c.occurrence_id)
    );
    assert_eq!(
        (a.attempt_count, b.attempt_count, c.attempt_count),
        (0, 0, 1),
        "one wake, for C"
    );
    assert_eq!(
        c.missed_due_times(),
        Some(7),
        "its own two, B and the three B stood for, and A, which ended for B"
    );
    assert_eq!(
        (a.missed_due_times(), b.missed_due_times()),
        (None, Some(3)),
        "an occurrence that ended for a later one keeps what it stood for"
    );
}

/// A scan leaves a latest-only schedule alone while its planning is owed. A
/// first claim makes the schedule's refill due. Only then does the row add a
/// later overdue occurrence, so the next scan sees it with planning still
/// owed, without a sleep deciding how many interval boundaries passed. A
/// schedule that fires each overdue occurrence is not held.
#[tokio::test]
async fn the_sqlite_scan_leaves_a_latest_only_schedule_alone_while_its_planning_is_owed() {
    let dir = tempfile::tempdir().expect("tempdir");
    for (name, held) in [("held.sqlite3", true), ("each.sqlite3", false)] {
        let service = sqlite_service(&dir, name);
        let now = Utc::now();
        // The automatic horizon stays ahead of this scene. Its due rows are
        // committed explicitly, as in the outage rows above.
        let first_automatic_due_utc = now + Duration::hours(1);
        let created = tool(
            &service,
            "meerkat_schedule_create",
            if held {
                latest_only_schedule(first_automatic_due_utc, 600)
            } else {
                interval_schedule(first_automatic_due_utc, 600, catch_up())
            },
        )
        .await;
        let schedule = service
            .get(&schedule_id_of(&created))
            .await
            .expect("the schedule reads");
        let planned = |ordinal: u64, due_at_utc: DateTime<Utc>| {
            Occurrence::planned_write_from_schedule(
                &schedule,
                OccurrenceOrdinal(ordinal),
                due_at_utc,
            )
            .expect("the occurrence authority plans the occurrence")
        };
        let first_planned = service
            .store()
            .commit_occurrence_write(planned(1000, now - Duration::seconds(60)))
            .await
            .expect("the first due occurrence is committed");
        let first_id = first_planned.occurrence_id.clone();
        let lease = firing_lease(&service).await;
        let first = claim_scan(&service, &lease, 64).await;
        assert!(
            first.row_faults.is_empty(),
            "{name}: {:?}",
            first.row_faults
        );
        assert_eq!(first.transitions.len(), 1, "{name}: one due occurrence");
        assert_eq!(
            (
                &first.transitions[0].occurrence_id,
                first.transitions[0].phase,
                first.transitions[0].attempt_count,
            ),
            (&first_id, OccurrencePhase::Claimed, 1),
            "{name}: the first due occurrence is claimed once"
        );
        let refill = service
            .store()
            .read_due_refill_candidates(64)
            .await
            .expect("the owed planning reads");
        assert!(
            refill.row_faults.is_empty(),
            "{name}: {:?}",
            refill.row_faults
        );
        assert_eq!(
            refill.candidates.len(),
            1,
            "{name}: the claim makes planning owed"
        );
        assert_eq!(
            refill.candidates[0].schedule.schedule_id,
            schedule.schedule_id
        );
        assert!(refill.candidates[0].refill_at_utc <= refill.store_now_utc);

        // This write makes the later due row visible only after the first
        // claim. It does not refill the schedule or settle its owed planning.
        let second_planned = service
            .store()
            .commit_occurrence_write(planned(1001, now - Duration::seconds(30)))
            .await
            .expect("the later due occurrence is committed");
        let second_id = second_planned.occurrence_id.clone();
        let still_owed = service
            .store()
            .read_due_refill_candidates(64)
            .await
            .expect("the planning still owed after the insert reads");
        assert!(
            still_owed.row_faults.is_empty(),
            "{name}: {:?}",
            still_owed.row_faults
        );
        assert_eq!(
            still_owed
                .candidates
                .iter()
                .map(|candidate| (&candidate.schedule.schedule_id, candidate.refill_at_utc))
                .collect::<Vec<_>>(),
            [(&schedule.schedule_id, refill.candidates[0].refill_at_utc)],
            "{name}: inserting a due occurrence leaves the same planning owed"
        );
        assert!(still_owed.candidates[0].refill_at_utc <= still_owed.store_now_utc);
        let second = claim_scan(&service, &lease, 64).await;
        assert!(
            second.row_faults.is_empty(),
            "{name}: {:?}",
            second.row_faults
        );
        if held {
            assert!(
                second.transitions.is_empty(),
                "{name}: nothing of the schedule is claimed or ended while its planning is owed"
            );
        } else {
            assert_eq!(
                second.transitions.len(),
                1,
                "{name}: every newly due occurrence is claimed even though planning is owed"
            );
            assert_eq!(second.transitions[0].occurrence_id, second_id);
        }
        let due = stored_until(&service, &created, now).await;
        assert_eq!(
            due.iter()
                .map(|occurrence| (
                    &occurrence.occurrence_id,
                    occurrence.phase,
                    occurrence.attempt_count,
                ))
                .collect::<Vec<_>>(),
            [
                (&first_id, OccurrencePhase::Claimed, 1),
                (
                    &second_id,
                    if held {
                        OccurrencePhase::Pending
                    } else {
                        OccurrencePhase::Claimed
                    },
                    if held { 0 } else { 1 },
                ),
            ],
            "{name}: the first claim stays claimed and only the fires-each policy claims the later due row"
        );
    }
}

/// The count an occurrence stands for (the due times a resume after an
/// outage skipped) is part of what this store keeps: an occurrence planned
/// with it reads back with it from a store opened again.
#[tokio::test]
async fn the_sqlite_store_keeps_the_count_an_occurrence_stands_for() {
    let dir = tempfile::tempdir().expect("tempdir");
    let newest_passed_utc = Utc::now().trunc_subsecs(0);
    let standing_due_utc = newest_passed_utc + Duration::seconds(600);
    let created = {
        let service = sqlite_service(&dir, "count.sqlite3");
        let created = tool(
            &service,
            "meerkat_schedule_create",
            latest_only_schedule(newest_passed_utc - Duration::seconds(50), 10),
        )
        .await;
        let schedule = service
            .get(&schedule_id_of(&created))
            .await
            .expect("the schedule reads");
        let write = Occurrence::planned_write_standing_for(
            &schedule,
            OccurrenceOrdinal(3000),
            standing_due_utc,
            Some(4),
        )
        .expect("the occurrence authority admits the count under latest only");
        let _commit = service
            .store()
            .commit_occurrence_write(write)
            .await
            .expect("the store commits the planned occurrence");
        created
    };

    let reopened = sqlite_service(&dir, "count.sqlite3");
    let stored = stored_until(&reopened, &created, standing_due_utc).await;
    let standing = stored
        .last()
        .expect("the occurrence that stands for missed due times is stored");
    assert_eq!(standing.due_at_utc, standing_due_utc);
    assert_eq!(standing.missed_due_times(), Some(4));
    assert!(
        stored[..stored.len() - 1]
            .iter()
            .all(|occurrence| occurrence.missed_due_times().is_none()),
        "no other occurrence of the schedule carries a count"
    );
}

/// The newest due occurrence of the revision does not decode. Nothing is
/// then known about the revision's newest for the scan: every stale
/// occurrence that asks gets the typed fault and none of them is claimed or
/// ended, so no stale occurrence fires in place of a newest that could not
/// be read.
#[tokio::test]
async fn a_newest_occurrence_that_does_not_decode_lets_no_stale_occurrence_fire() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("poisoned-newest.sqlite3");
    let service = ScheduleService::new(Arc::new(
        SqliteScheduleStore::open(&path).expect("open store"),
    ));
    let newest_passed_utc = Utc::now().trunc_subsecs(0);
    let first_due_utc = newest_passed_utc - Duration::seconds(50);
    let created = tool(
        &service,
        "meerkat_schedule_create",
        latest_only_schedule(first_due_utc, 10),
    )
    .await;
    let stale: Vec<DateTime<Utc>> = (0..4)
        .map(|step| first_due_utc + Duration::seconds(10 * step))
        .collect();
    planned_before_an_outage(&service, &created, &stale).await;
    let before = stored_until(&service, &created, newest_passed_utc).await;
    let newest_id = before
        .last()
        .expect("the newest passed occurrence is planned")
        .occurrence_id
        .to_string();

    // Break the newest row's document behind the store's back.
    let changed = Connection::open(&path)
        .expect("open the store's file")
        .execute(
            "UPDATE schedule_occurrences SET occurrence_json = ?1 WHERE occurrence_id = ?2",
            params![b"{".to_vec(), newest_id],
        )
        .expect("the newest row is rewritten");
    assert_eq!(changed, 1);

    let lease = firing_lease(&service).await;
    let scanned = claim_scan(&service, &lease, 64).await;
    assert!(
        scanned.transitions.is_empty(),
        "nothing is claimed or ended while the newest cannot be read: {} transition(s)",
        scanned.transitions.len()
    );
    let faulted: Vec<String> = scanned
        .row_faults
        .iter()
        .filter_map(|fault| fault.occurrence_id.clone())
        .collect();
    for older in &before[..4] {
        assert!(
            faulted.contains(&older.occurrence_id.to_string()),
            "the stale occurrence due {} is answered with a typed fault, the faults name {faulted:?}",
            older.due_at_utc
        );
    }
}

/// What a first claim reads to count the due times its wake replaces is
/// bounded by the last occurrence of the schedule revision that fired. Only
/// occurrences that ended for the claimed one, directly or through a chain,
/// count, and each of them is due after that last fired one: so the store
/// reads no occurrence document from the revision's earlier life, however
/// long it is.
///
/// The row gives the revision an earlier life behind the store's back: one
/// occurrence that fired, due before the scene, and before it five thousand
/// occurrences that ended superseded, none of which decodes. A claim that
/// read any of them would answer the typed fault and claim nothing. The
/// same scene without that earlier life is the control: the newest fires
/// and counts the same four due times in both.
#[tokio::test]
async fn the_first_claim_reads_no_occurrence_that_ended_before_the_last_one_that_fired() {
    const EARLIER_ENDED: i64 = 5000;
    let dir = tempfile::tempdir().expect("tempdir");
    let newest_passed_utc = Utc::now().trunc_subsecs(0);
    let first_due_utc = newest_passed_utc - Duration::seconds(50);
    let stale: Vec<DateTime<Utc>> = (0..4)
        .map(|step| first_due_utc + Duration::seconds(10 * step))
        .collect();

    let mut counts = Vec::new();
    for (name, earlier_life) in [("control.sqlite3", false), ("long-life.sqlite3", true)] {
        let path = dir.path().join(name);
        let service = ScheduleService::new(Arc::new(
            SqliteScheduleStore::open(&path).expect("open store"),
        ));
        let created = tool(
            &service,
            "meerkat_schedule_create",
            latest_only_schedule(first_due_utc, 10),
        )
        .await;
        planned_before_an_outage(&service, &created, &stale).await;
        let schedule_id = schedule_id_of(&created).to_string();

        if earlier_life {
            let connection = Connection::open(&path).expect("open the store's file");
            let revision: i64 = connection
                .query_row(
                    "SELECT schedule_revision FROM schedule_occurrences WHERE schedule_id = ?1 LIMIT 1",
                    params![schedule_id],
                    |row| row.get(0),
                )
                .expect("the schedule has an occurrence");
            let fired_due_ms = (first_due_utc - Duration::seconds(10)).timestamp_millis();
            let insert = "INSERT INTO schedule_occurrences
                 (occurrence_id, schedule_id, phase, schedule_revision, occurrence_ordinal, due_at_ms, occurrence_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)";
            connection
                .execute_batch("BEGIN IMMEDIATE")
                .expect("begin the earlier life");
            connection
                .execute(
                    insert,
                    params![
                        "earlier-fired",
                        schedule_id,
                        "completed",
                        revision,
                        1_000_000i64,
                        fired_due_ms,
                        b"{".to_vec()
                    ],
                )
                .expect("the earlier fired occurrence is written");
            for index in 0..EARLIER_ENDED {
                connection
                    .execute(
                        insert,
                        params![
                            format!("earlier-ended-{index}"),
                            schedule_id,
                            "superseded",
                            revision,
                            1_000_001 + index,
                            fired_due_ms - 10_000 * (index + 1),
                            b"{".to_vec()
                        ],
                    )
                    .expect("an earlier ended occurrence is written");
            }
            connection
                .execute_batch("COMMIT")
                .expect("commit the earlier life");
        }

        scan_until_settled(&service, 64, 6).await;

        // The earlier life does not decode, so the rows are read here and
        // not through the store's list.
        let connection = Connection::open(&path).expect("open the store's file");
        let claimed: Vec<Vec<u8>> = connection
            .prepare(
                "SELECT CAST(occurrence_json AS BLOB) FROM schedule_occurrences
                 WHERE schedule_id = ?1 AND phase = 'claimed'",
            )
            .expect("prepare")
            .query_map(params![schedule_id], |row| row.get(0))
            .expect("query")
            .collect::<Result<_, _>>()
            .expect("the claimed rows read");
        assert_eq!(claimed.len(), 1, "{name}: exactly one occurrence fires");
        let newest: Occurrence =
            serde_json::from_slice(&claimed[0]).expect("the claimed occurrence decodes");
        assert_eq!(newest.attempt_count, 1);
        let ended_for_it: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM schedule_occurrences
                 WHERE schedule_id = ?1 AND phase = 'superseded'
                   AND occurrence_id NOT LIKE 'earlier-%'",
                params![schedule_id],
                |row| row.get(0),
            )
            .expect("the count reads");
        assert_eq!(ended_for_it, 4, "{name}: the four stale occurrences end");
        counts.push(newest.missed_due_times());
        if earlier_life {
            let untouched: i64 = connection
                .query_row(
                    "SELECT COUNT(*) FROM schedule_occurrences
                     WHERE schedule_id = ?1 AND occurrence_id LIKE 'earlier-%'
                       AND occurrence_json = ?2",
                    params![schedule_id, b"{".to_vec()],
                    |row| row.get(0),
                )
                .expect("the count reads");
            assert_eq!(
                untouched,
                EARLIER_ENDED + 1,
                "the earlier life is as it was written"
            );
        }
    }
    assert_eq!(
        counts[0],
        Some(4),
        "control: the fired occurrence counts the four that ended for it"
    );
    assert_eq!(
        counts[1], counts[0],
        "the revision's earlier life changes nothing in what the wake replaces"
    );
}
