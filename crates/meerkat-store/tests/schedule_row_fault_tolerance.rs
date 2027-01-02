//! Per-row tolerance and scan-bounding contracts for the sqlite schedule
//! store (upstream asks 17-19, a downstream field regression: one poisoned row -
//! 31/31 occurrences pending across ~5 binary generations — starved every
//! schedule, silently, until operators hand-edited sqlite).
//!
//! - a poisoned occurrence or schedule row is skipped as a TYPED fault and
//!   its healthy neighbors still claim;
//! - terminal rows never enter the claim scan (the SQL prefilter), so a
//!   poisoned terminal row cannot even fault;
//! - the tolerant listing surfaces poisoned schedule rows while the strict
//!   `list_schedules` contract keeps failing wholesale;
//! - legacy Deleted tombstones that persisted a planning cursor heal at the
//!   durable-format parse boundary (upgrade-carry: written under version N,
//!   readable under N+1).

#![cfg(feature = "sqlite")]
#![allow(clippy::expect_used, clippy::unwrap_used)]

use chrono::{Duration, TimeZone, Utc};
use meerkat_core::{ContentInput, SessionId};
use meerkat_schedule::{
    ADMITTED_RECLAIM_ATTEMPT_CAP, AcquireScheduleExecutorLeaseOutcome,
    AcquireScheduleExecutorLeaseRequest, AdmissionEvidence, ClaimDueRequest, ClaimDueResult,
    CreateScheduleRequest, DeliveryAdmissionOutcome, DeliveryReceiptStage, IntervalTriggerSpec,
    MemoryScheduleStore, MisfirePolicy, MissingTargetPolicy, Occurrence, OccurrenceFailureClass,
    OccurrenceId, OccurrenceLifecycleEffect, OccurrenceLifecycleInput, OccurrenceOrdinal,
    OccurrencePhase, OverlapPolicy, RuntimeDeliveryOutcome, Schedule, ScheduleFilter,
    ScheduleLifecycleInput, SchedulePhase, ScheduleService, ScheduleStore,
    ScheduleStoreRowFaultKind, ScheduledSessionAction, SessionTargetBinding, TargetBinding,
    TriggerSpec,
};
use meerkat_store::SqliteScheduleStore;
use rusqlite::{Connection, params};
use std::{collections::BTreeMap, sync::Arc};

fn sample_schedule_request(name: &str) -> CreateScheduleRequest {
    CreateScheduleRequest {
        name: Some(name.to_string()),
        description: None,
        trigger: TriggerSpec::Interval(IntervalTriggerSpec {
            start_at_utc: Utc::now(),
            every_seconds: 60,
            end_at_utc: None,
        }),
        target: TargetBinding::session(SessionTargetBinding::ExactSession {
            session_id: SessionId::new(),
            action: ScheduledSessionAction::Prompt {
                prompt: ContentInput::from("scheduled prompt"),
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
        planning_horizon_occurrences: Some(1),
    }
}

async fn commit_schedule(store: &SqliteScheduleStore, name: &str) -> Schedule {
    let mutator = Schedule::apply(
        None,
        ScheduleLifecycleInput::Create(sample_schedule_request(name)),
    )
    .expect("schedule creation should pass generated authority");
    let schedule = mutator.schedule().clone();
    let _commit = store
        .commit_schedule_write(mutator.into_authorized_write())
        .await
        .expect("commit schedule");
    schedule
}

async fn commit_due_occurrence(store: &SqliteScheduleStore, schedule: &Schedule) -> Occurrence {
    commit_occurrence_at(
        store,
        schedule,
        OccurrenceOrdinal(0),
        Utc::now() - Duration::seconds(1),
    )
    .await
}

async fn commit_occurrence_at(
    store: &SqliteScheduleStore,
    schedule: &Schedule,
    ordinal: OccurrenceOrdinal,
    due_at_utc: chrono::DateTime<Utc>,
) -> Occurrence {
    let write = Occurrence::planned_write_from_schedule(schedule, ordinal, due_at_utc)
        .expect("occurrence planning should pass generated authority");
    let occurrence = write.occurrence().clone();
    let commit = store
        .commit_occurrence_write(write)
        .await
        .expect("commit occurrence");
    assert_eq!(commit.successor(), &occurrence);
    assert!(commit.effects().is_empty());
    assert!(commit.supersession_acks().is_empty());
    commit.successor().clone()
}

fn poison_row(path: &std::path::Path, table: &str, id_column: &str, json_column: &str, id: &str) {
    let conn = Connection::open(path).expect("open sqlite");
    let changed = conn
        .execute(
            &format!("UPDATE {table} SET {json_column} = ?2 WHERE {id_column} = ?1"),
            params![id, b"{not json".as_slice()],
        )
        .expect("poison row");
    assert_eq!(changed, 1, "poisoned row must exist");
}

fn claim_request() -> ClaimDueRequest {
    ClaimDueRequest {
        owner_id: "row-fault-test".to_string(),
        limit: 16,
        lease_duration: Duration::seconds(60),
    }
}

async fn claim_due(
    store: &SqliteScheduleStore,
    request: ClaimDueRequest,
) -> Result<ClaimDueResult, meerkat_schedule::ScheduleStoreError> {
    let lease = match store
        .acquire_executor_lease(AcquireScheduleExecutorLeaseRequest {
            owner_id: "row-fault-test-executor".into(),
            lease_duration: Duration::minutes(5),
        })
        .await?
    {
        AcquireScheduleExecutorLeaseOutcome::Acquired(lease) => lease,
        AcquireScheduleExecutorLeaseOutcome::Busy { .. } => unreachable!("single test executor"),
    };
    let result = store.claim_due_occurrences(&lease, request).await;
    store.release_executor_lease(lease).await?;
    result
}

#[tokio::test]
async fn zero_limit_claim_is_a_true_noop() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("schedules.sqlite3");
    let store = SqliteScheduleStore::open(&path).expect("open store");
    let schedule = commit_schedule(&store, "zero-limit").await;
    let occurrence = commit_due_occurrence(&store, &schedule).await;

    let result = claim_due(
        &store,
        ClaimDueRequest {
            owner_id: "must-not-own".to_string(),
            limit: 0,
            lease_duration: Duration::seconds(60),
        },
    )
    .await
    .expect("zero-limit claim");
    assert!(result.transitions.is_empty());
    assert!(result.row_faults.is_empty());
    let unchanged = store
        .get_occurrence(&occurrence.occurrence_id)
        .await
        .expect("read occurrence")
        .expect("occurrence exists");
    assert_eq!(unchanged.attempt_count, 0);
    assert_eq!(unchanged.claimed_by, None);

    let claimed = claim_due(&store, claim_request())
        .await
        .expect("later non-zero claim");
    assert_eq!(claimed.transitions.len(), 1);
    assert_eq!(
        claimed.transitions[0].occurrence_id,
        occurrence.occurrence_id
    );
}

#[tokio::test]
async fn poisoned_front_page_cannot_permanently_starve_later_due_work() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("schedules.sqlite3");
    let store = SqliteScheduleStore::open(&path).expect("open store");
    let base = Utc::now() - Duration::seconds(5);
    let mut poisoned_ids = Vec::new();
    let mut healthy = None;

    // limit=1 has a hard scan budget of 64. Put exactly 64 poisoned rows
    // before one healthy due row so a fixed "LIMIT 64 from the beginning"
    // implementation would starve it forever.
    for index in 0..65_u32 {
        let schedule = commit_schedule(&store, &format!("scan-row-{index}")).await;
        let occurrence = commit_occurrence_at(
            &store,
            &schedule,
            OccurrenceOrdinal(0),
            base + Duration::milliseconds(i64::from(index)),
        )
        .await;
        if index < 64 {
            poisoned_ids.push(occurrence.occurrence_id);
        } else {
            healthy = Some(occurrence);
        }
    }
    {
        let mut conn = Connection::open(&path).expect("open sqlite");
        let tx = conn.transaction().expect("begin poison transaction");
        for occurrence_id in &poisoned_ids {
            tx.execute(
                "UPDATE schedule_occurrences SET occurrence_json = ?2 WHERE occurrence_id = ?1",
                params![occurrence_id.to_string(), b"{not json".as_slice()],
            )
            .expect("poison occurrence");
        }
        tx.commit().expect("commit poison transaction");
    }

    let request = ClaimDueRequest {
        owner_id: "fair-scan".to_string(),
        limit: 1,
        lease_duration: Duration::seconds(60),
    };
    let first = claim_due(&store, request.clone())
        .await
        .expect("first bounded scan");
    assert!(first.transitions.is_empty());
    assert_eq!(first.row_faults.len(), 64);

    let second = claim_due(&store, request)
        .await
        .expect("cursor-advanced scan");
    let healthy = healthy.expect("healthy tail occurrence");
    assert_eq!(
        second
            .transitions
            .iter()
            .map(|occurrence| occurrence.occurrence_id.clone())
            .collect::<Vec<_>>(),
        vec![healthy.occurrence_id],
        "cursor progress across typed row faults must expose later healthy work"
    );
}

#[tokio::test]
async fn claim_scan_skips_poisoned_occurrence_row_and_claims_healthy_neighbor() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("schedules.sqlite3");
    let store = SqliteScheduleStore::open(&path).expect("open store");

    let healthy_schedule = commit_schedule(&store, "healthy").await;
    let healthy = commit_due_occurrence(&store, &healthy_schedule).await;
    let poisoned_schedule = commit_schedule(&store, "poisoned-occurrence").await;
    let poisoned = commit_due_occurrence(&store, &poisoned_schedule).await;
    poison_row(
        &path,
        "schedule_occurrences",
        "occurrence_id",
        "occurrence_json",
        &poisoned.occurrence_id.to_string(),
    );

    let result = claim_due(&store, claim_request())
        .await
        .expect("claim must not fail wholesale on a poisoned row");
    assert_eq!(
        result
            .transitions
            .iter()
            .map(|occurrence| occurrence.occurrence_id.clone())
            .collect::<Vec<_>>(),
        vec![healthy.occurrence_id.clone()],
        "the healthy neighbor must still claim"
    );
    assert_eq!(result.row_faults.len(), 1, "the skip must be a typed fault");
    let fault = &result.row_faults[0];
    assert_eq!(fault.kind, ScheduleStoreRowFaultKind::Deserialization);
    assert_eq!(
        fault.occurrence_id.as_deref(),
        Some(poisoned.occurrence_id.to_string().as_str()),
        "the fault must carry the poisoned row's occurrence id"
    );
    assert_eq!(
        fault.schedule_id.as_deref(),
        Some(poisoned_schedule.schedule_id.to_string().as_str()),
        "the fault must carry the owning schedule id"
    );
}

