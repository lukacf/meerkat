//! One class for a lost write precondition, on both schedule stores.
//!
//! A schedule write carries the state it was made from. When another writer
//! committed first, that precondition no longer holds and the store refuses
//! the write. Both stores answer that refusal as
//! `ScheduleStoreError::Concurrency`: the class the driver and the planner
//! read to tell "another writer won" from a fault. Every row here runs on
//! the in-memory store and on the SQLite store.
//!
//! - the driver's await-completion commit that loses to a supersession is a
//!   benign stop: the tick does not fail and the delivery is still awaited;
//! - each of the five calls that commit a schedule or an occurrence answers
//!   a lost precondition as `Concurrency` and writes nothing;
//! - a refill that another writer overtook is planned again in the same
//!   tick.

#![cfg(feature = "sqlite")]
#![allow(clippy::expect_used, clippy::unwrap_used)]

use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};
use meerkat_core::{ContentInput, SessionId};
use meerkat_schedule::{
    AdmissionEvidence, ClaimDueRequest, CreateScheduleRequest, DeliveryDispatch, DeliveryReceipt,
    DeliveryReceiptStage, DeliveryTerminal, IntervalTriggerSpec, MemoryScheduleStore,
    MisfirePolicy, MissingTargetPolicy, Occurrence, OccurrenceFilter, OccurrenceLifecycleInput,
    OccurrencePhase, OverlapPolicy, RuntimeDeliveryOutcome, Schedule, ScheduleDeliveryIdentity,
    ScheduleDomainError, ScheduleDriver, ScheduleDriverConfig, ScheduleId, ScheduleLifecycleInput,
    ScheduleService, ScheduleStore, ScheduleStoreError, ScheduleTargetDelivery,
    ScheduleTargetProbe, ScheduledSessionAction, SessionTargetBinding, TargetBinding,
    TargetProbeOutcome, TriggerSpec, UpdateScheduleRequest,
};
use meerkat_store::SqliteScheduleStore;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

type Store = Arc<dyn ScheduleStore>;

/// A store of each kind. The directory keeps the SQLite file for the row.
fn memory_store() -> (Store, Option<tempfile::TempDir>) {
    (Arc::new(MemoryScheduleStore::default()), None)
}

fn sqlite_store() -> (Store, Option<tempfile::TempDir>) {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = SqliteScheduleStore::open(dir.path().join("schedule.sqlite3")).expect("open store");
    (Arc::new(store), Some(dir))
}

fn prompt_target(prompt: &str) -> TargetBinding {
    TargetBinding::session(SessionTargetBinding::ExactSession {
        session_id: SessionId::new(),
        action: ScheduledSessionAction::Prompt {
            prompt: ContentInput::from(prompt),
            system_prompt: None,
            render_metadata: None,
            skill_refs: Vec::new(),
            additional_instructions: Vec::new(),
        },
    })
}

/// Due every ten seconds, one occurrence planned at a time, started far
/// enough back that the due times of these rows are in the past and inside
/// the catch-up window.
fn every_ten_seconds() -> CreateScheduleRequest {
    let start_at_utc = DateTime::<Utc>::from_timestamp_millis(
        (Utc::now() - Duration::seconds(100)).timestamp_millis(),
    )
    .expect("a timestamp");
    CreateScheduleRequest {
        name: Some("every-ten-seconds".to_string()),
        description: None,
        trigger: TriggerSpec::Interval(IntervalTriggerSpec {
            start_at_utc,
            every_seconds: 10,
            end_at_utc: None,
        }),
        target: prompt_target("scheduled prompt"),
        misfire_policy: MisfirePolicy::CatchUpWithin { window_seconds: 60 },
        overlap_policy: OverlapPolicy::AllowConcurrent,
        missing_target_policy: MissingTargetPolicy::MarkMisfired,
        labels: BTreeMap::new(),
        planning_horizon_days: Some(1),
        planning_horizon_occurrences: Some(1),
    }
}

