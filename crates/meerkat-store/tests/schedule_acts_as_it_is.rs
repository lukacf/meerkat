//! An operation that acts on the schedule as it is applies again when
//! another writer overtakes it.
//!
//! A pause, a resume and a delete name no revision: they act on the schedule
//! as the store holds it. The service reads the schedule, applies the
//! operation and commits a write that carries the state it was made from.
//! When another writer commits to the schedule between that read and that
//! commit, the store refuses the write as a concurrency loss
//! (`ScheduleStoreError::Concurrency`). The refusal says nothing about the
//! caller's request, which named no state to lose: the service reads the
//! schedule again and applies the operation to what it now holds, a small
//! bounded number of times, and only then answers the store's refusal.
//!
//! Every row here runs on the in-memory store and on the SQLite store, with
//! a store double that lets another writer commit first:
//!
//! - an operation overtaken once is applied to the other writer's schedule
//!   and answers as it does without a race, with the other writer's change
//!   kept;
//! - an operation the other writer already satisfied (it paused, it resumed,
//!   it deleted) answers what the operation answers for that state without a
//!   race, and commits what it commits there; a pause for the target behind
//!   a pause by name answers the schedule unchanged and writes nothing;
//! - an operation overtaken at every commit ends at the bound with the
//!   store's refusal, having written nothing of its own;
//! - an update is applied again too, and its caller's precondition is kept:
//!   overtaken by a writer that moved no revision it is applied to the
//!   schedule that writer left; one that names a revision and is overtaken
//!   by a revise answers the revision mismatch, as without a race; one that
//!   names none is applied to the revision the revise left;
//! - the schedule tool door (`meerkat_schedule_pause`) answers the paused
//!   schedule for a pause that was overtaken once.

#![cfg(feature = "sqlite")]
#![allow(clippy::expect_used, clippy::unwrap_used)]

use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};
use meerkat_core::{ContentInput, SessionId};
use meerkat_schedule::{
    AdmissionEvidence, ClaimDueRequest, CreateScheduleRequest, DeliveryReceipt,
    IntervalTriggerSpec, MemoryScheduleStore, MisfirePolicy, MissingTargetPolicy, Occurrence,
    OccurrenceFilter, OccurrenceLifecycleInput, OccurrencePhase, OverlapPolicy,
    RuntimeDeliveryOutcome, Schedule, ScheduleDomainError, ScheduleId, SchedulePhase,
    ScheduleService, ScheduleStore, ScheduleStoreError, ScheduledSessionAction,
    SessionTargetBinding, TargetBinding, TriggerSpec, UpdateScheduleRequest,
};
use meerkat_store::SqliteScheduleStore;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use uuid::Uuid;

type Store = Arc<dyn ScheduleStore>;

/// How often the service commits an operation that acts on the schedule as
/// it is before it answers the store's refusal: once, and three more times.
const COMMITS_AT_THE_BOUND: usize = 4;

/// A store of each kind. The directory keeps the SQLite file for the row.
fn memory_store() -> (Store, Option<tempfile::TempDir>) {
    (Arc::new(MemoryScheduleStore::default()), None)
}

fn sqlite_store() -> (Store, Option<tempfile::TempDir>) {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = SqliteScheduleStore::open(dir.path().join("schedule.sqlite3")).expect("open store");
    (Arc::new(store), Some(dir))
}