#[tokio::test]
async fn a_displaced_occurrence_is_never_claimed_or_counted_as_a_complete_refill() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("schedules.sqlite3");
    let store = SqliteScheduleStore::open(&path).unwrap();
    let schedule = commit_schedule(&store, "one").await;
    let displaced = commit_due_occurrence(&store, &schedule).await;
    let neighbor = commit_schedule(&store, "two").await;
    let healthy = commit_due_occurrence(&store, &neighbor).await;
    let conn = Connection::open(&path).unwrap();
    conn.execute(
        "UPDATE schedule_occurrences SET due_at_ms = due_at_ms - 1 WHERE occurrence_id = ?1",
        [displaced.occurrence_id.to_string()],
    )
    .unwrap();
    conn.execute("UPDATE schedule_schedules SET next_refill_at_ms = 9", [])
        .unwrap();

    let read = store.read_due_refill_candidates(2).await.unwrap();
    assert_eq!(read.row_faults.len(), 1);
    assert_eq!(
        read.row_faults[0].occurrence_id,
        Some(displaced.occurrence_id.to_string())
    );
    assert_eq!(read.candidates.len(), 1);
    assert_eq!(
        read.candidates[0].schedule.schedule_id,
        neighbor.schedule_id
    );

    let result = claim_due(&store, claim_request()).await.unwrap();
    assert_eq!(result.transitions.len(), 1);
    assert_eq!(result.transitions[0].occurrence_id, healthy.occurrence_id);
    assert_eq!(result.row_faults.len(), 1);
    assert_eq!(
        result.row_faults[0].occurrence_id,
        Some(displaced.occurrence_id.to_string())
    );
    assert_eq!(
        result.row_faults[0].kind,
        ScheduleStoreRowFaultKind::Deserialization
    );
}

#[tokio::test]
async fn refill_cursor_advances_past_a_poisoned_schedule_row() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("schedules.sqlite3");
    let store = SqliteScheduleStore::open(&path).expect("open store");
    let poisoned = commit_schedule(&store, "poisoned-refill").await;
    let healthy = commit_schedule(&store, "healthy-refill").await;
    {
        let conn = Connection::open(&path).expect("open sqlite");
        conn.execute(
            r"
            UPDATE schedule_schedules
            SET next_refill_at_ms = 1, schedule_json = ?2
            WHERE schedule_id = ?1
            ",
            params![poisoned.schedule_id.to_string(), b"{not json".as_slice()],
        )
        .expect("poison first refill row");
        conn.execute(
            r"
            UPDATE schedule_schedules
            SET next_refill_at_ms = 2
            WHERE schedule_id = ?1
            ",
            params![healthy.schedule_id.to_string()],
        )
        .expect("order healthy refill row after poison");
    }

    let first = store
        .read_due_refill_candidates(1)
        .await
        .expect("first bounded refill page");
    assert!(first.candidates.is_empty());
    assert_eq!(first.row_faults.len(), 1);
    assert_eq!(
        first.row_faults[0].schedule_id.as_deref(),
        Some(poisoned.schedule_id.to_string().as_str())
    );

    let second = store
        .read_due_refill_candidates(1)
        .await
        .expect("cursor-advanced refill page");
    assert_eq!(second.row_faults.len(), 0);
    assert_eq!(second.candidates.len(), 1);
    assert_eq!(
        second.candidates[0].schedule.schedule_id, healthy.schedule_id,
        "poisoned head row must not permanently hide later refill work"
    );
}

#[tokio::test]
async fn an_invalid_refill_clock_cannot_supply_a_wake_or_hide_its_neighbor() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("schedules.sqlite3");
    let store = SqliteScheduleStore::open(&path).unwrap();
    let invalid = commit_schedule(&store, "bad-clock").await;
    let healthy = commit_schedule(&store, "working-clock").await;
    let conn = Connection::open(&path).unwrap();
    conn.execute(
        "UPDATE schedule_schedules SET next_refill_at_ms = ?1 WHERE schedule_id = ?2",
        params![i64::MIN, invalid.schedule_id.to_string()],
    )
    .unwrap();
    conn.execute(
        "UPDATE schedule_schedules SET next_refill_at_ms = 9 WHERE schedule_id = ?1",
        [healthy.schedule_id.to_string()],
    )
    .unwrap();

    assert!(matches!(
        store.next_action_time_utc().await,
        Err(meerkat_schedule::ScheduleStoreError::Internal(_))
    ));
    let first = store.read_due_refill_candidates(1).await.unwrap();
    assert!(first.candidates.is_empty());
    assert_eq!(first.row_faults.len(), 1);
    assert_eq!(
        first.row_faults[0].schedule_id,
        Some(invalid.schedule_id.to_string())
    );
    assert_eq!(
        first.row_faults[0].kind,
        ScheduleStoreRowFaultKind::Deserialization
    );
    let next = store.read_due_refill_candidates(1).await.unwrap();
    assert!(next.row_faults.is_empty());
    assert_eq!(next.candidates.len(), 1);
    assert_eq!(next.candidates[0].schedule.schedule_id, healthy.schedule_id);
    assert_eq!(next.candidates[0].refill_at_utc.timestamp_millis(), 9);
}

#[tokio::test]
async fn the_wake_observation_requires_an_exact_instant_from_either_index() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("schedules.sqlite3");
    let store = SqliteScheduleStore::open(&path).unwrap();
    let schedule = commit_schedule(&store, "wake-heads").await;
    let occurrence = commit_due_occurrence(&store, &schedule).await;
    let due = occurrence.due_at_utc.timestamp_millis();
    let conn = Connection::open(&path).unwrap();
    for refill in [Some(due - 1), Some(due + 1), None] {
        conn.execute(
            "UPDATE schedule_schedules SET next_refill_at_ms = ?1",
            [refill],
        )
        .unwrap();
        let wake = store.next_action_time_utc().await.unwrap();
        assert_eq!(
            wake.next_action_at_utc.unwrap().timestamp_millis(),
            refill.unwrap_or(due).min(due)
        );
    }
    for value in [i64::MAX, i64::MIN] {
        conn.execute("UPDATE schedule_occurrences SET due_at_ms = ?1", [value])
            .unwrap();
        assert!(matches!(
            store.next_action_time_utc().await,
            Err(meerkat_schedule::ScheduleStoreError::Internal(_))
        ));
    }
}