/// Everything the store holds of the schedule: the schedule and all its
/// occurrences, ended ones included.
async fn held(store: &Store, schedule_id: &ScheduleId) -> (Schedule, Vec<Occurrence>) {
    let schedule = store
        .get_schedule(schedule_id)
        .await
        .expect("read schedule")
        .expect("the schedule");
    let occurrences = store
        .list_occurrences(OccurrenceFilter {
            schedule_id: Some(schedule_id.clone()),
            include_terminal: true,
            ..OccurrenceFilter::default()
        })
        .await
        .expect("list occurrences");
    (schedule, occurrences)
}

fn assert_lost_precondition<T: std::fmt::Debug>(call: &str, result: Result<T, ScheduleStoreError>) {
    assert!(
        matches!(
            &result,
            Err(ScheduleStoreError::Concurrency(detail)) if detail.contains("write precondition")
        ),
        "{call}: a write whose precondition another writer's commit took away is a \
         concurrency loss: {result:?}"
    );
}

/// What another writer does to the schedule, and where in the driver's tick
/// it lands.
enum Overtake {
    /// The schedule is deleted after the delivery was dispatched and before
    /// the driver commits the await-completion transition: the deletion's
    /// sweep supersedes the dispatching occurrence, so the await commit's
    /// precondition no longer holds.
    DeleteBeforeTheAwaitWrite(ScheduleId),
    /// The schedule's planning horizon is widened, and planned, after the
    /// tick read its refill candidates and before its refill commits: the
    /// refill's schedule write is made from a schedule that was since
    /// written.
    WidenTheHorizonAfterTheRefillRead(ScheduleId),
}

/// The inner store with one writer that overtakes the driver once, at the
/// armed place. Everything else is the inner store's.
struct OvertakingStore {
    inner: Store,
    armed: Mutex<Option<Overtake>>,
    overtook: AtomicBool,
}

impl OvertakingStore {
    fn new(inner: Store) -> Arc<Self> {
        Arc::new(Self {
            inner,
            armed: Mutex::new(None),
            overtook: AtomicBool::new(false),
        })
    }

    fn arm(&self, overtake: Overtake) {
        *self.armed.lock().expect("armed") = Some(overtake);
    }

    fn overtook(&self) -> bool {
        self.overtook.load(Ordering::SeqCst)
    }

    fn take_if(&self, wanted: impl Fn(&Overtake) -> bool) -> Option<Overtake> {
        let mut armed = self.armed.lock().expect("armed");
        if armed.as_ref().is_some_and(wanted) {
            armed.take()
        } else {
            None
        }
    }
}

#[async_trait]
impl ScheduleStore for OvertakingStore {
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
        let read = self.inner.read_due_refill_candidates(limit).await?;
        let overtake = self.take_if(|overtake| match overtake {
            Overtake::WidenTheHorizonAfterTheRefillRead(schedule_id) => read
                .candidates
                .iter()
                .any(|candidate| &candidate.schedule.schedule_id == schedule_id),
            Overtake::DeleteBeforeTheAwaitWrite(_) => false,
        });
        if let Some(Overtake::WidenTheHorizonAfterTheRefillRead(schedule_id)) = overtake {
            let widened = ScheduleService::new(Arc::clone(&self.inner))
                .update(
                    &schedule_id,
                    UpdateScheduleRequest {
                        planning_horizon_occurrences: Some(2),
                        ..UpdateScheduleRequest::default()
                    },
                )
                .await
                .expect("the other writer widens the planning horizon");
            assert!(widened.planning_cursor_utc.is_some());
            self.overtook.store(true, Ordering::SeqCst);
        }
        Ok(read)
    }

    async fn commit_schedule_write(
        &self,
        write: meerkat_schedule::AuthorizedScheduleWrite,
    ) -> Result<meerkat_schedule::ScheduleTransitionCommit, ScheduleStoreError> {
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
        let awaiting = write.occurrence().phase == OccurrencePhase::AwaitingCompletion;
        let overtake = self.take_if(|overtake| {
            awaiting && matches!(overtake, Overtake::DeleteBeforeTheAwaitWrite(_))
        });
        if let Some(Overtake::DeleteBeforeTheAwaitWrite(schedule_id)) = overtake {
            let _deleted = ScheduleService::new(Arc::clone(&self.inner))
                .delete(&schedule_id)
                .await
                .expect("the other writer deletes the schedule");
            self.overtook.store(true, Ordering::SeqCst);
        }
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

/// A delivery the target accepts at once. Its completion says when it is
/// awaited: only the driver's completion waiter awaits it.
#[derive(Default)]
struct AwaitedDelivery {
    completion_awaited: Arc<AtomicBool>,
}

#[async_trait]
impl ScheduleTargetDelivery for AwaitedDelivery {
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
        let completion_awaited = Arc::clone(&self.completion_awaited);
        Ok(DeliveryDispatch {
            receipt,
            correlation_id: Some(identity.correlation_id.clone()),
            materialized_session_id: None,
            completion: Box::pin(async move {
                completion_awaited.store(true, Ordering::SeqCst);
                Ok(DeliveryTerminal::completed(None))
            }),
        })
    }
}