/// Due every ten minutes from an hour ago, two occurrences planned at a
/// time.
fn every_ten_minutes() -> CreateScheduleRequest {
    let start_at_utc = DateTime::<Utc>::from_timestamp_millis(
        (Utc::now() - Duration::hours(1)).timestamp_millis(),
    )
    .expect("a timestamp");
    CreateScheduleRequest {
        name: Some("every-ten-minutes".to_string()),
        description: None,
        trigger: TriggerSpec::Interval(IntervalTriggerSpec {
            start_at_utc,
            every_seconds: 600,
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
        misfire_policy: MisfirePolicy::Skip,
        overlap_policy: OverlapPolicy::AllowConcurrent,
        missing_target_policy: MissingTargetPolicy::MarkMisfired,
        labels: BTreeMap::new(),
        planning_horizon_days: Some(1),
        planning_horizon_occurrences: Some(2),
    }
}

async fn stored(store: &Store, schedule_id: &ScheduleId) -> Schedule {
    store
        .get_schedule(schedule_id)
        .await
        .expect("read schedule")
        .expect("the schedule")
}

/// The occurrences of the schedule's revision that have not ended.
async fn outstanding_occurrences(store: &Store, schedule: &Schedule) -> Vec<Occurrence> {
    store
        .list_occurrences(OccurrenceFilter {
            schedule_id: Some(schedule.schedule_id.clone()),
            include_terminal: false,
            ..OccurrenceFilter::default()
        })
        .await
        .expect("list occurrences")
        .into_iter()
        .filter(|occurrence| occurrence.schedule_revision == schedule.revision)
        .collect()
}

async fn pending_occurrences(store: &Store, schedule: &Schedule) -> Vec<Occurrence> {
    outstanding_occurrences(store, schedule)
        .await
        .into_iter()
        .filter(|occurrence| occurrence.phase == OccurrencePhase::Pending)
        .collect()
}

async fn pending_due_times(store: &Store, schedule: &Schedule) -> Vec<DateTime<Utc>> {
    pending_occurrences(store, schedule)
        .await
        .into_iter()
        .map(|occurrence| occurrence.due_at_utc)
        .collect()
}

/// A planning horizon of three occurrences where the schedule was created
/// with two: an update to it plans one more due time. It names the revision
/// its caller read, when the caller gives one.
fn a_wider_planning_horizon(read: Option<&Schedule>) -> UpdateScheduleRequest {
    UpdateScheduleRequest {
        expected_revision: read.map(|schedule| schedule.revision),
        planning_horizon_occurrences: Some(3),
        ..UpdateScheduleRequest::default()
    }
}

/// Write a pending occurrence of the schedule's revision for the due time
/// after its planning cursor straight through the store, as no planner
/// does: the schedule and its cursor stay as they are.
async fn write_the_due_time_after_the_planning_cursor(
    store: &Store,
    schedule_id: &ScheduleId,
) -> Occurrence {
    let schedule = stored(store, schedule_id).await;
    let cursor_utc = schedule
        .planning_cursor_utc
        .expect("the schedule has planned");
    let foreign = Occurrence::planned_write_from_schedule(
        &schedule,
        schedule.next_occurrence_ordinal,
        cursor_utc + Duration::seconds(600),
    )
    .expect("a planned occurrence");
    let written = foreign.occurrence().clone();
    let _written = store
        .commit_occurrence_write(foreign)
        .await
        .expect("the next due time's occurrence is written");
    written
}

/// Claim a pending occurrence, as the driver does. The claim is made at the
/// occurrence's own due time: an occurrence is claimed once it is due.
async fn claim(store: &Store, pending: Occurrence) {
    let now_utc = pending.due_at_utc;
    let claim = pending
        .apply(OccurrenceLifecycleInput::Claim {
            owner_id: "the-driver".to_string(),
            at_utc: now_utc,
            lease_expires_at_utc: now_utc + Duration::minutes(10),
            claim_token: Uuid::now_v7(),
            admission_evidence: AdmissionEvidence::None,
        })
        .expect("a claim");
    let _claimed = store
        .commit_occurrence_write(claim.into_authorized_write())
        .await
        .expect("the claim is written");
}

fn assert_one_occurrence_for_each_due_time(occurrences: &[Occurrence]) {
    let due_times: Vec<_> = occurrences
        .iter()
        .map(|occurrence| occurrence.due_at_utc)
        .collect();
    assert_eq!(
        due_times.iter().collect::<BTreeSet<_>>().len(),
        due_times.len(),
        "a due time has two occurrences: {due_times:?}"
    );
}

/// What the other writer does to the schedule when it overtakes.
#[derive(Clone, Copy)]
enum OtherWriter {
    /// It describes the schedule anew: the schedule's state changes, its
    /// phase and its revision do not.
    Describes,
    /// It pauses the schedule by name.
    Pauses,
    /// It resumes the schedule by name.
    Resumes,
    /// It revises the schedule: it gives it another trigger, which raises
    /// the schedule's revision.
    Revises,
    /// It is another planner: it widens the schedule's planning horizon,
    /// which plans the next due time and moves the planning cursor on the
    /// schedule. No new revision.
    PlansAhead,
    /// It is the driver: it claims the schedule's earliest pending
    /// occurrence. The schedule is not written.
    ClaimsAPendingOccurrence,
    /// Start an already claimed delivery after the revise has planned.
    StartsDispatch { complete: bool },
    /// It writes a pending occurrence for the due time after the planning
    /// cursor straight through the store. The schedule is not written.
    WritesTheNextDueTime,
    /// It deletes the schedule.
    Deletes,
}

/// Due every twenty minutes from an hour ago: another trigger than the
/// schedule was created with, so an update to it is a revise.
fn every_twenty_minutes() -> TriggerSpec {
    let start_at_utc = DateTime::<Utc>::from_timestamp_millis(
        (Utc::now() - Duration::hours(1)).timestamp_millis(),
    )
    .expect("a timestamp");
    TriggerSpec::Interval(IntervalTriggerSpec {
        start_at_utc,
        every_seconds: 1200,
        end_at_utc: None,
    })
}

/// A rename by a caller that read the schedule at `read`: it names that
/// revision. A rename moves no revision.
fn rename_at(read: &Schedule) -> UpdateScheduleRequest {
    UpdateScheduleRequest {
        expected_revision: Some(read.revision),
        name: Some("renamed".to_string()),
        ..UpdateScheduleRequest::default()
    }
}

fn renamed(schedule: &Schedule) -> bool {
    schedule.config.name.as_deref() == Some("renamed")
}

/// The inner store with another writer that commits to the schedule first:
/// before each of the first `overtakes` commits of a schedule write, the
/// other writer commits its own change to that schedule on the inner store.
/// The overtaken write is then handed to the inner store as it was made.
/// Everything else is the inner store's.
struct OvertakenCommits {
    inner: Store,
    schedule_id: ScheduleId,
    other_writer: OtherWriter,
    overtakes_left: AtomicUsize,
    /// The schedule commits the service under test handed over.
    commits: AtomicUsize,
}

impl OvertakenCommits {
    fn new(
        inner: Store,
        schedule_id: ScheduleId,
        other_writer: OtherWriter,
        overtakes: usize,
    ) -> Arc<Self> {
        Arc::new(Self {
            inner,
            schedule_id,
            other_writer,
            overtakes_left: AtomicUsize::new(overtakes),
            commits: AtomicUsize::new(0),
        })
    }

    fn commits(&self) -> usize {
        self.commits.load(Ordering::SeqCst)
    }

    /// Count the commit, and let the other writer commit first while it has
    /// overtakes left.
    async fn before_a_schedule_commit(&self) {
        let commit = self.commits.fetch_add(1, Ordering::SeqCst) + 1;
        let overtakes = self
            .overtakes_left
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                left.checked_sub(1)
            })
            .is_ok();
        if !overtakes {
            return;
        }
        let other = ScheduleService::new(Arc::clone(&self.inner));
        match self.other_writer {
            OtherWriter::Describes => {
                other
                    .update(
                        &self.schedule_id,
                        UpdateScheduleRequest {
                            description: Some(format!("described before commit {commit}")),
                            ..UpdateScheduleRequest::default()
                        },
                    )
                    .await
                    .expect("the other writer describes the schedule");
            }
            OtherWriter::Pauses => {
                other
                    .pause(&self.schedule_id)
                    .await
                    .expect("the other writer pauses the schedule");
            }
            OtherWriter::Resumes => {
                other
                    .resume(&self.schedule_id)
                    .await
                    .expect("the other writer resumes the schedule");
            }
            OtherWriter::Revises => {
                other
                    .update(
                        &self.schedule_id,
                        UpdateScheduleRequest {
                            trigger: Some(every_twenty_minutes()),
                            ..UpdateScheduleRequest::default()
                        },
                    )
                    .await
                    .expect("the other writer revises the schedule");
            }
            OtherWriter::PlansAhead => {
                other
                    .update(&self.schedule_id, a_wider_planning_horizon(None))
                    .await
                    .expect("the other planner plans ahead");
            }
            OtherWriter::ClaimsAPendingOccurrence => {
                let schedule = stored(&self.inner, &self.schedule_id).await;
                let earliest = pending_occurrences(&self.inner, &schedule)
                    .await
                    .into_iter()
                    .min_by_key(|occurrence| occurrence.due_at_utc)
                    .expect("a pending occurrence");
                claim(&self.inner, earliest).await;
            }
            OtherWriter::StartsDispatch { complete } => {
                let schedule = stored(&self.inner, &self.schedule_id).await;
                let claimed = outstanding_occurrences(&self.inner, &schedule)
                    .await
                    .into_iter()
                    .find(|row| row.phase == OccurrencePhase::Claimed)
                    .expect("claimed before the update read its pending occurrences");
                self.inner
                    .transition_occurrence_with_receipt_if_current(
                        &claimed.occurrence_id,
                        claimed.attempt_count,
                        claimed.claim_token(),
                        OccurrenceLifecycleInput::DispatchStarted {
                            correlation_id: Some(claimed.occurrence_id.to_string()),
                            at_utc: claimed.due_at_utc,
                        },
                        None,
                    )
                    .await
                    .expect("start dispatch")
                    .expect("current claim");
                if complete {
                    self.inner
                        .transition_occurrence_with_receipt_if_current(
                            &claimed.occurrence_id,
                            claimed.attempt_count,
                            claimed.claim_token(),
                            OccurrenceLifecycleInput::Complete {
                                at_utc: claimed.due_at_utc,
                            },
                            None,
                        )
                        .await
                        .expect("complete dispatch")
                        .expect("current dispatch");
                }
            }
            OtherWriter::WritesTheNextDueTime => {
                let _pending =
                    write_the_due_time_after_the_planning_cursor(&self.inner, &self.schedule_id)
                        .await;
            }
            OtherWriter::Deletes => {
                other
                    .delete(&self.schedule_id)
                    .await
                    .expect("the other writer deletes the schedule");
            }
        }
    }
}

#[async_trait]
impl ScheduleStore for OvertakenCommits {
    fn kind(&self) -> meerkat_schedule::ScheduleStoreKind {
        self.inner.kind()
    }

    fn wake_mode(&self) -> meerkat_schedule::ScheduleStoreWakeMode {
        self.inner.wake_mode()
    }

    async fn wait_for_durable_wake(&self) -> Result<(), ScheduleStoreError> {
        self.inner.wait_for_durable_wake().await
    }

    async fn acquire_executor_lease(
        &self,
        request: meerkat_schedule::AcquireScheduleExecutorLeaseRequest,
    ) -> Result<meerkat_schedule::AcquireScheduleExecutorLeaseOutcome, ScheduleStoreError> {
        self.inner.acquire_executor_lease(request).await
    }

    async fn renew_executor_lease(
        &self,
        request: meerkat_schedule::RenewScheduleExecutorLeaseRequest,
    ) -> Result<meerkat_schedule::RenewScheduleExecutorLeaseOutcome, ScheduleStoreError> {
        self.inner.renew_executor_lease(request).await
    }

    async fn release_executor_lease(
        &self,
        lease: meerkat_schedule::ScheduleExecutorLease,
    ) -> Result<(), ScheduleStoreError> {
        self.inner.release_executor_lease(lease).await
    }

    async fn get_store_time_utc(&self) -> Result<DateTime<Utc>, ScheduleStoreError> {
        self.inner.get_store_time_utc().await
    }

    async fn next_action_time_utc(
        &self,
    ) -> Result<meerkat_schedule::ScheduleStoreActionTime, ScheduleStoreError> {
        self.inner.next_action_time_utc().await
    }

    async fn read_due_refill_candidates(
        &self,
        limit: usize,
    ) -> Result<meerkat_schedule::ScheduleRefillBatch, ScheduleStoreError> {
        self.inner.read_due_refill_candidates(limit).await
    }

    async fn commit_schedule_write(
        &self,
        write: meerkat_schedule::AuthorizedScheduleWrite,
    ) -> Result<meerkat_schedule::ScheduleTransitionCommit, ScheduleStoreError> {
        self.before_a_schedule_commit().await;
        self.inner.commit_schedule_write(write).await
    }

    async fn get_schedule(
        &self,
        schedule_id: &ScheduleId,
    ) -> Result<Option<Schedule>, ScheduleStoreError> {
        self.inner.get_schedule(schedule_id).await
    }