#[tokio::test]
async fn sqlite_far_future_schedule_records_exact_refill_wake_without_due_scan() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("schedules.sqlite3");
    let store = Arc::new(SqliteScheduleStore::open(&path).expect("open store"));
    let service = ScheduleService::new(store.clone());
    let start_at_utc = Utc
        .timestamp_millis_opt((Utc::now() + Duration::days(3)).timestamp_millis())
        .single()
        .expect("millisecond timestamp");
    let mut request = sample_schedule_request("far-future-refill");
    request.trigger = TriggerSpec::Interval(IntervalTriggerSpec {
        start_at_utc,
        every_seconds: 60,
        end_at_utc: None,
    });
    request.planning_horizon_days = Some(1);
    request.planning_horizon_occurrences = Some(1);

    let schedule = service.create(request).await.expect("create schedule");
    assert!(
        service
            .list_occurrences(&schedule.schedule_id)
            .await
            .expect("list occurrences")
            .is_empty()
    );
    assert_eq!(
        store
            .next_action_time_utc()
            .await
            .expect("next action")
            .next_action_at_utc,
        Some(start_at_utc - Duration::days(1))
    );
    assert!(
        store
            .read_due_refill_candidates(32)
            .await
            .expect("due refills")
            .candidates
            .is_empty(),
        "ordinary ticks must not revisit a schedule before its exact refill wake"
    );
}

#[tokio::test]
async fn claim_scan_skips_occurrences_of_a_poisoned_schedule_row() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("schedules.sqlite3");
    let store = SqliteScheduleStore::open(&path).expect("open store");

    let healthy_schedule = commit_schedule(&store, "healthy").await;
    let healthy = commit_due_occurrence(&store, &healthy_schedule).await;
    let poisoned_schedule = commit_schedule(&store, "poisoned-schedule").await;
    let _orphaned = commit_due_occurrence(&store, &poisoned_schedule).await;
    poison_row(
        &path,
        "schedule_schedules",
        "schedule_id",
        "schedule_json",
        &poisoned_schedule.schedule_id.to_string(),
    );

    let result = claim_due(&store, claim_request())
        .await
        .expect("claim must not fail wholesale on a poisoned schedule row");
    assert_eq!(
        result
            .transitions
            .iter()
            .map(|occurrence| occurrence.occurrence_id.clone())
            .collect::<Vec<_>>(),
        vec![healthy.occurrence_id.clone()],
    );
    assert_eq!(result.row_faults.len(), 1);
    assert_eq!(
        result.row_faults[0].schedule_id.as_deref(),
        Some(poisoned_schedule.schedule_id.to_string().as_str()),
    );
}

/// Ask 19: terminal rows never enter the claim scan. A poisoned TERMINAL row
/// produces no fault at all — proof the SQL prefilter excluded it before the
/// parse boundary (and that multi-GB terminal history never pays per-tick
/// deserialization).
#[tokio::test]
async fn claim_scan_never_deserializes_terminal_rows() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("schedules.sqlite3");
    let store = SqliteScheduleStore::open(&path).expect("open store");

    let schedule = commit_schedule(&store, "with-terminal-history").await;
    let terminal = commit_due_occurrence(&store, &schedule).await;
    {
        // Force the row's PHASE COLUMN terminal, then poison its JSON: only
        // a scan that reads the row would notice.
        let conn = Connection::open(&path).expect("open sqlite");
        conn.execute(
            "UPDATE schedule_occurrences SET phase = 'completed', occurrence_json = ?2 WHERE occurrence_id = ?1",
            params![terminal.occurrence_id.to_string(), b"{not json".as_slice()],
        )
        .expect("terminalize and poison row");
    }
    let healthy_schedule = commit_schedule(&store, "healthy").await;
    let healthy = commit_due_occurrence(&store, &healthy_schedule).await;

    let result = claim_due(&store, claim_request())
        .await
        .expect("claim over terminal poison must succeed");
    assert_eq!(
        result
            .transitions
            .iter()
            .map(|occurrence| occurrence.occurrence_id.clone())
            .collect::<Vec<_>>(),
        vec![healthy.occurrence_id.clone()],
    );
    assert!(
        result.row_faults.is_empty(),
        "a terminal row must never be read, so it can never fault: {:?}",
        result.row_faults
    );
}

/// Ask 19, schedule half of the prefilter: rows of non-active schedules never
/// enter the claim scan. The schedule row's JSON is poisoned so the Rust-side
/// canonical-phase guard cannot be what excludes it — zero faults proves the
/// SQL `s.phase = 'active'` predicate excluded the row before the parse
/// boundary.
#[tokio::test]
async fn claim_scan_never_deserializes_rows_of_non_active_schedules() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("schedules.sqlite3");
    let store = SqliteScheduleStore::open(&path).expect("open store");

    let tombstoned_schedule = commit_schedule(&store, "tombstoned").await;
    let _pending_under_tombstone = commit_due_occurrence(&store, &tombstoned_schedule).await;
    {
        // Force the schedule row's PHASE COLUMN non-active, then poison its
        // JSON: only a scan that reads the row would notice.
        let conn = Connection::open(&path).expect("open sqlite");
        let changed = conn
            .execute(
                "UPDATE schedule_schedules SET phase = 'deleted', schedule_json = ?2 WHERE schedule_id = ?1",
                params![
                    tombstoned_schedule.schedule_id.to_string(),
                    b"{not json".as_slice()
                ],
            )
            .expect("tombstone and poison schedule row");
        assert_eq!(changed, 1);
    }
    let healthy_schedule = commit_schedule(&store, "healthy").await;
    let healthy = commit_due_occurrence(&store, &healthy_schedule).await;

    let result = claim_due(&store, claim_request())
        .await
        .expect("claim over a non-active poisoned schedule row must succeed");
    assert_eq!(
        result
            .transitions
            .iter()
            .map(|occurrence| occurrence.occurrence_id.clone())
            .collect::<Vec<_>>(),
        vec![healthy.occurrence_id.clone()],
    );
    assert!(
        result.row_faults.is_empty(),
        "a non-active schedule's rows must never be read, so they can never fault: {:?}",
        result.row_faults
    );
}

/// A store WRITE failure inside the per-row misfire arm must abort the whole
/// claim transaction (nothing commits), NOT degrade into a per-row fault: a
/// committed misfire receipt without the terminalized occurrence row would be
/// an intra-row split commit.
#[tokio::test]
async fn claim_misfire_store_write_failure_aborts_the_whole_claim() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("schedules.sqlite3");
    let store = SqliteScheduleStore::open(&path).expect("open store");

    let schedule = commit_schedule(&store, "misfire-required").await;
    // Due far beyond the 3600s catch-up window → MisfireRequired.
    let write = Occurrence::planned_write_from_schedule(
        &schedule,
        OccurrenceOrdinal(0),
        Utc::now() - Duration::hours(2),
    )
    .expect("occurrence planning should pass generated authority");
    let misfired = write.occurrence().clone();
    let commit = store
        .commit_occurrence_write(write)
        .await
        .expect("commit occurrence");
    assert_eq!(commit.successor(), &misfired);
    assert!(commit.effects().is_empty());
    assert!(commit.supersession_acks().is_empty());

    {
        // Deterministic write-failure injection: receipts INSERTs abort.
        let conn = Connection::open(&path).expect("open sqlite");
        conn.execute_batch(
            "CREATE TRIGGER synthetic_receipt_write_failure
             BEFORE INSERT ON schedule_receipts
             BEGIN SELECT RAISE(ABORT, 'synthetic receipt write failure'); END;",
        )
        .expect("install failing trigger");
    }

    let error = claim_due(&store, claim_request())
        .await
        .expect_err("a store write failure must abort the claim wholesale");
    assert!(
        error
            .to_string()
            .contains("synthetic receipt write failure"),
        "the abort must carry the store failure, got: {error}"
    );

    // Nothing committed: the occurrence row was not terminalized.
    let conn = Connection::open(&path).expect("open sqlite");
    let phase: String = conn
        .query_row(
            "SELECT phase FROM schedule_occurrences WHERE occurrence_id = ?1",
            params![misfired.occurrence_id.to_string()],
            |row| row.get(0),
        )
        .expect("occurrence row present");
    assert_eq!(
        phase, "pending",
        "the transaction must roll back the misfire terminalization"
    );
    let receipts: i64 = conn
        .query_row("SELECT COUNT(*) FROM schedule_receipts", [], |row| {
            row.get(0)
        })
        .expect("count receipts");
    assert_eq!(receipts, 0, "no orphan receipt may commit");
}