fn driver_over(store: Store, delivery: Arc<AwaitedDelivery>) -> ScheduleDriver {
    ScheduleDriver::new(
        ScheduleService::new(Arc::clone(&store)),
        store,
        Arc::new(ReadyProbe),
        delivery,
        "driver-owner",
        ScheduleDriverConfig {
            claim_limit: 8,
            lease_duration: Duration::seconds(30),
        },
    )
}

/// The driver dispatches a delivery and then commits the occurrence's
/// await-completion transition. Here another writer deletes the schedule
/// between the two, and the deletion supersedes the dispatching occurrence:
/// the await commit's precondition no longer holds. That is a benign stop.
/// The tick does not fail, and the driver still awaits the delivery it
/// dispatched, so that the delivery's end is recorded for the superseded
/// occurrence.
async fn the_await_commit_that_loses_to_a_supersession_still_awaits_the_delivery(inner: Store) {
    let created = ScheduleService::new(Arc::clone(&inner))
        .create(CreateScheduleRequest {
            name: Some("once".to_string()),
            trigger: TriggerSpec::Once {
                due_at_utc: Utc::now() - Duration::seconds(1),
            },
            ..every_ten_seconds()
        })
        .await
        .expect("create the schedule");
    let overtaking = OvertakingStore::new(Arc::clone(&inner));
    overtaking.arm(Overtake::DeleteBeforeTheAwaitWrite(
        created.schedule_id.clone(),
    ));
    let delivery = Arc::new(AwaitedDelivery::default());
    let completion_awaited = Arc::clone(&delivery.completion_awaited);
    let store: Store = overtaking.clone();
    let driver = driver_over(store, delivery);

    let tick = driver.tick_once().await;
    assert!(
        overtaking.overtook(),
        "the schedule was deleted before the await commit: {tick:?}"
    );
    // Two seconds for the waiter to take the completion, whatever the tick
    // answered.
    for _ in 0..200 {
        if completion_awaited.load(Ordering::SeqCst) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(
        completion_awaited.load(Ordering::SeqCst),
        "the driver awaits the delivery it dispatched (not awaited within two seconds); \
         its tick answered {tick:?}"
    );
    let tick = tick.expect("an await commit that lost to the supersession is not the tick's error");
    assert_eq!(tick.claimed_occurrences, 1, "{tick:?}");
    let (_, occurrences) = held(&inner, &created.schedule_id).await;
    assert_eq!(
        occurrences
            .iter()
            .map(|occurrence| occurrence.phase)
            .collect::<Vec<_>>(),
        [OccurrencePhase::Superseded],
        "the deletion superseded the dispatching occurrence"
    );
}

#[tokio::test]
async fn memory_the_await_commit_that_loses_to_a_supersession_still_awaits_the_delivery() {
    let (store, _dir) = memory_store();
    the_await_commit_that_loses_to_a_supersession_still_awaits_the_delivery(store).await;
}

#[tokio::test]
async fn sqlite_the_await_commit_that_loses_to_a_supersession_still_awaits_the_delivery() {
    let (store, _dir) = sqlite_store();
    the_await_commit_that_loses_to_a_supersession_still_awaits_the_delivery(store).await;
}

/// Each call that commits a schedule or an occurrence, given a write made
/// before another writer's commit, answers `Concurrency` and writes nothing.
/// The schedule's precondition is lost by a planning change of the schedule
/// (no new revision), an occurrence's by a claim of that occurrence.
async fn a_lost_write_precondition_is_a_concurrency_loss_and_nothing_is_written(store: Store) {
    let service = ScheduleService::new(Arc::clone(&store));
    let created = service
        .create(every_ten_seconds())
        .await
        .expect("create the schedule");
    let schedule_id = created.schedule_id.clone();
    let (overtaken, occurrences) = held(&store, &schedule_id).await;
    assert_eq!(occurrences.len(), 1);
    let pending = occurrences[0].clone();
    // A due time no occurrence holds, so the rule of one occurrence per due
    // time is not what refuses a write below.
    let free_due_utc = pending.due_at_utc + Duration::hours(1);

    // Writes made from the schedule and the occurrence as they are now.
    let pause_of_the_overtaken_schedule = || {
        Schedule::apply(
            Some(overtaken.clone()),
            ScheduleLifecycleInput::Pause { at_utc: Utc::now() },
        )
        .expect("a pause")
        .into_authorized_write()
    };
    let window_of_the_overtaken_schedule = || {
        Schedule::apply(
            Some(overtaken.clone()),
            ScheduleLifecycleInput::RecordPlanningWindow {
                planning_cursor_utc: free_due_utc,
                next_occurrence_ordinal: overtaken.next_occurrence_ordinal.next(),
            },
        )
        .expect("a planning window")
        .into_authorized_write()
    };
    let new_occurrence_of_the_overtaken_schedule = || {
        Occurrence::planned_write_from_schedule(
            &overtaken,
            overtaken.next_occurrence_ordinal,
            free_due_utc,
        )
        .expect("a planned occurrence")
    };
    let claim_of_the_pending_occurrence = |owner: &str| {
        let now_utc = Utc::now();
        pending
            .clone()
            .apply(OccurrenceLifecycleInput::Claim {
                owner_id: owner.to_string(),
                at_utc: now_utc,
                lease_expires_at_utc: now_utc + Duration::minutes(10),
                claim_token: Uuid::now_v7(),
                admission_evidence: AdmissionEvidence::None,
            })
            .expect("a claim")
            .into_authorized_write()
    };

    // Another writer commits first: the schedule's planning horizon is
    // widened (and planned), and the pending occurrence is claimed.
    let widened = service
        .update(
            &schedule_id,
            UpdateScheduleRequest {
                planning_horizon_occurrences: Some(2),
                ..UpdateScheduleRequest::default()
            },
        )
        .await
        .expect("the other writer's schedule write");
    assert_eq!(
        widened.revision, overtaken.revision,
        "a planning change is no new revision"
    );
    let _claimed = store
        .commit_occurrence_write(claim_of_the_pending_occurrence("the-other-writer"))
        .await
        .expect("the other writer's claim");
    let before = held(&store, &schedule_id).await;

    assert_lost_precondition(
        "commit_schedule_write",
        store
            .commit_schedule_write(pause_of_the_overtaken_schedule())
            .await,
    );
    assert_eq!(held(&store, &schedule_id).await, before);

    assert_lost_precondition(
        "commit_schedule_mutation",
        store
            .commit_schedule_mutation(pause_of_the_overtaken_schedule(), Vec::new())
            .await,
    );
    assert_eq!(held(&store, &schedule_id).await, before);

    assert_lost_precondition(
        "commit_schedule_refill",
        store
            .commit_schedule_refill(
                window_of_the_overtaken_schedule(),
                vec![new_occurrence_of_the_overtaken_schedule()],
                None,
            )
            .await,
    );
    assert_eq!(
        held(&store, &schedule_id).await,
        before,
        "commit_schedule_refill wrote neither the planning window nor the occurrence"
    );

    assert_lost_precondition(
        "commit_occurrence_write",
        store
            .commit_occurrence_write(claim_of_the_pending_occurrence("too-late"))
            .await,
    );
    assert_eq!(held(&store, &schedule_id).await, before);

    assert_lost_precondition(
        "commit_occurrence_writes",
        store
            .commit_occurrence_writes(vec![
                new_occurrence_of_the_overtaken_schedule(),
                claim_of_the_pending_occurrence("too-late"),
            ])
            .await,
    );
    assert_eq!(
        held(&store, &schedule_id).await,
        before,
        "commit_occurrence_writes wrote nothing of the refused batch"
    );
}

#[tokio::test]
async fn memory_a_lost_write_precondition_is_a_concurrency_loss_and_nothing_is_written() {
    let (store, _dir) = memory_store();
    a_lost_write_precondition_is_a_concurrency_loss_and_nothing_is_written(store).await;
}

#[tokio::test]
async fn sqlite_a_lost_write_precondition_is_a_concurrency_loss_and_nothing_is_written() {
    let (store, _dir) = sqlite_store();
    a_lost_write_precondition_is_a_concurrency_loss_and_nothing_is_written(store).await;
}

/// A tick reads its refill candidates and then refills each from that read.
/// Here another writer changes and plans the schedule between the two. The
/// refill's schedule write is then made from a schedule that was since
/// written: the store refuses it, the refill reads the store and plans once
/// more, and with the other writer's occurrences pending nothing is left to
/// plan. The tick reports no refill fault, and no due time has two
/// occurrences.
async fn a_refill_another_writer_overtook_is_planned_again_in_the_same_tick(inner: Store) {
    let service = ScheduleService::new(Arc::clone(&inner));
    let created = service
        .create(every_ten_seconds())
        .await
        .expect("create the schedule");
    let overtaking = OvertakingStore::new(Arc::clone(&inner));
    let store: Store = overtaking.clone();
    let driver = driver_over(store, Arc::new(AwaitedDelivery::default()));

    // First tick: the first due time fires, so the schedule owes a refill.
    let tick = driver.tick_once().await.expect("first tick");
    assert_eq!(tick.claimed_occurrences, 1, "{tick:?}");
    assert!(tick.refill_faults.is_empty(), "{tick:?}");

    overtaking.arm(Overtake::WidenTheHorizonAfterTheRefillRead(
        created.schedule_id.clone(),
    ));
    let tick = driver.tick_once().await.expect("second tick");
    assert!(
        overtaking.overtook(),
        "the schedule was written between the tick's read and its refill: {tick:?}"
    );
    assert!(
        tick.refill_faults.is_empty(),
        "an overtaken refill is planned again from the store, it is no refill fault: {tick:?}"
    );
    let (_, occurrences) = held(&inner, &created.schedule_id).await;
    let due_times: Vec<_> = occurrences
        .iter()
        .map(|occurrence| occurrence.due_at_utc)
        .collect();
    let distinct: BTreeSet<_> = due_times.iter().collect();
    assert_eq!(
        distinct.len(),
        due_times.len(),
        "a due time has two occurrences: {due_times:?}"
    );
    assert_eq!(
        due_times.len(),
        3,
        "the first due time and the other writer's two, nothing of the overtaken refill"
    );
}

#[tokio::test]
async fn memory_a_refill_another_writer_overtook_is_planned_again_in_the_same_tick() {
    let (store, _dir) = memory_store();
    a_refill_another_writer_overtook_is_planned_again_in_the_same_tick(store).await;
}

#[tokio::test]
async fn sqlite_a_refill_another_writer_overtook_is_planned_again_in_the_same_tick() {
    let (store, _dir) = sqlite_store();
    a_refill_another_writer_overtook_is_planned_again_in_the_same_tick(store).await;
}