    async fn list_schedules(
        &self,
        filter: meerkat_schedule::ScheduleFilter,
    ) -> Result<Vec<Schedule>, ScheduleStoreError> {
        self.inner.list_schedules(filter).await
    }

    async fn commit_occurrence_write(
        &self,
        write: meerkat_schedule::AuthorizedOccurrenceWrite,
    ) -> Result<meerkat_schedule::OccurrenceTransitionCommit, ScheduleStoreError> {
        self.inner.commit_occurrence_write(write).await
    }

    async fn commit_occurrence_writes(
        &self,
        writes: Vec<meerkat_schedule::AuthorizedOccurrenceWrite>,
    ) -> Result<Vec<meerkat_schedule::OccurrenceTransitionCommit>, ScheduleStoreError> {
        self.inner.commit_occurrence_writes(writes).await
    }

    async fn commit_schedule_mutation(
        &self,
        schedule: meerkat_schedule::AuthorizedScheduleWrite,
        occurrences: Vec<meerkat_schedule::AuthorizedOccurrenceWrite>,
    ) -> Result<meerkat_schedule::ScheduleMutationCommit, ScheduleStoreError> {
        self.before_a_schedule_commit().await;
        self.inner
            .commit_schedule_mutation(schedule, occurrences)
            .await
    }

    async fn commit_schedule_refill(
        &self,
        schedule: meerkat_schedule::AuthorizedScheduleWrite,
        occurrences: Vec<meerkat_schedule::AuthorizedOccurrenceWrite>,
        next_refill_at_utc: Option<DateTime<Utc>>,
    ) -> Result<meerkat_schedule::ScheduleMutationCommit, ScheduleStoreError> {
        self.before_a_schedule_commit().await;
        self.inner
            .commit_schedule_refill(schedule, occurrences, next_refill_at_utc)
            .await
    }

    async fn record_refill_deadline_if_current(
        &self,
        schedule_id: &ScheduleId,
        expected_revision: meerkat_schedule::ScheduleRevision,
        expected_refill_at_utc: DateTime<Utc>,
        next_refill_at_utc: Option<DateTime<Utc>>,
    ) -> Result<(), ScheduleStoreError> {
        self.inner
            .record_refill_deadline_if_current(
                schedule_id,
                expected_revision,
                expected_refill_at_utc,
                next_refill_at_utc,
            )
            .await
    }

    async fn get_occurrence(
        &self,
        occurrence_id: &meerkat_schedule::OccurrenceId,
    ) -> Result<Option<Occurrence>, ScheduleStoreError> {
        self.inner.get_occurrence(occurrence_id).await
    }

    async fn list_occurrences(
        &self,
        filter: OccurrenceFilter,
    ) -> Result<Vec<Occurrence>, ScheduleStoreError> {
        self.inner.list_occurrences(filter).await
    }

    async fn list_receipts(
        &self,
        occurrence_id: &meerkat_schedule::OccurrenceId,
    ) -> Result<Vec<DeliveryReceipt>, ScheduleStoreError> {
        self.inner.list_receipts(occurrence_id).await
    }

    async fn claim_due_occurrences(
        &self,
        lease: &meerkat_schedule::ScheduleExecutorLease,
        request: ClaimDueRequest,
    ) -> Result<meerkat_schedule::ClaimDueResult, ScheduleStoreError> {
        self.inner.claim_due_occurrences(lease, request).await
    }

    async fn renew_occurrence_lease_if_current(
        &self,
        request: meerkat_schedule::RenewOccurrenceLeaseRequest,
    ) -> Result<meerkat_schedule::RenewOccurrenceLeaseResult, ScheduleStoreError> {
        self.inner.renew_occurrence_lease_if_current(request).await
    }

    async fn transition_occurrence_if_current(
        &self,
        occurrence_id: &meerkat_schedule::OccurrenceId,
        expected_attempt: u32,
        expected_claim_token: Option<Uuid>,
        transition: OccurrenceLifecycleInput,
    ) -> Result<Option<meerkat_schedule::OccurrenceTransitionCommit>, ScheduleStoreError> {
        self.inner
            .transition_occurrence_if_current(
                occurrence_id,
                expected_attempt,
                expected_claim_token,
                transition,
            )
            .await
    }

    async fn transition_occurrence_with_receipt_if_current(
        &self,
        occurrence_id: &meerkat_schedule::OccurrenceId,
        expected_attempt: u32,
        expected_claim_token: Option<Uuid>,
        transition: OccurrenceLifecycleInput,
        runtime_outcome: Option<RuntimeDeliveryOutcome>,
    ) -> Result<Option<meerkat_schedule::OccurrenceTransitionCommit>, ScheduleStoreError> {
        self.inner
            .transition_occurrence_with_receipt_if_current(
                occurrence_id,
                expected_attempt,
                expected_claim_token,
                transition,
                runtime_outcome,
            )
            .await
    }
}

/// A schedule on `inner` and a service whose commits to it another writer
/// overtakes `overtakes` times. `paused` first pauses the schedule by name.
async fn overtaken_service(
    inner: &Store,
    other_writer: OtherWriter,
    overtakes: usize,
    paused: bool,
) -> (ScheduleService, Arc<OvertakenCommits>, ScheduleId) {
    let plain = ScheduleService::new(Arc::clone(inner));
    let created = plain
        .create(every_ten_minutes())
        .await
        .expect("create the schedule");
    if paused {
        plain
            .pause(&created.schedule_id)
            .await
            .expect("pause the schedule");
    }
    let overtaken = OvertakenCommits::new(
        Arc::clone(inner),
        created.schedule_id.clone(),
        other_writer,
        overtakes,
    );
    let store: Store = overtaken.clone();
    (ScheduleService::new(store), overtaken, created.schedule_id)
}

fn described_by_the_other_writer(schedule: &Schedule) -> bool {
    schedule
        .config
        .description
        .as_deref()
        .is_some_and(|description| description.starts_with("described before commit"))
}

/// A pause whose commit another writer overtook is applied to the schedule
/// that writer left: the schedule is paused, and the other writer's
/// description stands.
async fn a_pause_overtaken_once_pauses_the_schedule_the_other_writer_left(inner: Store) {
    let (service, overtaken, schedule_id) =
        overtaken_service(&inner, OtherWriter::Describes, 1, false).await;

    let paused = service.pause(&schedule_id).await;

    let paused = paused.expect("a pause names no revision and is applied again when overtaken");
    assert_eq!(paused.phase, SchedulePhase::Paused);
    assert!(described_by_the_other_writer(&paused), "{paused:?}");
    assert_eq!(overtaken.commits(), 2, "the overtaken commit and one more");
    let held = stored(&inner, &schedule_id).await;
    assert_eq!(held.phase, SchedulePhase::Paused);
    assert!(described_by_the_other_writer(&held), "{held:?}");
}

/// A delete whose commit another writer overtook deletes the schedule that
/// writer left.
async fn a_delete_overtaken_once_deletes_the_schedule_the_other_writer_left(inner: Store) {
    let (service, overtaken, schedule_id) =
        overtaken_service(&inner, OtherWriter::Describes, 1, false).await;

    let deleted = service.delete(&schedule_id).await;

    let deleted = deleted.expect("a delete names no revision and is applied again when overtaken");
    assert_eq!(deleted.phase, SchedulePhase::Deleted);
    assert!(described_by_the_other_writer(&deleted), "{deleted:?}");
    assert_eq!(overtaken.commits(), 2);
    let held = stored(&inner, &schedule_id).await;
    assert_eq!(held.phase, SchedulePhase::Deleted);
    assert!(
        pending_due_times(&inner, &held).await.is_empty(),
        "a deleted schedule holds no pending occurrence"
    );
}

/// A resume whose commit another writer overtook resumes the schedule that
/// writer left, and plans its occurrences once: no due time twice.
async fn a_resume_overtaken_once_resumes_and_plans_once(inner: Store) {
    let (service, overtaken, schedule_id) =
        overtaken_service(&inner, OtherWriter::Describes, 1, true).await;

    let resumed = service.resume(&schedule_id).await;

    let resumed = resumed.expect("a resume names no revision and is applied again when overtaken");
    assert_eq!(resumed.phase, SchedulePhase::Active);
    assert!(described_by_the_other_writer(&resumed), "{resumed:?}");
    assert_eq!(overtaken.commits(), 2);
    let held = stored(&inner, &schedule_id).await;
    assert_eq!(held.phase, SchedulePhase::Active);
    let due_times = pending_due_times(&inner, &held).await;
    assert!(
        !due_times.is_empty(),
        "the resume planned the schedule's occurrences"
    );
    assert_eq!(
        due_times.iter().collect::<BTreeSet<_>>().len(),
        due_times.len(),
        "no due time is planned twice: {due_times:?}"
    );
}