#[tokio::test]
async fn tolerant_listing_surfaces_poisoned_schedule_rows_and_strict_listing_stays_strict() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("schedules.sqlite3");
    let store = SqliteScheduleStore::open(&path).expect("open store");

    let healthy = commit_schedule(&store, "healthy").await;
    let poisoned = commit_schedule(&store, "poisoned").await;
    poison_row(
        &path,
        "schedule_schedules",
        "schedule_id",
        "schedule_json",
        &poisoned.schedule_id.to_string(),
    );

    let (schedules, faults) = store
        .list_schedules_with_row_faults(ScheduleFilter::default())
        .await
        .expect("tolerant listing must survive a poisoned row");
    assert_eq!(
        schedules
            .iter()
            .map(|schedule| schedule.schedule_id.clone())
            .collect::<Vec<_>>(),
        vec![healthy.schedule_id.clone()],
    );
    assert_eq!(faults.len(), 1);
    assert_eq!(
        faults[0].schedule_id.as_deref(),
        Some(poisoned.schedule_id.to_string().as_str()),
    );
    assert!(faults[0].occurrence_id.is_none());

    // The strict trait contract is unchanged: whole-listing failure.
    store
        .list_schedules(ScheduleFilter::default())
        .await
        .expect_err("strict listing keeps failing wholesale");
}

/// Ask 18 upgrade-carry: a Deleted tombstone written by a binary generation
/// whose Delete transition did not clear the planning cursor must heal at
/// the durable-format parse boundary — `list()` (strict!) and `get` succeed
/// and the healed tombstone carries no cursor. Before this, such rows
/// needed manual sqlite surgery.
#[tokio::test]
async fn legacy_deleted_tombstone_with_planning_cursor_heals_on_read() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("schedules.sqlite3");
    let store = SqliteScheduleStore::open(&path).expect("open store");

    let schedule = commit_schedule(&store, "to-delete").await;
    let deleted = Schedule::apply(
        Some(schedule),
        ScheduleLifecycleInput::Delete { at_utc: Utc::now() },
    )
    .expect("delete should pass generated authority");
    let tombstone = deleted.schedule().clone();
    let commit = store
        .commit_schedule_mutation(deleted.into_authorized_write(), Vec::new())
        .await
        .expect("commit tombstone");
    let (schedule_commit, occurrence_commits) = commit.into_parts();
    assert_eq!(schedule_commit.successor(), &tombstone);
    assert_eq!(schedule_commit.successor().phase, SchedulePhase::Deleted);
    assert!(occurrence_commits.is_empty());

    // Re-shape the persisted row into the legacy form: planning cursor
    // retained on BOTH the machine state and the projection.
    {
        let conn = Connection::open(&path).expect("open sqlite");
        let json: Vec<u8> = conn
            .query_row(
                "SELECT schedule_json FROM schedule_schedules WHERE schedule_id = ?1",
                params![tombstone.schedule_id.to_string()],
                |row| row.get(0),
            )
            .expect("select tombstone json");
        let mut value = serde_json::from_slice::<serde_json::Value>(&json).expect("parse json");
        value["machine_state"]["planning_cursor_utc_ms"] = serde_json::json!(1_700_000_000_000u64);
        value["planning_cursor_utc"] = serde_json::json!("2023-11-14T22:13:20Z");
        let updated = serde_json::to_vec(&value).expect("serialize legacy tombstone");
        conn.execute(
            "UPDATE schedule_schedules SET schedule_json = ?2 WHERE schedule_id = ?1",
            params![tombstone.schedule_id.to_string(), updated],
        )
        .expect("write legacy tombstone");
    }

    // The STRICT listing must succeed over the legacy tombstone.
    let listed = store
        .list_schedules(ScheduleFilter {
            include_deleted: true,
            ..ScheduleFilter::default()
        })
        .await
        .expect("list over a legacy tombstone must succeed");
    let healed = listed
        .iter()
        .find(|candidate| candidate.schedule_id == tombstone.schedule_id)
        .expect("tombstone listed");
    assert!(
        healed.planning_cursor_utc.is_none(),
        "healing must clear the projection cursor"
    );
    let reserialized = serde_json::to_value(healed).expect("healed tombstone reserializes");
    assert!(
        reserialized["machine_state"]["planning_cursor_utc_ms"].is_null(),
        "healing must clear the machine-state cursor: {reserialized}"
    );

    let fetched = store
        .get_schedule(&tombstone.schedule_id)
        .await
        .expect("get over a legacy tombstone must succeed")
        .expect("tombstone present");
    assert!(fetched.planning_cursor_utc.is_none());
}

// --- Admission evidence from the receipt history ---
//
// A reclaim past the misfire deadline depends on what the occurrence's
// receipt history proves about its earlier attempts' target admission. The
// SQLite store decodes that history from receipt_json (no stage column); the
// in-memory store reads its typed receipts. The rows below drive both stores
// through the same history and expect the same claim scan.

/// How far an occurrence's first attempt got before its executor died.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FirstAttempt {
    /// Claimed only: no dispatch receipt.
    Claimed,
    /// A DispatchStarted receipt and no DispatchAccepted one.
    DispatchStarted,
    /// A DispatchAccepted receipt.
    DispatchAccepted,
}

/// A one-second catch-up window, short enough to pass while a test waits.
fn evidence_schedule_request(name: &str) -> CreateScheduleRequest {
    CreateScheduleRequest {
        misfire_policy: MisfirePolicy::CatchUpWithin { window_seconds: 1 },
        ..sample_schedule_request(name)
    }
}

async fn claim_due_in(store: &dyn ScheduleStore, lease_duration: Duration) -> ClaimDueResult {
    let lease = match store
        .acquire_executor_lease(AcquireScheduleExecutorLeaseRequest {
            owner_id: "admission-evidence-executor".into(),
            lease_duration: Duration::minutes(5),
        })
        .await
        .expect("acquire executor lease")
    {
        AcquireScheduleExecutorLeaseOutcome::Acquired(lease) => lease,
        AcquireScheduleExecutorLeaseOutcome::Busy { .. } => unreachable!("single test executor"),
    };
    let result = store
        .claim_due_occurrences(
            &lease,
            ClaimDueRequest {
                owner_id: "admission-evidence".to_string(),
                limit: 16,
                lease_duration,
            },
        )
        .await
        .expect("claim scan");
    store
        .release_executor_lease(lease)
        .await
        .expect("release executor lease");
    result
}

async fn current_occurrence(store: &dyn ScheduleStore, occurrence_id: &OccurrenceId) -> Occurrence {
    store
        .get_occurrence(occurrence_id)
        .await
        .expect("read occurrence")
        .expect("occurrence exists")
}

/// Plan one occurrence due now under a one-second catch-up window, claim it
/// with a 50 ms lease, record the receipts of `first`, then wait until both
/// the lease and the misfire window have passed.
async fn lapse_past_the_deadline_after(
    store: &dyn ScheduleStore,
    first: FirstAttempt,
    name: &str,
) -> OccurrenceId {
    let mutator = Schedule::apply(
        None,
        ScheduleLifecycleInput::Create(evidence_schedule_request(name)),
    )
    .expect("schedule creation should pass generated authority");
    let schedule = mutator.schedule().clone();
    let _schedule_commit = store
        .commit_schedule_write(mutator.into_authorized_write())
        .await
        .expect("commit schedule");
    let write = Occurrence::planned_write_from_schedule(
        &schedule,
        OccurrenceOrdinal(0),
        Utc::now() - Duration::milliseconds(100),
    )
    .expect("occurrence planning should pass generated authority");
    let occurrence_id = write.occurrence().occurrence_id.clone();
    let _occurrence_commit = store
        .commit_occurrence_write(write)
        .await
        .expect("commit occurrence");

    let claimed = claim_due_in(store, Duration::milliseconds(50)).await;
    assert_eq!(claimed.transitions.len(), 1, "{first:?}: the first claim");
    let claimed = claimed.transitions[0].successor().clone();
    assert_eq!(claimed.attempt_count, 1);
    if first != FirstAttempt::Claimed {
        let started = store
            .transition_occurrence_with_receipt_if_current(
                &occurrence_id,
                1,
                claimed.claim_token(),
                OccurrenceLifecycleInput::DispatchStarted {
                    correlation_id: Some("admission-evidence-correlation".to_string()),
                    at_utc: Utc::now(),
                },
                None,
            )
            .await
            .expect("record the dispatch start")
            .expect("the claim is current");
        if first == FirstAttempt::DispatchAccepted {
            let _accepted = store
                .transition_occurrence_with_receipt_if_current(
                    &occurrence_id,
                    1,
                    started.successor().claim_token(),
                    OccurrenceLifecycleInput::DispatchAccepted {
                        admission_outcome: DeliveryAdmissionOutcome::Accepted,
                        at_utc: Utc::now(),
                    },
                    Some(RuntimeDeliveryOutcome::AdmissionAccepted),
                )
                .await
                .expect("record the admission")
                .expect("the claim is current");
        }
    }
    // The executor dies: the 50 ms lease and the misfire window (one second
    // after due) both pass.
    tokio::time::sleep(std::time::Duration::from_millis(1_300)).await;
    occurrence_id
}