/// The two operations a target's owner sends act on the schedule as it is
/// too: a pause for the target and a resume for the target that another
/// writer overtook are applied again, and say that they changed the
/// schedule.
async fn a_pause_and_a_resume_for_the_target_overtaken_once_are_applied_again(inner: Store) {
    let (service, overtaken, schedule_id) =
        overtaken_service(&inner, OtherWriter::Describes, 1, false).await;

    let paused = service.pause_for_target(&schedule_id).await;

    let (paused, changed) = paused.expect("a pause for the target is applied again when overtaken");
    assert!(changed);
    assert_eq!(paused.phase, SchedulePhase::Paused);
    assert_eq!(overtaken.commits(), 2);

    let again = OvertakenCommits::new(
        Arc::clone(&inner),
        schedule_id.clone(),
        OtherWriter::Describes,
        1,
    );
    let store: Store = again.clone();
    let resumed = ScheduleService::new(store)
        .resume_for_target(&schedule_id)
        .await;

    let (resumed, changed) =
        resumed.expect("a resume for the target is applied again when overtaken");
    assert!(changed);
    assert_eq!(resumed.phase, SchedulePhase::Active);
    assert_eq!(again.commits(), 2);
    assert_eq!(
        stored(&inner, &schedule_id).await.phase,
        SchedulePhase::Active
    );
}

/// The class and text of what an operation answers, for comparing an
/// overtaken operation with the same operation without a race.
fn answer(result: &Result<Schedule, ScheduleDomainError>) -> String {
    match result {
        Ok(schedule) => format!("ok: {:?}", schedule.phase),
        Err(error) => format!("refused: {error}"),
    }
}

/// When the other writer did what the operation asks (it paused the
/// schedule), the pause that reads again answers what a pause of a paused
/// schedule answers without a race, and commits what that pause commits:
/// nothing more than the overtaken commit is its own.
async fn a_pause_the_other_writer_made_first_answers_as_a_pause_of_a_paused_schedule(
    inner: Store,
    without_a_race: Store,
) {
    let (unraced, counted, paused_id) =
        overtaken_service(&without_a_race, OtherWriter::Describes, 0, true).await;
    let a_pause_of_a_paused_schedule = answer(&unraced.pause(&paused_id).await);

    let (service, overtaken, schedule_id) =
        overtaken_service(&inner, OtherWriter::Pauses, 1, false).await;

    let paused = service.pause(&schedule_id).await;

    assert_eq!(
        answer(&paused),
        a_pause_of_a_paused_schedule,
        "the pause read the schedule again and answered for the state it found"
    );
    assert_eq!(
        stored(&inner, &schedule_id).await.phase,
        SchedulePhase::Paused
    );
    assert_eq!(
        overtaken.commits(),
        1 + counted.commits(),
        "the overtaken commit, and what a pause of a paused schedule commits without a race"
    );
}

/// When the other writer resumed the schedule, the resume that reads again
/// answers what a resume of an active schedule answers without a race.
async fn a_resume_the_other_writer_made_first_answers_as_a_resume_of_an_active_schedule(
    inner: Store,
    without_a_race: Store,
) {
    let (unraced, counted, active_id) =
        overtaken_service(&without_a_race, OtherWriter::Describes, 0, false).await;
    let a_resume_of_an_active_schedule =
        answer(&unraced.resume(&active_id).await).replace(&active_id.to_string(), "<the schedule>");

    let (service, overtaken, schedule_id) =
        overtaken_service(&inner, OtherWriter::Resumes, 1, true).await;

    let resumed = service.resume(&schedule_id).await;

    assert_eq!(
        answer(&resumed).replace(&schedule_id.to_string(), "<the schedule>"),
        a_resume_of_an_active_schedule,
        "the resume read the schedule again and answered for the state it found"
    );
    let held = stored(&inner, &schedule_id).await;
    assert_eq!(held.phase, SchedulePhase::Active);
    assert_eq!(
        overtaken.commits(),
        1 + counted.commits(),
        "the overtaken commit, and what a resume of an active schedule commits without a race"
    );
    let due_times = pending_due_times(&inner, &held).await;
    assert_eq!(
        due_times.iter().collect::<BTreeSet<_>>().len(),
        due_times.len(),
        "no due time is planned twice: {due_times:?}"
    );
}

/// A pause for the target whose commit a pause by name overtook reads a
/// paused schedule: it answers that schedule unchanged, says that it
/// changed nothing, and writes nothing. The pause stays the other writer's,
/// a pause by name.
async fn a_pause_for_the_target_behind_a_pause_by_name_answers_unchanged(inner: Store) {
    let (service, overtaken, schedule_id) =
        overtaken_service(&inner, OtherWriter::Pauses, 1, false).await;

    let (paused, changed) = service
        .pause_for_target(&schedule_id)
        .await
        .expect("a pause for the target of a schedule paused meanwhile answers the schedule");

    assert!(!changed, "the other writer's pause stands: {paused:?}");
    assert_eq!(paused.phase, SchedulePhase::Paused);
    assert!(!paused.paused_for_target(), "the pause is a pause by name");
    assert_eq!(overtaken.commits(), 1, "only the overtaken commit");
    let held = stored(&inner, &schedule_id).await;
    assert_eq!(held.phase, SchedulePhase::Paused);
    assert!(!held.paused_for_target());
}

/// When the other writer deleted the schedule, the delete that reads again
/// answers what a delete of a deleted schedule answers without a race.
async fn a_delete_the_other_writer_made_first_answers_as_a_delete_of_a_deleted_schedule(
    inner: Store,
    without_a_race: Store,
) {
    let (unraced, counted, deleted_id) =
        overtaken_service(&without_a_race, OtherWriter::Describes, 0, false).await;
    ScheduleService::new(Arc::clone(&without_a_race))
        .delete(&deleted_id)
        .await
        .expect("the first delete");
    let a_delete_of_a_deleted_schedule = answer(&unraced.delete(&deleted_id).await);

    let (service, overtaken, schedule_id) =
        overtaken_service(&inner, OtherWriter::Deletes, 1, false).await;

    let deleted = service.delete(&schedule_id).await;

    assert_eq!(
        answer(&deleted),
        a_delete_of_a_deleted_schedule,
        "the delete read the schedule again and answered for the state it found"
    );
    assert_eq!(
        stored(&inner, &schedule_id).await.phase,
        SchedulePhase::Deleted
    );
    assert_eq!(
        overtaken.commits(),
        1 + counted.commits(),
        "the overtaken commit, and what a delete of a deleted schedule commits without a race"
    );
}

/// An operation another writer overtakes at every commit ends at the bound:
/// it answers the store's refusal, the typed concurrency loss, after a
/// fixed small number of commits, and the schedule holds nothing of it.
async fn a_pause_overtaken_at_every_commit_ends_at_the_bound_with_the_stores_refusal(inner: Store) {
    let (service, overtaken, schedule_id) =
        overtaken_service(&inner, OtherWriter::Describes, usize::MAX, false).await;

    let paused = service.pause(&schedule_id).await;

    assert!(
        matches!(
            &paused,
            Err(ScheduleDomainError::Store(ScheduleStoreError::Concurrency(detail)))
                if detail.contains("write precondition")
        ),
        "a pause that is overtaken every time answers the store's concurrency loss: {paused:?}"
    );
    assert_eq!(
        overtaken.commits(),
        COMMITS_AT_THE_BOUND,
        "the pause is committed once and applied again three times"
    );
    let held = stored(&inner, &schedule_id).await;
    assert_eq!(
        held.phase,
        SchedulePhase::Active,
        "nothing of the pause was written"
    );
    assert!(described_by_the_other_writer(&held), "{held:?}");
}

/// An update whose commit another writer overtook is applied again when the
/// revision its caller named still holds: the other writer described the
/// schedule, which moves no revision, so the rename is applied to the
/// schedule that writer left and both changes stand.
async fn an_update_overtaken_by_a_writer_that_moved_no_revision_is_applied(inner: Store) {
    let (service, overtaken, schedule_id) =
        overtaken_service(&inner, OtherWriter::Describes, 1, false).await;
    let read = stored(&inner, &schedule_id).await;

    let updated = service
        .update(&schedule_id, rename_at(&read))
        .await
        .expect("an update whose named revision still holds is applied again when overtaken");

    assert!(renamed(&updated), "{updated:?}");
    assert!(described_by_the_other_writer(&updated), "{updated:?}");
    assert_eq!(
        updated.revision, read.revision,
        "a rename moves no revision"
    );
    assert_eq!(overtaken.commits(), 2, "the overtaken commit and one more");
    let held = stored(&inner, &schedule_id).await;
    assert!(renamed(&held), "{held:?}");
    assert!(described_by_the_other_writer(&held), "{held:?}");
    assert_eq!(held.revision, read.revision);
}

/// An update that names a revision and is overtaken by a revise answers the
/// revision mismatch: what the same update answers without a race for a
/// schedule that was revised after its caller read it. It is not an internal
/// error, and nothing of the update is written.
async fn an_update_overtaken_by_a_revise_answers_the_revision_mismatch(
    inner: Store,
    without_a_race: Store,
) {
    let (unraced, counted, revised_id) =
        overtaken_service(&without_a_race, OtherWriter::Describes, 0, false).await;
    let read_before_the_revise = stored(&without_a_race, &revised_id).await;
    ScheduleService::new(Arc::clone(&without_a_race))
        .update(
            &revised_id,
            UpdateScheduleRequest {
                trigger: Some(every_twenty_minutes()),
                ..UpdateScheduleRequest::default()
            },
        )
        .await
        .expect("the revise");
    let an_update_at_a_stale_revision = answer(
        &unraced
            .update(&revised_id, rename_at(&read_before_the_revise))
            .await,
    )
    .replace(&revised_id.to_string(), "<the schedule>");

    let (service, overtaken, schedule_id) =
        overtaken_service(&inner, OtherWriter::Revises, 1, false).await;
    let read = stored(&inner, &schedule_id).await;

    let updated = service.update(&schedule_id, rename_at(&read)).await;

    assert!(
        matches!(&updated, Err(ScheduleDomainError::InvalidSchedule(_))),
        "an update whose named revision moved answers the revision mismatch: {updated:?}"
    );
    assert_eq!(
        answer(&updated).replace(&schedule_id.to_string(), "<the schedule>"),
        an_update_at_a_stale_revision,
        "the update read the schedule again and answered for the revision it found"
    );
    assert_eq!(
        overtaken.commits(),
        1 + counted.commits(),
        "the overtaken commit, and what an update at a stale revision commits without a race"
    );
    let held = stored(&inner, &schedule_id).await;
    assert!(
        held.revision > read.revision,
        "the other writer's revise stands"
    );
    assert!(
        !renamed(&held),
        "nothing of the update was written: {held:?}"
    );
}

/// An update that names no revision acts on the schedule as it is: overtaken
/// by a revise, it is applied to the revision that writer left.
async fn an_update_that_names_no_revision_is_applied_to_the_revision_a_revise_left(inner: Store) {
    let (service, overtaken, schedule_id) =
        overtaken_service(&inner, OtherWriter::Revises, 1, false).await;
    let read = stored(&inner, &schedule_id).await;

    let updated = service
        .update(
            &schedule_id,
            UpdateScheduleRequest {
                name: Some("renamed".to_string()),
                ..UpdateScheduleRequest::default()
            },
        )
        .await
        .expect("an update that names no revision is applied again when overtaken");

    assert!(renamed(&updated), "{updated:?}");
    assert!(
        updated.revision > read.revision,
        "the other writer's revise stands"
    );
    assert!(
        matches!(&updated.trigger, TriggerSpec::Interval(interval) if interval.every_seconds == 1200),
        "the other writer's trigger stands: {:?}",
        updated.trigger
    );
    assert_eq!(overtaken.commits(), 2);
    let held = stored(&inner, &schedule_id).await;
    assert!(renamed(&held), "{held:?}");
    assert_eq!(held.revision, updated.revision);
}

/// A revising update (another trigger) that is overtaken by a writer that
/// moved no revision is applied again and plans the new revision once: no
/// due time twice.
async fn a_revising_update_overtaken_once_plans_the_new_revision_once(inner: Store) {
    let (service, overtaken, schedule_id) =
        overtaken_service(&inner, OtherWriter::Describes, 1, false).await;
    let read = stored(&inner, &schedule_id).await;

    let updated = service
        .update(
            &schedule_id,
            UpdateScheduleRequest {
                expected_revision: Some(read.revision),
                trigger: Some(every_twenty_minutes()),
                ..UpdateScheduleRequest::default()
            },
        )
        .await
        .expect("a revise whose named revision still holds is applied again when overtaken");

    assert!(updated.revision > read.revision, "the update is a revise");
    assert!(described_by_the_other_writer(&updated), "{updated:?}");
    assert_eq!(overtaken.commits(), 2);
    let held = stored(&inner, &schedule_id).await;
    assert_eq!(held.revision, updated.revision);
    let due_times = pending_due_times(&inner, &held).await;
    assert!(
        !due_times.is_empty(),
        "the revise planned the new revision's occurrences"
    );
    assert_eq!(
        due_times.iter().collect::<BTreeSet<_>>().len(),
        due_times.len(),
        "no due time is planned twice: {due_times:?}"
    );
}

/// An update another writer overtakes at every commit ends at the bound with
/// the store's refusal, and the schedule holds nothing of it.
async fn an_update_overtaken_at_every_commit_ends_at_the_bound_with_the_stores_refusal(
    inner: Store,
) {
    let (service, overtaken, schedule_id) =
        overtaken_service(&inner, OtherWriter::Describes, usize::MAX, false).await;
    let read = stored(&inner, &schedule_id).await;

    let updated = service.update(&schedule_id, rename_at(&read)).await;

    assert!(
        matches!(
            &updated,
            Err(ScheduleDomainError::Store(ScheduleStoreError::Concurrency(detail)))
                if detail.contains("write precondition")
        ),
        "an update that is overtaken every time answers the store's concurrency loss: {updated:?}"
    );
    assert_eq!(
        overtaken.commits(),
        COMMITS_AT_THE_BOUND,
        "the update is committed once and applied again three times"
    );
    let held = stored(&inner, &schedule_id).await;
    assert!(
        !renamed(&held),
        "nothing of the update was written: {held:?}"
    );
    assert!(described_by_the_other_writer(&held), "{held:?}");
}

/// An update overtaken by a pause is applied to the paused schedule: a
/// pause moves no revision, so the revision the update names still holds.
async fn an_update_overtaken_by_a_pause_is_applied_to_the_paused_schedule(inner: Store) {
    let (service, overtaken, schedule_id) =
        overtaken_service(&inner, OtherWriter::Pauses, 1, false).await;
    let read = stored(&inner, &schedule_id).await;

    let updated = service
        .update(&schedule_id, rename_at(&read))
        .await
        .expect("an update whose named revision still holds is applied again when overtaken");

    assert!(renamed(&updated), "{updated:?}");
    assert_eq!(updated.phase, SchedulePhase::Paused);
    assert_eq!(updated.revision, read.revision, "a pause moves no revision");
    assert_eq!(overtaken.commits(), 2);
    let held = stored(&inner, &schedule_id).await;
    assert!(renamed(&held), "{held:?}");
    assert_eq!(held.phase, SchedulePhase::Paused);
}

/// An update overtaken by a delete answers what the same update answers
/// without a race for a schedule that was deleted after its caller read it.
async fn an_update_overtaken_by_a_delete_answers_as_an_update_of_a_deleted_schedule(
    inner: Store,
    without_a_race: Store,
) {
    let (unraced, counted, deleted_id) =
        overtaken_service(&without_a_race, OtherWriter::Describes, 0, false).await;
    let read_before_the_delete = stored(&without_a_race, &deleted_id).await;
    ScheduleService::new(Arc::clone(&without_a_race))
        .delete(&deleted_id)
        .await
        .expect("the delete");
    let an_update_of_a_deleted_schedule = answer(
        &unraced
            .update(&deleted_id, rename_at(&read_before_the_delete))
            .await,
    )
    .replace(&deleted_id.to_string(), "<the schedule>");

    let (service, overtaken, schedule_id) =
        overtaken_service(&inner, OtherWriter::Deletes, 1, false).await;
    let read = stored(&inner, &schedule_id).await;

    let updated = service.update(&schedule_id, rename_at(&read)).await;

    assert_eq!(
        answer(&updated).replace(&schedule_id.to_string(), "<the schedule>"),
        an_update_of_a_deleted_schedule,
        "the update read the schedule again and answered for the state it found"
    );
    assert_eq!(
        overtaken.commits(),
        1 + counted.commits(),
        "the overtaken commit, and what an update of a deleted schedule commits without a race"
    );
    let held = stored(&inner, &schedule_id).await;
    assert_eq!(held.phase, SchedulePhase::Deleted);
    assert!(
        !renamed(&held),
        "nothing of the update was written: {held:?}"
    );
}