/// What one claim scan after the lapse did to the occurrence.
#[derive(Debug, PartialEq, Eq)]
struct ReclaimView {
    phase: OccurrencePhase,
    attempt_count: u32,
    reclaimed_after_admission: bool,
    reclaimed_after_unproven_dispatch: bool,
    row_faults: usize,
}

async fn reclaim_scan(store: &dyn ScheduleStore, occurrence_id: &OccurrenceId) -> ReclaimView {
    let result = claim_due_in(store, Duration::seconds(60)).await;
    let effects: Vec<OccurrenceLifecycleEffect> = result
        .transitions
        .iter()
        .filter(|commit| commit.successor().occurrence_id == *occurrence_id)
        .flat_map(|commit| commit.effects().iter().cloned())
        .collect();
    let occurrence = current_occurrence(store, occurrence_id).await;
    ReclaimView {
        phase: occurrence.phase,
        attempt_count: occurrence.attempt_count,
        reclaimed_after_admission: effects
            .contains(&OccurrenceLifecycleEffect::ReclaimedAfterAdmission),
        reclaimed_after_unproven_dispatch: effects
            .contains(&OccurrenceLifecycleEffect::ReclaimedAfterUnprovenDispatch),
        row_faults: result.row_faults.len(),
    }
}

/// The SQLite store and the in-memory store derive the same evidence from the
/// same receipt history, one of whose SQLite rows is stored as TEXT:
/// - no dispatch receipt: the lapse past the deadline is not reclaimed (the
///   refused reclaim is the row's typed fault, as before) and the next scan
///   misfires it;
/// - a DispatchStarted receipt only: reclaimed as an unproven dispatch;
/// - a DispatchAccepted receipt: reclaimed as an admitted delivery, with no
///   row fault.
#[tokio::test]
async fn both_stores_derive_the_same_admission_evidence_from_the_receipt_history() {
    for first in [
        FirstAttempt::Claimed,
        FirstAttempt::DispatchStarted,
        FirstAttempt::DispatchAccepted,
    ] {
        let name = format!("admission-evidence-{first:?}");
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("schedules.sqlite3");
        let sqlite = SqliteScheduleStore::open(&path).expect("open store");
        let memory = MemoryScheduleStore::new();

        let sqlite_id = lapse_past_the_deadline_after(&sqlite, first, &name).await;
        let memory_id = lapse_past_the_deadline_after(&memory, first, &name).await;
        if first == FirstAttempt::DispatchAccepted {
            // A receipt row written as TEXT reads like a BLOB one.
            let conn = Connection::open(&path).expect("open sqlite");
            conn.execute(
                "UPDATE schedule_receipts SET receipt_json = CAST(receipt_json AS TEXT) WHERE occurrence_id = ?1",
                params![sqlite_id.to_string()],
            )
            .expect("rewrite receipts as text");
            let text_rows: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM schedule_receipts WHERE occurrence_id = ?1 AND typeof(receipt_json) = 'text'",
                    params![sqlite_id.to_string()],
                    |row| row.get(0),
                )
                .expect("count text receipts");
            assert!(text_rows >= 2, "the history is stored as TEXT: {text_rows}");
        }

        let sqlite_view = reclaim_scan(&sqlite, &sqlite_id).await;
        let memory_view = reclaim_scan(&memory, &memory_id).await;
        let expected = match first {
            FirstAttempt::Claimed => ReclaimView {
                phase: OccurrencePhase::Pending,
                attempt_count: 1,
                reclaimed_after_admission: false,
                reclaimed_after_unproven_dispatch: false,
                row_faults: 1,
            },
            FirstAttempt::DispatchStarted => ReclaimView {
                phase: OccurrencePhase::Claimed,
                attempt_count: 2,
                reclaimed_after_admission: false,
                reclaimed_after_unproven_dispatch: true,
                row_faults: 0,
            },
            FirstAttempt::DispatchAccepted => ReclaimView {
                phase: OccurrencePhase::Claimed,
                attempt_count: 2,
                reclaimed_after_admission: true,
                reclaimed_after_unproven_dispatch: false,
                row_faults: 0,
            },
        };
        assert_eq!(sqlite_view, expected, "{first:?}: the SQLite store");
        assert_eq!(memory_view, expected, "{first:?}: the in-memory store");

        if first == FirstAttempt::Claimed {
            // No recorded dispatch: the misfire policy decides, as before.
            for (store, occurrence_id) in [
                (&sqlite as &dyn ScheduleStore, &sqlite_id),
                (&memory as &dyn ScheduleStore, &memory_id),
            ] {
                let view = reclaim_scan(store, occurrence_id).await;
                assert_eq!(view.phase, OccurrencePhase::Misfired, "{:?}", store.kind());
                assert_eq!(view.row_faults, 0, "{:?}", store.kind());
            }
        }
    }
}

/// An admitted occurrence is reclaimed past its misfire deadline once per
/// lapsed lease until its attempts reach the cap; then it ends
/// delivery_failed with lease_lost and the exhausted detail, never misfired.
/// The scan that expires the last lapsed lease resolves the exhaustion
/// itself, with no row fault: the refused reclaim at the cap is the
/// machine's design, not a row incident.
#[tokio::test]
async fn an_admitted_occurrence_that_used_up_its_reclaims_ends_lease_lost() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("schedules.sqlite3");
    let sqlite = SqliteScheduleStore::open(&path).expect("open store");
    let memory = MemoryScheduleStore::new();
    for store in [&sqlite as &dyn ScheduleStore, &memory as &dyn ScheduleStore] {
        let occurrence_id =
            lapse_past_the_deadline_after(store, FirstAttempt::DispatchAccepted, "exhausted").await;
        // Each scan after a lapsed lease reclaims the next attempt.
        for attempt in 2..=ADMITTED_RECLAIM_ATTEMPT_CAP {
            let result = claim_due_in(store, Duration::milliseconds(50)).await;
            assert!(result.row_faults.is_empty(), "{:?}", result.row_faults);
            let occurrence = current_occurrence(store, &occurrence_id).await;
            assert_eq!(occurrence.phase, OccurrencePhase::Claimed);
            assert_eq!(occurrence.attempt_count, attempt);
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        // At the cap one scan expires the lapsed lease and resolves the
        // exhaustion: no reclaim past the cap, and no row fault for the
        // refused reclaim.
        let result = claim_due_in(store, Duration::seconds(60)).await;
        assert!(
            result.row_faults.is_empty(),
            "{:?}: {:?}",
            store.kind(),
            result.row_faults
        );
        let effects: Vec<OccurrenceLifecycleEffect> = result
            .transitions
            .iter()
            .filter(|commit| commit.successor().occurrence_id == occurrence_id)
            .flat_map(|commit| commit.effects().iter().cloned())
            .collect();
        assert!(
            effects.contains(&OccurrenceLifecycleEffect::LeaseExpired),
            "{:?}: {effects:?}",
            store.kind()
        );
        assert!(
            effects.contains(&OccurrenceLifecycleEffect::DeliveryFailed),
            "{:?}: {effects:?}",
            store.kind()
        );
        let occurrence = current_occurrence(store, &occurrence_id).await;
        assert_eq!(
            occurrence.phase,
            OccurrencePhase::DeliveryFailed,
            "{:?}",
            store.kind()
        );
        assert_eq!(occurrence.attempt_count, ADMITTED_RECLAIM_ATTEMPT_CAP);
        // The last attempt keeps both receipts: its lease expiry and the
        // exhaustion.
        let last_attempt: Vec<DeliveryReceiptStage> = store
            .list_receipts(&occurrence_id)
            .await
            .expect("list receipts")
            .into_iter()
            .filter(|receipt| receipt.attempt == ADMITTED_RECLAIM_ATTEMPT_CAP)
            .map(|receipt| receipt.stage)
            .collect();
        assert!(
            last_attempt.contains(&DeliveryReceiptStage::LeaseExpired)
                && last_attempt.contains(&DeliveryReceiptStage::DeliveryFailed),
            "{:?}: {last_attempt:?}",
            store.kind()
        );
        assert_eq!(
            occurrence.failure_class,
            Some(OccurrenceFailureClass::LeaseLost)
        );
        assert_eq!(
            occurrence.failure_detail.as_deref(),
            Some(
                occurrence
                    .reclaim_exhausted_detail(AdmissionEvidence::Accepted)
                    .as_str()
            )
        );
    }
}