/// The store holds, for the schedule's revision, an occurrence at the due
/// time after its planning cursor that is not pending: another writer wrote
/// it straight through the store and claimed it. The planner plans from the
/// revision's pending occurrences and its cursor, so it plans that due time
/// again, and the store refuses the second occurrence for it. No writer of
/// the schedule is involved: the schedule itself stays as it was read.
async fn hold_the_due_time_after_the_planning_cursor(store: &Store, schedule_id: &ScheduleId) {
    let written = write_the_due_time_after_the_planning_cursor(store, schedule_id).await;
    claim(store, written).await;
}

/// What a refusal that is not about another writer answers: the service's
/// internal error with its own wording and the store's text, after the one
/// commit. It is not the store's concurrency class, which says that another
/// writer overtook the write and that the operation can be made again.
fn assert_refused_without_another_writer<T: std::fmt::Debug>(
    result: &Result<T, ScheduleDomainError>,
    commits: usize,
) {
    assert!(
        matches!(
            result,
            Err(ScheduleDomainError::Internal(detail))
                if detail.contains("no other writer changed the schedule")
                    && detail.contains("already has an occurrence due at")
        ),
        "a store refusal that no other writer caused is not a concurrency loss: {result:?}"
    );
    assert_eq!(
        commits, 1,
        "the operation is not applied again when no writer changed the schedule"
    );
}

/// An update whose planned occurrence meets a due time the revision already
/// holds is refused once, as the service's internal error with the store's
/// reason: nobody overtook it, so it is not applied again and it is not
/// answered as a concurrency loss. The schedule holds nothing of it.
async fn an_update_the_store_refuses_without_another_writer_is_refused_once(inner: Store) {
    let (service, counted, schedule_id) =
        overtaken_service(&inner, OtherWriter::Describes, 0, false).await;
    hold_the_due_time_after_the_planning_cursor(&inner, &schedule_id).await;
    let read = stored(&inner, &schedule_id).await;

    let updated = service
        .update(
            &schedule_id,
            UpdateScheduleRequest {
                expected_revision: Some(read.revision),
                planning_horizon_occurrences: Some(3),
                ..UpdateScheduleRequest::default()
            },
        )
        .await;

    assert_refused_without_another_writer(&updated, counted.commits());
    assert_eq!(
        stored(&inner, &schedule_id).await,
        read,
        "nothing of the update was written"
    );
}

/// A resume whose planned occurrence meets a due time the revision already
/// holds is refused once in the same way, and the schedule stays paused.
async fn a_resume_the_store_refuses_without_another_writer_is_refused_once(inner: Store) {
    let (service, counted, schedule_id) =
        overtaken_service(&inner, OtherWriter::Describes, 0, true).await;
    hold_the_due_time_after_the_planning_cursor(&inner, &schedule_id).await;
    ScheduleService::new(Arc::clone(&inner))
        .update(
            &schedule_id,
            UpdateScheduleRequest {
                planning_horizon_occurrences: Some(3),
                ..UpdateScheduleRequest::default()
            },
        )
        .await
        .expect("a paused schedule takes a wider horizon and plans nothing");
    let read = stored(&inner, &schedule_id).await;

    let resumed = service.resume(&schedule_id).await;

    assert_refused_without_another_writer(&resumed, counted.commits());
    assert_eq!(
        stored(&inner, &schedule_id).await,
        read,
        "the schedule stays paused, as it was read"
    );
}

/// Another planner takes the due time first: it plans the due time this
/// update is about to plan, in one commit with the planning cursor on the
/// schedule. The update's commit is refused, the schedule it reads again
/// differs, and the update is applied again: it plans from the store, finds
/// the due time planned, and succeeds. It is not answered as a refusal that
/// nobody caused.
async fn an_update_another_planner_overtook_is_applied_again(inner: Store) {
    let (service, overtaken, schedule_id) =
        overtaken_service(&inner, OtherWriter::PlansAhead, 1, false).await;
    let read = stored(&inner, &schedule_id).await;

    let updated = service
        .update(&schedule_id, a_wider_planning_horizon(Some(&read)))
        .await
        .expect("an update another planner overtook is applied again");

    assert_eq!(
        updated.revision, read.revision,
        "planning moves no revision"
    );
    assert_eq!(overtaken.commits(), 2, "the overtaken commit and one more");
    let held = stored(&inner, &schedule_id).await;
    let outstanding = outstanding_occurrences(&inner, &held).await;
    assert_eq!(outstanding.len(), 3, "{outstanding:?}");
    assert_one_occurrence_for_each_due_time(&outstanding);
}

/// The driver claims one of the schedule's pending occurrences between the
/// update's read and its commit. The claim writes no schedule and takes no
/// due time the update plans (the occurrence was read as pending, so its
/// due time was not planned again): the update's commit is not refused.
async fn an_update_is_not_refused_when_the_driver_claims_meanwhile(inner: Store) {
    let (service, overtaken, schedule_id) =
        overtaken_service(&inner, OtherWriter::ClaimsAPendingOccurrence, 1, false).await;
    let read = stored(&inner, &schedule_id).await;

    let updated = service
        .update(&schedule_id, a_wider_planning_horizon(Some(&read)))
        .await
        .expect("a claim of a pending occurrence does not refuse an update");

    assert_eq!(updated.revision, read.revision);
    assert_eq!(overtaken.commits(), 1, "the commit is not refused");
    let held = stored(&inner, &schedule_id).await;
    let outstanding = outstanding_occurrences(&inner, &held).await;
    assert!(
        outstanding
            .iter()
            .any(|occurrence| occurrence.phase == OccurrencePhase::Claimed),
        "the driver's claim stands: {outstanding:?}"
    );
    assert_one_occurrence_for_each_due_time(&outstanding);
}

/// A writer outside the planner writes a pending occurrence for the due
/// time this update is about to plan, straight through the store and
/// without the schedule. The store refuses the update's occurrence for that
/// due time while the schedule is as the update read it. The schedule's
/// pending occurrences differ, though, so the update was overtaken: it is
/// applied again, plans from the store, finds the due time planned, and
/// succeeds. A repeat cures it, so it is not the internal error.
async fn an_update_overtaken_by_a_pending_occurrence_alone_is_applied_again(inner: Store) {
    let (service, overtaken, schedule_id) =
        overtaken_service(&inner, OtherWriter::WritesTheNextDueTime, 1, false).await;
    let read = stored(&inner, &schedule_id).await;

    let updated = service
        .update(&schedule_id, a_wider_planning_horizon(Some(&read)))
        .await
        .expect("an update overtaken by a pending occurrence is applied again");

    assert_eq!(updated.revision, read.revision);
    assert_eq!(overtaken.commits(), 2, "the overtaken commit and one more");
    let held = stored(&inner, &schedule_id).await;
    let outstanding = outstanding_occurrences(&inner, &held).await;
    assert_eq!(outstanding.len(), 3, "{outstanding:?}");
    assert_one_occurrence_for_each_due_time(&outstanding);
}

/// The schedule tool door (the `meerkat_schedule_*` tools the MCP server,
/// the CLI and JSON-RPC's schedule call serve) answers a pause that was
/// overtaken once with the paused schedule, not with an internal error.
async fn the_schedule_tool_door_answers_an_overtaken_pause_with_the_paused_schedule(inner: Store) {
    let (service, overtaken, schedule_id) =
        overtaken_service(&inner, OtherWriter::Describes, 1, false).await;

    let reply = meerkat_schedule::handle_schedule_tools_call(
        &service,
        "meerkat_schedule_pause",
        &serde_json::json!({ "schedule_id": schedule_id }),
    )
    .await;

    let reply = reply.expect("the door answers a pause that lost one race with the schedule");
    assert_eq!(reply["schedule_id"], serde_json::json!(schedule_id));
    assert_eq!(reply["phase"], serde_json::json!("paused"), "{reply}");
    assert_eq!(overtaken.commits(), 2);
    assert_eq!(
        stored(&inner, &schedule_id).await.phase,
        SchedulePhase::Paused
    );
}

#[tokio::test]
async fn memory_a_pause_overtaken_once_pauses_the_schedule_the_other_writer_left() {
    let (store, _dir) = memory_store();
    a_pause_overtaken_once_pauses_the_schedule_the_other_writer_left(store).await;
}

#[tokio::test]
async fn sqlite_a_pause_overtaken_once_pauses_the_schedule_the_other_writer_left() {
    let (store, _dir) = sqlite_store();
    a_pause_overtaken_once_pauses_the_schedule_the_other_writer_left(store).await;
}

#[tokio::test]
async fn memory_a_delete_overtaken_once_deletes_the_schedule_the_other_writer_left() {
    let (store, _dir) = memory_store();
    a_delete_overtaken_once_deletes_the_schedule_the_other_writer_left(store).await;
}

#[tokio::test]
async fn sqlite_a_delete_overtaken_once_deletes_the_schedule_the_other_writer_left() {
    let (store, _dir) = sqlite_store();
    a_delete_overtaken_once_deletes_the_schedule_the_other_writer_left(store).await;
}

#[tokio::test]
async fn memory_a_resume_overtaken_once_resumes_and_plans_once() {
    let (store, _dir) = memory_store();
    a_resume_overtaken_once_resumes_and_plans_once(store).await;
}

#[tokio::test]
async fn sqlite_a_resume_overtaken_once_resumes_and_plans_once() {
    let (store, _dir) = sqlite_store();
    a_resume_overtaken_once_resumes_and_plans_once(store).await;
}

#[tokio::test]
async fn memory_a_pause_and_a_resume_for_the_target_overtaken_once_are_applied_again() {
    let (store, _dir) = memory_store();
    a_pause_and_a_resume_for_the_target_overtaken_once_are_applied_again(store).await;
}

#[tokio::test]
async fn sqlite_a_pause_and_a_resume_for_the_target_overtaken_once_are_applied_again() {
    let (store, _dir) = sqlite_store();
    a_pause_and_a_resume_for_the_target_overtaken_once_are_applied_again(store).await;
}

#[tokio::test]
async fn memory_a_pause_for_the_target_behind_a_pause_by_name_answers_unchanged() {
    let (store, _dir) = memory_store();
    a_pause_for_the_target_behind_a_pause_by_name_answers_unchanged(store).await;
}

#[tokio::test]
async fn sqlite_a_pause_for_the_target_behind_a_pause_by_name_answers_unchanged() {
    let (store, _dir) = sqlite_store();
    a_pause_for_the_target_behind_a_pause_by_name_answers_unchanged(store).await;
}

#[tokio::test]
async fn memory_a_resume_the_other_writer_made_first_answers_as_a_resume_of_an_active_schedule() {
    let (store, _dir) = memory_store();
    let (without_a_race, _other_dir) = memory_store();
    a_resume_the_other_writer_made_first_answers_as_a_resume_of_an_active_schedule(
        store,
        without_a_race,
    )
    .await;
}

#[tokio::test]
async fn sqlite_a_resume_the_other_writer_made_first_answers_as_a_resume_of_an_active_schedule() {
    let (store, _dir) = sqlite_store();
    let (without_a_race, _other_dir) = sqlite_store();
    a_resume_the_other_writer_made_first_answers_as_a_resume_of_an_active_schedule(
        store,
        without_a_race,
    )
    .await;
}

#[tokio::test]
async fn memory_a_pause_the_other_writer_made_first_answers_as_a_pause_of_a_paused_schedule() {
    let (store, _dir) = memory_store();
    let (without_a_race, _other_dir) = memory_store();
    a_pause_the_other_writer_made_first_answers_as_a_pause_of_a_paused_schedule(
        store,
        without_a_race,
    )
    .await;
}

#[tokio::test]
async fn sqlite_a_pause_the_other_writer_made_first_answers_as_a_pause_of_a_paused_schedule() {
    let (store, _dir) = sqlite_store();
    let (without_a_race, _other_dir) = sqlite_store();
    a_pause_the_other_writer_made_first_answers_as_a_pause_of_a_paused_schedule(
        store,
        without_a_race,
    )
    .await;
}

#[tokio::test]
async fn memory_a_delete_the_other_writer_made_first_answers_as_a_delete_of_a_deleted_schedule() {
    let (store, _dir) = memory_store();
    let (without_a_race, _other_dir) = memory_store();
    a_delete_the_other_writer_made_first_answers_as_a_delete_of_a_deleted_schedule(
        store,
        without_a_race,
    )
    .await;
}

#[tokio::test]
async fn sqlite_a_delete_the_other_writer_made_first_answers_as_a_delete_of_a_deleted_schedule() {
    let (store, _dir) = sqlite_store();
    let (without_a_race, _other_dir) = sqlite_store();
    a_delete_the_other_writer_made_first_answers_as_a_delete_of_a_deleted_schedule(
        store,
        without_a_race,
    )
    .await;
}

#[tokio::test]
async fn memory_a_pause_overtaken_at_every_commit_ends_at_the_bound_with_the_stores_refusal() {
    let (store, _dir) = memory_store();
    a_pause_overtaken_at_every_commit_ends_at_the_bound_with_the_stores_refusal(store).await;
}

#[tokio::test]
async fn sqlite_a_pause_overtaken_at_every_commit_ends_at_the_bound_with_the_stores_refusal() {
    let (store, _dir) = sqlite_store();
    a_pause_overtaken_at_every_commit_ends_at_the_bound_with_the_stores_refusal(store).await;
}

#[tokio::test]
async fn memory_the_schedule_tool_door_answers_an_overtaken_pause_with_the_paused_schedule() {
    let (store, _dir) = memory_store();
    the_schedule_tool_door_answers_an_overtaken_pause_with_the_paused_schedule(store).await;
}

#[tokio::test]
async fn sqlite_the_schedule_tool_door_answers_an_overtaken_pause_with_the_paused_schedule() {
    let (store, _dir) = sqlite_store();
    the_schedule_tool_door_answers_an_overtaken_pause_with_the_paused_schedule(store).await;
}

#[tokio::test]
async fn memory_an_update_overtaken_by_a_writer_that_moved_no_revision_is_applied() {
    let (store, _dir) = memory_store();
    an_update_overtaken_by_a_writer_that_moved_no_revision_is_applied(store).await;
}

#[tokio::test]
async fn sqlite_an_update_overtaken_by_a_writer_that_moved_no_revision_is_applied() {
    let (store, _dir) = sqlite_store();
    an_update_overtaken_by_a_writer_that_moved_no_revision_is_applied(store).await;
}

#[tokio::test]
async fn memory_an_update_overtaken_by_a_revise_answers_the_revision_mismatch() {
    let (store, _dir) = memory_store();
    let (without_a_race, _other_dir) = memory_store();
    an_update_overtaken_by_a_revise_answers_the_revision_mismatch(store, without_a_race).await;
}

#[tokio::test]
async fn sqlite_an_update_overtaken_by_a_revise_answers_the_revision_mismatch() {
    let (store, _dir) = sqlite_store();
    let (without_a_race, _other_dir) = sqlite_store();
    an_update_overtaken_by_a_revise_answers_the_revision_mismatch(store, without_a_race).await;
}

#[tokio::test]
async fn memory_an_update_that_names_no_revision_is_applied_to_the_revision_a_revise_left() {
    let (store, _dir) = memory_store();
    an_update_that_names_no_revision_is_applied_to_the_revision_a_revise_left(store).await;
}

#[tokio::test]
async fn sqlite_an_update_that_names_no_revision_is_applied_to_the_revision_a_revise_left() {
    let (store, _dir) = sqlite_store();
    an_update_that_names_no_revision_is_applied_to_the_revision_a_revise_left(store).await;
}

#[tokio::test]
async fn memory_a_revising_update_overtaken_once_plans_the_new_revision_once() {
    let (store, _dir) = memory_store();
    a_revising_update_overtaken_once_plans_the_new_revision_once(store).await;
}

#[tokio::test]
async fn sqlite_a_revising_update_overtaken_once_plans_the_new_revision_once() {
    let (store, _dir) = sqlite_store();
    a_revising_update_overtaken_once_plans_the_new_revision_once(store).await;
}