/// Rewrite the stored JSON of `occurrence_id`'s `dispatch_accepted` receipt
/// to the bytes `rewrite` makes of it.
fn rewrite_admission_receipt(
    path: &std::path::Path,
    occurrence_id: &OccurrenceId,
    rewrite: fn(serde_json::Value) -> Vec<u8>,
) {
    let conn = Connection::open(path).expect("open sqlite");
    let receipts: Vec<(String, Vec<u8>)> = conn
        .prepare(
            "SELECT receipt_id, CAST(receipt_json AS BLOB) FROM schedule_receipts WHERE occurrence_id = ?1",
        )
        .expect("prepare the receipt read")
        .query_map(params![occurrence_id.to_string()], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .expect("read the receipt history")
        .collect::<Result<_, _>>()
        .expect("read the receipt rows");
    let mut admissions = receipts.into_iter().filter_map(|(receipt_id, json)| {
        serde_json::from_slice::<serde_json::Value>(&json)
            .ok()
            .filter(|receipt| receipt["stage"] == "dispatch_accepted")
            .map(|receipt| (receipt_id, receipt))
    });
    let (receipt_id, receipt) = admissions.next().expect("the admission receipt");
    assert!(admissions.next().is_none(), "one admission receipt");
    let changed = conn
        .execute(
            "UPDATE schedule_receipts SET receipt_json = ?2 WHERE receipt_id = ?1",
            params![receipt_id, rewrite(receipt)],
        )
        .expect("rewrite the admission receipt");
    assert_eq!(changed, 1);
}

/// A receipt of the history whose stage does not decode is the occurrence's
/// typed fault in the claim scan, never read as missing evidence: the row is
/// neither reclaimed nor misfired, and its neighbors still claim. The
/// admission receipt is made undecodable three ways: bytes that are not JSON,
/// a stage this release does not know, and no stage. Skipping it would read
/// the history as an unproven dispatch and reclaim the row.
#[tokio::test]
async fn a_receipt_whose_stage_does_not_decode_is_the_rows_typed_fault() {
    let cases: [(&str, fn(serde_json::Value) -> Vec<u8>); 3] = [
        ("bytes that are not JSON", |_| b"{not json".to_vec()),
        ("a stage this release does not know", |mut receipt| {
            receipt["stage"] = serde_json::json!("a_stage_of_a_newer_release");
            serde_json::to_vec(&receipt).expect("encode the receipt")
        }),
        ("no stage", |mut receipt| {
            receipt
                .as_object_mut()
                .expect("a receipt object")
                .remove("stage");
            serde_json::to_vec(&receipt).expect("encode the receipt")
        }),
    ];
    for (case, rewrite) in cases {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("schedules.sqlite3");
        let store = SqliteScheduleStore::open(&path).expect("open store");
        let occurrence_id = lapse_past_the_deadline_after(
            &store,
            FirstAttempt::DispatchAccepted,
            "poisoned-history",
        )
        .await;
        rewrite_admission_receipt(&path, &occurrence_id, rewrite);
        let neighbor_schedule = commit_schedule(&store, "healthy-neighbor").await;
        let neighbor = commit_due_occurrence(&store, &neighbor_schedule).await;

        let result = claim_due_in(&store, Duration::seconds(60)).await;
        assert_eq!(result.row_faults.len(), 1, "{case}");
        assert_eq!(
            result.row_faults[0].kind,
            ScheduleStoreRowFaultKind::Deserialization,
            "{case}"
        );
        assert_eq!(
            result.row_faults[0].occurrence_id.as_deref(),
            Some(occurrence_id.to_string().as_str()),
            "{case}"
        );
        assert!(
            result.row_faults[0].detail.contains("receipt history"),
            "{case}: {}",
            result.row_faults[0].detail
        );
        assert!(
            result
                .transitions
                .iter()
                .any(|commit| commit.successor().occurrence_id == neighbor.occurrence_id),
            "{case}: the healthy neighbor still claims"
        );
        // The faulted row keeps its first attempt untouched: still
        // Dispatching after its recorded admission, its lapsed lease neither
        // expired nor reclaimed.
        let untouched = current_occurrence(&store, &occurrence_id).await;
        assert_eq!(untouched.phase, OccurrencePhase::Dispatching, "{case}");
        assert_eq!(untouched.attempt_count, 1, "{case}");
    }
}

/// A receipt whose other fields this build cannot decode (a runtime outcome
/// of a newer release, a corrupt timestamp) still yields its stage: the
/// admission evidence reads, and the lapsed row is reclaimed as an admitted
/// delivery with no row fault. Decoding the whole receipt pinned such a row
/// as a fault on every scan, never claimed, misfired or exhausted.
#[tokio::test]
async fn a_receipt_whose_other_fields_do_not_decode_still_yields_its_stage() {
    let cases: [(&str, fn(serde_json::Value) -> Vec<u8>); 2] = [
        ("a runtime outcome of a newer release", |mut receipt| {
            receipt["runtime_outcome"] =
                serde_json::json!({ "kind": "an_outcome_of_a_newer_release" });
            serde_json::to_vec(&receipt).expect("encode the receipt")
        }),
        ("a corrupt timestamp", |mut receipt| {
            receipt["recorded_at_utc"] = serde_json::json!("not a timestamp");
            serde_json::to_vec(&receipt).expect("encode the receipt")
        }),
    ];
    for (case, rewrite) in cases {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("schedules.sqlite3");
        let store = SqliteScheduleStore::open(&path).expect("open store");
        let occurrence_id = lapse_past_the_deadline_after(
            &store,
            FirstAttempt::DispatchAccepted,
            "newer-receipt-fields",
        )
        .await;
        rewrite_admission_receipt(&path, &occurrence_id, rewrite);

        assert_eq!(
            reclaim_scan(&store, &occurrence_id).await,
            ReclaimView {
                phase: OccurrencePhase::Claimed,
                attempt_count: 2,
                reclaimed_after_admission: true,
                reclaimed_after_unproven_dispatch: false,
                row_faults: 0,
            },
            "{case}"
        );
    }
}

mod reclaimed_dispatch_session_binding {
    use super::*;
    use meerkat_schedule::{OccurrenceFilter, ScheduleId};

    async fn dispatch(store: &dyn ScheduleStore, lease: Duration) -> Occurrence {
        let claims = claim_due_in(store, lease).await;
        assert!(claims.row_faults.is_empty(), "{:?}", claims.row_faults);
        assert_eq!(claims.transitions.len(), 1);
        start_dispatch(
            store,
            claims.transitions[0].successor(),
            claims.store_now_utc,
        )
        .await
    }

    async fn start_dispatch(
        store: &dyn ScheduleStore,
        claimed: &Occurrence,
        at_utc: chrono::DateTime<Utc>,
    ) -> Occurrence {
        assert_eq!(claimed.phase, OccurrencePhase::Claimed);
        let started = store
            .transition_occurrence_with_receipt_if_current(
                &claimed.occurrence_id,
                claimed.attempt_count,
                claimed.claim_token(),
                OccurrenceLifecycleInput::DispatchStarted {
                    correlation_id: Some(claimed.occurrence_id.to_string()),
                    at_utc,
                },
                None,
            )
            .await
            .expect("start dispatch")
            .expect("current claim");
        assert_eq!(started.successor().phase, OccurrencePhase::Dispatching);
        started.successor().clone()
    }

    async fn stored(store: &dyn ScheduleStore, id: &ScheduleId) -> (Schedule, Vec<Occurrence>) {
        let schedule = store.get_schedule(id).await.unwrap().expect("schedule");
        let mut rows = store
            .list_occurrences(OccurrenceFilter {
                schedule_id: Some(id.clone()),
                include_terminal: true,
                ..Default::default()
            })
            .await
            .expect("read all occurrences");
        rows.sort_by_key(|row| row.occurrence_ordinal);
        (schedule, rows)
    }

    fn materializing_target() -> TargetBinding {
        TargetBinding::session(SessionTargetBinding::materialize_on_demand(
            serde_json::from_value(serde_json::json!({"model": "claude-sonnet-4-6"}))
                .expect("session spec"),
            ScheduledSessionAction::Prompt {
                prompt: ContentInput::from("scheduled prompt"),
                system_prompt: None,
                render_metadata: None,
                skill_refs: Vec::new(),
                additional_instructions: Vec::new(),
            },
        ))
    }

    async fn only_current_dispatch_binds(store: Arc<dyn ScheduleStore>) {
        let service = ScheduleService::new(Arc::clone(&store));
        let target = materializing_target();
        let schedule = service
            .create(CreateScheduleRequest {
                trigger: TriggerSpec::Interval(IntervalTriggerSpec {
                    start_at_utc: Utc::now() - Duration::seconds(1),
                    every_seconds: 3600,
                    end_at_utc: None,
                }),
                planning_horizon_occurrences: Some(3),
                target: target.clone(),
                ..sample_schedule_request("reclaimed-materialization")
            })
            .await
            .expect("one due and two future occurrences");
        let id = &schedule.schedule_id;
        let store = store.as_ref();
        let old = dispatch(store, Duration::milliseconds(50)).await;
        let expiry = old.lease_expires_at_utc.expect("first lease");
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while store.get_store_time_utc().await.unwrap() <= expiry {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("first lease expires");
        let current = dispatch(store, Duration::minutes(5)).await;
        assert_eq!(old.occurrence_id, current.occurrence_id);
        assert_eq!(old.schedule_revision, current.schedule_revision);
        assert_eq!((old.attempt_count, current.attempt_count), (1, 2));
        assert_ne!(old.claim_token(), current.claim_token());
        let before = stored(store, id).await;
        assert_eq!(before.0.revision, old.schedule_revision);
        assert_eq!(before.0.target, target);
        assert_eq!(before.1.len(), 3);
        assert_eq!(before.1[0], current);
        assert!(
            before.1[1..]
                .iter()
                .all(|row| row.phase == OccurrencePhase::Pending && row.target_snapshot == target)
        );

        // Even the correct deterministic session id cannot authorize the
        // old dispatch to publish this binding ahead of its replacement.
        let session = current.materialized_session_id();
        let _stale = service
            .bind_materialized_session_for_occurrence(&old, &session)
            .await;
        assert_eq!(stored(store, id).await, before);

        service
            .bind_materialized_session_for_occurrence(&current, &session)
            .await
            .expect("bind the current dispatch");
        let bound = stored(store, id).await;
        let mut expected = target;
        assert!(expected.bind_materialized_session(&session));
        assert_eq!(bound.0.revision, current.schedule_revision);
        assert_eq!(bound.0.target, expected);
        assert_eq!(bound.1.len(), before.1.len());
        for (prior, row) in before.1.iter().zip(&bound.1) {
            assert_eq!(row.occurrence_id, prior.occurrence_id);
            assert_eq!(row.phase, prior.phase);
            assert_eq!(row.attempt_count, prior.attempt_count);
            assert_eq!(row.claim_token(), prior.claim_token());
            assert_eq!(row.target_snapshot, expected);
        }

        // A different late result cannot replace the winner's session.
        let _late = service
            .bind_materialized_session_for_occurrence(&old, &SessionId::new())
            .await;
        assert_eq!(stored(store, id).await, bound);
    }

    #[tokio::test]
    async fn memory_only_current_dispatch_binds() {
        only_current_dispatch_binds(Arc::new(MemoryScheduleStore::new())).await;
    }

    #[tokio::test]
    async fn sqlite_only_current_dispatch_binds() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store =
            SqliteScheduleStore::open(dir.path().join("schedules.sqlite3")).expect("open store");
        only_current_dispatch_binds(Arc::new(store)).await;
    }

    async fn concurrent_dispatch_binding(store: Arc<dyn ScheduleStore>) {
        let service = ScheduleService::new(Arc::clone(&store));
        let competitor = ScheduleService::new(Arc::clone(&store));
        let store = store.as_ref();
        let target = materializing_target();
        let schedule = service
            .create(CreateScheduleRequest {
                trigger: TriggerSpec::Interval(IntervalTriggerSpec {
                    start_at_utc: Utc::now() - Duration::seconds(32),
                    every_seconds: 30,
                    end_at_utc: None,
                }),
                planning_horizon_occurrences: Some(3),
                overlap_policy: OverlapPolicy::AllowConcurrent,
                target: target.clone(),
                ..sample_schedule_request("concurrent-materialization")
            })
            .await
            .expect("two due occurrences and a future fire");
        let id = &schedule.schedule_id;
        let planned = stored(store, id).await;
        assert_eq!(planned.1.len(), 3);
        let pending = &planned.1[2];
        assert_eq!(pending.phase, OccurrencePhase::Pending);
        assert_eq!(pending.claim_token(), None);
        assert!(
            competitor
                .bind_materialized_session_for_occurrence(
                    pending,
                    &pending.materialized_session_id()
                )
                .await
                .is_err()
        );
        assert!(
            competitor
                .record_dispatch_materialization(
                    pending.clone(),
                    &pending.materialized_session_id()
                )
                .await
                .is_err()
        );
        assert_eq!(
            stored(store, id).await,
            planned,
            "a tokenless request cannot publish"
        );

        // Both fires start from the same unbound schedule. Pause B after
        // DispatchStarted so A wins the bind before B requests admission.
        let claims = claim_due_in(store, Duration::minutes(5)).await;
        assert!(claims.row_faults.is_empty(), "{:?}", claims.row_faults);
        assert_eq!(claims.transitions.len(), 2);
        let a = start_dispatch(
            store,
            claims.transitions[0].successor(),
            claims.store_now_utc,
        )
        .await;
        let b = start_dispatch(
            store,
            claims.transitions[1].successor(),
            claims.store_now_utc,
        )
        .await;
        assert_eq!(a.schedule_revision, b.schedule_revision);
        assert_eq!(a.target_snapshot, target);
        assert_eq!(b.target_snapshot, target);
        let winner = a.materialized_session_id();
        let competing = b.materialized_session_id();
        assert_ne!(winner, competing);

        service
            .bind_materialized_session_for_occurrence(&a, &winner)
            .await
            .expect("A wins the binding");
        let bound = stored(store, id).await;
        let mut expected = target;
        assert!(expected.bind_materialized_session(&winner));
        assert_eq!(bound.0.target, expected);
        assert_eq!(bound.0.revision, b.schedule_revision);
        assert_eq!(
            current_occurrence(store, &a.occurrence_id)
                .await
                .target_snapshot,
            expected
        );
        assert_eq!(
            current_occurrence(store, &pending.occurrence_id)
                .await
                .target_snapshot,
            expected
        );
        assert_eq!(
            current_occurrence(store, &b.occurrence_id).await,
            b,
            "B is still current, dispatching and unbound"
        );
        let receipts = store.list_receipts(&b.occurrence_id).await.unwrap();

        let result = competitor
            .bind_materialized_session_for_occurrence(&b, &competing)
            .await;
        assert!(result.is_err(), "B must be rejected before admission");
        assert_eq!(stored(store, id).await, bound);
        assert_eq!(
            store.list_receipts(&b.occurrence_id).await.unwrap(),
            receipts
        );
    }

    #[tokio::test]
    async fn memory_concurrent_dispatch_binding() {
        concurrent_dispatch_binding(Arc::new(MemoryScheduleStore::new())).await;
    }

    #[tokio::test]
    async fn sqlite_concurrent_dispatch_binding() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store =
            SqliteScheduleStore::open(dir.path().join("schedules.sqlite3")).expect("open store");
        concurrent_dispatch_binding(Arc::new(store)).await;
    }
}

#[derive(Clone, Copy, Debug)]
enum DispatchWrite {
    WithReceipt,
    Transition,
    Raw,
    FoldedBatch,
}

/// Start the first attempt at its due time, 16 seconds ago. Its 15-second
/// lease has already elapsed on the real store clock, inside both the
/// 600-second catch-up window and a revise's one-minute planning window.
async fn revise_after_reclaim(store: Arc<dyn ScheduleStore>, first: FirstAttempt) {
    revise_after_reclaim_using(store, first, DispatchWrite::WithReceipt).await;
}

async fn revise_after_reclaim_using(
    store: Arc<dyn ScheduleStore>,
    first: FirstAttempt,
    write: DispatchWrite,
) {
    use meerkat_schedule::{ScheduleStoreError, UpdateScheduleRequest};

    let service = ScheduleService::new(store.clone());
    let created = service
        .create(CreateScheduleRequest {
            trigger: TriggerSpec::Once {
                due_at_utc: Utc::now() - Duration::seconds(16),
            },
            misfire_policy: MisfirePolicy::CatchUpWithin {
                window_seconds: 600,
            },
            ..sample_schedule_request("reclaim before revise")
        })
        .await
        .expect("one-off");
    let id = &created.schedule_id;
    let pending = service.list_occurrences(id).await.unwrap().pop().unwrap();
    let due = pending.due_at_utc;
    let occurrence_id = pending.occurrence_id.clone();
    let token = uuid::Uuid::now_v7();
    let claim = pending
        .apply(OccurrenceLifecycleInput::Claim {
            owner_id: "lost driver".into(),
            at_utc: due,
            lease_expires_at_utc: due + Duration::seconds(15),
            claim_token: token,
            admission_evidence: AdmissionEvidence::None,
        })
        .unwrap();
    let claim_commit = store
        .commit_occurrence_write(claim.into_authorized_write())
        .await
        .unwrap();
    if !matches!(write, DispatchWrite::WithReceipt) {
        let start = OccurrenceLifecycleInput::DispatchStarted {
            correlation_id: Some(occurrence_id.to_string()),
            at_utc: due,
        };
        let accepted = OccurrenceLifecycleInput::DispatchAccepted {
            admission_outcome: DeliveryAdmissionOutcome::Accepted,
            at_utc: due,
        };
        let wait = OccurrenceLifecycleInput::AwaitCompletion { at_utc: due };
        let mut inputs = vec![start];
        if first == FirstAttempt::DispatchAccepted {
            inputs.push(accepted);
        }
        inputs.push(wait);
        if matches!(write, DispatchWrite::FoldedBatch) {
            let mut inputs = inputs.into_iter();
            let mut folded = claim_commit
                .successor()
                .clone()
                .apply(inputs.next().unwrap())
                .unwrap();
            for input in inputs {
                let next = folded.occurrence().clone().apply(input).unwrap();
                folded.absorb_followup(next).unwrap();
            }
            let _commits = store
                .commit_occurrence_writes(vec![folded.into_authorized_write()])
                .await
                .unwrap();
        } else {
            for input in inputs {
                let _commit = match write {
                    DispatchWrite::Raw => {
                        let row = current_occurrence(&*store, &occurrence_id).await;
                        store
                            .commit_occurrence_write(
                                row.apply(input).unwrap().into_authorized_write(),
                            )
                            .await
                            .unwrap()
                    }
                    _ => store
                        .transition_occurrence_if_current(&occurrence_id, 1, Some(token), input)
                        .await
                        .unwrap()
                        .unwrap(),
                };
            }
        }
    } else if first != FirstAttempt::Claimed {
        let _start = store
            .transition_occurrence_with_receipt_if_current(
                &occurrence_id,
                1,
                Some(token),
                OccurrenceLifecycleInput::DispatchStarted {
                    correlation_id: Some(occurrence_id.to_string()),
                    at_utc: due,
                },
                None,
            )
            .await
            .unwrap()
            .unwrap();
        if first == FirstAttempt::DispatchAccepted {
            let _accepted = store
                .transition_occurrence_with_receipt_if_current(
                    &occurrence_id,
                    1,
                    Some(token),
                    OccurrenceLifecycleInput::DispatchAccepted {
                        admission_outcome: DeliveryAdmissionOutcome::Accepted,
                        at_utc: due,
                    },
                    Some(RuntimeDeliveryOutcome::AdmissionAccepted),
                )
                .await
                .unwrap()
                .unwrap();
        }
        let _wait = store
            .transition_occurrence_if_current(
                &occurrence_id,
                1,
                Some(token),
                OccurrenceLifecycleInput::AwaitCompletion { at_utc: due },
            )
            .await
            .unwrap()
            .unwrap();
    }
    // The driver dies. The next one reclaims but has not redispatched.
    let _scan = claim_due_in(&*store, Duration::seconds(15)).await;
    let reclaimed = current_occurrence(&*store, &occurrence_id).await;
    assert_eq!(reclaimed.phase, OccurrencePhase::Claimed);
    assert_eq!(reclaimed.attempt_count, 2);
    assert_eq!(reclaimed.dispatched_at_utc, None);

    let receipts = store.list_receipts(&occurrence_id).await.unwrap();
    for (stage, expected) in [
        (
            DeliveryReceiptStage::DispatchStarted,
            first != FirstAttempt::Claimed,
        ),
        (
            DeliveryReceiptStage::DispatchAccepted,
            first == FirstAttempt::DispatchAccepted,
        ),
    ] {
        assert_eq!(
            receipts.iter().filter(|r| r.stage == stage).count(),
            usize::from(expected),
            "{write:?} must preserve each dispatch receipt exactly once"
        );
    }
    let revise = |window_seconds| UpdateScheduleRequest {
        misfire_policy: Some(MisfirePolicy::CatchUpWithin { window_seconds }),
        ..UpdateScheduleRequest::default()
    };
    let revised = service.update(id, revise(601)).await.unwrap();
    let history = service.list_occurrences(id).await.unwrap();
    let old = history
        .iter()
        .find(|row| row.occurrence_id == occurrence_id)
        .unwrap();
    assert_eq!(old.phase, OccurrencePhase::Superseded);
    assert_eq!(old.dispatched_at_utc, None);
    if first == FirstAttempt::Claimed {
        assert!(
            history
                .iter()
                .any(|row| row.schedule_revision == revised.revision && row.due_at_utc == due)
        );
        return;
    }
    assert_eq!(
        history.len(),
        1,
        "{first:?}: a lost lease cannot authorize another delivery"
    );
    // A second edit sees only the superseded row and its receipts.
    let again = service.update(id, revise(602)).await.unwrap();
    assert_eq!(service.list_occurrences(id).await.unwrap().len(), 1);

    // A stale planner that missed the receipt must also lose at commit.
    let duplicate =
        Occurrence::planned_write_from_schedule(&again, again.next_occurrence_ordinal, due)
            .unwrap();
    assert!(matches!(
        store.commit_occurrence_write(duplicate).await,
        Err(ScheduleStoreError::Concurrency(_))
    ));
}