#[tokio::test]
async fn memory_an_update_overtaken_at_every_commit_ends_at_the_bound_with_the_stores_refusal() {
    let (store, _dir) = memory_store();
    an_update_overtaken_at_every_commit_ends_at_the_bound_with_the_stores_refusal(store).await;
}

#[tokio::test]
async fn sqlite_an_update_overtaken_at_every_commit_ends_at_the_bound_with_the_stores_refusal() {
    let (store, _dir) = sqlite_store();
    an_update_overtaken_at_every_commit_ends_at_the_bound_with_the_stores_refusal(store).await;
}

#[tokio::test]
async fn memory_an_update_overtaken_by_a_pause_is_applied_to_the_paused_schedule() {
    let (store, _dir) = memory_store();
    an_update_overtaken_by_a_pause_is_applied_to_the_paused_schedule(store).await;
}

#[tokio::test]
async fn sqlite_an_update_overtaken_by_a_pause_is_applied_to_the_paused_schedule() {
    let (store, _dir) = sqlite_store();
    an_update_overtaken_by_a_pause_is_applied_to_the_paused_schedule(store).await;
}

#[tokio::test]
async fn memory_an_update_overtaken_by_a_delete_answers_as_an_update_of_a_deleted_schedule() {
    let (store, _dir) = memory_store();
    let (without_a_race, _other_dir) = memory_store();
    an_update_overtaken_by_a_delete_answers_as_an_update_of_a_deleted_schedule(
        store,
        without_a_race,
    )
    .await;
}

#[tokio::test]
async fn sqlite_an_update_overtaken_by_a_delete_answers_as_an_update_of_a_deleted_schedule() {
    let (store, _dir) = sqlite_store();
    let (without_a_race, _other_dir) = sqlite_store();
    an_update_overtaken_by_a_delete_answers_as_an_update_of_a_deleted_schedule(
        store,
        without_a_race,
    )
    .await;
}

#[tokio::test]
async fn memory_an_update_another_planner_overtook_is_applied_again() {
    let (store, _dir) = memory_store();
    an_update_another_planner_overtook_is_applied_again(store).await;
}

#[tokio::test]
async fn sqlite_an_update_another_planner_overtook_is_applied_again() {
    let (store, _dir) = sqlite_store();
    an_update_another_planner_overtook_is_applied_again(store).await;
}

#[tokio::test]
async fn memory_an_update_is_not_refused_when_the_driver_claims_meanwhile() {
    let (store, _dir) = memory_store();
    an_update_is_not_refused_when_the_driver_claims_meanwhile(store).await;
}

#[tokio::test]
async fn sqlite_an_update_is_not_refused_when_the_driver_claims_meanwhile() {
    let (store, _dir) = sqlite_store();
    an_update_is_not_refused_when_the_driver_claims_meanwhile(store).await;
}

#[tokio::test]
async fn memory_an_update_overtaken_by_a_pending_occurrence_alone_is_applied_again() {
    let (store, _dir) = memory_store();
    an_update_overtaken_by_a_pending_occurrence_alone_is_applied_again(store).await;
}

#[tokio::test]
async fn sqlite_an_update_overtaken_by_a_pending_occurrence_alone_is_applied_again() {
    let (store, _dir) = sqlite_store();
    an_update_overtaken_by_a_pending_occurrence_alone_is_applied_again(store).await;
}

#[tokio::test]
async fn memory_an_update_the_store_refuses_without_another_writer_is_refused_once() {
    let (store, _dir) = memory_store();
    an_update_the_store_refuses_without_another_writer_is_refused_once(store).await;
}

#[tokio::test]
async fn sqlite_an_update_the_store_refuses_without_another_writer_is_refused_once() {
    let (store, _dir) = sqlite_store();
    an_update_the_store_refuses_without_another_writer_is_refused_once(store).await;
}

#[tokio::test]
async fn memory_a_resume_the_store_refuses_without_another_writer_is_refused_once() {
    let (store, _dir) = memory_store();
    a_resume_the_store_refuses_without_another_writer_is_refused_once(store).await;
}

#[tokio::test]
async fn sqlite_a_resume_the_store_refuses_without_another_writer_is_refused_once() {
    let (store, _dir) = sqlite_store();
    a_resume_the_store_refuses_without_another_writer_is_refused_once(store).await;
}

/// The operations that are applied again (a pause, a resume and a delete,
/// the two calls for the target, and an update) still run inside a spawned
/// task, which takes only a future that can move between threads: a host
/// calls them from its request handlers and from tasks of its own. This row
/// is a compile-time guard first (a future that could no longer be sent
/// would not build here); it then runs them on a schedule nobody else
/// writes.
#[tokio::test]
async fn the_operations_that_act_on_the_schedule_as_it_is_run_in_a_spawned_task() {
    let (store, _dir) = memory_store();
    let service = ScheduleService::new(store);
    let schedule_id = service
        .create(every_ten_minutes())
        .await
        .expect("create the schedule")
        .schedule_id;

    let task = tokio::spawn(async move {
        let (paused, changed) = service.pause_for_target(&schedule_id).await?;
        assert!(changed);
        assert_eq!(paused.phase, SchedulePhase::Paused);
        let (resumed, changed) = service.resume_for_target(&schedule_id).await?;
        assert!(changed);
        assert_eq!(resumed.phase, SchedulePhase::Active);
        service.pause(&schedule_id).await?;
        service.resume(&schedule_id).await?;
        let updated = service
            .update(
                &schedule_id,
                UpdateScheduleRequest {
                    name: Some("renamed".to_string()),
                    ..UpdateScheduleRequest::default()
                },
            )
            .await?;
        assert!(renamed(&updated));
        service.delete(&schedule_id).await
    });

    let deleted = task
        .await
        .expect("the task ran to its end")
        .expect("each of the operations answered the schedule");
    assert_eq!(deleted.phase, SchedulePhase::Deleted);
}

/// The old claim is absent from both reads of the pending set. The start
/// changes only that claim, after the update has planned its replacement.
async fn revise_during_dispatch(inner: Store) {
    for (dispatch, complete) in [(false, false), (true, false), (true, true)] {
        let due = Utc::now() - Duration::seconds(1);
        let created = ScheduleService::new(inner.clone())
            .create(CreateScheduleRequest {
                trigger: TriggerSpec::Once { due_at_utc: due },
                ..every_ten_minutes()
            })
            .await
            .expect("one-off");
        let id = &created.schedule_id;
        let pending = pending_occurrences(&inner, &created)
            .await
            .pop()
            .expect("one due");
        let due = pending.due_at_utc;
        claim(&inner, pending).await;
        let store = OvertakenCommits::new(
            inner.clone(),
            id.clone(),
            OtherWriter::StartsDispatch { complete },
            usize::from(dispatch),
        );
        let revised = ScheduleService::new(store.clone())
            .update(
                id,
                UpdateScheduleRequest {
                    expected_revision: Some(created.revision),
                    misfire_policy: Some(MisfirePolicy::CatchUpWithin { window_seconds: 60 }),
                    ..UpdateScheduleRequest::default()
                },
            )
            .await
            .expect("revise the policy");
        assert!(revised.revision > created.revision);
        let rows = inner
            .list_occurrences(OccurrenceFilter {
                schedule_id: Some(id.clone()),
                include_terminal: true,
                ..OccurrenceFilter::default()
            })
            .await
            .expect("history");
        let old = rows
            .iter()
            .find(|row| row.schedule_revision == created.revision)
            .expect("old claim");
        assert_eq!(
            old.phase,
            if complete {
                OccurrencePhase::Completed
            } else {
                OccurrencePhase::Superseded
            }
        );
        assert_eq!(old.dispatched_at_utc.is_some(), dispatch);
        let expected = if dispatch { vec![] } else { vec![due] };
        assert_eq!(
            pending_due_times(&inner, &revised).await,
            expected,
            "only the claim without a dispatch may be replanned"
        );
        assert_eq!(store.commits(), if dispatch { 2 } else { 1 });
    }
}

#[tokio::test]
async fn memory_revise_during_dispatch() {
    let (store, _dir) = memory_store();
    revise_during_dispatch(store).await;
}

#[tokio::test]
async fn sqlite_revise_during_dispatch() {
    let (store, _dir) = sqlite_store();
    revise_during_dispatch(store).await;
}