#[tokio::test]
async fn memory_revise_after_reclaim() {
    for first in [
        FirstAttempt::Claimed,
        FirstAttempt::DispatchStarted,
        FirstAttempt::DispatchAccepted,
    ] {
        revise_after_reclaim(Arc::new(MemoryScheduleStore::new()), first).await;
    }
}

#[tokio::test]
async fn sqlite_revise_after_reclaim() {
    for first in [
        FirstAttempt::Claimed,
        FirstAttempt::DispatchStarted,
        FirstAttempt::DispatchAccepted,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteScheduleStore::open(dir.path().join("revise.sqlite3")).unwrap();
        revise_after_reclaim(Arc::new(store), first).await;
    }
}

#[tokio::test]
async fn raw_revise_after_reclaim() {
    for write in [
        DispatchWrite::Transition,
        DispatchWrite::Raw,
        DispatchWrite::FoldedBatch,
    ] {
        for first in [
            FirstAttempt::DispatchStarted,
            FirstAttempt::DispatchAccepted,
        ] {
            revise_after_reclaim_using(Arc::new(MemoryScheduleStore::new()), first, write).await;
            let dir = tempfile::tempdir().unwrap();
            let store = SqliteScheduleStore::open(dir.path().join("raw-revise.sqlite3")).unwrap();
            revise_after_reclaim_using(Arc::new(store), first, write).await;
        }
    }
}
