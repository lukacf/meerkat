use crate::error::{ScheduleDomainError, ScheduleStoreError};
use crate::lifecycle::{
    AdmissionEvidence, ClaimedDispatchDisposition, CompletionSupersessionDisposition,
    OccurrenceLifecycleEffect, OccurrenceLifecycleInput, StaleCompletionArrivalTrigger,
};
use crate::service::ScheduleService;
use crate::store::{
    AcquireScheduleExecutorLeaseOutcome, AcquireScheduleExecutorLeaseRequest, ClaimDueRequest,
    RenewOccurrenceLeaseOutcome, RenewOccurrenceLeaseRequest, RenewScheduleExecutorLeaseOutcome,
    RenewScheduleExecutorLeaseRequest, ScheduleExecutorLease, ScheduleStore,
};
use crate::types::{
    DeliveryAdmissionOutcome, DeliveryCompletionFailureReason, DeliveryFailureReason,
    DeliveryReceipt, IdentityTargetBinding, Occurrence, OccurrenceId, OccurrencePhase,
    OccurrenceTargetProbeOutcome, RuntimeCompletionOutcome, RuntimeDeliveryOutcome,
};
use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};
use futures::Future;
use futures::future::{self, Either};
use meerkat_core::SessionId;
use std::fmt;
use std::pin::Pin;
use std::sync::Arc;

const REFILL_CANDIDATE_LIMIT: usize = 32;

pub type DeliveryCompletion =
    Pin<Box<dyn Future<Output = Result<DeliveryTerminal, ScheduleDomainError>> + Send + 'static>>;

pub struct DeliveryDispatch {
    pub receipt: DeliveryReceipt,
    pub correlation_id: Option<String>,
    pub materialized_session_id: Option<SessionId>,
    pub completion: DeliveryCompletion,
}

/// Stable identity of one occurrence's external delivery effect. The driver
/// commits this identity in `DispatchStarted` before calling the adapter.
/// Every retry of the occurrence, including a lease-expiry reclaim in another
/// process, receives these same values and must use `idempotency_key` at the
/// target admission boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduleDeliveryIdentity {
    pub idempotency_key: String,
    pub correlation_id: String,
}

impl ScheduleDeliveryIdentity {
    pub fn for_occurrence(occurrence: &Occurrence) -> Self {
        Self {
            idempotency_key: format!(
                "schedule:{}:occurrence:{}",
                occurrence.schedule_id, occurrence.occurrence_id
            ),
            correlation_id: occurrence.occurrence_id.to_string(),
        }
    }
}

impl fmt::Debug for DeliveryDispatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DeliveryDispatch")
            .field("receipt", &self.receipt)
            .field("correlation_id", &self.correlation_id)
            .field("materialized_session_id", &self.materialized_session_id)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone)]
pub struct DeliveryTerminal {
    pub phase: OccurrencePhase,
    pub receipt: Option<DeliveryReceipt>,
    pub detail: Option<String>,
    pub delivery_failure_reason: Option<DeliveryFailureReason>,
    pub runtime_completion_outcome: Option<RuntimeCompletionOutcome>,
    pub runtime_outcome: Option<RuntimeDeliveryOutcome>,
}

impl DeliveryTerminal {
    pub fn completed(receipt: Option<DeliveryReceipt>) -> Self {
        Self {
            phase: OccurrencePhase::Completed,
            receipt,
            detail: None,
            delivery_failure_reason: None,
            runtime_completion_outcome: None,
            runtime_outcome: None,
        }
    }

    pub fn delivery_failed(detail: impl Into<String>, reason: DeliveryFailureReason) -> Self {
        Self {
            phase: OccurrencePhase::DeliveryFailed,
            receipt: None,
            detail: Some(detail.into()),
            delivery_failure_reason: Some(reason),
            runtime_completion_outcome: None,
            runtime_outcome: None,
        }
    }

    pub fn runtime_completion(
        outcome: RuntimeCompletionOutcome,
        detail: Option<String>,
        runtime_outcome: Option<RuntimeDeliveryOutcome>,
    ) -> Self {
        Self {
            phase: OccurrencePhase::AwaitingCompletion,
            receipt: None,
            detail,
            delivery_failure_reason: None,
            runtime_completion_outcome: Some(outcome),
            runtime_outcome,
        }
    }
}

#[derive(Debug, Clone)]
pub enum TargetProbeOutcome {
    Ready,
    Busy { detail: Option<String> },
    Missing { detail: Option<String> },
}

#[async_trait]
pub trait ScheduleTargetProbe: Send + Sync {
    async fn probe_target(
        &self,
        occurrence: &Occurrence,
    ) -> Result<TargetProbeOutcome, ScheduleDomainError>;
}

/// Create-time deliverability classification of an identity target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdentityTargetDeliverability {
    /// Some host on this surface recognizes the identity form. Current
    /// absence (for example a not-yet-spawned mob member) stays a fire-time
    /// condition governed by the schedule's `missing_target_policy`.
    Deliverable,
    /// No host on this surface recognizes the identity; occurrences could
    /// only ever misfire as `target_missing`.
    NeverDeliverable { detail: Option<String> },
}

/// Surface-composed create-time probe for identity targets.
///
/// Unlike [`ScheduleTargetProbe`] this is binding-level (no occurrence
/// exists yet): it judges whether the identity form is deliverable at all on
/// this surface, not whether the target is ready right now. Attached to a
/// [`crate::ScheduleService`] via `attach_identity_target_probe`, which holds
/// it weakly while the attaching surface owns it, it lets create/update
/// refuse schedules whose every occurrence would misfire.
#[async_trait]
pub trait ScheduleIdentityTargetProbe: Send + Sync {
    async fn probe_identity_target(
        &self,
        binding: &IdentityTargetBinding,
    ) -> Result<IdentityTargetDeliverability, ScheduleDomainError>;
}

/// What a host answers a schedule write an agent's own turn makes
/// ([`ScheduleWriteJudge`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScheduleWriteVerdict {
    /// The write stands for a writer the host judges: the target names
    /// nobody a message could go to, or the writer could message whom the
    /// target names.
    Accepted,
    /// The writer could not message whom the schedule's target names.
    OutOfReach,
    /// The turn belongs to nobody the host judges (no member of a mob it
    /// holds): the host says nothing of this writer's reach. The schedule
    /// tools then take the write, except a schedule into a session other
    /// than the writer's own, which they hold to the host's statements
    /// about the writer.
    NotAMember,
    /// Whether it could cannot be read now. Never read as "it could".
    Unavailable,
}

/// A host's judgement of a schedule create or update an agent's own turn
/// makes: whether the writer's own message to whom the schedule's target
/// names would be accepted.
///
/// A schedule fires later under the host's authority, where nobody asks who
/// wrote it, so the write is the seam where the writer's reach applies. A
/// host that holds agents which can message each other attaches its judge
/// to the [`crate::ScheduleService`] its schedule tools write through
/// (`attach_write_judge`); the agent-facing schedule tools ask it for every
/// create and update a session's turn makes, with the target the schedule
/// has after the call. A host's own write on the service is never judged.
///
/// The service keeps the judge for as long as any clone of it lives, so an
/// implementation holds what it reads weakly and answers
/// [`ScheduleWriteVerdict::Unavailable`] once that is gone.
#[async_trait]
pub trait ScheduleWriteJudge: Send + Sync {
    /// Judge the write of a schedule aimed at `target` by the turn of the
    /// session `writer_session`.
    async fn judge_schedule_write(
        &self,
        writer_session: &meerkat_core::SessionId,
        target: &crate::TargetBinding,
    ) -> ScheduleWriteVerdict;
}

#[async_trait]
pub trait ScheduleTargetDelivery: Send + Sync {
    /// Realize the already-committed `DispatchStarted` intent.
    ///
    /// Implementations must durably deduplicate `identity.idempotency_key`
    /// before acknowledging admission. `Ok` means the returned dispatch
    /// describes either that first admission or an exact replay. The
    /// completion of an exact replay resolves from the original input's own
    /// terminal outcome: the driver waits for it exactly as it waits for a
    /// first admission, and never records a terminal at admission. An ordinary
    /// `Err` is permitted only when no target-side effect was admitted. If an
    /// implementation cannot prove whether admission happened, or the target
    /// cannot take the delivery now and admitted nothing, it must return
    /// [`ScheduleDomainError::DeliveryRepairDeferred`] so the occurrence stays
    /// reclaimable and the same stable identity is retried. While the
    /// occurrence's misfire window is open the driver itself asks again
    /// under the same claim and the same attempt: after half a second, then
    /// after twice the previous wait, never longer than the claim lease. So
    /// one claim can call this method several times with the same identity,
    /// the first repeat within half a second, where a repeat used to come
    /// with the next claim: the deduplication above is what makes them one
    /// delivery. Past the misfire deadline the driver asks no more and the
    /// claim lapses with its lease.
    async fn deliver_occurrence(
        &self,
        occurrence: &Occurrence,
        identity: &ScheduleDeliveryIdentity,
    ) -> Result<DeliveryDispatch, ScheduleDomainError>;

    /// Redeliver a reclaimed occurrence whose earlier attempt recorded its
    /// dispatch, without a fresh admission (see [`ExistingDelivery`]). The
    /// driver has committed the attempt's `DispatchStarted` intent, as for
    /// [`Self::deliver_occurrence`].
    ///
    /// The default delivers an [`ExistingDelivery::Admitted`] occurrence
    /// through [`Self::deliver_occurrence`], whose contract already requires
    /// the identity's durable deduplication, and answers
    /// [`ExistingDeliveryAnswer::NotAdmittedPastDeadline`] for
    /// [`ExistingDelivery::UnprovenLate`]: an implementation that cannot
    /// tell whether it admitted the identity never delivers a late
    /// occurrence fresh, and the occurrence ends misfired as before.
    /// Implementations that decide it inside their admission override this.
    async fn deliver_existing_occurrence(
        &self,
        occurrence: &Occurrence,
        identity: &ScheduleDeliveryIdentity,
        existing: ExistingDelivery,
    ) -> Result<ExistingDeliveryAnswer, ScheduleDomainError> {
        match existing {
            ExistingDelivery::Admitted => self
                .deliver_occurrence(occurrence, identity)
                .await
                .map(ExistingDeliveryAnswer::Dispatch),
            ExistingDelivery::UnprovenLate => Ok(ExistingDeliveryAnswer::NotAdmittedPastDeadline),
            ExistingDelivery::UnprovenBusy => Err(ScheduleDomainError::DeliveryRepairDeferred {
                detail: "target cannot look up an earlier admission while busy".into(),
            }),
        }
    }
}

/// How the driver redelivers a reclaimed occurrence whose earlier attempt
/// recorded its dispatch ([`ScheduleTargetDelivery::deliver_existing_occurrence`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ExistingDelivery {
    /// An earlier attempt's target admission is recorded (a DispatchAccepted
    /// receipt). The redelivery must find that admission and never admit
    /// the delivery fresh; the occurrence then waits for that input's own
    /// outcome. A target that no longer knows the admission ends the
    /// occurrence delivery_failed, with nothing admitted.
    ///
    /// A host runnable keeps no admission record and runs again, so for host
    /// runnables the guarantee is at-least-once and relies on the runnable
    /// deduplicating on its `delivery_idempotency_key`. The trait's default
    /// and the surface hosts' defaults (a mob host, a session host that does
    /// not decide existing-only admission) redeliver an admitted occurrence
    /// through the ordinary delivery and rely on its durable deduplication:
    /// a target that lost the admission admits the delivery again.
    Admitted,
    /// Only an earlier attempt's dispatch start is recorded, and the
    /// occurrence is past its misfire deadline. The redelivery may only find
    /// an admission of the same identity; a target that holds none answers
    /// [`ExistingDeliveryAnswer::NotAdmittedPastDeadline`], and the
    /// occurrence ends misfired.
    UnprovenLate,
    /// The target is busy inside the window. Look up this delivery key
    /// without admitting a new input. Defer if the lookup is unavailable.
    UnprovenBusy,
}

/// The answer of [`ScheduleTargetDelivery::deliver_existing_occurrence`].
#[derive(Debug)]
#[non_exhaustive]
pub enum ExistingDeliveryAnswer {
    /// The target found the earlier admission: the dispatch of that replay.
    Dispatch(DeliveryDispatch),
    /// For [`ExistingDelivery::UnprovenLate`]: the target never admitted the
    /// delivery, and admitted nothing now.
    NotAdmittedPastDeadline,
    /// The busy target found no input for this key. Its active work belongs
    /// to another delivery.
    NotAdmittedWhileBusy,
}

#[derive(Debug, Clone)]
pub struct ScheduleDriverConfig {
    pub claim_limit: usize,
    pub lease_duration: Duration,
}

impl Default for ScheduleDriverConfig {
    fn default() -> Self {
        Self {
            claim_limit: 32,
            lease_duration: Duration::seconds(60),
        }
    }
}

/// The wait before a deferred delivery is asked again, as (the first wait in
/// milliseconds, the factor it grows by with each further try): half a second
/// before a claim's first redrive and twice the previous wait before each
/// later one, never longer than the configured claim lease.
const DEFERRED_REDRIVE_FIRST_WAIT_MS_AND_FACTOR: (i64, i64) = (500, 2);

/// The wait before a claim's redrive number `redrive`, counted from 1
/// ([`DEFERRED_REDRIVE_FIRST_WAIT_MS_AND_FACTOR`]).
fn deferred_redrive_wait(redrive: u32, lease_duration: Duration) -> Duration {
    let (first_wait_ms, factor) = DEFERRED_REDRIVE_FIRST_WAIT_MS_AND_FACTOR;
    let lease_ms = lease_duration.num_milliseconds().max(0);
    let mut wait_ms = first_wait_ms;
    for _ in 1..redrive {
        if wait_ms >= lease_ms {
            break;
        }
        wait_ms = wait_ms.saturating_mul(factor);
    }
    Duration::milliseconds(wait_ms.min(lease_ms))
}

/// What a tick saw when the store's firing lease is held under this driver
/// incarnation's own executor owner id while the driver holds no witness for
/// it: the driver is locked out behind a lease nobody can renew or release.
///
/// A reply the driver never received leaves this behind: the store committed
/// an acquisition or a renewal and the driver saw an error, or its tick was
/// dropped while that call was in flight, or a release failed after the
/// driver gave its witness up. The driver cannot claim until
/// the lease expires. This is an observation of one store answer; nothing is
/// taken back, and a lease another executor holds is never reported here.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ScheduleExecutorLockout {
    /// This driver incarnation's own executor owner id, as the store names
    /// the holder.
    pub holder_owner_id: String,
    /// When the store says that lease was acquired. `None` when the store's
    /// non-authorizing lease view cannot be read or no longer shows the lease.
    pub held_since_utc: Option<DateTime<Utc>>,
    /// When the lease expires and the lockout ends.
    pub expires_at_utc: DateTime<Utc>,
}

#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct ScheduleTickReport {
    /// True only when this tick held the store-issued singular firing lease.
    /// A false report with no [`Self::executor_lockout`] is a healthy standby
    /// observation, not progress.
    pub executor_authorized: bool,
    /// Set when this tick found the driver locked out behind its own lease.
    /// Always `None` on an authorized tick and while another executor holds
    /// the lease.
    pub executor_lockout: Option<ScheduleExecutorLockout>,
    pub planned_occurrences: usize,
    pub claimed_occurrences: usize,
    /// New terminal outcomes committed by this tick. A transition that
    /// preserves an earlier sweep's terminal receipt does not count again.
    pub terminalized_occurrences: usize,
    /// Schedule or Pending-occurrence rows the bounded refill scan skipped as
    /// typed per-row faults instead of failing the tick wholesale.
    pub schedule_row_faults: Vec<crate::ScheduleStoreRowFault>,
    /// Occurrence rows the claim scan skipped as typed per-row faults.
    pub occurrence_row_faults: Vec<crate::ScheduleStoreRowFault>,
    /// Per-schedule horizon-refill failures. A schedule whose planning
    /// refill errors is reported and skipped so its neighbors still plan
    /// and claim.
    pub refill_faults: Vec<ScheduleRefillFault>,
}

impl ScheduleTickReport {
    /// Whether this tick moved any work: planned, claimed, or terminalized
    /// at least one occurrence. Hosts use this as the pacing signal — a run
    /// of ticks with no progress (idle store, or a stuck one) is safe to
    /// poll less aggressively, and on a remote store every needless tick is
    /// billed (2026-07-29 incident: a no-progress tick retried at 4Hz
    /// forever; a BigQuery-store consumer flagged the query spam as a
    /// parity blocker).
    pub fn made_progress(&self) -> bool {
        self.planned_occurrences > 0
            || self.claimed_occurrences > 0
            || self.terminalized_occurrences > 0
    }

    /// Total typed faults this tick surfaced (rows skipped or schedules
    /// whose refill failed). Non-zero means an operator-visible incident
    /// even though the tick itself succeeded for healthy rows.
    pub fn fault_count(&self) -> usize {
        self.schedule_row_faults.len() + self.occurrence_row_faults.len() + self.refill_faults.len()
    }

    /// Operator-facing bounded sample of the current fault page.
    ///
    /// Durable scans can encounter a different poisoned page on every tick.
    /// Health logs need enough attribution to investigate without copying an
    /// unbounded page (or an unbounded corrupt payload) into every heartbeat.
    pub fn bounded_fault_summary(&self, max_samples: usize, max_chars_per_sample: usize) -> String {
        use std::fmt::Write as _;

        fn truncate_sample(sample: String, max_chars: usize) -> String {
            let mut chars = sample.chars();
            let truncated = chars.by_ref().take(max_chars).collect::<String>();
            if chars.next().is_some() {
                format!("{truncated}...")
            } else {
                truncated
            }
        }

        let mut samples = self
            .schedule_row_faults
            .iter()
            .map(|fault| {
                format!(
                    "schedule-row {}: {:?} fault: {}",
                    fault.schedule_id.as_deref().unwrap_or("?"),
                    fault.kind,
                    fault.detail
                )
            })
            .chain(self.occurrence_row_faults.iter().map(|fault| {
                format!(
                    "occurrence-row {} (schedule={}): {:?} fault: {}",
                    fault.occurrence_id.as_deref().unwrap_or("?"),
                    fault.schedule_id.as_deref().unwrap_or("?"),
                    fault.kind,
                    fault.detail
                )
            }))
            .chain(
                self.refill_faults
                    .iter()
                    .map(|fault| format!("refill {}: {}", fault.schedule_id, fault.detail)),
            );
        let mut out = String::new();
        let mut emitted = 0usize;
        for sample in samples.by_ref().take(max_samples) {
            let _ = writeln!(out, "{}", truncate_sample(sample, max_chars_per_sample));
            emitted += 1;
        }
        let omitted = self.fault_count().saturating_sub(emitted);
        if omitted > 0 {
            let _ = writeln!(out, "... {omitted} additional fault(s) omitted");
        }
        out
    }

    /// Full diagnostic fingerprint of the fault set.
    ///
    /// Hosts must not use this volatile, unbounded detail as their incident
    /// identity; rate limiting is keyed by a stable failure class and logs use
    /// [`Self::bounded_fault_summary`].
    pub fn fault_fingerprint(&self) -> String {
        use std::fmt::Write as _;
        let mut out = String::new();
        for fault in &self.schedule_row_faults {
            let _ = writeln!(out, "schedule-row: {fault}");
        }
        for fault in &self.occurrence_row_faults {
            let _ = writeln!(out, "occurrence-row: {fault}");
        }
        for fault in &self.refill_faults {
            let _ = writeln!(out, "refill {}: {}", fault.schedule_id, fault.detail);
        }
        out
    }
}

/// A schedule whose horizon refill failed during a driver tick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduleRefillFault {
    pub schedule_id: crate::ScheduleId,
    pub detail: String,
}

enum ClaimedOccurrenceDispatchState {
    Ready(Occurrence),
    Frozen,
    Supersede {
        occurrence: Occurrence,
        superseded_by_revision: crate::ScheduleRevision,
    },
}

enum TargetProbeResolution {
    Continue(Box<Occurrence>, Option<ExistingDelivery>),
    Terminalized,
    StaleClaim,
}

/// Typed result of `terminalize_occurrence_inner`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TerminalizeOutcome {
    /// The transition was applied and a terminal receipt was minted.
    Applied,
    /// The transition was applied but the machine emitted
    /// `LateCompletionResolutionRecorded` — no fresh receipt is minted
    /// (the commit-time supersession sweep already minted the canonical one).
    LateRecorded,
    /// The transition was a no-op (zero effects, e.g. `SupersedeAlreadySuperseded`).
    /// No receipt is minted.
    IdempotentNoop,
    /// The store screen rejected the claim evidence (attempt/token mismatch).
    /// The caller is responsible for feeding `ClassifyStaleCompletionArrival`.
    StaleClaim,
}

/// How far [`ScheduleDriver::start_claimed_dispatch`] took a claimed
/// occurrence.
enum ClaimedDispatchStart {
    /// The dispatch start is recorded.
    Started {
        dispatch_commit: crate::OccurrenceTransitionCommit,
        delivery_identity: ScheduleDeliveryIdentity,
        existing: Option<ExistingDelivery>,
    },
    /// The occurrence ended, or left this claim's hands, before any dispatch.
    Ended { terminalized: bool },
}

/// How the executor lease step of one tick ended.
enum ExecutorLeaseStep {
    /// This tick holds the store-issued firing lease.
    Held(ScheduleExecutorLease),
    /// The lease is held elsewhere and the tick is a standby. `Some` when the
    /// store names this driver incarnation's own executor owner id as the
    /// holder.
    Standby(Option<ScheduleExecutorLockout>),
}

pub struct ScheduleDriver {
    service: ScheduleService,
    store: Arc<dyn ScheduleStore>,
    probe: Arc<dyn ScheduleTargetProbe>,
    dispatcher: OccurrenceDispatcher,
    /// Dropped with the driver, which ends the tasks that redrive deferred
    /// deliveries.
    _redrives_stop: crate::tokio::sync::watch::Receiver<()>,
    owner_id: String,
    executor_owner_id: String,
    executor_lease: crate::tokio::sync::Mutex<Option<ScheduleExecutorLease>>,
    tick_gate: crate::tokio::sync::Mutex<()>,
    config: ScheduleDriverConfig,
}

impl ScheduleDriver {
    pub fn new(
        service: ScheduleService,
        store: Arc<dyn ScheduleStore>,
        probe: Arc<dyn ScheduleTargetProbe>,
        delivery: Arc<dyn ScheduleTargetDelivery>,
        owner_id: impl Into<String>,
        config: ScheduleDriverConfig,
    ) -> Self {
        let owner_id = owner_id.into();
        let (driver_lifetime, redrives_stop) = crate::tokio::sync::watch::channel(());
        let dispatcher = OccurrenceDispatcher {
            service: service.clone(),
            store: Arc::clone(&store),
            delivery,
            lease_duration: config.lease_duration,
            redrives: Arc::new(DeferredRedrives {
                claims: std::sync::Mutex::new(std::collections::BTreeSet::new()),
                driver_lifetime,
            }),
        };
        Self {
            service,
            store,
            probe,
            dispatcher,
            _redrives_stop: redrives_stop,
            executor_owner_id: format!("{owner_id}:{}", uuid::Uuid::now_v7()),
            owner_id,
            executor_lease: crate::tokio::sync::Mutex::new(None),
            tick_gate: crate::tokio::sync::Mutex::new(()),
            config,
        }
    }

    async fn acquire_or_renew_executor_lease(
        &self,
    ) -> Result<ExecutorLeaseStep, ScheduleDomainError> {
        let lease_duration = self.config.lease_duration.max(Duration::seconds(15));
        let mut slot = self.executor_lease.lock().await;
        if let Some(current) = slot.clone() {
            match self
                .store
                .renew_executor_lease(RenewScheduleExecutorLeaseRequest {
                    lease: current,
                    lease_duration,
                })
                .await?
            {
                RenewScheduleExecutorLeaseOutcome::Renewed(renewed) => {
                    *slot = Some(renewed.clone());
                    return Ok(ExecutorLeaseStep::Held(renewed));
                }
                RenewScheduleExecutorLeaseOutcome::Stale => *slot = None,
            }
        }
        match self
            .store
            .acquire_executor_lease(AcquireScheduleExecutorLeaseRequest {
                owner_id: self.executor_owner_id.clone(),
                lease_duration,
            })
            .await?
        {
            AcquireScheduleExecutorLeaseOutcome::Acquired(lease) => {
                *slot = Some(lease.clone());
                Ok(ExecutorLeaseStep::Held(lease))
            }
            AcquireScheduleExecutorLeaseOutcome::Busy {
                current_owner_id,
                expires_at_utc,
            } => {
                // The driver asks to acquire only while it holds no witness,
                // and its executor owner id is minted once per incarnation: a
                // holder with that id is a lease this driver can neither
                // renew nor release. Any other holder is another executor,
                // and nothing about it leaves this answer.
                if current_owner_id != self.executor_owner_id {
                    return Ok(ExecutorLeaseStep::Standby(None));
                }
                let held_since_utc = self.own_executor_lease_acquired_at().await;
                Ok(ExecutorLeaseStep::Standby(Some(ScheduleExecutorLockout {
                    holder_owner_id: current_owner_id,
                    held_since_utc,
                    expires_at_utc,
                })))
            }
        }
    }

    /// When the store says the lease held under this driver's own executor
    /// owner id was acquired. It only completes the lockout report and
    /// decides nothing: a store without the non-authorizing lease view, a
    /// failed read, or a view that no longer shows that lease all answer
    /// `None`.
    async fn own_executor_lease_acquired_at(&self) -> Option<DateTime<Utc>> {
        match self.store.observe_executor_lease().await {
            Ok(observation) => observation
                .active
                .filter(|active| active.owner_id == self.executor_owner_id)
                .map(|active| active.acquired_at_utc),
            Err(error) => {
                tracing::debug!(
                    %error,
                    "executor lease view unreadable while reporting a lockout behind the driver's own lease"
                );
                None
            }
        }
    }

    pub async fn release_executor_lease(&self) -> Result<(), ScheduleDomainError> {
        let _tick = self.tick_gate.lock().await;
        let lease = self.executor_lease.lock().await.take();
        if let Some(lease) = lease {
            self.store.release_executor_lease(lease).await?;
        }
        Ok(())
    }

    /// Maximum idle wait that keeps the store-owned executor lease live.
    /// Hosts clamp every sleep/wake wait to this interval, including stores
    /// whose ordinary work wake is push-only or process-local.
    pub fn executor_heartbeat_interval(&self) -> std::time::Duration {
        let lease_duration = self.config.lease_duration.max(Duration::seconds(15));
        let half_ms = (lease_duration.num_milliseconds() / 2).max(1);
        std::time::Duration::from_millis(u64::try_from(half_ms).unwrap_or(u64::MAX))
    }

    pub async fn tick_once(&self) -> Result<ScheduleTickReport, ScheduleDomainError> {
        // Renewal replaces the exact executor witness. Serialize ticks from
        // this driver incarnation so one concurrent tick cannot stale the
        // witness another tick is about to present to the claim transaction.
        let _tick = self.tick_gate.lock().await;
        let mut report = ScheduleTickReport::default();
        let executor_lease = match self.acquire_or_renew_executor_lease().await? {
            ExecutorLeaseStep::Held(lease) => lease,
            ExecutorLeaseStep::Standby(lockout) => {
                report.executor_lockout = lockout;
                return Ok(report);
            }
        };
        report.executor_authorized = true;
        self.tick_once_authorized(report, executor_lease).await
    }

    /// Run one tick while allowing a host to cancel only after executor lease
    /// acquisition or renewal has committed and its local witness is installed.
    ///
    /// Cancelling the ordinary [`Self::tick_once`] future can lose that witness
    /// if a remote store commits acquisition just before the future is dropped.
    /// Hosts that need bounded shutdown use this seam so later tick work remains
    /// cancellable without orphaning the executor lease.
    pub async fn tick_once_until_cancelled<F>(
        &self,
        cancellation: F,
    ) -> Result<Option<ScheduleTickReport>, ScheduleDomainError>
    where
        F: std::future::Future,
    {
        let _tick = self.tick_gate.lock().await;
        let mut report = ScheduleTickReport::default();
        let executor_lease = match self.acquire_or_renew_executor_lease().await? {
            ExecutorLeaseStep::Held(lease) => lease,
            ExecutorLeaseStep::Standby(lockout) => {
                report.executor_lockout = lockout;
                return Ok(Some(report));
            }
        };
        report.executor_authorized = true;
        crate::tokio::pin!(cancellation);
        crate::tokio::select! {
            biased;
            _ = &mut cancellation => Ok(None),
            result = self.tick_once_authorized(report, executor_lease) => result.map(Some),
        }
    }

    async fn tick_once_authorized(
        &self,
        mut report: ScheduleTickReport,
        executor_lease: ScheduleExecutorLease,
    ) -> Result<ScheduleTickReport, ScheduleDomainError> {
        // Per-row tolerance end to end: a poisoned schedule row, a poisoned
        // occurrence row, or one schedule whose refill fails must not starve
        // every other schedule. Every skip is a typed fault in the report —
        // never a silent drop.
        let refill_batch = self
            .store
            .read_due_refill_candidates(REFILL_CANDIDATE_LIMIT)
            .await?;
        report.schedule_row_faults = refill_batch.row_faults;
        for candidate in refill_batch.candidates {
            let schedule_id = candidate.schedule.schedule_id.clone();
            match self
                .service
                .refill_candidate(candidate, refill_batch.store_now_utc)
                .await
            {
                Ok(planned) => report.planned_occurrences += planned.len(),
                Err(error) => report.refill_faults.push(ScheduleRefillFault {
                    schedule_id,
                    detail: error.to_string(),
                }),
            }
        }

        let claimed = self
            .store
            .claim_due_occurrences(
                &executor_lease,
                ClaimDueRequest {
                    owner_id: self.owner_id.clone(),
                    limit: self.config.claim_limit,
                    lease_duration: self.config.lease_duration,
                },
            )
            .await?;
        report.occurrence_row_faults = claimed.row_faults;

        // One claimed occurrence's fault must not strand the rest of the
        // batch, claimed but undelivered until their leases expire: every
        // claimed occurrence is handled, then the tick fails with the first
        // fault. Only a claim scan that breaks the store contract still fails
        // the tick at once.
        let mut first_fault = None;
        for commit in claimed.transitions {
            let successor = commit.successor();
            match successor.phase {
                OccurrencePhase::Claimed => {
                    if !commit
                        .effects()
                        .iter()
                        .any(|effect| matches!(effect, OccurrenceLifecycleEffect::Claimed))
                    {
                        return Err(claim_scan_contract_violation(
                            "claim scan committed a Claimed successor without a Claimed effect"
                                .to_string(),
                            first_fault.as_ref(),
                        ));
                    }
                    report.claimed_occurrences += 1;
                    // A reclaim of an occurrence whose earlier attempt
                    // recorded its dispatch redelivers without a fresh
                    // admission.
                    let existing = commit.effects().iter().find_map(|effect| match effect {
                        OccurrenceLifecycleEffect::ReclaimedAfterAdmission => {
                            Some(ExistingDelivery::Admitted)
                        }
                        OccurrenceLifecycleEffect::ReclaimedAfterUnprovenDispatch => {
                            Some(ExistingDelivery::UnprovenLate)
                        }
                        _ => None,
                    });
                    match self
                        .handle_claimed_occurrence(
                            successor.clone(),
                            claimed.store_now_utc,
                            existing,
                        )
                        .await
                    {
                        Ok(true) => report.terminalized_occurrences += 1,
                        Ok(false) => {}
                        Err(error) if first_fault.is_none() => first_fault = Some(error),
                        Err(error) => tracing::error!(
                            occurrence_id = %successor.occurrence_id,
                            %error,
                            "claimed occurrence failed after an earlier fault in the same tick"
                        ),
                    }
                }
                OccurrencePhase::Misfired => {
                    if !commit
                        .effects()
                        .iter()
                        .any(|effect| matches!(effect, OccurrenceLifecycleEffect::Misfired))
                    {
                        return Err(claim_scan_contract_violation(
                            "claim scan committed a Misfired successor without a Misfired effect"
                                .to_string(),
                            first_fault.as_ref(),
                        ));
                    }
                }
                // An admitted delivery whose reclaims are used up ends
                // delivery_failed (lease_lost) in the scan itself.
                OccurrencePhase::DeliveryFailed => {
                    if !commit
                        .effects()
                        .iter()
                        .any(|effect| matches!(effect, OccurrenceLifecycleEffect::DeliveryFailed))
                    {
                        return Err(claim_scan_contract_violation(
                            "claim scan committed a DeliveryFailed successor without a DeliveryFailed effect"
                                .to_string(),
                            first_fault.as_ref(),
                        ));
                    }
                }
                OccurrencePhase::Pending => {
                    if !commit
                        .effects()
                        .iter()
                        .any(|effect| matches!(effect, OccurrenceLifecycleEffect::LeaseExpired))
                    {
                        return Err(claim_scan_contract_violation(
                            "claim scan committed a Pending lease-expiry successor without a LeaseExpired effect"
                                .to_string(),
                            first_fault.as_ref(),
                        ));
                    }
                }
                // Latest wins among overdue occurrences: an older pending
                // occurrence the scan ended for a later due one. Nothing is
                // delivered for it. A revision supersession never comes from
                // the scan, so a superseded commit that names no later
                // occurrence breaks the scan's contract.
                OccurrencePhase::Superseded => {
                    if successor.superseded_by_occurrence().is_none()
                        || !commit
                            .effects()
                            .iter()
                            .any(|effect| matches!(effect, OccurrenceLifecycleEffect::Superseded))
                    {
                        return Err(claim_scan_contract_violation(
                            "claim scan committed a Superseded successor that names no later occurrence or carries no Superseded effect"
                                .to_string(),
                            first_fault.as_ref(),
                        ));
                    }
                }
                phase => {
                    return Err(claim_scan_contract_violation(
                        format!(
                            "claim scan returned unsupported committed occurrence phase {phase:?}"
                        ),
                        first_fault.as_ref(),
                    ));
                }
            }
        }

        match first_fault {
            Some(error) => Err(error),
            None => Ok(report),
        }
    }

    async fn handle_claimed_occurrence(
        &self,
        occurrence: Occurrence,
        store_now_utc: chrono::DateTime<Utc>,
        existing: Option<ExistingDelivery>,
    ) -> Result<bool, ScheduleDomainError> {
        let (occurrence_id, attempt, claim_token) = (
            occurrence.occurrence_id.clone(),
            occurrence.attempt_count,
            occurrence.claim_token(),
        );
        match self
            .start_claimed_dispatch(occurrence, store_now_utc, existing)
            .await
        {
            Ok(ClaimedDispatchStart::Started {
                dispatch_commit,
                delivery_identity,
                existing,
            }) => {
                self.deliver_started_dispatch(
                    dispatch_commit,
                    delivery_identity,
                    store_now_utc,
                    existing,
                )
                .await
            }
            Ok(ClaimedDispatchStart::Ended { terminalized }) => Ok(terminalized),
            Err(fault) => Err(self
                .release_claim_before_dispatch(
                    &occurrence_id,
                    attempt,
                    claim_token,
                    store_now_utc,
                    fault,
                )
                .await),
        }
    }

    /// Give a claimed occurrence back when the driver stops handling it
    /// before its dispatch start is recorded, and return the fault that
    /// stopped it.
    ///
    /// The row is claimed with nothing in flight. Left alone it waits out its
    /// claim lease, and under the shipped defaults (a 60 s lease, a 30 s
    /// `skip` grace) that always ends past the misfire deadline: one
    /// transient fault would cost the occurrence. The occurrence machine
    /// admits the release from `Claimed` only (`ReleaseClaimBeforeDispatch`);
    /// the next scan then claims the occurrence again inside its misfire
    /// window, or ends it misfired past it. The window is not widened.
    ///
    /// Only a claim with no recorded dispatch is given back. The release
    /// carries what the receipt history proves about earlier attempts, read
    /// the way the claim scan reads it, and the machine refuses it for an
    /// occurrence whose earlier attempt recorded its dispatch: that claim
    /// lapses with its lease, so the attempts such an occurrence has past
    /// its deadline are spent one per claim lease, never one per failed tick.
    ///
    /// One attempt, and nothing is remembered: when the receipt history
    /// cannot be read or the release cannot be written (the store is still
    /// down), or the machine refuses the release, that is logged and the row
    /// takes the lapse path it took before. So one transient fault is
    /// covered, not two in a row.
    ///
    /// An occurrence that fails before dispatch on every tick is given back
    /// on every tick while its window is open. Each release leaves one
    /// `lease_expired` receipt, and each claim that follows counts an
    /// attempt. The host's failure backoff paces those ticks.
    async fn release_claim_before_dispatch(
        &self,
        occurrence_id: &OccurrenceId,
        attempt: u32,
        claim_token: Option<uuid::Uuid>,
        store_now_utc: DateTime<Utc>,
        fault: ScheduleDomainError,
    ) -> ScheduleDomainError {
        let released = match self.store.list_receipts(occurrence_id).await {
            Ok(receipts) => {
                let admission_evidence = AdmissionEvidence::from_receipt_stages(
                    receipts.iter().map(|receipt| receipt.stage),
                );
                // `Ok(None)`: the claim is no longer this attempt's to give
                // back.
                self.store
                    .transition_occurrence_with_receipt_if_current(
                        occurrence_id,
                        attempt,
                        claim_token,
                        OccurrenceLifecycleInput::ReleaseClaimBeforeDispatch {
                            admission_evidence,
                            at_utc: store_now_utc,
                        },
                        None,
                    )
                    .await
                    .map(|_| ())
            }
            Err(read_error) => Err(read_error),
        };
        if let Err(release_error) = released {
            tracing::warn!(
                %occurrence_id,
                attempt,
                %fault,
                %release_error,
                "a claimed occurrence was not given back before dispatch: the store failed, or the occurrence machine refused the release (an earlier attempt recorded its dispatch, this attempt's dispatch start is recorded, or the occurrence has ended); what its claim lease decides stands"
            );
        }
        fault
    }

    /// Everything the driver does with a claimed occurrence up to the write
    /// that records its dispatch start. Until that write commits nothing is
    /// in flight, so an error from here leaves a claim that
    /// [`Self::release_claim_before_dispatch`] gives back.
    async fn start_claimed_dispatch(
        &self,
        occurrence: Occurrence,
        store_now_utc: chrono::DateTime<Utc>,
        existing: Option<ExistingDelivery>,
    ) -> Result<ClaimedDispatchStart, ScheduleDomainError> {
        let frozen_occurrence = occurrence.clone();
        let occurrence = match self
            .reconcile_claimed_occurrence_before_dispatch(occurrence)
            .await?
        {
            ClaimedOccurrenceDispatchState::Ready(occurrence) => occurrence,
            ClaimedOccurrenceDispatchState::Frozen => {
                let Some(commit) = self
                    .store
                    .transition_occurrence_with_receipt_if_current(
                        &frozen_occurrence.occurrence_id,
                        frozen_occurrence.attempt_count,
                        frozen_occurrence.claim_token(),
                        OccurrenceLifecycleInput::ReleaseLeaseForPausedSchedule {
                            at_utc: store_now_utc,
                        },
                        None,
                    )
                    .await?
                else {
                    return Ok(ClaimedDispatchStart::Ended {
                        terminalized: false,
                    });
                };
                if !committed_or_superseded(
                    &commit,
                    OccurrencePhase::Pending,
                    OccurrenceLifecycleEffect::LeaseExpired,
                ) {
                    return Err(ScheduleDomainError::Internal(
                        "unexpected committed paused-schedule lease release".to_string(),
                    ));
                }
                return Ok(ClaimedDispatchStart::Ended {
                    terminalized: false,
                });
            }
            ClaimedOccurrenceDispatchState::Supersede {
                occurrence,
                superseded_by_revision,
            } => {
                let terminalized = self
                    .dispatcher
                    .terminalize_occurrence(
                        occurrence,
                        OccurrenceLifecycleInput::Supersede {
                            superseded_by_revision,
                            at_utc: store_now_utc,
                        },
                        None,
                    )
                    .await?;
                return Ok(ClaimedDispatchStart::Ended { terminalized });
            }
        };

        let (occurrence, existing) = match self
            .resolve_target_probe(occurrence, store_now_utc, existing)
            .await?
        {
            TargetProbeResolution::Continue(occurrence, existing) => (*occurrence, existing),
            TargetProbeResolution::Terminalized => {
                return Ok(ClaimedDispatchStart::Ended { terminalized: true });
            }
            TargetProbeResolution::StaleClaim => {
                return Ok(ClaimedDispatchStart::Ended {
                    terminalized: false,
                });
            }
        };

        let occurrence = match self
            .resolve_condition(occurrence, store_now_utc, existing)
            .await?
        {
            TargetProbeResolution::Continue(occurrence, _) => *occurrence,
            TargetProbeResolution::Terminalized => {
                return Ok(ClaimedDispatchStart::Ended { terminalized: true });
            }
            TargetProbeResolution::StaleClaim => {
                return Ok(ClaimedDispatchStart::Ended {
                    terminalized: false,
                });
            }
        };

        let delivery_identity = ScheduleDeliveryIdentity::for_occurrence(&occurrence);
        // Persist durable dispatch intent and its stable external identity
        // before the adapter can perform any target-side effect. A crash:
        // - after this commit but before delivery leaves the intent-bearing
        //   occurrence row reclaimable;
        // - after delivery but before observation replays the same idempotency
        //   key, never a newly minted effect identity.
        let Some(dispatch_commit) = self
            .store
            .transition_occurrence_with_receipt_if_current(
                &occurrence.occurrence_id,
                occurrence.attempt_count,
                occurrence.claim_token(),
                OccurrenceLifecycleInput::DispatchStarted {
                    correlation_id: Some(delivery_identity.correlation_id.clone()),
                    at_utc: store_now_utc,
                },
                None,
            )
            .await?
        else {
            return Ok(ClaimedDispatchStart::Ended {
                terminalized: false,
            });
        };
        if released_before_dispatch(&dispatch_commit) {
            return Ok(ClaimedDispatchStart::Ended {
                terminalized: false,
            });
        }
        Ok(ClaimedDispatchStart::Started {
            dispatch_commit,
            delivery_identity,
            existing,
        })
    }

    /// The dispatch start is durable: admit the delivery at the target and
    /// follow it to its completion waiter.
    async fn deliver_started_dispatch(
        &self,
        dispatch_commit: crate::OccurrenceTransitionCommit,
        delivery_identity: ScheduleDeliveryIdentity,
        store_now_utc: chrono::DateTime<Utc>,
        existing: Option<ExistingDelivery>,
    ) -> Result<bool, ScheduleDomainError> {
        if !dispatch_commit
            .effects()
            .iter()
            .any(|effect| matches!(effect, OccurrenceLifecycleEffect::DispatchStarted))
        {
            return Err(ScheduleDomainError::Internal(
                "committed dispatch-start transition lost its generated lifecycle effect"
                    .to_string(),
            ));
        }
        let dispatching = dispatch_commit.successor().clone();
        match self
            .dispatcher
            .deliver(dispatching, &delivery_identity, store_now_utc, existing)
            .await?
        {
            Delivered::Settled { terminalized } => Ok(terminalized),
            Delivered::Deferred {
                dispatching,
                detail,
            } => {
                self.dispatcher
                    .redrive_deferred(dispatching, delivery_identity, existing, &detail)
                    .await;
                Ok(false)
            }
        }
    }
}

/// What a delivery of a claimed occurrence came to.
enum Delivered {
    /// The delivery is settled for this claim: admitted and handed to its
    /// completion waiter, ended, or no longer this claim's. `terminalized`
    /// says whether the occurrence reached a terminal phase.
    Settled { terminalized: bool },
    /// The target deferred the delivery: it admitted nothing, or cannot say
    /// whether it did. The occurrence is as the last lease renewal left it.
    Deferred {
        dispatching: Occurrence,
        detail: String,
    },
}

/// The part of a dispatch that follows the recorded dispatch start: the
/// target's admission and what the driver records of it. The tick runs it for
/// a claim's first delivery and a redrive task runs it for each later one, so
/// an admission is recorded and waited for by the same code whoever asked.
#[derive(Clone)]
struct OccurrenceDispatcher {
    service: ScheduleService,
    store: Arc<dyn ScheduleStore>,
    delivery: Arc<dyn ScheduleTargetDelivery>,
    lease_duration: Duration,
    redrives: Arc<DeferredRedrives>,
}

/// The claims whose deferred delivery a task is redriving, and the signal
/// that ends those tasks with the driver.
struct DeferredRedrives {
    /// One entry per claim (occurrence id and attempt) with a live task.
    claims: std::sync::Mutex<std::collections::BTreeSet<(String, u32)>>,
    /// The driver owns the only receiver. Its drop wakes every waiting task
    /// and is observable synchronously by tasks returning from store I/O.
    driver_lifetime: crate::tokio::sync::watch::Sender<()>,
}

impl DeferredRedrives {
    fn claims(&self) -> std::sync::MutexGuard<'_, std::collections::BTreeSet<(String, u32)>> {
        self.claims
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// Removes a claim from the redriven set when its task ends, however it ends.
struct RedrivenClaim {
    redrives: Arc<DeferredRedrives>,
    claim: (String, u32),
}

impl Drop for RedrivenClaim {
    fn drop(&mut self) {
        self.redrives.claims().remove(&self.claim);
    }
}

impl OccurrenceDispatcher {
    /// Ask the target to admit the delivery of a dispatching occurrence and
    /// record what it answers: an admission is recorded and handed to a
    /// completion waiter, a failure ends the occurrence, and a deferral is
    /// handed back to the caller with the occurrence.
    async fn deliver(
        &self,
        mut dispatching: Occurrence,
        delivery_identity: &ScheduleDeliveryIdentity,
        store_now_utc: chrono::DateTime<Utc>,
        existing: Option<ExistingDelivery>,
    ) -> Result<Delivered, ScheduleDomainError> {
        // The lease is renewed while the target admits the delivery, as it is
        // while the delivery runs: an admission slower than the lease must not
        // let another executor reclaim the occurrence mid-call. A renewal
        // rewrites the durable occurrence, so the writes below start from the
        // renewed one.
        let lease_duration = self.lease_duration;
        let delivered = match existing {
            None => {
                let (delivered, renewed) = run_with_lease_renewal(
                    &self.store,
                    &dispatching,
                    lease_duration,
                    self.delivery
                        .deliver_occurrence(&dispatching, delivery_identity),
                )
                .await;
                if let Some(renewed) = renewed {
                    dispatching = renewed;
                }
                delivered
            }
            Some(existing) => {
                let (answer, renewed) = run_with_lease_renewal(
                    &self.store,
                    &dispatching,
                    lease_duration,
                    self.delivery.deliver_existing_occurrence(
                        &dispatching,
                        delivery_identity,
                        existing,
                    ),
                )
                .await;
                if let Some(renewed) = renewed {
                    dispatching = renewed;
                }
                match answer {
                    Ok(ExistingDeliveryAnswer::Dispatch(dispatch)) => Ok(dispatch),
                    Ok(ExistingDeliveryAnswer::NotAdmittedPastDeadline)
                        if existing == ExistingDelivery::UnprovenBusy =>
                    {
                        Err(ScheduleDomainError::DeliveryRepairDeferred {
                            detail: "target did not confirm a busy admission lookup".into(),
                        })
                    }
                    Ok(
                        ExistingDeliveryAnswer::NotAdmittedPastDeadline
                        | ExistingDeliveryAnswer::NotAdmittedWhileBusy,
                    ) => {
                        let terminalized = self
                            .resolve_existing_delivery_not_admitted(
                                dispatching,
                                existing,
                                store_now_utc,
                            )
                            .await?;
                        return Ok(Delivered::Settled { terminalized });
                    }
                    Err(error) => Err(error),
                }
            }
        };
        let dispatch = match delivered {
            Ok(dispatch) => dispatch,
            Err(ScheduleDomainError::DeliveryRepairDeferred { detail }) => {
                return Ok(Delivered::Deferred {
                    dispatching,
                    detail,
                });
            }
            Err(error) => {
                let detail = error.to_string();
                let terminalized = self
                    .terminalize_occurrence(
                        dispatching,
                        OccurrenceLifecycleInput::ResolveDeliveryFailure {
                            reason: DeliveryFailureReason::TransportError,
                            detail: Some(detail),
                            at_utc: store_now_utc,
                        },
                        None,
                    )
                    .await?;
                return Ok(Delivered::Settled { terminalized });
            }
        };

        // Check the reply against the target the original dispatch could
        // bind, before publishing anything on behalf of the adapter. This
        // projection is never written back as a durable occurrence.
        let mut proposed = dispatching.target_snapshot.clone();
        if let Some(session) = dispatch.materialized_session_id.as_ref() {
            proposed.bind_materialized_session(session);
        }
        let admission_outcome =
            validate_dispatch_receipt(&dispatching, delivery_identity, &dispatch, &proposed)?;
        if let Some(session) = dispatch.materialized_session_id.as_ref() {
            // Even if a sweep or reclaim has fenced the binding, hand the
            // reply to the generated transitions under the ORIGINAL claim.
            // Only the former can still receive the completion.
            self.service
                .bind_returned_session(&dispatching, session)
                .await?;
        }
        if dispatch.receipt.stage == crate::DeliveryReceiptStage::DispatchAccepted {
            let admission_outcome = admission_outcome.ok_or_else(|| {
                ScheduleDomainError::Internal(
                    "dispatch-accepted receipt omitted a successful admission outcome".to_string(),
                )
            })?;
            let Some(commit) = self
                .store
                .transition_occurrence_with_receipt_if_current(
                    &dispatching.occurrence_id,
                    dispatching.attempt_count,
                    dispatching.claim_token(),
                    OccurrenceLifecycleInput::DispatchAccepted {
                        admission_outcome,
                        at_utc: store_now_utc,
                    },
                    dispatch.receipt.runtime_outcome.clone(),
                )
                .await?
            else {
                return Ok(Delivered::Settled {
                    terminalized: false,
                });
            };
            // Deduplicated and fresh admissions both need the terminal
            // result. A sweep can also win before this write. The machine
            // then keeps the sweep receipt and still permits the waiter.
            if !committed_or_superseded(
                &commit,
                OccurrencePhase::Dispatching,
                OccurrenceLifecycleEffect::DispatchAccepted,
            ) {
                return Err(ScheduleDomainError::Internal(
                    "unexpected committed admission result".to_string(),
                ));
            }
        }

        // The target may have durably pinned the resident session even
        // when admission was refused. Apply to the current row under the
        // original claim, never a snapshot taken before the target ran.
        let Some(commit) = self
            .store
            .transition_occurrence_if_current(
                &dispatching.occurrence_id,
                dispatching.attempt_count,
                dispatching.claim_token(),
                OccurrenceLifecycleInput::AwaitCompletion {
                    at_utc: store_now_utc,
                },
            )
            .await?
        else {
            return Ok(Delivered::Settled {
                terminalized: false,
            });
        };
        // AwaitCompletionAfterSupersession is a no-op. The waiter still
        // delivers the actual resolution as a typed late arrival.
        if !committed_or_superseded(
            &commit,
            OccurrencePhase::AwaitingCompletion,
            OccurrenceLifecycleEffect::AwaitingCompletion,
        ) {
            return Err(ScheduleDomainError::Internal(
                "committed await-completion transition carried an incomplete or invalid lifecycle result"
                    .to_string(),
            ));
        }
        self.spawn_completion_waiter(commit.successor().clone(), dispatch.completion);
        Ok(Delivered::Settled {
            terminalized: false,
        })
    }

    /// Start the one task that asks the target again for a claim whose
    /// delivery it deferred ([`Self::redrive`]).
    ///
    /// No task is started for a redelivery the claim scan named as late (an
    /// unproven dispatch start past the misfire deadline): that claim keeps
    /// its lease and the late rules decide, as before. A claim that already
    /// has a task gets no second one.
    async fn redrive_deferred(
        &self,
        dispatching: Occurrence,
        delivery_identity: ScheduleDeliveryIdentity,
        existing: Option<ExistingDelivery>,
        detail: &str,
    ) {
        let claim = (
            dispatching.occurrence_id.to_string(),
            dispatching.attempt_count,
        );
        // The delivery itself may have taken the rest of the window.
        // Read the store's clock again before arranging another attempt.
        let Some(token) = dispatching.claim_token() else {
            return;
        };
        let redriven = self.redrive_preflight(&dispatching, token, existing).await
            && self.redrives.claims().insert(claim.clone());
        tracing::warn!(
            occurrence_id = %dispatching.occurrence_id,
            attempt = dispatching.attempt_count,
            detail = %detail,
            redriven,
            "the target deferred the delivery; the occurrence keeps its claim"
        );
        if !redriven {
            return;
        }
        let redriven_claim = RedrivenClaim {
            redrives: Arc::clone(&self.redrives),
            claim,
        };
        let dispatcher = self.clone();
        crate::tokio::spawn(async move {
            let _redriven_claim = redriven_claim;
            dispatcher
                .redrive(dispatching, delivery_identity, existing)
                .await;
        });
    }

    async fn redrive_preflight(
        &self,
        dispatching: &Occurrence,
        claim_token: uuid::Uuid,
        existing: Option<ExistingDelivery>,
    ) -> bool {
        match self.store.get_store_time_utc().await {
            Ok(now) => Self::redrive_allowed(dispatching, claim_token, existing, now),
            Err(error) => {
                tracing::warn!(
                    occurrence_id = %dispatching.occurrence_id,
                    attempt = dispatching.attempt_count,
                    %error,
                    "the store's time could not be read; the deferred claim lapses with its lease"
                );
                false
            }
        }
    }

    fn redrive_allowed(
        dispatching: &Occurrence,
        claim_token: uuid::Uuid,
        existing: Option<ExistingDelivery>,
        store_now_utc: DateTime<Utc>,
    ) -> bool {
        match dispatching.allows_deferred_redrive(claim_token, existing, store_now_utc) {
            Ok(allowed) => allowed,
            Err(error) => {
                tracing::warn!(
                    occurrence_id = %dispatching.occurrence_id,
                    attempt = dispatching.attempt_count,
                    %error,
                    "the occurrence could not authorize a deferred delivery"
                );
                false
            }
        }
    }

    /// Ask the target again for a delivery it deferred, under the same claim.
    ///
    /// A target defers a delivery when it cannot take it now and admitted
    /// nothing, or cannot say whether it admitted it
    /// ([`ScheduleDomainError::DeliveryRepairDeferred`]). Left to its claim
    /// lease, such an occurrence is reclaimed only when the lease lapses,
    /// which under the shipped defaults (a 60 s lease, a 30 s `skip` grace)
    /// is always past the misfire deadline: the late claim finds no admission
    /// and the occurrence ends misfired with nothing delivered. This task
    /// asks again while the misfire window is open, after a wait that grows
    /// with each try ([`DEFERRED_REDRIVE_FIRST_WAIT_MS_AND_FACTOR`]).
    ///
    /// Every try is the same attempt's: the claim is kept, its lease is
    /// renewed while the task waits, and the target is asked with the same
    /// [`ScheduleDeliveryIdentity`], so it answers a repeat as a repeat. No
    /// claim is taken and no attempt is counted, so the reclaims an
    /// occurrence has past its misfire deadline are what they were. An
    /// admission is recorded and waited for by [`Self::deliver`], the code
    /// the tick runs.
    ///
    /// The task ends, and asks nothing more, when the delivery is settled;
    /// when the store's time, read before each try, is past the misfire
    /// deadline; when the claim cannot be proven to be this attempt's (one
    /// lease renewal before each try is the proof); and when the driver is
    /// dropped. A claim it leaves keeps the lease of its last renewal and
    /// lapses with it, and the expiry and reclaim rules decide as before.
    /// Nothing of it is stored: a process that ends while the task waits
    /// leaves the claim to its lease in the same way.
    async fn redrive(
        &self,
        mut dispatching: Occurrence,
        delivery_identity: ScheduleDeliveryIdentity,
        existing: Option<ExistingDelivery>,
    ) {
        let occurrence_id = dispatching.occurrence_id.clone();
        let attempt = dispatching.attempt_count;
        let (Some(claim_token), Some(owner_id)) =
            (dispatching.claim_token(), dispatching.claimed_by.clone())
        else {
            return;
        };
        let mut tries = 0_u32;
        loop {
            tries = tries.saturating_add(1);
            let wait = deferred_redrive_wait(tries, self.lease_duration)
                .to_std()
                .unwrap_or_default();
            let (stopped, renewed) =
                run_with_lease_renewal(&self.store, &dispatching, self.lease_duration, async {
                    crate::tokio::select! {
                        biased;
                        () = self.redrives.driver_lifetime.closed() => true,
                        () = crate::tokio::time::sleep(wait) => false,
                    }
                })
                .await;
            if let Some(renewed) = renewed {
                dispatching = renewed;
            }
            if stopped {
                tracing::debug!(
                    %occurrence_id,
                    attempt,
                    "the driver stopped; the deferred delivery is asked no more and its claim lapses with its lease"
                );
                return;
            }
            // Avoid extending the lease once recovery should take over.
            if !self
                .redrive_preflight(&dispatching, claim_token, existing)
                .await
                || self.redrives.driver_lifetime.is_closed()
            {
                return;
            }
            // No ask without the live claim: one renewal proves the claim is
            // still this attempt's and gives the store's time of the try.
            let store_now_utc = match renew_lease_once(
                &self.store,
                &dispatching,
                claim_token,
                &owner_id,
                self.lease_duration,
            )
            .await
            {
                LeaseRenewalAttempt::Renewed {
                    store_now_utc,
                    occurrence,
                } => {
                    dispatching = occurrence;
                    store_now_utc
                }
                LeaseRenewalAttempt::StaleClaim => {
                    tracing::debug!(
                        %occurrence_id,
                        attempt,
                        "the claim is no longer this attempt's; the deferred delivery is asked no more"
                    );
                    return;
                }
                LeaseRenewalAttempt::Transient(error) | LeaseRenewalAttempt::Fatal(error) => {
                    tracing::warn!(
                        %occurrence_id,
                        attempt,
                        %error,
                        "the claim could not be proven; the deferred delivery is asked no more and its claim lapses with its lease"
                    );
                    return;
                }
            };
            // The store can cross the deadline during renewal. Only the
            // committed successor and its own store time can permit this ask.
            // Shutdown can also arrive during renewal. Check at the handoff,
            // then let an ask already in flight record its answer even if
            // the driver is dropped while the target is admitting it.
            if !Self::redrive_allowed(&dispatching, claim_token, existing, store_now_utc)
                || self.redrives.driver_lifetime.is_closed()
            {
                return;
            }
            match self
                .deliver(dispatching, &delivery_identity, store_now_utc, existing)
                .await
            {
                Ok(Delivered::Settled { .. }) => return,
                Ok(Delivered::Deferred {
                    dispatching: deferred,
                    detail,
                }) => {
                    tracing::debug!(
                        %occurrence_id,
                        attempt,
                        tries,
                        detail = %detail,
                        "the target deferred the delivery again"
                    );
                    dispatching = deferred;
                }
                Err(error) => {
                    tracing::error!(
                        %occurrence_id,
                        attempt,
                        %error,
                        "a redriven delivery failed after the target's answer; its claim lapses with its lease"
                    );
                    return;
                }
            }
        }
    }
}

impl ScheduleDriver {
    async fn reconcile_claimed_occurrence_before_dispatch(
        &self,
        occurrence: Occurrence,
    ) -> Result<ClaimedOccurrenceDispatchState, ScheduleDomainError> {
        let current = match self.service.get(&occurrence.schedule_id).await {
            Ok(schedule) => schedule,
            Err(ScheduleDomainError::Store(crate::ScheduleStoreError::ScheduleNotFound {
                ..
            })) => {
                return Err(ScheduleDomainError::Internal(format!(
                    "claimed occurrence references missing schedule {}",
                    occurrence.schedule_id
                )));
            }
            Err(error) => return Err(error),
        };

        // The schedule's current phase and revision are pure observations. The
        // OccurrenceLifecycleMachine — not this driver — classifies the
        // pre-dispatch disposition; we mirror the emitted verdict and fail
        // closed if no disposition is emitted.
        let verdict = occurrence
            .classify_claimed_dispatch_disposition(current.phase, current.revision)
            .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?;

        match verdict.disposition {
            ClaimedDispatchDisposition::FutureRevision => {
                Err(ScheduleDomainError::Internal(format!(
                    "claimed occurrence {} has future revision {} ahead of schedule {}",
                    occurrence.occurrence_id, occurrence.schedule_revision.0, current.revision.0
                )))
            }
            ClaimedDispatchDisposition::Frozen => Ok(ClaimedOccurrenceDispatchState::Frozen),
            ClaimedDispatchDisposition::Supersede => {
                let superseded_by_revision = verdict.superseded_by_revision.ok_or_else(|| {
                    ScheduleDomainError::Internal(
                        "occurrence authority classified Supersede without a superseding revision"
                            .to_string(),
                    )
                })?;
                Ok(ClaimedOccurrenceDispatchState::Supersede {
                    occurrence,
                    superseded_by_revision,
                })
            }
            ClaimedDispatchDisposition::Ready => {
                let occurrence = self
                    .service
                    .sync_occurrence_target_with_schedule(occurrence)
                    .await?;
                Ok(ClaimedOccurrenceDispatchState::Ready(occurrence))
            }
        }
    }
}

impl OccurrenceDispatcher {
    async fn terminalize_occurrence(
        &self,
        occurrence: Occurrence,
        lifecycle: OccurrenceLifecycleInput,
        receipt: Option<DeliveryReceipt>,
    ) -> Result<bool, ScheduleDomainError> {
        let stale_trigger = match &lifecycle {
            OccurrenceLifecycleInput::Supersede { .. } => {
                Some(StaleCompletionArrivalTrigger::Supersede)
            }
            OccurrenceLifecycleInput::ResolveDeliveryFailure { .. } => {
                Some(StaleCompletionArrivalTrigger::ResolveDeliveryFailure)
            }
            _ => None,
        };
        let id = occurrence.occurrence_id.clone();
        let outcome =
            terminalize_occurrence_inner(self.store.clone(), occurrence, lifecycle, receipt, None)
                .await?;
        if outcome == TerminalizeOutcome::StaleClaim
            && let Some(trigger) = stale_trigger
        {
            classify_stale_arrival(self.store.clone(), &id, trigger).await;
        }
        // Only a fresh terminal receipt counts toward this tick. The sweep
        // already owns the terminal receipt for a late resolution.
        Ok(outcome == TerminalizeOutcome::Applied)
    }

    /// The target holds no admission of a redelivery that had to find one.
    /// Inside the window a busy target then skips this delivery.
    /// An unproven late one ends misfired, as the misfire policy ends a late
    /// occurrence the target never started; nothing was delivered. An
    /// admitted one answering so breaks the trait's contract (it must find
    /// the admission or fail the delivery) and ends delivery_failed.
    async fn resolve_existing_delivery_not_admitted(
        &self,
        dispatching: Occurrence,
        existing: ExistingDelivery,
        store_now_utc: DateTime<Utc>,
    ) -> Result<bool, ScheduleDomainError> {
        let lifecycle = match existing {
            ExistingDelivery::UnprovenBusy => OccurrenceLifecycleInput::ResolveBusyNotAdmitted {
                at_utc: store_now_utc,
            },
            ExistingDelivery::UnprovenLate => {
                OccurrenceLifecycleInput::ResolveUnprovenLateNotAdmitted {
                    admission_evidence: AdmissionEvidence::Started,
                    detail: Some(
                        "dispatch started past the misfire deadline and the target never admitted it"
                            .to_string(),
                    ),
                    at_utc: store_now_utc,
                }
            }
            ExistingDelivery::Admitted => OccurrenceLifecycleInput::ResolveDeliveryFailure {
                reason: DeliveryFailureReason::InternalError,
                detail: Some(
                    "the target answered not admitted for a delivery whose admission is recorded"
                        .to_string(),
                ),
                at_utc: store_now_utc,
            },
        };
        self.terminalize_occurrence(dispatching, lifecycle, None)
            .await
    }
}

impl ScheduleDriver {
    /// `existing` is the redelivery the claim named: the occurrence machine
    /// never ends one on a busy target, since it starts no new run.
    async fn resolve_target_probe(
        &self,
        occurrence: Occurrence,
        store_now_utc: DateTime<Utc>,
        existing: Option<ExistingDelivery>,
    ) -> Result<TargetProbeResolution, ScheduleDomainError> {
        let (outcome, detail) = match self.probe.probe_target(&occurrence).await? {
            TargetProbeOutcome::Ready => (OccurrenceTargetProbeOutcome::Ready, None),
            TargetProbeOutcome::Busy { detail } => (
                OccurrenceTargetProbeOutcome::Busy,
                detail.or_else(|| Some("target busy".to_string())),
            ),
            TargetProbeOutcome::Missing { detail } => (
                OccurrenceTargetProbeOutcome::Missing,
                detail.or_else(|| Some("target missing".to_string())),
            ),
        };

        let lifecycle = OccurrenceLifecycleInput::ResolveTargetProbe {
            outcome,
            redelivery: existing,
            detail,
            at_utc: store_now_utc,
        };
        // Predict the terminal phase the generated authority will resolve the
        // probe to so we can route Claimed (no receipt) and Skipped/Misfired
        // (typed delivery receipt) through the correct store method.
        let predicted_phase = occurrence
            .clone()
            .apply(lifecycle.clone())
            .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?
            .occurrence()
            .phase;
        let commit = match predicted_phase {
            OccurrencePhase::Claimed => {
                self.store
                    .transition_occurrence_if_current(
                        &occurrence.occurrence_id,
                        occurrence.attempt_count,
                        occurrence.claim_token(),
                        lifecycle,
                    )
                    .await?
            }
            OccurrencePhase::Skipped | OccurrencePhase::Misfired => {
                self.store
                    .transition_occurrence_with_receipt_if_current(
                        &occurrence.occurrence_id,
                        occurrence.attempt_count,
                        occurrence.claim_token(),
                        lifecycle,
                        None,
                    )
                    .await?
            }
            other => {
                return Err(ScheduleDomainError::Internal(format!(
                    "generated occurrence authority resolved target probe to unsupported phase: {other:?}"
                )));
            }
        };
        let Some(commit) = commit else {
            return Ok(TargetProbeResolution::StaleClaim);
        };
        if released_before_dispatch(&commit) {
            return Ok(TargetProbeResolution::StaleClaim);
        }
        let effect_is_valid = match commit.successor().phase {
            OccurrencePhase::Claimed => {
                matches!(
                    commit.effects(),
                    [] | [OccurrenceLifecycleEffect::CheckBusyAdmission]
                ) && commit.supersession_acks().is_empty()
            }
            OccurrencePhase::Skipped => commit
                .effects()
                .iter()
                .any(|effect| matches!(effect, OccurrenceLifecycleEffect::Skipped)),
            OccurrencePhase::Misfired => commit
                .effects()
                .iter()
                .any(|effect| matches!(effect, OccurrenceLifecycleEffect::Misfired)),
            other => {
                return Err(ScheduleDomainError::Internal(format!(
                    "committed target probe resolved to unsupported phase: {other:?}"
                )));
            }
        };
        if !effect_is_valid {
            return Err(ScheduleDomainError::Internal(format!(
                "committed target probe {:?} successor carried inconsistent lifecycle effects",
                commit.successor().phase
            )));
        }
        let updated = commit.successor().clone();

        match updated.phase {
            OccurrencePhase::Claimed => {
                let mode = match commit.effects() {
                    [OccurrenceLifecycleEffect::CheckBusyAdmission] => {
                        Some(ExistingDelivery::UnprovenBusy)
                    }
                    _ => existing,
                };
                Ok(TargetProbeResolution::Continue(Box::new(updated), mode))
            }
            OccurrencePhase::Skipped | OccurrencePhase::Misfired => {
                Ok(TargetProbeResolution::Terminalized)
            }
            other => Err(ScheduleDomainError::Internal(format!(
                "generated occurrence authority resolved target probe to unsupported phase: {other:?}"
            ))),
        }
    }

    /// Ask the host whether the condition the occurrence's schedule names
    /// is met, and hand the verdict to the occurrence authority, which
    /// decides: met leaves the occurrence claimed and the dispatch goes
    /// on; not met ends it skipped, written with its skip receipt, and it
    /// never fires.
    ///
    /// The condition is the schedule's as it is now, like the references a
    /// wake reads. A schedule that names none costs one schedule read here
    /// and nothing else. A condition that cannot be checked (no live host
    /// answers for conditions, or the host cannot tell now) and a store
    /// that cannot write the skip are faults before the dispatch start:
    /// the occurrence is not fired and its claim is given back, so a later
    /// tick asks again inside the occurrence's window.
    ///
    /// The verdict is asked for before the first dispatch of an occurrence
    /// only. A redelivery of a dispatch that was recorded was judged
    /// before that dispatch, and the occurrence authority takes no verdict
    /// once a dispatch started. A claim clears what its occurrence held of
    /// an earlier attempt's dispatch, so a second or later attempt reads
    /// it where the claim did, in the occurrence's receipts
    /// ([`AdmissionEvidence::from_receipt_stages`]): an attempt whose
    /// earlier one recorded a dispatch start redelivers that dispatch and
    /// is not judged; one whose earlier attempts recorded none (each claim
    /// was given back before its dispatch) is judged as a first attempt
    /// is. Receipts that cannot be read are a fault before the dispatch
    /// start, like a condition that cannot be checked.
    async fn resolve_condition(
        &self,
        occurrence: Occurrence,
        store_now_utc: DateTime<Utc>,
        existing: Option<ExistingDelivery>,
    ) -> Result<TargetProbeResolution, ScheduleDomainError> {
        if existing.is_some() {
            return Ok(TargetProbeResolution::Continue(
                Box::new(occurrence),
                existing,
            ));
        }
        let schedule = self.service.get(&occurrence.schedule_id).await?;
        let Some(name) = schedule.condition().cloned() else {
            return Ok(TargetProbeResolution::Continue(
                Box::new(occurrence),
                existing,
            ));
        };
        if occurrence.attempt_count > 1 {
            let receipts = self.store.list_receipts(&occurrence.occurrence_id).await?;
            let earlier_attempts = AdmissionEvidence::from_receipt_stages(
                receipts.iter().map(|receipt| receipt.stage),
            );
            if earlier_attempts != AdmissionEvidence::None {
                return Ok(TargetProbeResolution::Continue(
                    Box::new(occurrence),
                    existing,
                ));
            }
        }
        let cannot_check = |why: &str| {
            ScheduleDomainError::ProbeFailed(format!(
                "the condition '{name}' of schedule {} could not be checked: {why}",
                occurrence.schedule_id
            ))
        };
        let Some(host) = self.service.condition_host() else {
            return Err(cannot_check(
                "no host of this surface answers for conditions",
            ));
        };
        let met = match host.check(&name, &occurrence).await {
            crate::ScheduleConditionVerdict::Met => true,
            crate::ScheduleConditionVerdict::NotMet => false,
            crate::ScheduleConditionVerdict::Unavailable => {
                return Err(cannot_check("the host cannot tell now"));
            }
        };
        let detail = (!met).then(|| format!("condition '{name}' is not met"));
        // The occurrence authority decides what the verdict means.
        let decided_phase = occurrence
            .clone()
            .resolve_condition(met, detail.clone(), store_now_utc)
            .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?
            .occurrence()
            .phase;
        match decided_phase {
            OccurrencePhase::Claimed => Ok(TargetProbeResolution::Continue(
                Box::new(occurrence),
                existing,
            )),
            OccurrencePhase::Skipped => {
                let Some(commit) = self
                    .store
                    .skip_occurrence_for_condition_if_current(
                        &occurrence.occurrence_id,
                        occurrence.attempt_count,
                        occurrence.claim_token(),
                        detail,
                        store_now_utc,
                    )
                    .await?
                else {
                    return Ok(TargetProbeResolution::StaleClaim);
                };
                if released_before_dispatch(&commit) {
                    return Ok(TargetProbeResolution::StaleClaim);
                }
                if commit.successor().phase != OccurrencePhase::Skipped
                    || !commit
                        .effects()
                        .iter()
                        .any(|effect| matches!(effect, OccurrenceLifecycleEffect::Skipped))
                {
                    return Err(ScheduleDomainError::Internal(
                        "a condition skip committed without a Skipped successor and its effect"
                            .to_string(),
                    ));
                }
                Ok(TargetProbeResolution::Terminalized)
            }
            other => Err(ScheduleDomainError::Internal(format!(
                "generated occurrence authority resolved a condition verdict to unsupported \
                 phase: {other:?}"
            ))),
        }
    }
}

impl OccurrenceDispatcher {
    fn spawn_completion_waiter(&self, occurrence: Occurrence, completion: DeliveryCompletion) {
        let store = self.store.clone();
        let schedule_id = occurrence.schedule_id.clone();
        let occurrence_id = occurrence.occurrence_id.clone();
        let lease_duration = self.lease_duration;
        crate::tokio::spawn(async move {
            // While the delivery runs, keep the machine-owned lease alive at
            // ~lease/2 cadence through the RenewLease authority input. A
            // lease that genuinely expires from here on means this waiter is
            // gone (process death) — reclaim stays legal.
            let completion =
                run_completion_with_lease_renewal(&store, &occurrence, lease_duration, completion)
                    .await;
            if let Err(ScheduleDomainError::DeliveryRepairDeferred { detail }) = &completion {
                tracing::warn!(
                    schedule_id = ?schedule_id,
                    occurrence_id = ?occurrence_id,
                    attempt = occurrence.attempt_count,
                    detail = %detail,
                    "bounded live delivery repair exhausted; stopping lease renewal without terminalizing occurrence"
                );
                return;
            }
            let result = complete_dispatched_occurrence(store, occurrence, completion).await;
            // All legitimate interleaving paths (late arrivals, stale claims,
            // idempotent no-ops) are classified as Ok by the time they reach
            // here. A residual Err is a real internal fault.
            if let Err(error) = result {
                tracing::error!(
                    schedule_id = ?schedule_id,
                    occurrence_id = ?occurrence_id,
                    %error,
                    "completion waiter encountered unexpected fault after totality guard"
                );
            }
        });
    }
}

/// A claim scan that breaks the store contract fails the tick at once. The
/// tick returns the violation, so a fault an earlier claimed occurrence of the
/// same tick hit is logged rather than dropped.
fn claim_scan_contract_violation(
    detail: String,
    earlier_fault: Option<&ScheduleDomainError>,
) -> ScheduleDomainError {
    if let Some(earlier) = earlier_fault {
        tracing::error!(
            error = %earlier,
            "claimed occurrence fault superseded by a claim scan contract violation in the same tick"
        );
    }
    ScheduleDomainError::Internal(detail)
}

/// A pause can win while a target or condition host is answering. The
/// transaction that would have used the answer released the claim instead.
fn released_before_dispatch(commit: &crate::OccurrenceTransitionCommit) -> bool {
    commit.successor().phase == OccurrencePhase::Pending
        && commit
            .effects()
            .contains(&OccurrenceLifecycleEffect::LeaseExpired)
        && commit.supersession_acks().is_empty()
}

/// Validate a committed result at a handoff where the occurrence machine
/// also admits a no-op after supersession. Never infer a successful write
/// from the phase observed in a later read.
fn committed_or_superseded(
    commit: &crate::OccurrenceTransitionCommit,
    expected: OccurrencePhase,
    effect: OccurrenceLifecycleEffect,
) -> bool {
    let row = commit.successor();
    commit.supersession_acks().is_empty()
        && ((row.phase == expected && commit.effects().contains(&effect))
            || matches!(
                row.supersession_arrival(commit.effects()),
                Some(crate::store::SupersessionArrival::IdempotentNoop)
            ))
}

fn validate_dispatch_receipt(
    occurrence: &Occurrence,
    identity: &ScheduleDeliveryIdentity,
    dispatch: &DeliveryDispatch,
    proposed_target: &crate::TargetBinding,
) -> Result<Option<DeliveryAdmissionOutcome>, ScheduleDomainError> {
    let receipt = &dispatch.receipt;
    if receipt.occurrence_id != occurrence.occurrence_id
        || receipt.attempt != occurrence.attempt_count
    {
        return Err(ScheduleDomainError::Internal(format!(
            "delivery adapter returned receipt for occurrence {} attempt {}, expected {} attempt {}",
            receipt.occurrence_id,
            receipt.attempt,
            occurrence.occurrence_id,
            occurrence.attempt_count
        )));
    }
    let expected_correlation = Some(identity.correlation_id.as_str());
    if receipt.correlation_id.as_deref() != expected_correlation
        || dispatch.correlation_id.as_deref() != expected_correlation
    {
        return Err(ScheduleDomainError::Internal(format!(
            "delivery adapter rewrote stable correlation identity for occurrence {}",
            occurrence.occurrence_id
        )));
    }
    if receipt.materialized_session_id != dispatch.materialized_session_id
        || receipt.materialized_session_id
            != crate::types::target_materialized_session_id(proposed_target)
    {
        return Err(ScheduleDomainError::Internal(format!(
            "delivery adapter returned materialized target inconsistent with occurrence {}",
            occurrence.occurrence_id
        )));
    }
    match (&receipt.stage, &receipt.runtime_outcome) {
        (
            crate::DeliveryReceiptStage::DispatchAccepted,
            Some(RuntimeDeliveryOutcome::AdmissionAccepted),
        ) => Ok(Some(DeliveryAdmissionOutcome::Accepted)),
        (
            crate::DeliveryReceiptStage::DispatchAccepted,
            Some(RuntimeDeliveryOutcome::AdmissionDeduplicated),
        ) => Ok(Some(DeliveryAdmissionOutcome::Deduplicated)),
        (crate::DeliveryReceiptStage::DispatchStarted, None) => Ok(None),
        (stage, outcome) => Err(ScheduleDomainError::Internal(format!(
            "delivery adapter returned invalid admission receipt stage {stage:?} with outcome {outcome:?}"
        ))),
    }
}

/// Drive the delivery's completion future while renewing the occurrence's
/// lease at ~half the lease duration (2026-07 P0: the fixed 60s lease was
/// never renewed, so every delivery longer than the lease — a routine
/// session turn — was reclaimed mid-flight as a presumed-dead deliverer).
/// The renewal itself is [`run_with_lease_renewal`].
async fn run_completion_with_lease_renewal(
    store: &Arc<dyn ScheduleStore>,
    occurrence: &Occurrence,
    lease_duration: Duration,
    completion: DeliveryCompletion,
) -> Result<DeliveryTerminal, ScheduleDomainError> {
    run_with_lease_renewal(store, occurrence, lease_duration, completion)
        .await
        .0
}

/// Drive `work` while renewing the claimed occurrence's lease at ~half the
/// lease duration. The driver runs both the target's admission call and the
/// delivery's completion inside it, so neither lets the lease lapse while it
/// runs: an admission can outlast the lease too (a cold executor rebuild, a
/// mob Begin, an outcome read inside the call).
///
/// Renewal goes through one store-atomic seam: the store samples its clock,
/// screens the exact attempt/token witness, applies the machine's
/// `RenewLease`, and commits in one critical section/transaction. Transient
/// mechanism failures retry with bounded backoff inside the last proven lease
/// budget; stale evidence or a terminal store failure stops renewal and lets
/// the caller's later commit take the stale-screening path.
///
/// Returns the work's output and, when a renewal committed, the last renewed
/// occurrence. That is the durable row the renewal wrote, so a caller that
/// later writes against the occurrence's exact prior state starts from it.
async fn run_with_lease_renewal<T>(
    store: &Arc<dyn ScheduleStore>,
    occurrence: &Occurrence,
    lease_duration: Duration,
    work: impl Future<Output = T>,
) -> (T, Option<Occurrence>) {
    let mut work = std::pin::pin!(work);
    let mut renewed = None;
    let Some(interval) = lease_renewal_interval(lease_duration) else {
        return (work.await, renewed);
    };
    let Some(claim_token) = occurrence.claim_token() else {
        // No claim token on a dispatching occurrence is unreachable through
        // the claim path; without one the machine cannot authorize renewal.
        return (work.await, renewed);
    };
    let Some(expected_owner_id) = occurrence.claimed_by.as_deref() else {
        tracing::error!(
            occurrence_id = %occurrence.occurrence_id,
            attempt = occurrence.attempt_count,
            "dispatched occurrence omitted durable claim owner; lease cannot be renewed"
        );
        return (work.await, renewed);
    };
    let mut lease_deadline = monotonic_lease_deadline(Utc::now(), occurrence.lease_expires_at_utc)
        .unwrap_or_else(std::time::Instant::now);
    let mut renewal_delay = interval;
    let mut transient_backoff = std::time::Duration::from_millis(50);
    loop {
        let tick = Box::pin(crate::tokio::time::sleep(renewal_delay));
        if let Either::Left((output, _tick)) = future::select(work.as_mut(), tick).await {
            return (output, renewed);
        }
        match renew_lease_once(
            store,
            occurrence,
            claim_token,
            expected_owner_id,
            lease_duration,
        )
        .await
        {
            LeaseRenewalAttempt::Renewed {
                store_now_utc,
                occurrence: successor,
            } => {
                let Some(next_deadline) =
                    monotonic_lease_deadline(store_now_utc, successor.lease_expires_at_utc)
                else {
                    tracing::error!(
                        occurrence_id = %successor.occurrence_id,
                        attempt = successor.attempt_count,
                        "lease renewal committed without a durable expiry"
                    );
                    return (work.await, Some(successor));
                };
                renewed = Some(successor);
                lease_deadline = next_deadline;
                renewal_delay = interval;
                transient_backoff = std::time::Duration::from_millis(50);
            }
            LeaseRenewalAttempt::StaleClaim => {
                tracing::debug!(
                    occurrence_id = %occurrence.occurrence_id,
                    attempt = occurrence.attempt_count,
                    "lease renewal stopped: exact claim evidence is no longer current"
                );
                return (work.await, renewed);
            }
            LeaseRenewalAttempt::Transient(error) => {
                let now = std::time::Instant::now();
                let remaining = lease_deadline.saturating_duration_since(now);
                if remaining.is_zero() {
                    tracing::warn!(
                        occurrence_id = %occurrence.occurrence_id,
                        attempt = occurrence.attempt_count,
                        %error,
                        "lease renewal exhausted the last proven lease budget"
                    );
                    return (work.await, renewed);
                }
                renewal_delay = transient_backoff.min(remaining);
                transient_backoff = transient_backoff
                    .saturating_mul(2)
                    .min(interval)
                    .min(std::time::Duration::from_secs(2));
                tracing::warn!(
                    occurrence_id = %occurrence.occurrence_id,
                    attempt = occurrence.attempt_count,
                    retry_in_ms = renewal_delay.as_millis(),
                    remaining_lease_ms = remaining.as_millis(),
                    %error,
                    "transient lease renewal fault; retrying inside durable lease budget"
                );
            }
            LeaseRenewalAttempt::Fatal(error) => {
                tracing::error!(
                    occurrence_id = %occurrence.occurrence_id,
                    attempt = occurrence.attempt_count,
                    %error,
                    "lease renewal stopped on terminal store or authority fault"
                );
                return (work.await, renewed);
            }
        }
    }
}

/// Renewal cadence: half the lease, so one missed tick still leaves a full
/// half-lease of slack before expiry. `None` disables renewal for
/// non-positive leases.
fn lease_renewal_interval(lease_duration: Duration) -> Option<std::time::Duration> {
    let half_ms = lease_duration.num_milliseconds() / 2;
    if half_ms <= 0 {
        return None;
    }
    u64::try_from(half_ms)
        .ok()
        .map(std::time::Duration::from_millis)
}

fn monotonic_lease_deadline(
    store_now_utc: DateTime<Utc>,
    lease_expires_at_utc: Option<DateTime<Utc>>,
) -> Option<std::time::Instant> {
    let remaining = lease_expires_at_utc? - store_now_utc;
    let remaining = remaining.to_std().unwrap_or_default();
    Some(std::time::Instant::now() + remaining)
}

enum LeaseRenewalAttempt {
    Renewed {
        store_now_utc: DateTime<Utc>,
        occurrence: Occurrence,
    },
    StaleClaim,
    Transient(ScheduleStoreError),
    Fatal(ScheduleStoreError),
}

/// One store-atomic renewal attempt. The driver classifies only the store's
/// typed mechanism outcome; it does not reconstruct time or lease policy.
async fn renew_lease_once(
    store: &Arc<dyn ScheduleStore>,
    occurrence: &Occurrence,
    claim_token: uuid::Uuid,
    expected_owner_id: &str,
    lease_duration: Duration,
) -> LeaseRenewalAttempt {
    let result = store
        .renew_occurrence_lease_if_current(RenewOccurrenceLeaseRequest {
            occurrence_id: occurrence.occurrence_id.clone(),
            expected_attempt: occurrence.attempt_count,
            claim_token,
            expected_owner_id: expected_owner_id.to_string(),
            lease_duration,
        })
        .await;
    match result {
        Ok(result) => match result.outcome {
            RenewOccurrenceLeaseOutcome::Renewed(commit) => {
                if commit
                    .effects()
                    .iter()
                    .any(|effect| matches!(effect, OccurrenceLifecycleEffect::LeaseRenewed))
                {
                    LeaseRenewalAttempt::Renewed {
                        store_now_utc: result.store_now_utc,
                        occurrence: commit.successor().clone(),
                    }
                } else {
                    LeaseRenewalAttempt::Fatal(ScheduleStoreError::Internal(
                        "committed lease renewal lost its LeaseRenewed lifecycle effect"
                            .to_string(),
                    ))
                }
            }
            RenewOccurrenceLeaseOutcome::StaleClaim => LeaseRenewalAttempt::StaleClaim,
        },
        Err(error) if error.is_transient() => LeaseRenewalAttempt::Transient(error),
        Err(error) => LeaseRenewalAttempt::Fatal(error),
    }
}

async fn complete_dispatched_occurrence(
    store: Arc<dyn ScheduleStore>,
    occurrence: Occurrence,
    completion: Result<DeliveryTerminal, ScheduleDomainError>,
) -> Result<(), ScheduleDomainError> {
    let store_now_utc = store.get_store_time_utc().await?;
    let current_schedule = store.get_schedule(&occurrence.schedule_id).await?;
    if let Some(schedule) = current_schedule {
        // The schedule's current phase and revision are pure observations. The
        // OccurrenceLifecycleMachine — not this driver — classifies whether the
        // completed delivery is superseded; we mirror the emitted verdict and
        // fail closed if no disposition is emitted.
        let verdict = occurrence
            .classify_completion_supersession(schedule.phase, schedule.revision)
            .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?;
        match verdict.disposition {
            CompletionSupersessionDisposition::Supersede => {
                let superseded_by_revision = verdict.superseded_by_revision.ok_or_else(|| {
                    ScheduleDomainError::Internal(
                        "occurrence authority classified completion Supersede without a superseding revision"
                            .to_string(),
                    )
                })?;
                let outcome = terminalize_occurrence_inner(
                    store.clone(),
                    occurrence.clone(),
                    OccurrenceLifecycleInput::Supersede {
                        superseded_by_revision,
                        at_utc: store_now_utc,
                    },
                    None,
                    None,
                )
                .await?;
                // The supersession verdict is computed against this waiter's
                // (stale) occurrence snapshot, which still reads
                // `AwaitingCompletion` even though a commit-time supersession
                // sweep (schedule delete/update D1) has already moved the
                // durable row to terminal `Superseded`. The `Supersede`
                // terminalize therefore lands as either `IdempotentNoop`
                // (`SupersedeAlreadySuperseded`, claim evidence still matched)
                // or `StaleClaim` (claim evidence revoked) — both meaning the
                // occurrence is already terminally superseded and this delivery
                // is a late arrival. In that case the delivery's *actual*
                // terminal outcome (e.g. a completed delivery) must still be
                // recorded as a typed late-arrival fact on the Superseded row,
                // so fall through to the delivery-terminal resolution below.
                // Only an `Applied`/`LateRecorded` Supersede committed the
                // terminal itself, fully accounting the completion → return.
                if !matches!(
                    outcome,
                    TerminalizeOutcome::StaleClaim | TerminalizeOutcome::IdempotentNoop
                ) {
                    return Ok(());
                }
            }
            CompletionSupersessionDisposition::Proceed => {}
            // 0.7.2 D2a: the occurrence snapshot is already Superseded (the
            // schedule-commit supersession sweep landed between dispatch and
            // completion). Fall through: the delivery resolution below lands
            // on the occurrence authority's late-arrival transitions as a
            // typed record, never a guard rejection.
            CompletionSupersessionDisposition::AlreadySuperseded => {}
        }
    }

    let terminal = match completion {
        Ok(terminal) => terminal,
        Err(error) => {
            let (reason, detail) = delivery_completion_failure_evidence(error);
            let outcome = terminalize_occurrence_inner(
                store.clone(),
                occurrence.clone(),
                OccurrenceLifecycleInput::ResolveDeliveryCompletionFailure {
                    reason,
                    detail,
                    at_utc: store_now_utc,
                },
                None,
                None,
            )
            .await?;
            if outcome == TerminalizeOutcome::StaleClaim {
                classify_stale_arrival(
                    store,
                    &occurrence.occurrence_id,
                    StaleCompletionArrivalTrigger::ResolveDeliveryCompletionFailure,
                )
                .await;
            }
            return Ok(());
        }
    };

    let (lifecycle, stale_trigger) = if let Some(outcome) = terminal.runtime_completion_outcome {
        (
            OccurrenceLifecycleInput::ResolveRuntimeCompletion {
                outcome,
                detail: terminal.detail.clone(),
                at_utc: store_now_utc,
            },
            StaleCompletionArrivalTrigger::ResolveRuntimeCompletion,
        )
    } else {
        match terminal.phase {
            OccurrencePhase::Completed => (
                OccurrenceLifecycleInput::Complete {
                    at_utc: store_now_utc,
                },
                StaleCompletionArrivalTrigger::Complete,
            ),
            OccurrencePhase::Skipped | OccurrencePhase::Misfired => {
                return Err(ScheduleDomainError::Internal(format!(
                    "delivery terminal returned unsupported adapter-selected occurrence phase: {:?}",
                    terminal.phase
                )));
            }
            OccurrencePhase::DeliveryFailed => (
                OccurrenceLifecycleInput::ResolveDeliveryFailure {
                    reason: terminal.delivery_failure_reason.ok_or_else(|| {
                        ScheduleDomainError::Internal(
                            "delivery failed terminal omitted generated failure reason".to_string(),
                        )
                    })?,
                    detail: terminal.detail.clone(),
                    at_utc: store_now_utc,
                },
                StaleCompletionArrivalTrigger::ResolveDeliveryFailure,
            ),
            other => {
                return Err(ScheduleDomainError::Internal(format!(
                    "delivery terminal returned non-terminal occurrence phase: {other:?}"
                )));
            }
        }
    };

    let outcome = terminalize_occurrence_inner(
        store.clone(),
        occurrence.clone(),
        lifecycle,
        terminal.receipt,
        terminal.runtime_outcome,
    )
    .await?;
    if outcome == TerminalizeOutcome::StaleClaim {
        // 0.7.2 D2a: the claim evidence (attempt count / token) no longer
        // matches the durable row (the occurrence was reclaimed for a new
        // attempt while this waiter's completion was in flight). Record the
        // screened arrival as a typed machine fact on the current row.
        classify_stale_arrival(store, &occurrence.occurrence_id, stale_trigger).await;
    }
    Ok(())
}

/// Feed a `ClassifyStaleCompletionArrival` input to the occurrence authority
/// for an arrival whose claim evidence was stale (0.7.2 D2a). Fetches the
/// current row without a claim precondition, applies the classification, and
/// commits. Never returns an error — the classification is observability-only
/// and must not disrupt the caller's completion path.
async fn classify_stale_arrival(
    store: Arc<dyn ScheduleStore>,
    occurrence_id: &OccurrenceId,
    trigger: StaleCompletionArrivalTrigger,
) {
    let result: Result<(), ScheduleDomainError> = async {
        let Some(current) = store.get_occurrence(occurrence_id).await? else {
            return Ok(());
        };
        let mutator = current
            .apply(OccurrenceLifecycleInput::ClassifyStaleCompletionArrival { trigger })
            .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?;
        // Log the classification effect before consuming the mutator.
        let commit = store
            .commit_occurrence_write(mutator.into_authorized_write())
            .await?;
        let effect = commit
            .effects()
            .iter()
            .find(|e| {
                matches!(
                    e,
                    OccurrenceLifecycleEffect::StaleCompletionArrivalClassified { .. }
                )
            })
            .ok_or_else(|| {
                ScheduleDomainError::Internal(
                    "committed stale-arrival classification lost its generated lifecycle effect"
                        .to_string(),
                )
            })?;
        tracing::debug!(
            occurrence_id = %occurrence_id,
            ?trigger,
            ?effect,
            "stale completion arrival classified as typed machine fact"
        );
        Ok(())
    }
    .await;
    if let Err(error) = result {
        tracing::debug!(
            occurrence_id = %occurrence_id,
            ?trigger,
            %error,
            "stale completion arrival classification could not be committed (concurrent modification)"
        );
    }
}

fn delivery_completion_failure_evidence(
    error: ScheduleDomainError,
) -> (DeliveryCompletionFailureReason, Option<String>) {
    match error {
        ScheduleDomainError::DeliveryCompletionFailed { reason, detail } => (reason, Some(detail)),
        ScheduleDomainError::DeliveryRepairDeferred { detail } => (
            DeliveryCompletionFailureReason::CompletionFutureFailed,
            Some(format!(
                "delivery repair deferral reached terminal completion classification unexpectedly: {detail}"
            )),
        ),
        other => (
            DeliveryCompletionFailureReason::CompletionFutureFailed,
            Some(other.to_string()),
        ),
    }
}

/// Apply a terminal transition to an occurrence through the claim-screened
/// store seam and decide receipt policy from the emitted machine effects.
///
/// Receipt policy (0.7.2 D1/D2a):
/// - `Applied` — normal terminal transition; mint and append the receipt.
/// - `LateRecorded` — transition emitted `LateCompletionResolutionRecorded`
///   meaning the occurrence was already Superseded by the commit-time sweep;
///   that sweep already minted the canonical superseded receipt, so no
///   second receipt is appended here.
/// - `IdempotentNoop` — transition emitted zero effects (e.g.
///   `SupersedeAlreadySuperseded`); the first supersession wins, no receipt.
/// - `StaleClaim` — store screen rejected claim evidence; caller must feed
///   `ClassifyStaleCompletionArrival` to record the stale arrival as a
///   typed machine fact.
async fn terminalize_occurrence_inner(
    store: Arc<dyn ScheduleStore>,
    occurrence: Occurrence,
    lifecycle: OccurrenceLifecycleInput,
    _receipt: Option<DeliveryReceipt>,
    runtime_outcome: Option<RuntimeDeliveryOutcome>,
) -> Result<TerminalizeOutcome, ScheduleDomainError> {
    use crate::store::SupersessionArrival;

    let allow_noop = matches!(
        &lifecycle,
        OccurrenceLifecycleInput::Supersede { .. }
            | OccurrenceLifecycleInput::ResolveUnprovenLateNotAdmitted { .. }
            | OccurrenceLifecycleInput::ResolveBusyNotAdmitted { .. }
    );
    // The same transaction screens the original attempt and token, applies
    // the transition, and uses its effects to decide whether to append a
    // receipt. Never retry an old completion under a newer attempt's claim.
    let Some(commit) = store
        .transition_occurrence_with_receipt_if_current(
            &occurrence.occurrence_id,
            occurrence.attempt_count,
            occurrence.claim_token(),
            lifecycle,
            runtime_outcome,
        )
        .await?
    else {
        return Ok(TerminalizeOutcome::StaleClaim);
    };
    match commit.successor().supersession_arrival(commit.effects()) {
        Some(SupersessionArrival::LateCompletion) => return Ok(TerminalizeOutcome::LateRecorded),
        Some(SupersessionArrival::IdempotentNoop) if allow_noop => {
            return Ok(TerminalizeOutcome::IdempotentNoop);
        }
        None => {}
        Some(SupersessionArrival::IdempotentNoop) => {
            return Err(ScheduleDomainError::Internal(
                "terminal transition resolved on a superseded occurrence without a late-completion record"
                    .to_string(),
            ));
        }
    }

    let has_required_effect = match commit.successor().phase {
        OccurrencePhase::Completed => commit
            .effects()
            .iter()
            .any(|effect| matches!(effect, OccurrenceLifecycleEffect::Completed)),
        OccurrencePhase::Skipped => commit
            .effects()
            .iter()
            .any(|effect| matches!(effect, OccurrenceLifecycleEffect::Skipped)),
        OccurrencePhase::Misfired => commit
            .effects()
            .iter()
            .any(|effect| matches!(effect, OccurrenceLifecycleEffect::Misfired)),
        OccurrencePhase::Superseded => commit
            .effects()
            .iter()
            .any(|effect| matches!(effect, OccurrenceLifecycleEffect::Superseded)),
        OccurrencePhase::DeliveryFailed => commit
            .effects()
            .iter()
            .any(|effect| matches!(effect, OccurrenceLifecycleEffect::DeliveryFailed)),
        other => {
            return Err(ScheduleDomainError::Internal(format!(
                "terminal transition committed non-terminal successor phase {other:?}"
            )));
        }
    };
    if !has_required_effect {
        return Err(ScheduleDomainError::Internal(format!(
            "terminal transition committed {:?} without its required lifecycle effect",
            commit.successor().phase
        )));
    }
    Ok(TerminalizeOutcome::Applied)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::large_futures, clippy::panic)]

    use super::*;

    async fn test_executor_lease<S: ScheduleStore + ?Sized>(
        store: &Arc<S>,
    ) -> ScheduleExecutorLease {
        match store
            .acquire_executor_lease(AcquireScheduleExecutorLeaseRequest {
                owner_id: format!("test-executor:{}", uuid::Uuid::now_v7()),
                lease_duration: Duration::minutes(5),
            })
            .await
            .expect("acquire test executor lease")
        {
            AcquireScheduleExecutorLeaseOutcome::Acquired(lease) => lease,
            AcquireScheduleExecutorLeaseOutcome::Busy {
                current_owner_id, ..
            } => {
                panic!("test executor lease busy under {current_owner_id}")
            }
        }
    }
    use crate::types::{
        CreateScheduleRequest, DeliveryReceiptStage, IntervalTriggerSpec, OccurrenceFailureClass,
        ScheduledSessionAction, SessionMaterializationSpec, SessionTargetBinding, TargetBinding,
    };
    use crate::{
        MemoryScheduleStore, MisfirePolicy, MissingTargetPolicy, OverlapPolicy, TriggerSpec,
        UpdateScheduleRequest,
    };
    use chrono::Duration;
    use meerkat_core::ContentInput;
    use std::collections::{BTreeMap, BTreeSet};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::sync::{Mutex, oneshot};
    use tokio::time::sleep;
    use uuid::Uuid;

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

    struct StaticProbe(TargetProbeOutcome);

    #[async_trait]
    impl ScheduleTargetProbe for StaticProbe {
        async fn probe_target(
            &self,
            _occurrence: &Occurrence,
        ) -> Result<TargetProbeOutcome, ScheduleDomainError> {
            Ok(self.0.clone())
        }
    }

    struct MaterializationFailureDelivery;

    #[async_trait]
    impl ScheduleTargetDelivery for MaterializationFailureDelivery {
        async fn deliver_occurrence(
            &self,
            occurrence: &Occurrence,
            identity: &ScheduleDeliveryIdentity,
        ) -> Result<DeliveryDispatch, ScheduleDomainError> {
            let mut receipt = DeliveryReceipt::new(
                occurrence.occurrence_id.clone(),
                occurrence.attempt_count,
                DeliveryReceiptStage::DispatchStarted,
            );
            receipt.correlation_id = Some(identity.correlation_id.clone());
            Ok(DeliveryDispatch {
                receipt,
                correlation_id: Some(identity.correlation_id.clone()),
                materialized_session_id: None,
                completion: Box::pin(async {
                    Ok(DeliveryTerminal {
                        phase: OccurrencePhase::DeliveryFailed,
                        receipt: None,
                        detail: Some("session creation failed".into()),
                        delivery_failure_reason: Some(
                            DeliveryFailureReason::TargetMaterializationFailed,
                        ),
                        runtime_completion_outcome: None,
                        runtime_outcome: None,
                    })
                }),
            })
        }
    }

    #[derive(Default)]
    struct CompletingDelivery {
        dispatched_occurrences: Arc<Mutex<Vec<crate::OccurrenceId>>>,
    }

    #[async_trait]
    impl ScheduleTargetDelivery for CompletingDelivery {
        async fn deliver_occurrence(
            &self,
            occurrence: &Occurrence,
            identity: &ScheduleDeliveryIdentity,
        ) -> Result<DeliveryDispatch, ScheduleDomainError> {
            self.dispatched_occurrences
                .lock()
                .await
                .push(occurrence.occurrence_id.clone());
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

    /// A delivery that materializes the occurrence's deterministic session, as
    /// the surface adapter does for a materialize-on-demand target, and
    /// completes at once.
    #[derive(Default)]
    struct MaterializingDelivery;

    #[async_trait]
    impl ScheduleTargetDelivery for MaterializingDelivery {
        async fn deliver_occurrence(
            &self,
            occurrence: &Occurrence,
            identity: &ScheduleDeliveryIdentity,
        ) -> Result<DeliveryDispatch, ScheduleDomainError> {
            let session_id = occurrence.materialized_session_id();
            let mut receipt = DeliveryReceipt::new(
                occurrence.occurrence_id.clone(),
                occurrence.attempt_count,
                DeliveryReceiptStage::DispatchAccepted,
            );
            receipt.correlation_id = Some(identity.correlation_id.clone());
            receipt.materialized_session_id = Some(session_id.clone());
            receipt.runtime_outcome = Some(RuntimeDeliveryOutcome::AdmissionAccepted);
            Ok(DeliveryDispatch {
                receipt,
                correlation_id: Some(identity.correlation_id.clone()),
                materialized_session_id: Some(session_id),
                completion: Box::pin(async { Ok(DeliveryTerminal::completed(None)) }),
            })
        }
    }

    /// The first fire of a materialize-on-demand schedule binds the session it
    /// materialized and completes.
    #[tokio::test]
    async fn a_materializing_first_fire_binds_its_session_and_completes() {
        let store = Arc::new(MemoryScheduleStore::new());
        let shared_store: Arc<dyn ScheduleStore> = store.clone();
        let service = ScheduleService::new(Arc::clone(&shared_store));
        let schedule = service
            .create(CreateScheduleRequest {
                name: Some("materializing".into()),
                description: None,
                trigger: TriggerSpec::Once {
                    due_at_utc: Utc::now() - Duration::seconds(1),
                },
                target: materialize_on_demand_target("scheduled prompt"),
                misfire_policy: MisfirePolicy::Skip,
                overlap_policy: OverlapPolicy::AllowConcurrent,
                missing_target_policy: MissingTargetPolicy::Skip,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await
            .expect("create schedule");
        let driver = ScheduleDriver::new(
            service.clone(),
            shared_store,
            Arc::new(ReadyProbe),
            Arc::new(MaterializingDelivery),
            "driver-owner",
            ScheduleDriverConfig {
                claim_limit: 8,
                lease_duration: Duration::seconds(30),
            },
        );
        let tick = driver.tick_once().await;
        assert!(tick.is_ok(), "the tick must succeed: {tick:?}");
        let occurrence =
            wait_for_occurrence_phase(&service, &schedule.schedule_id, OccurrencePhase::Completed)
                .await
                .expect("the first fire completes");
        let materialized = occurrence.materialized_session_id();
        assert_eq!(
            crate::types::target_materialized_session_id(&occurrence.target_snapshot),
            Some(materialized.clone()),
            "the occurrence records the session its dispatch materialized"
        );
        let schedule = service.get(&schedule.schedule_id).await.expect("schedule");
        assert_eq!(
            crate::types::target_materialized_session_id(&schedule.target),
            Some(materialized),
            "later fires reuse the materialized session"
        );
    }

    #[tokio::test]
    async fn reclaimed_concurrent_admission_keeps_its_session_over_the_schedule_default()
    -> Result<(), ScheduleDomainError> {
        use crate::types::target_materialized_session_id;

        let store: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::new());
        let service = ScheduleService::new(store.clone());
        let now = Utc::now();
        let schedule = service
            .create(CreateScheduleRequest {
                trigger: TriggerSpec::Interval(IntervalTriggerSpec {
                    start_at_utc: now - Duration::seconds(11),
                    every_seconds: 10,
                    end_at_utc: Some(now),
                }),
                planning_horizon_occurrences: Some(2),
                ..skip_once_request("concurrent-materializations", Duration::seconds(1))
            })
            .await?;
        let first = claim_and_start_dispatch_without_waiter(&store, Duration::minutes(5)).await?;
        let second =
            claim_and_start_dispatch_without_waiter(&store, Duration::milliseconds(50)).await?;
        assert_ne!(first.occurrence_id, second.occurrence_id);
        for row in [&first, &second] {
            assert_eq!(row.schedule_id, schedule.schedule_id);
            assert_eq!(row.phase, OccurrencePhase::Dispatching);
            assert_eq!(target_materialized_session_id(&row.target_snapshot), None);
        }

        // Both adapters have admitted before either reply publishes its session.
        let a = MaterializingDelivery
            .deliver_occurrence(&first, &ScheduleDeliveryIdentity::for_occurrence(&first))
            .await?;
        let b = MaterializingDelivery
            .deliver_occurrence(&second, &ScheduleDeliveryIdentity::for_occurrence(&second))
            .await?;
        let default = a.materialized_session_id.as_ref().expect("first session");
        let admitted = b.materialized_session_id.as_ref().expect("second session");
        assert_ne!(default, admitted);
        for (row, reply) in [(&first, &a), (&second, &b)] {
            let session = reply.materialized_session_id.as_ref().expect("session");
            service.bind_returned_session(row, session).await?;
            let accepted = store
                .transition_occurrence_with_receipt_if_current(
                    &row.occurrence_id,
                    row.attempt_count,
                    row.claim_token(),
                    OccurrenceLifecycleInput::DispatchAccepted {
                        admission_outcome: DeliveryAdmissionOutcome::Accepted,
                        at_utc: store.get_store_time_utc().await?,
                    },
                    reply.receipt.runtime_outcome.clone(),
                )
                .await?
                .expect("original dispatch claim");
            let current = accepted.successor();
            assert_eq!(
                target_materialized_session_id(&current.target_snapshot).as_ref(),
                Some(session)
            );
            let receipts = store.list_receipts(&row.occurrence_id).await?;
            let receipt = receipts.last().expect("admission receipt");
            assert_eq!(receipt.stage, DeliveryReceiptStage::DispatchAccepted);
            assert_eq!(receipt.materialized_session_id.as_ref(), Some(session));
            assert_eq!(current.last_receipt.as_ref(), Some(receipt));
        }

        // Crash after the receipt, before installing the completion waiter.
        let expiry = second.lease_expires_at_utc.expect("second dispatch lease");
        let deadline = std::time::Instant::now() + FACT_WAIT;
        while store.get_store_time_utc().await? <= expiry {
            assert!(
                std::time::Instant::now() < deadline,
                "second lease did not expire"
            );
            sleep(FACT_POLL).await;
        }
        let executor = test_executor_lease(&store).await;
        let claims = store
            .claim_due_occurrences(
                &executor,
                ClaimDueRequest {
                    owner_id: "replacement".into(),
                    limit: 1,
                    lease_duration: Duration::minutes(5),
                },
            )
            .await?;
        store.release_executor_lease(executor).await?;
        assert!(claims.row_faults.is_empty(), "{:?}", claims.row_faults);
        assert_eq!(claims.transitions.len(), 1);
        let reclaim = &claims.transitions[0];
        assert!(
            reclaim
                .effects()
                .contains(&OccurrenceLifecycleEffect::ReclaimedAfterAdmission)
        );
        let claimed = reclaim.successor();
        assert_eq!(claimed.occurrence_id, second.occurrence_id);
        assert_eq!(claimed.attempt_count, 2);
        assert_ne!(claimed.claim_token(), second.claim_token());
        assert_eq!(
            target_materialized_session_id(&claimed.target_snapshot).as_ref(),
            Some(admitted)
        );
        let synced = service
            .sync_occurrence_target_with_schedule(claimed.clone())
            .await?;
        assert_eq!(synced, *claimed);
        assert_eq!(
            store.get_occurrence(&second.occurrence_id).await?.as_ref(),
            Some(claimed)
        );
        let current = service.get(&schedule.schedule_id).await?;
        assert_eq!(
            target_materialized_session_id(&current.target).as_ref(),
            Some(default)
        );
        Ok(())
    }

    /// Completes like [`CompletingDelivery`], except that the dispatch for an
    /// occurrence of `faulty_schedule` rewrites the stable correlation
    /// identity: an adapter fault the driver refuses.
    struct CorrelationRewritingDelivery {
        faulty_schedule: crate::ScheduleId,
        completing: CompletingDelivery,
    }

    #[async_trait]
    impl ScheduleTargetDelivery for CorrelationRewritingDelivery {
        async fn deliver_occurrence(
            &self,
            occurrence: &Occurrence,
            identity: &ScheduleDeliveryIdentity,
        ) -> Result<DeliveryDispatch, ScheduleDomainError> {
            let mut dispatch = self
                .completing
                .deliver_occurrence(occurrence, identity)
                .await?;
            if occurrence.schedule_id == self.faulty_schedule {
                // A plausible new binding must not escape a malformed reply.
                let session = occurrence.materialized_session_id();
                dispatch.materialized_session_id = Some(session.clone());
                dispatch.receipt.materialized_session_id = Some(session);
                dispatch.receipt.correlation_id = Some("rewritten".into());
                dispatch.correlation_id = Some("rewritten".into());
            }
            Ok(dispatch)
        }
    }

    #[tokio::test]
    async fn cancellation_waits_for_executor_lease_witness_before_stopping_tick() {
        let store = Arc::new(MemoryScheduleStore::new());
        let shared_store: Arc<dyn ScheduleStore> = store.clone();
        let service = ScheduleService::new(Arc::clone(&shared_store));
        let driver = ScheduleDriver::new(
            service,
            shared_store,
            Arc::new(ReadyProbe),
            Arc::new(CompletingDelivery::default()),
            "cancellation-safe-driver",
            ScheduleDriverConfig {
                claim_limit: 1,
                lease_duration: Duration::seconds(30),
            },
        );

        let report = driver
            .tick_once_until_cancelled(std::future::ready(()))
            .await
            .expect("lease acquisition should complete before cancellation");
        assert!(
            report.is_none(),
            "ready cancellation must stop before schedule work"
        );
        assert!(
            store
                .observe_executor_lease()
                .await
                .expect("executor lease should remain observable")
                .active
                .is_some(),
            "cancellation must not strand a committed lease outside the driver witness"
        );

        driver
            .release_executor_lease()
            .await
            .expect("witnessed executor lease should remain releasable");
        assert!(
            store
                .observe_executor_lease()
                .await
                .expect("released executor lease should remain observable")
                .active
                .is_none()
        );
    }

    /// What the wrapped store's non-authorizing lease view answers.
    #[derive(Clone, Copy)]
    enum LeaseView {
        Store,
        Unsupported,
        AnotherHolder,
    }

    /// Hold one store call or accepted reply until the driver is dropped.
    #[derive(Default)]
    struct RedrivePause {
        armed: std::sync::atomic::AtomicBool,
        entered: tokio::sync::Notify,
        resume: tokio::sync::Notify,
    }

    impl RedrivePause {
        async fn pause_if_armed(&self) {
            if self.armed.swap(false, Ordering::SeqCst) {
                self.entered.notify_one();
                self.resume.notified().await;
            }
        }
    }

    /// Wrapper store that loses executor-lease replies the way a dropped
    /// connection does: the inner store commits and the caller sees a
    /// transport error. A release, a schedule read and chosen occurrence
    /// writes can be made to fail before they reach the inner store.
    struct ReplyLossStore {
        inner: Arc<dyn ScheduleStore>,
        lose_next_acquire_reply: std::sync::atomic::AtomicBool,
        lose_next_renew_reply: std::sync::atomic::AtomicBool,
        fail_next_release: std::sync::atomic::AtomicBool,
        lease_view: std::sync::Mutex<LeaseView>,
        /// The lease the inner store committed and the caller never saw.
        orphaned: Mutex<Option<ScheduleExecutorLease>>,
        /// Fail the next occurrence write that records a dispatch start.
        fail_next_dispatch_start_write: std::sync::atomic::AtomicBool,
        /// Fail this many occurrence writes that record anything else.
        fail_other_transition_writes: AtomicUsize,
        /// Fail the next schedule read.
        fail_next_schedule_read: std::sync::atomic::AtomicBool,
        /// Fail the next read of an occurrence's receipt history.
        fail_next_receipt_read: std::sync::atomic::AtomicBool,
        /// How many occurrence writes asked to give a claim back.
        release_writes: AtomicUsize,
        /// Optional clock readings for the redrive preflight and its CAS.
        redrive_clock: Mutex<Option<(DateTime<Utc>, DateTime<Utc>)>>,
        clock_pause: RedrivePause,
        renewal_pause: RedrivePause,
    }

    impl ReplyLossStore {
        fn new(inner: Arc<dyn ScheduleStore>) -> Self {
            Self {
                inner,
                lose_next_acquire_reply: std::sync::atomic::AtomicBool::new(false),
                lose_next_renew_reply: std::sync::atomic::AtomicBool::new(false),
                fail_next_release: std::sync::atomic::AtomicBool::new(false),
                lease_view: std::sync::Mutex::new(LeaseView::Store),
                orphaned: Mutex::new(None),
                fail_next_dispatch_start_write: std::sync::atomic::AtomicBool::new(false),
                fail_other_transition_writes: AtomicUsize::new(0),
                fail_next_schedule_read: std::sync::atomic::AtomicBool::new(false),
                fail_next_receipt_read: std::sync::atomic::AtomicBool::new(false),
                release_writes: AtomicUsize::new(0),
                redrive_clock: Mutex::new(None),
                clock_pause: RedrivePause::default(),
                renewal_pause: RedrivePause::default(),
            }
        }

        fn set_lease_view(&self, view: LeaseView) {
            *self.lease_view.lock().expect("lease view lock") = view;
        }

        /// End the orphaned lease as its expiry would.
        async fn end_orphaned_lease(&self) {
            let lease = self
                .orphaned
                .lock()
                .await
                .take()
                .expect("a reply was lost and left a lease behind");
            self.inner
                .release_executor_lease(lease)
                .await
                .expect("end the orphaned lease");
        }
    }

    #[async_trait]
    impl ScheduleStore for ReplyLossStore {
        fn kind(&self) -> crate::ScheduleStoreKind {
            self.inner.kind()
        }

        fn wake_mode(&self) -> crate::ScheduleStoreWakeMode {
            self.inner.wake_mode()
        }

        async fn wait_for_durable_wake(&self) -> Result<(), ScheduleStoreError> {
            self.inner.wait_for_durable_wake().await
        }

        async fn acquire_executor_lease(
            &self,
            request: crate::AcquireScheduleExecutorLeaseRequest,
        ) -> Result<crate::AcquireScheduleExecutorLeaseOutcome, ScheduleStoreError> {
            let outcome = self.inner.acquire_executor_lease(request).await?;
            if self.lose_next_acquire_reply.swap(false, Ordering::SeqCst) {
                if let AcquireScheduleExecutorLeaseOutcome::Acquired(lease) = outcome {
                    *self.orphaned.lock().await = Some(lease);
                }
                return Err(ScheduleStoreError::Transient(
                    "injected: acquire reply lost".to_string(),
                ));
            }
            Ok(outcome)
        }

        async fn renew_executor_lease(
            &self,
            request: crate::RenewScheduleExecutorLeaseRequest,
        ) -> Result<crate::RenewScheduleExecutorLeaseOutcome, ScheduleStoreError> {
            let outcome = self.inner.renew_executor_lease(request).await?;
            if self.lose_next_renew_reply.swap(false, Ordering::SeqCst) {
                if let RenewScheduleExecutorLeaseOutcome::Renewed(lease) = outcome {
                    *self.orphaned.lock().await = Some(lease);
                }
                return Err(ScheduleStoreError::Transient(
                    "injected: renew reply lost".to_string(),
                ));
            }
            Ok(outcome)
        }

        async fn release_executor_lease(
            &self,
            lease: crate::ScheduleExecutorLease,
        ) -> Result<(), ScheduleStoreError> {
            if self.fail_next_release.swap(false, Ordering::SeqCst) {
                *self.orphaned.lock().await = Some(lease);
                return Err(ScheduleStoreError::Transient(
                    "injected: release failed".to_string(),
                ));
            }
            self.inner.release_executor_lease(lease).await
        }

        async fn observe_executor_lease(
            &self,
        ) -> Result<crate::ScheduleExecutorLeaseObservation, ScheduleStoreError> {
            let view = *self.lease_view.lock().expect("lease view lock");
            match view {
                LeaseView::Store => self.inner.observe_executor_lease().await,
                LeaseView::Unsupported => Err(ScheduleStoreError::Internal(
                    "injected: lease view unsupported".to_string(),
                )),
                LeaseView::AnotherHolder => {
                    let mut observation = self.inner.observe_executor_lease().await?;
                    if let Some(active) = observation.active.as_mut() {
                        active.owner_id = "another-executor:took-over".to_string();
                        active.acquired_at_utc += Duration::seconds(1);
                    }
                    Ok(observation)
                }
            }
        }

        async fn get_store_time_utc(&self) -> Result<DateTime<Utc>, ScheduleStoreError> {
            self.clock_pause.pause_if_armed().await;
            if let Some((now, _)) = *self.redrive_clock.lock().await {
                return Ok(now);
            }
            self.inner.get_store_time_utc().await
        }

        async fn next_action_time_utc(
            &self,
        ) -> Result<crate::ScheduleStoreActionTime, ScheduleStoreError> {
            self.inner.next_action_time_utc().await
        }

        async fn read_due_refill_candidates(
            &self,
            limit: usize,
        ) -> Result<crate::ScheduleRefillBatch, ScheduleStoreError> {
            self.inner.read_due_refill_candidates(limit).await
        }

        async fn commit_schedule_write(
            &self,
            write: crate::AuthorizedScheduleWrite,
        ) -> Result<crate::ScheduleTransitionCommit, ScheduleStoreError> {
            self.inner.commit_schedule_write(write).await
        }

        async fn get_schedule(
            &self,
            schedule_id: &crate::ScheduleId,
        ) -> Result<Option<crate::Schedule>, ScheduleStoreError> {
            if self.fail_next_schedule_read.swap(false, Ordering::SeqCst) {
                return Err(ScheduleStoreError::Transient(
                    "injected: schedule read failed".to_string(),
                ));
            }
            self.inner.get_schedule(schedule_id).await
        }

        async fn list_schedules(
            &self,
            filter: crate::ScheduleFilter,
        ) -> Result<Vec<crate::Schedule>, ScheduleStoreError> {
            self.inner.list_schedules(filter).await
        }

        async fn commit_occurrence_write(
            &self,
            write: crate::AuthorizedOccurrenceWrite,
        ) -> Result<crate::OccurrenceTransitionCommit, ScheduleStoreError> {
            self.inner.commit_occurrence_write(write).await
        }

        async fn commit_occurrence_writes(
            &self,
            writes: Vec<crate::AuthorizedOccurrenceWrite>,
        ) -> Result<Vec<crate::OccurrenceTransitionCommit>, ScheduleStoreError> {
            self.inner.commit_occurrence_writes(writes).await
        }

        async fn commit_schedule_mutation(
            &self,
            schedule: crate::AuthorizedScheduleWrite,
            occurrences: Vec<crate::AuthorizedOccurrenceWrite>,
        ) -> Result<crate::ScheduleMutationCommit, ScheduleStoreError> {
            self.inner
                .commit_schedule_mutation(schedule, occurrences)
                .await
        }

        async fn commit_schedule_refill(
            &self,
            schedule: crate::AuthorizedScheduleWrite,
            occurrences: Vec<crate::AuthorizedOccurrenceWrite>,
            next_refill_at_utc: Option<DateTime<Utc>>,
        ) -> Result<crate::ScheduleMutationCommit, ScheduleStoreError> {
            self.inner
                .commit_schedule_refill(schedule, occurrences, next_refill_at_utc)
                .await
        }

        async fn record_refill_deadline_if_current(
            &self,
            schedule_id: &crate::ScheduleId,
            expected_revision: crate::ScheduleRevision,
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
            occurrence_id: &crate::OccurrenceId,
        ) -> Result<Option<Occurrence>, ScheduleStoreError> {
            self.inner.get_occurrence(occurrence_id).await
        }

        async fn list_occurrences(
            &self,
            filter: crate::OccurrenceFilter,
        ) -> Result<Vec<Occurrence>, ScheduleStoreError> {
            self.inner.list_occurrences(filter).await
        }

        async fn list_receipts(
            &self,
            occurrence_id: &crate::OccurrenceId,
        ) -> Result<Vec<DeliveryReceipt>, ScheduleStoreError> {
            if self.fail_next_receipt_read.swap(false, Ordering::SeqCst) {
                return Err(ScheduleStoreError::Transient(
                    "injected: receipt read failed".to_string(),
                ));
            }
            self.inner.list_receipts(occurrence_id).await
        }

        async fn claim_due_occurrences(
            &self,
            lease: &crate::ScheduleExecutorLease,
            request: ClaimDueRequest,
        ) -> Result<crate::ClaimDueResult, ScheduleStoreError> {
            self.inner.claim_due_occurrences(lease, request).await
        }

        async fn renew_occurrence_lease_if_current(
            &self,
            request: crate::RenewOccurrenceLeaseRequest,
        ) -> Result<crate::RenewOccurrenceLeaseResult, ScheduleStoreError> {
            self.renewal_pause.pause_if_armed().await;
            // Commit the actual renewal through the inner store's token and
            // attempt CAS at the injected store time. Its successor and the
            // time returned to the driver must describe the same write.
            let mut clock = self.redrive_clock.lock().await;
            if let Some((now, at)) = clock.as_mut() {
                *now = *at;
                let commit = self
                    .inner
                    .transition_occurrence_if_current(
                        &request.occurrence_id,
                        request.expected_attempt,
                        Some(request.claim_token),
                        OccurrenceLifecycleInput::RenewLease {
                            claim_token: request.claim_token,
                            lease_expires_at_utc: *at + request.lease_duration,
                            at_utc: *at,
                        },
                    )
                    .await?;
                return Ok(crate::RenewOccurrenceLeaseResult {
                    store_now_utc: *at,
                    outcome: commit.map_or(
                        RenewOccurrenceLeaseOutcome::StaleClaim,
                        RenewOccurrenceLeaseOutcome::Renewed,
                    ),
                });
            }
            drop(clock);
            self.inner.renew_occurrence_lease_if_current(request).await
        }

        async fn transition_occurrence_if_current(
            &self,
            occurrence_id: &crate::OccurrenceId,
            expected_attempt: u32,
            expected_claim_token: Option<Uuid>,
            transition: OccurrenceLifecycleInput,
        ) -> Result<Option<crate::OccurrenceTransitionCommit>, ScheduleStoreError> {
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
            occurrence_id: &crate::OccurrenceId,
            expected_attempt: u32,
            expected_claim_token: Option<Uuid>,
            transition: OccurrenceLifecycleInput,
            runtime_outcome: Option<RuntimeDeliveryOutcome>,
        ) -> Result<Option<crate::OccurrenceTransitionCommit>, ScheduleStoreError> {
            if matches!(
                transition,
                OccurrenceLifecycleInput::ReleaseClaimBeforeDispatch { .. }
            ) {
                self.release_writes.fetch_add(1, Ordering::SeqCst);
            }
            if matches!(transition, OccurrenceLifecycleInput::DispatchStarted { .. }) {
                if self
                    .fail_next_dispatch_start_write
                    .swap(false, Ordering::SeqCst)
                {
                    return Err(ScheduleStoreError::Transient(
                        "injected: dispatch start write failed".to_string(),
                    ));
                }
            } else if self
                .fail_other_transition_writes
                .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |remaining| {
                    remaining.checked_sub(1)
                })
                .is_ok()
            {
                return Err(ScheduleStoreError::Transient(
                    "injected: occurrence write failed".to_string(),
                ));
            }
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

    fn executor_lease_test_driver(store: Arc<dyn ScheduleStore>, owner_id: &str) -> ScheduleDriver {
        ScheduleDriver::new(
            ScheduleService::new(Arc::clone(&store)),
            store,
            Arc::new(ReadyProbe),
            Arc::new(CompletingDelivery::default()),
            owner_id,
            ScheduleDriverConfig {
                claim_limit: 1,
                lease_duration: Duration::seconds(30),
            },
        )
    }

    /// The lease the store holds, as its non-authorizing view shows it.
    async fn held_executor_lease(store: &Arc<dyn ScheduleStore>) -> crate::ActiveScheduleExecutor {
        store
            .observe_executor_lease()
            .await
            .expect("the executor lease view reads")
            .active
            .expect("the store holds an executor lease")
    }

    /// The report of a tick that found the driver locked out behind its own
    /// lease: a standby that moved nothing, naming the lease the store holds
    /// under the driver's own executor owner id.
    async fn expect_lockout_behind_own_lease(
        report: &ScheduleTickReport,
        store: &Arc<dyn ScheduleStore>,
        driver_owner_id: &str,
    ) {
        assert!(
            !report.executor_authorized,
            "a locked-out tick holds no firing lease"
        );
        assert!(!report.made_progress(), "a locked-out tick moves no work");
        assert_eq!(report.fault_count(), 0, "a lockout is not a row fault");
        let held = held_executor_lease(store).await;
        assert!(
            held.owner_id.starts_with(&format!("{driver_owner_id}:")),
            "the store's lease is this driver's own: {}",
            held.owner_id
        );
        let lockout = report
            .executor_lockout
            .as_ref()
            .expect("the tick reports the lockout behind the driver's own lease");
        assert_eq!(lockout.holder_owner_id, held.owner_id);
        assert_eq!(lockout.held_since_utc, Some(held.acquired_at_utc));
        assert_eq!(lockout.expires_at_utc, held.expires_at_utc);
    }

    /// The store committed the acquisition and the reply never reached the
    /// driver: every later tick finds the lease held under the driver's own
    /// id, and says so instead of reporting a healthy standby.
    #[tokio::test]
    async fn a_lost_acquire_reply_is_reported_as_a_lockout_behind_the_drivers_own_lease() {
        let inner: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::new());
        let store = Arc::new(ReplyLossStore::new(Arc::clone(&inner)));
        let driver = executor_lease_test_driver(store.clone(), "lockout-driver");

        store.lose_next_acquire_reply.store(true, Ordering::SeqCst);
        let lost = driver.tick_once().await;
        assert!(
            matches!(&lost, Err(error) if error.to_string().contains("acquire reply lost")),
            "the tick that loses the reply fails with the transport error: {lost:?}"
        );

        let report = driver
            .tick_once()
            .await
            .expect("a locked-out tick is not an error");
        expect_lockout_behind_own_lease(&report, &inner, "lockout-driver").await;

        // The host's cancellable entry point reports the same.
        let report = driver
            .tick_once_until_cancelled(std::future::pending::<()>())
            .await
            .expect("a locked-out tick is not an error")
            .expect("the tick was not cancelled");
        expect_lockout_behind_own_lease(&report, &inner, "lockout-driver").await;

        // Once the orphaned lease is gone the driver acquires again and the
        // report carries no lockout.
        store.end_orphaned_lease().await;
        let report = driver
            .tick_once()
            .await
            .expect("the tick after the lockout");
        assert!(report.executor_authorized);
        assert!(report.executor_lockout.is_none());
    }

    /// The store committed a renewal and the reply never reached the driver:
    /// the driver's witness is stale, and the lease it then asks for is held
    /// under its own id.
    #[tokio::test]
    async fn a_lost_renew_reply_is_reported_as_a_lockout_behind_the_drivers_own_lease() {
        let inner: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::new());
        let store = Arc::new(ReplyLossStore::new(Arc::clone(&inner)));
        let driver = executor_lease_test_driver(store.clone(), "lockout-driver");

        let report = driver.tick_once().await.expect("the first tick acquires");
        assert!(report.executor_authorized);
        assert!(report.executor_lockout.is_none());

        store.lose_next_renew_reply.store(true, Ordering::SeqCst);
        let lost = driver.tick_once().await;
        assert!(
            matches!(&lost, Err(error) if error.to_string().contains("renew reply lost")),
            "the tick that loses the reply fails with the transport error: {lost:?}"
        );

        let report = driver
            .tick_once()
            .await
            .expect("a locked-out tick is not an error");
        expect_lockout_behind_own_lease(&report, &inner, "lockout-driver").await;
    }

    /// A release that fails after the driver gave its witness up leaves the
    /// same orphan.
    #[tokio::test]
    async fn a_failed_release_is_reported_as_a_lockout_behind_the_drivers_own_lease() {
        let inner: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::new());
        let store = Arc::new(ReplyLossStore::new(Arc::clone(&inner)));
        let driver = executor_lease_test_driver(store.clone(), "lockout-driver");

        let report = driver.tick_once().await.expect("the first tick acquires");
        assert!(report.executor_authorized);

        store.fail_next_release.store(true, Ordering::SeqCst);
        let released = driver.release_executor_lease().await;
        assert!(
            matches!(&released, Err(error) if error.to_string().contains("release failed")),
            "the release fails: {released:?}"
        );

        let report = driver
            .tick_once()
            .await
            .expect("a locked-out tick is not an error");
        expect_lockout_behind_own_lease(&report, &inner, "lockout-driver").await;
    }

    /// The acquisition time is read from the store's non-authorizing lease
    /// view. A store without that view, or a view that no longer shows the
    /// driver's own lease, leaves the time out; the lockout is reported all
    /// the same, and names nobody but the driver itself.
    #[tokio::test]
    async fn a_lockout_is_reported_without_its_start_when_the_lease_view_does_not_show_it() {
        for view in [LeaseView::Unsupported, LeaseView::AnotherHolder] {
            let inner: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::new());
            let store = Arc::new(ReplyLossStore::new(Arc::clone(&inner)));
            let driver = executor_lease_test_driver(store.clone(), "lockout-driver");

            store.lose_next_acquire_reply.store(true, Ordering::SeqCst);
            driver
                .tick_once()
                .await
                .expect_err("the tick that loses the reply fails");
            store.set_lease_view(view);

            let report = driver
                .tick_once()
                .await
                .expect("a locked-out tick is not an error");
            assert!(!report.executor_authorized);
            let held = held_executor_lease(&inner).await;
            let lockout = report
                .executor_lockout
                .as_ref()
                .expect("the tick reports the lockout behind the driver's own lease");
            assert_eq!(lockout.holder_owner_id, held.owner_id);
            assert!(lockout.holder_owner_id.starts_with("lockout-driver:"));
            assert_eq!(lockout.held_since_utc, None);
            assert_eq!(lockout.expires_at_utc, held.expires_at_utc);
        }
    }

    /// A second driver behind another driver's lease is the plain standby it
    /// always was: no lockout, and nothing about the holder.
    #[tokio::test]
    async fn a_lease_held_by_another_driver_is_a_plain_standby() {
        let store: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::new());
        let holder = executor_lease_test_driver(Arc::clone(&store), "first-driver");
        let standby = executor_lease_test_driver(Arc::clone(&store), "second-driver");

        let report = holder.tick_once().await.expect("the holder's tick");
        assert!(report.executor_authorized);

        let report = standby.tick_once().await.expect("the standby's tick");
        assert!(!report.executor_authorized);
        assert!(
            report.executor_lockout.is_none(),
            "another driver's lease is not a lockout: {report:?}"
        );
        let report = standby
            .tick_once_until_cancelled(std::future::pending::<()>())
            .await
            .expect("the standby's tick")
            .expect("the tick was not cancelled");
        assert!(!report.executor_authorized);
        assert!(report.executor_lockout.is_none());
    }

    /// A restarted host is a new incarnation with a new executor owner id.
    /// Behind the lease its previous incarnation left it is a plain standby,
    /// although both carry the same host owner id.
    #[tokio::test]
    async fn a_restarted_host_behind_its_previous_incarnations_lease_is_a_plain_standby() {
        let store: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::new());
        let previous = executor_lease_test_driver(Arc::clone(&store), "same-host");
        let report = previous.tick_once().await.expect("the first incarnation");
        assert!(report.executor_authorized);
        let left_behind = held_executor_lease(&store).await;
        // The process dies without releasing.
        drop(previous);

        let restarted = executor_lease_test_driver(Arc::clone(&store), "same-host");
        let report = restarted.tick_once().await.expect("the restarted host");
        assert!(!report.executor_authorized);
        assert!(
            report.executor_lockout.is_none(),
            "the previous incarnation's lease is not this incarnation's lockout: {report:?}"
        );
        assert_eq!(
            held_executor_lease(&store).await,
            left_behind,
            "the standby took nothing over"
        );
    }

    #[derive(Default)]
    struct RepairDeferredDelivery {
        attempts: Arc<Mutex<Vec<u32>>>,
    }

    #[async_trait]
    impl ScheduleTargetDelivery for RepairDeferredDelivery {
        async fn deliver_occurrence(
            &self,
            occurrence: &Occurrence,
            identity: &ScheduleDeliveryIdentity,
        ) -> Result<DeliveryDispatch, ScheduleDomainError> {
            self.attempts.lock().await.push(occurrence.attempt_count);
            let mut receipt = DeliveryReceipt::new(
                occurrence.occurrence_id.clone(),
                occurrence.attempt_count,
                DeliveryReceiptStage::DispatchAccepted,
            );
            receipt.correlation_id = Some(identity.correlation_id.clone());
            // This fixture exercises the case where a newly accepted
            // delivery loses its completion authority and must remain
            // reclaimable. A deduplicated admission would wait for its
            // completion the same way: the occurrence machine records no
            // terminal at admission for either outcome.
            receipt.runtime_outcome = Some(RuntimeDeliveryOutcome::AdmissionAccepted);
            Ok(DeliveryDispatch {
                receipt,
                correlation_id: Some(identity.correlation_id.clone()),
                materialized_session_id: None,
                completion: Box::pin(async {
                    Err(ScheduleDomainError::DeliveryRepairDeferred {
                        detail: "durable target terminal unavailable".to_string(),
                    })
                }),
            })
        }
    }

    #[derive(Default)]
    struct ControlledCompletionDelivery {
        senders: Arc<Mutex<Vec<oneshot::Sender<DeliveryTerminal>>>>,
        observed_dispatches: Arc<Mutex<Vec<(Occurrence, ScheduleDeliveryIdentity)>>>,
    }

    #[async_trait]
    impl ScheduleTargetDelivery for ControlledCompletionDelivery {
        async fn deliver_occurrence(
            &self,
            occurrence: &Occurrence,
            identity: &ScheduleDeliveryIdentity,
        ) -> Result<DeliveryDispatch, ScheduleDomainError> {
            self.observed_dispatches
                .lock()
                .await
                .push((occurrence.clone(), identity.clone()));
            let mut receipt = DeliveryReceipt::new(
                occurrence.occurrence_id.clone(),
                occurrence.attempt_count,
                DeliveryReceiptStage::DispatchAccepted,
            );
            receipt.correlation_id = Some(identity.correlation_id.clone());
            receipt.runtime_outcome = Some(RuntimeDeliveryOutcome::AdmissionAccepted);
            let (tx, rx) = oneshot::channel();
            self.senders.lock().await.push(tx);
            Ok(DeliveryDispatch {
                receipt,
                correlation_id: Some(identity.correlation_id.clone()),
                materialized_session_id: None,
                completion: Box::pin(async move {
                    rx.await.map_err(|_| ScheduleDomainError::DriverStopped)
                }),
            })
        }
    }

    #[derive(Default)]
    struct CountingProbe {
        calls: Arc<Mutex<u32>>,
    }

    #[async_trait]
    impl ScheduleTargetProbe for CountingProbe {
        async fn probe_target(
            &self,
            _occurrence: &Occurrence,
        ) -> Result<TargetProbeOutcome, ScheduleDomainError> {
            *self.calls.lock().await += 1;
            Ok(TargetProbeOutcome::Ready)
        }
    }

    #[derive(Default)]
    struct CountingDelivery {
        calls: Arc<Mutex<u32>>,
    }

    #[async_trait]
    impl ScheduleTargetDelivery for CountingDelivery {
        async fn deliver_occurrence(
            &self,
            occurrence: &Occurrence,
            identity: &ScheduleDeliveryIdentity,
        ) -> Result<DeliveryDispatch, ScheduleDomainError> {
            *self.calls.lock().await += 1;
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

    #[derive(Default)]
    struct IdempotentDelivery {
        effect_keys: Arc<Mutex<BTreeSet<String>>>,
        external_effect_count: Arc<Mutex<usize>>,
        admissions: Arc<Mutex<Vec<RuntimeDeliveryOutcome>>>,
        /// When set, a deduplicated replay answers with the original
        /// effect's own Completed terminal instead of an unavailable
        /// completion authority.
        replay_answers_original_completion: bool,
    }

    #[async_trait]
    impl ScheduleTargetDelivery for IdempotentDelivery {
        async fn deliver_occurrence(
            &self,
            occurrence: &Occurrence,
            identity: &ScheduleDeliveryIdentity,
        ) -> Result<DeliveryDispatch, ScheduleDomainError> {
            let inserted = self
                .effect_keys
                .lock()
                .await
                .insert(identity.idempotency_key.clone());
            if inserted {
                *self.external_effect_count.lock().await += 1;
            }
            let admission = if inserted {
                RuntimeDeliveryOutcome::AdmissionAccepted
            } else {
                RuntimeDeliveryOutcome::AdmissionDeduplicated
            };
            let admission_was_deduplicated =
                admission == RuntimeDeliveryOutcome::AdmissionDeduplicated;
            let replay_answers_original_completion = self.replay_answers_original_completion;
            self.admissions.lock().await.push(admission.clone());
            let mut receipt = DeliveryReceipt::new(
                occurrence.occurrence_id.clone(),
                occurrence.attempt_count,
                DeliveryReceiptStage::DispatchAccepted,
            );
            receipt.correlation_id = Some(identity.correlation_id.clone());
            receipt.runtime_outcome = Some(admission);
            Ok(DeliveryDispatch {
                receipt,
                correlation_id: Some(identity.correlation_id.clone()),
                materialized_session_id: None,
                completion: Box::pin(async move {
                    if admission_was_deduplicated && !replay_answers_original_completion {
                        Err(ScheduleDomainError::DeliveryCompletionFailed {
                            reason: DeliveryCompletionFailureReason::RuntimeCompletionAuthorityUnavailable,
                            detail: "original completion channel did not survive the crash"
                                .to_string(),
                        })
                    } else {
                        Ok(DeliveryTerminal::completed(None))
                    }
                }),
            })
        }
    }

    /// A target that admits one input per stable idempotency key and settles
    /// it only when the test says so. A redelivery under the same key
    /// deduplicates and returns a completion that waits for that same
    /// existing input, the way a runtime-backed host attaches a replay to the
    /// original input's own outcome.
    #[derive(Default)]
    struct KeyedInputDelivery {
        inputs: Arc<Mutex<BTreeMap<String, tokio::sync::watch::Sender<Option<DeliveryTerminal>>>>>,
        admissions: Arc<Mutex<Vec<RuntimeDeliveryOutcome>>>,
    }

    impl KeyedInputDelivery {
        /// Settle the input admitted under `idempotency_key` with `terminal`.
        async fn settle(&self, idempotency_key: &str, terminal: DeliveryTerminal) {
            let inputs = self.inputs.lock().await;
            let input = inputs
                .get(idempotency_key)
                .expect("the settled input was admitted under its stable key");
            input.send_replace(Some(terminal));
        }

        async fn wait_for_admission_count(&self, expected: usize) {
            let deadline = std::time::Instant::now() + FACT_WAIT;
            loop {
                if self.admissions.lock().await.len() >= expected {
                    return;
                }
                if std::time::Instant::now() >= deadline {
                    break;
                }
                sleep(FACT_POLL).await;
            }
            panic!("timed out waiting for {expected} keyed input admissions");
        }
    }

    #[async_trait]
    impl ScheduleTargetDelivery for KeyedInputDelivery {
        async fn deliver_occurrence(
            &self,
            occurrence: &Occurrence,
            identity: &ScheduleDeliveryIdentity,
        ) -> Result<DeliveryDispatch, ScheduleDomainError> {
            let (admission, mut terminal_rx) = {
                let mut inputs = self.inputs.lock().await;
                match inputs.get(&identity.idempotency_key) {
                    Some(existing) => (
                        RuntimeDeliveryOutcome::AdmissionDeduplicated,
                        existing.subscribe(),
                    ),
                    None => {
                        let (terminal_tx, terminal_rx) = tokio::sync::watch::channel(None);
                        inputs.insert(identity.idempotency_key.clone(), terminal_tx);
                        (RuntimeDeliveryOutcome::AdmissionAccepted, terminal_rx)
                    }
                }
            };
            self.admissions.lock().await.push(admission.clone());
            let mut receipt = DeliveryReceipt::new(
                occurrence.occurrence_id.clone(),
                occurrence.attempt_count,
                DeliveryReceiptStage::DispatchAccepted,
            );
            receipt.correlation_id = Some(identity.correlation_id.clone());
            receipt.runtime_outcome = Some(admission);
            Ok(DeliveryDispatch {
                receipt,
                correlation_id: Some(identity.correlation_id.clone()),
                materialized_session_id: None,
                completion: Box::pin(async move {
                    loop {
                        let settled = terminal_rx.borrow_and_update().clone();
                        if let Some(terminal) = settled {
                            return Ok(terminal);
                        }
                        if terminal_rx.changed().await.is_err() {
                            return Err(ScheduleDomainError::DriverStopped);
                        }
                    }
                }),
            })
        }
    }

    /// Wrapper store for the per-row-tolerance driver test: injects typed
    /// row faults into the bounded refill page and claim result, and refuses
    /// one candidate's refill: the commit of what it plans, and the
    /// acknowledgement when it plans nothing.
    struct RowFaultInjectingStore {
        inner: Arc<dyn ScheduleStore>,
        refill_poisoned: crate::ScheduleId,
        transient_renewals_remaining: Arc<AtomicUsize>,
        renewal_attempts: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl ScheduleStore for RowFaultInjectingStore {
        fn kind(&self) -> crate::ScheduleStoreKind {
            self.inner.kind()
        }

        fn wake_mode(&self) -> crate::ScheduleStoreWakeMode {
            self.inner.wake_mode()
        }

        async fn wait_for_durable_wake(&self) -> Result<(), ScheduleStoreError> {
            self.inner.wait_for_durable_wake().await
        }

        async fn acquire_executor_lease(
            &self,
            request: crate::AcquireScheduleExecutorLeaseRequest,
        ) -> Result<crate::AcquireScheduleExecutorLeaseOutcome, ScheduleStoreError> {
            self.inner.acquire_executor_lease(request).await
        }

        async fn renew_executor_lease(
            &self,
            request: crate::RenewScheduleExecutorLeaseRequest,
        ) -> Result<crate::RenewScheduleExecutorLeaseOutcome, ScheduleStoreError> {
            self.inner.renew_executor_lease(request).await
        }

        async fn release_executor_lease(
            &self,
            lease: crate::ScheduleExecutorLease,
        ) -> Result<(), ScheduleStoreError> {
            self.inner.release_executor_lease(lease).await
        }

        async fn get_store_time_utc(&self) -> Result<DateTime<Utc>, ScheduleStoreError> {
            self.inner.get_store_time_utc().await
        }

        async fn next_action_time_utc(
            &self,
        ) -> Result<crate::ScheduleStoreActionTime, ScheduleStoreError> {
            self.inner.next_action_time_utc().await
        }

        async fn read_due_refill_candidates(
            &self,
            limit: usize,
        ) -> Result<crate::ScheduleRefillBatch, ScheduleStoreError> {
            let mut batch = self.inner.read_due_refill_candidates(limit).await?;
            let schedule = self
                .inner
                .get_schedule(&self.refill_poisoned)
                .await?
                .expect("injected refill schedule");
            let pending_occurrences = self
                .inner
                .list_occurrences(crate::OccurrenceFilter {
                    schedule_id: Some(schedule.schedule_id.clone()),
                    phase: Some(OccurrencePhase::Pending),
                    include_terminal: false,
                    ..crate::OccurrenceFilter::default()
                })
                .await?;
            batch.candidates.push(crate::ScheduleRefillCandidate {
                schedule,
                pending_occurrences,
                refill_at_utc: batch.store_now_utc,
            });
            batch.row_faults.push(crate::ScheduleStoreRowFault {
                schedule_id: Some("poisoned-schedule-row".to_string()),
                occurrence_id: None,
                kind: crate::ScheduleStoreRowFaultKind::Deserialization,
                detail: "injected schedule row fault".to_string(),
            });
            Ok(batch)
        }

        async fn commit_schedule_write(
            &self,
            write: crate::AuthorizedScheduleWrite,
        ) -> Result<crate::ScheduleTransitionCommit, ScheduleStoreError> {
            self.inner.commit_schedule_write(write).await
        }

        async fn get_schedule(
            &self,
            schedule_id: &crate::ScheduleId,
        ) -> Result<Option<crate::Schedule>, ScheduleStoreError> {
            if schedule_id == &self.refill_poisoned {
                return Err(ScheduleStoreError::Internal(
                    "injected refill poison".to_string(),
                ));
            }
            self.inner.get_schedule(schedule_id).await
        }

        async fn list_schedules(
            &self,
            filter: crate::ScheduleFilter,
        ) -> Result<Vec<crate::Schedule>, ScheduleStoreError> {
            self.inner.list_schedules(filter).await
        }

        async fn list_schedules_with_row_faults(
            &self,
            _filter: crate::ScheduleFilter,
        ) -> Result<(Vec<crate::Schedule>, Vec<crate::ScheduleStoreRowFault>), ScheduleStoreError>
        {
            Err(ScheduleStoreError::Internal(
                "ordinary driver tick must not call the operator list API".to_string(),
            ))
        }

        async fn commit_occurrence_write(
            &self,
            write: crate::AuthorizedOccurrenceWrite,
        ) -> Result<crate::OccurrenceTransitionCommit, ScheduleStoreError> {
            self.inner.commit_occurrence_write(write).await
        }

        async fn commit_schedule_mutation(
            &self,
            schedule: crate::AuthorizedScheduleWrite,
            occurrences: Vec<crate::AuthorizedOccurrenceWrite>,
        ) -> Result<crate::ScheduleMutationCommit, ScheduleStoreError> {
            self.inner
                .commit_schedule_mutation(schedule, occurrences)
                .await
        }

        async fn commit_schedule_refill(
            &self,
            schedule: crate::AuthorizedScheduleWrite,
            occurrences: Vec<crate::AuthorizedOccurrenceWrite>,
            next_refill_at_utc: Option<DateTime<Utc>>,
        ) -> Result<crate::ScheduleMutationCommit, ScheduleStoreError> {
            if schedule.schedule_id() == &self.refill_poisoned {
                return Err(ScheduleStoreError::Internal(
                    "injected refill poison".to_string(),
                ));
            }
            self.inner
                .commit_schedule_refill(schedule, occurrences, next_refill_at_utc)
                .await
        }

        async fn record_refill_deadline_if_current(
            &self,
            schedule_id: &crate::ScheduleId,
            expected_revision: crate::ScheduleRevision,
            expected_refill_at_utc: DateTime<Utc>,
            next_refill_at_utc: Option<DateTime<Utc>>,
        ) -> Result<(), ScheduleStoreError> {
            if schedule_id == &self.refill_poisoned {
                return Err(ScheduleStoreError::Internal(
                    "injected refill poison".to_string(),
                ));
            }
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
            occurrence_id: &crate::OccurrenceId,
        ) -> Result<Option<Occurrence>, ScheduleStoreError> {
            self.inner.get_occurrence(occurrence_id).await
        }

        async fn list_occurrences(
            &self,
            filter: crate::OccurrenceFilter,
        ) -> Result<Vec<Occurrence>, ScheduleStoreError> {
            self.inner.list_occurrences(filter).await
        }

        async fn list_receipts(
            &self,
            occurrence_id: &crate::OccurrenceId,
        ) -> Result<Vec<DeliveryReceipt>, ScheduleStoreError> {
            self.inner.list_receipts(occurrence_id).await
        }

        async fn claim_due_occurrences(
            &self,
            lease: &crate::ScheduleExecutorLease,
            request: ClaimDueRequest,
        ) -> Result<crate::ClaimDueResult, ScheduleStoreError> {
            let mut result = self.inner.claim_due_occurrences(lease, request).await?;
            result.row_faults.push(crate::ScheduleStoreRowFault {
                schedule_id: Some("poisoned-schedule-row".to_string()),
                occurrence_id: Some("poisoned-occurrence-row".to_string()),
                kind: crate::ScheduleStoreRowFaultKind::Deserialization,
                detail: "injected occurrence row fault".to_string(),
            });
            Ok(result)
        }

        async fn renew_occurrence_lease_if_current(
            &self,
            request: crate::RenewOccurrenceLeaseRequest,
        ) -> Result<crate::RenewOccurrenceLeaseResult, ScheduleStoreError> {
            self.renewal_attempts.fetch_add(1, Ordering::SeqCst);
            if self
                .transient_renewals_remaining
                .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |remaining| {
                    remaining.checked_sub(1)
                })
                .is_ok()
            {
                return Err(ScheduleStoreError::Transient(
                    "injected renewal contention".to_string(),
                ));
            }
            self.inner.renew_occurrence_lease_if_current(request).await
        }

        async fn transition_occurrence_if_current(
            &self,
            occurrence_id: &crate::OccurrenceId,
            expected_attempt: u32,
            expected_claim_token: Option<Uuid>,
            transition: OccurrenceLifecycleInput,
        ) -> Result<Option<crate::OccurrenceTransitionCommit>, ScheduleStoreError> {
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
            occurrence_id: &crate::OccurrenceId,
            expected_attempt: u32,
            expected_claim_token: Option<Uuid>,
            transition: OccurrenceLifecycleInput,
            runtime_outcome: Option<crate::RuntimeDeliveryOutcome>,
        ) -> Result<Option<crate::OccurrenceTransitionCommit>, ScheduleStoreError> {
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

    /// Asks 16+17: one poisoned schedule row, one poisoned occurrence row,
    /// and one schedule whose refill errors must each surface as typed
    /// faults in the tick report while every healthy neighbor still plans
    /// and claims — the tick itself succeeds.
    #[tokio::test]
    async fn tick_reports_row_faults_and_still_services_healthy_schedules() {
        let memory = Arc::new(MemoryScheduleStore::default());
        let bootstrap_service = ScheduleService::new(memory.clone());
        let row_fault_create_request = |name: &str, start_at_utc| CreateScheduleRequest {
            name: Some(name.into()),
            description: None,
            trigger: TriggerSpec::Interval(IntervalTriggerSpec {
                start_at_utc,
                every_seconds: 60,
                end_at_utc: None,
            }),
            target: materialize_on_demand_target("scheduled prompt"),
            misfire_policy: MisfirePolicy::Skip,
            overlap_policy: OverlapPolicy::AllowConcurrent,
            missing_target_policy: MissingTargetPolicy::MarkMisfired,
            labels: BTreeMap::new(),
            planning_horizon_days: Some(1),
            planning_horizon_occurrences: Some(1),
        };
        let healthy = bootstrap_service
            .create(row_fault_create_request("healthy", Utc::now()))
            .await
            .expect("create healthy schedule");
        let refill_poisoned = bootstrap_service
            // A future trigger: this schedule exists to fail its refill, so it
            // must have nothing claimable that would reach the dispatch path.
            .create(row_fault_create_request(
                "refill-poisoned",
                Utc::now() + Duration::hours(1),
            ))
            .await
            .expect("create refill-poisoned schedule");

        let store: Arc<dyn ScheduleStore> = Arc::new(RowFaultInjectingStore {
            inner: memory,
            refill_poisoned: refill_poisoned.schedule_id.clone(),
            transient_renewals_remaining: Arc::new(AtomicUsize::new(0)),
            renewal_attempts: Arc::new(AtomicUsize::new(0)),
        });
        let service = ScheduleService::new(store.clone());
        let delivery = Arc::new(CompletingDelivery::default());
        let driver = ScheduleDriver::new(
            service,
            store,
            Arc::new(ReadyProbe),
            delivery,
            "driver-owner",
            ScheduleDriverConfig {
                claim_limit: 8,
                lease_duration: Duration::seconds(30),
            },
        );

        let report = driver
            .tick_once()
            .await
            .expect("tick must succeed despite per-row faults");
        assert_eq!(
            report.claimed_occurrences, 1,
            "the healthy schedule's due occurrence must still claim: {report:?}"
        );
        assert_eq!(report.schedule_row_faults.len(), 1);
        assert_eq!(
            report.schedule_row_faults[0].schedule_id.as_deref(),
            Some("poisoned-schedule-row")
        );
        assert_eq!(report.occurrence_row_faults.len(), 1);
        assert_eq!(
            report.occurrence_row_faults[0].occurrence_id.as_deref(),
            Some("poisoned-occurrence-row")
        );
        assert_eq!(report.refill_faults.len(), 1);
        assert_eq!(
            report.refill_faults[0].schedule_id,
            refill_poisoned.schedule_id
        );
        assert!(
            report
                .refill_faults
                .iter()
                .all(|fault| fault.schedule_id != healthy.schedule_id),
            "the healthy schedule must not fault"
        );
        assert_eq!(report.fault_count(), 3);
        assert!(!report.fault_fingerprint().is_empty());
    }

    /// A schedule that is due every ten seconds and plans one occurrence at
    /// a time, started far enough back that the due times of the rows below
    /// are all in the past and inside its catch-up window.
    fn every_ten_seconds_request() -> CreateScheduleRequest {
        let start_at_utc = DateTime::<Utc>::from_timestamp_millis(
            (Utc::now() - Duration::seconds(100)).timestamp_millis(),
        )
        .expect("a timestamp");
        CreateScheduleRequest {
            name: Some("every-ten-seconds".into()),
            description: None,
            trigger: TriggerSpec::Interval(IntervalTriggerSpec {
                start_at_utc,
                every_seconds: 10,
                end_at_utc: None,
            }),
            target: materialize_on_demand_target("scheduled prompt"),
            misfire_policy: MisfirePolicy::CatchUpWithin { window_seconds: 60 },
            overlap_policy: OverlapPolicy::AllowConcurrent,
            missing_target_policy: MissingTargetPolicy::MarkMisfired,
            labels: BTreeMap::new(),
            planning_horizon_days: Some(1),
            planning_horizon_occurrences: Some(1),
        }
    }

    fn completing_driver(
        store: Arc<dyn ScheduleStore>,
        delivery: Arc<CompletingDelivery>,
    ) -> ScheduleDriver {
        ScheduleDriver::new(
            ScheduleService::new(store.clone()),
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

    /// The due times of every occurrence the store holds for the schedule,
    /// in the store's order.
    async fn due_times_of(
        service: &ScheduleService,
        schedule_id: &crate::ScheduleId,
    ) -> Vec<DateTime<Utc>> {
        service
            .list_occurrences(schedule_id)
            .await
            .expect("occurrences")
            .into_iter()
            .map(|occurrence| occurrence.due_at_utc)
            .collect()
    }

    fn assert_one_occurrence_for_each_due_time(due_times: &[DateTime<Utc>]) {
        let distinct: BTreeSet<_> = due_times.iter().collect();
        assert_eq!(
            distinct.len(),
            due_times.len(),
            "a due time has two occurrences: {due_times:?}"
        );
    }

    /// The state a refill's first plan cannot see. The planner plans from a
    /// schedule's pending occurrences and its planning cursor. Here the
    /// schedule's first due time is planned (the cursor stands at it), and
    /// another writer wrote the next due time's occurrence straight through
    /// the store and claimed it: the revision holds an occurrence beyond its
    /// cursor that is not pending.
    struct HeldBeyondTheCursor {
        store: Arc<dyn ScheduleStore>,
        service: ScheduleService,
        schedule: crate::Schedule,
        first: Occurrence,
        held: Occurrence,
    }

    async fn a_due_time_held_beyond_the_planning_cursor() -> HeldBeyondTheCursor {
        held_beyond_the_planning_cursor_of(every_ten_seconds_request(), Duration::seconds(10)).await
    }

    /// The same state for a schedule made from `request`, whose due times
    /// are `step` apart.
    async fn held_beyond_the_planning_cursor_of(
        request: CreateScheduleRequest,
        step: Duration,
    ) -> HeldBeyondTheCursor {
        let store: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::default());
        let service = ScheduleService::new(store.clone());
        let created = service.create(request).await.expect("create schedule");
        let schedule = service.get(&created.schedule_id).await.expect("schedule");
        let mut planned = service
            .list_occurrences(&schedule.schedule_id)
            .await
            .expect("occurrences");
        assert_eq!(planned.len(), 1);
        let first = planned.remove(0);
        assert_eq!(schedule.planning_cursor_utc, Some(first.due_at_utc));

        let foreign = Occurrence::planned_write_from_schedule(
            &schedule,
            schedule.next_occurrence_ordinal,
            first.due_at_utc + step,
        )
        .expect("a planned occurrence");
        let held = foreign.occurrence().clone();
        let _written = store
            .commit_occurrence_write(foreign)
            .await
            .expect("the next due time's first occurrence is written");
        let now_utc = Utc::now();
        let claim = held
            .clone()
            .apply(OccurrenceLifecycleInput::Claim {
                owner_id: "another-writer".into(),
                at_utc: now_utc,
                lease_expires_at_utc: now_utc + Duration::minutes(10),
                claim_token: Uuid::now_v7(),
                admission_evidence: crate::AdmissionEvidence::None,
            })
            .expect("claim");
        let _claimed = store
            .commit_occurrence_write(claim.into_authorized_write())
            .await
            .expect("the claim is written");
        HeldBeyondTheCursor {
            store,
            service,
            schedule,
            first,
            held,
        }
    }

    /// The planner's side of the store's rule, in a driver tick. A refill
    /// whose first plan holds a due time the revision already has (see
    /// [`a_due_time_held_beyond_the_planning_cursor`]) is refused by the
    /// store. The refill then reads the schedule and what the revision holds
    /// from the store and plans once more: the tick reports no refill fault,
    /// the due time after the held one is planned, the held due time keeps
    /// its one occurrence and nothing is delivered for it a second time.
    #[tokio::test]
    async fn a_refused_refill_plans_again_from_the_store_and_the_held_due_time_fires_once() {
        let HeldBeyondTheCursor {
            store,
            service,
            schedule,
            first,
            held,
        } = a_due_time_held_beyond_the_planning_cursor().await;
        let delivery = Arc::new(CompletingDelivery::default());
        let dispatched = Arc::clone(&delivery.dispatched_occurrences);
        let driver = completing_driver(store.clone(), delivery);

        // First tick: the first due time fires and leaves pending, so the
        // schedule owes a refill.
        let tick = driver.tick_once().await.expect("first tick");
        assert_eq!(tick.claimed_occurrences, 1, "{tick:?}");
        assert!(tick.refill_faults.is_empty(), "{tick:?}");

        // Second tick: the refill's first plan is the held due time, the
        // store refuses it, and the refill plans from the store.
        let tick = driver.tick_once().await.expect("second tick");
        assert!(tick.refill_faults.is_empty(), "{tick:?}");
        assert_eq!(tick.planned_occurrences, 1, "{tick:?}");
        let occurrences = service
            .list_occurrences(&schedule.schedule_id)
            .await
            .expect("occurrences");
        let of_the_held_due_time: Vec<_> = occurrences
            .iter()
            .filter(|occurrence| occurrence.due_at_utc == held.due_at_utc)
            .map(|occurrence| occurrence.occurrence_id.clone())
            .collect();
        assert_eq!(
            of_the_held_due_time,
            std::slice::from_ref(&held.occurrence_id),
            "the held due time has its one occurrence"
        );
        let after_the_held_one: Vec<_> = occurrences
            .iter()
            .filter(|occurrence| occurrence.due_at_utc > held.due_at_utc)
            .collect();
        assert_eq!(after_the_held_one.len(), 1, "{occurrences:?}");
        assert_eq!(
            after_the_held_one[0].due_at_utc,
            held.due_at_utc + Duration::seconds(10),
            "the due time after the held one is planned"
        );
        assert_eq!(
            dispatched.lock().await.as_slice(),
            [
                first.occurrence_id.clone(),
                after_the_held_one[0].occurrence_id.clone()
            ],
            "this driver delivered the first due time and the one after the held one, \
             and nothing for the held one"
        );

        // Third tick: the planning cursor is past the held due time, so the
        // refill's first plan is accepted.
        let tick = driver.tick_once().await.expect("third tick");
        assert_eq!(
            (tick.planned_occurrences, tick.refill_faults.len()),
            (1, 0),
            "{tick:?}"
        );
        assert_one_occurrence_for_each_due_time(
            &due_times_of(&service, &schedule.schedule_id).await,
        );
    }

    /// The same refusal through `refill_horizon`: the call plans again from
    /// the store and answers the occurrence it wrote, not the refusal.
    #[tokio::test]
    async fn a_refused_refill_horizon_plans_again_from_the_store() {
        let HeldBeyondTheCursor {
            store,
            service,
            schedule,
            first: _,
            held,
        } = a_due_time_held_beyond_the_planning_cursor().await;
        // The first due time is claimed, so the schedule holds no pending
        // occurrence and a refill has one to plan.
        let executor_lease = test_executor_lease(&store).await;
        let claimed = store
            .claim_due_occurrences(
                &executor_lease,
                ClaimDueRequest {
                    owner_id: "driver-owner".to_string(),
                    limit: 8,
                    lease_duration: Duration::seconds(30),
                },
            )
            .await
            .expect("claim the first due time");
        assert_eq!(claimed.transitions.len(), 1);
        assert!(claimed.row_faults.is_empty());

        let planned = service
            .refill_horizon(&schedule.schedule_id)
            .await
            .expect("a refused first plan is planned again from the store");
        let planned_due_times: Vec<_> = planned
            .iter()
            .map(|occurrence| occurrence.due_at_utc)
            .collect();
        assert_eq!(
            planned_due_times,
            [held.due_at_utc + Duration::seconds(10)],
            "the due time after the held one is planned"
        );
        assert_one_occurrence_for_each_due_time(
            &due_times_of(&service, &schedule.schedule_id).await,
        );
    }

    /// A refill that another writer overtook, on the in-memory store. A
    /// tick reads its refill candidates first and plans from that read.
    /// Here another service on the same store refills the schedule and its
    /// new due time is delivered between this one's read and its refill.
    /// This one's plan is then the due time the other already planned, with
    /// a schedule write whose precondition no longer holds. The in-memory
    /// store answers that as `Concurrency`, and the refill plans from the
    /// store, after the other's planning cursor, in the same call: no
    /// refill fault. The SQLite store answers the same class; its rows,
    /// through a driver tick, are in `meerkat-store`
    /// (`tests/schedule_lost_precondition_class.rs`).
    #[tokio::test]
    async fn a_refused_refill_overtaken_on_the_memory_store_plans_from_the_winners_cursor() {
        let store: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::default());
        let winner = ScheduleService::new(store.clone());
        let loser = ScheduleService::new(store.clone());
        let created = winner
            .create(every_ten_seconds_request())
            .await
            .expect("create schedule");
        let schedule_id = created.schedule_id.clone();
        let delivery = Arc::new(CompletingDelivery::default());
        let winners_driver = completing_driver(store.clone(), delivery);
        let tick = winners_driver.tick_once().await.expect("first tick");
        assert_eq!(tick.claimed_occurrences, 1, "{tick:?}");

        // The overtaken side reads its candidates: the schedule owes a refill.
        let read = store
            .read_due_refill_candidates(8)
            .await
            .expect("refill candidates");
        let candidate = read
            .candidates
            .into_iter()
            .find(|candidate| candidate.schedule.schedule_id == schedule_id)
            .expect("the schedule owes a refill");
        assert!(candidate.pending_occurrences.is_empty());

        // The other service refills first, and its due time fires.
        let won = winner
            .refill_horizon(&schedule_id)
            .await
            .expect("the winner's refill");
        assert_eq!(won.len(), 1);
        let tick = winners_driver.tick_once().await.expect("second tick");
        assert_eq!(tick.claimed_occurrences, 1, "{tick:?}");
        assert!(tick.refill_faults.is_empty(), "{tick:?}");
        let winners_cursor = winner
            .get(&schedule_id)
            .await
            .expect("schedule")
            .planning_cursor_utc;
        assert_eq!(winners_cursor, Some(won[0].due_at_utc));

        // The overtaken side refills from what it read before.
        let planned = loser
            .refill_candidate(candidate, read.store_now_utc)
            .await
            .expect("an overtaken refill is no refill fault on this store");
        let planned_due_times: Vec<_> = planned
            .iter()
            .map(|occurrence| occurrence.due_at_utc)
            .collect();
        assert_eq!(
            planned_due_times,
            [won[0].due_at_utc + Duration::seconds(10)],
            "the loser plans the due time after the winner's cursor"
        );
        assert_one_occurrence_for_each_due_time(&due_times_of(&winner, &schedule_id).await);
    }

    /// The same overtaken refill where the other service's occurrence is
    /// still pending: planned again from the store, the refill has nothing
    /// to plan. The schedule was written since this side read it, so the
    /// refill deadline in the store is the other service's and this side
    /// records none against the deadline it read: the call answers no
    /// occurrence and no error, and the schedule is not offered for a
    /// refill again.
    #[tokio::test]
    async fn a_refused_refill_overtaken_with_nothing_left_to_plan_leaves_the_winners_deadline() {
        let store: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::default());
        let winner = ScheduleService::new(store.clone());
        let loser = ScheduleService::new(store.clone());
        let created = winner
            .create(every_ten_seconds_request())
            .await
            .expect("create schedule");
        let schedule_id = created.schedule_id.clone();
        let winners_driver =
            completing_driver(store.clone(), Arc::new(CompletingDelivery::default()));
        let tick = winners_driver.tick_once().await.expect("first tick");
        assert_eq!(tick.claimed_occurrences, 1, "{tick:?}");

        let read = store
            .read_due_refill_candidates(8)
            .await
            .expect("refill candidates");
        let candidate = read
            .candidates
            .into_iter()
            .find(|candidate| candidate.schedule.schedule_id == schedule_id)
            .expect("the schedule owes a refill");

        let won = winner
            .refill_horizon(&schedule_id)
            .await
            .expect("the winner's refill");
        assert_eq!(won.len(), 1);

        let planned = loser
            .refill_candidate(candidate, read.store_now_utc)
            .await
            .expect("an overtaken refill with nothing left to plan is no error on this store");
        assert!(planned.is_empty(), "{planned:?}");
        assert_eq!(
            due_times_of(&winner, &schedule_id).await.len(),
            2,
            "the first due time and the winner's, nothing else"
        );
        let offered_again = store
            .read_due_refill_candidates(8)
            .await
            .expect("refill candidates")
            .candidates
            .into_iter()
            .any(|candidate| candidate.schedule.schedule_id == schedule_id);
        assert!(
            !offered_again,
            "the winner's refill deadline stands: its occurrence is pending, no refill is owed"
        );
    }

    /// A refused refill with nothing left to plan, on a schedule nobody else
    /// wrote. The schedule's trigger ends after its second planned due
    /// time, and that due time is held beyond the planning cursor
    /// ([`held_beyond_the_planning_cursor_of`]). The refill's first plan is
    /// the held due time; planned again from the store there is nothing
    /// after it. The refill then records the schedule's refill deadline
    /// against the one it was offered under: no refill fault, and the next
    /// tick is not offered the schedule again.
    #[tokio::test]
    async fn a_refused_refill_with_nothing_left_to_plan_records_the_refill_deadline() {
        // Every ten seconds like the other rows, and ended after the second
        // due time the create's walk reaches.
        let request = every_ten_seconds_request();
        let TriggerSpec::Interval(mut interval) = request.trigger.clone() else {
            unreachable!("an interval trigger");
        };
        interval.end_at_utc = Some(interval.start_at_utc + Duration::seconds(65));
        let request = CreateScheduleRequest {
            name: Some("two-due-times".into()),
            trigger: TriggerSpec::Interval(interval.clone()),
            ..request
        };
        let HeldBeyondTheCursor {
            store,
            service,
            schedule,
            first,
            held,
        } = held_beyond_the_planning_cursor_of(request, Duration::seconds(10)).await;
        assert_eq!(
            (first.due_at_utc, held.due_at_utc),
            (
                interval.start_at_utc + Duration::seconds(50),
                interval.start_at_utc + Duration::seconds(60)
            ),
            "the trigger's last two due times"
        );
        let driver = completing_driver(store.clone(), Arc::new(CompletingDelivery::default()));

        // First tick: the first due time fires, so the schedule owes a refill.
        let tick = driver.tick_once().await.expect("first tick");
        assert_eq!(tick.claimed_occurrences, 1, "{tick:?}");
        let owes_a_refill = |batch: crate::ScheduleRefillBatch| {
            batch
                .candidates
                .iter()
                .any(|candidate| candidate.schedule.schedule_id == schedule.schedule_id)
        };
        assert!(owes_a_refill(
            store
                .read_due_refill_candidates(8)
                .await
                .expect("refill candidates")
        ));

        // Second tick: the first plan is refused, the second plans nothing.
        let tick = driver.tick_once().await.expect("second tick");
        assert_eq!(
            (tick.planned_occurrences, tick.refill_faults.len()),
            (0, 0),
            "{tick:?}"
        );
        assert_eq!(
            due_times_of(&service, &schedule.schedule_id).await,
            [first.due_at_utc, held.due_at_utc],
            "nothing was planned after the held due time"
        );
        assert!(
            !owes_a_refill(
                store
                    .read_due_refill_candidates(8)
                    .await
                    .expect("refill candidates")
            ),
            "the refill deadline is recorded: the schedule is not offered again"
        );
    }

    /// A due time the revision holds beyond its planning cursor, delivered:
    /// the schedule's first due time is planned (the cursor stands at it),
    /// another writer wrote the next due time's occurrence straight through
    /// the store, and one driver tick fired both. The schedule then holds
    /// no pending occurrence and owes a refill whose first plan is the held
    /// due time.
    async fn a_delivered_due_time_held_beyond_the_planning_cursor(
        request: CreateScheduleRequest,
        options: &crate::ScheduleDefinitionOptions,
    ) -> (
        Arc<dyn ScheduleStore>,
        ScheduleService,
        ScheduleDriver,
        crate::Schedule,
    ) {
        let store: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::default());
        let service = ScheduleService::new(store.clone());
        let created = service
            .create_with_options(request, options)
            .await
            .expect("create schedule");
        let schedule = service.get(&created.schedule_id).await.expect("schedule");
        let planned = service
            .list_occurrences(&schedule.schedule_id)
            .await
            .expect("occurrences");
        assert_eq!(planned.len(), 1);
        assert_eq!(schedule.planning_cursor_utc, Some(planned[0].due_at_utc));
        let foreign = Occurrence::planned_write_from_schedule(
            &schedule,
            schedule.next_occurrence_ordinal,
            planned[0].due_at_utc + Duration::seconds(10),
        )
        .expect("a planned occurrence");
        let _written = store
            .commit_occurrence_write(foreign)
            .await
            .expect("the next due time's first occurrence is written");
        let driver = completing_driver(store.clone(), Arc::new(CompletingDelivery::default()));
        let tick = driver.tick_once().await.expect("first tick");
        assert_eq!(tick.claimed_occurrences, 2, "{tick:?}");
        // Both deliveries complete on their own tasks: the scene is the one
        // where neither occurrence is still on its way.
        let both_ended = async {
            loop {
                let occurrences = service
                    .list_occurrences(&schedule.schedule_id)
                    .await
                    .expect("occurrences");
                if occurrences
                    .iter()
                    .all(|occurrence| occurrence.phase == OccurrencePhase::Completed)
                {
                    break;
                }
                sleep(std::time::Duration::from_millis(10)).await;
            }
        };
        tokio::time::timeout(std::time::Duration::from_secs(20), both_ended)
            .await
            .expect("both delivered occurrences complete");
        (store, service, driver, schedule)
    }

    /// A refused refill that ends the schedule as spent. The trigger ends
    /// after its second due time, and that due time is held beyond the
    /// planning cursor and already delivered. The refill's first plan is
    /// the held due time and the store refuses it. Planned again from the
    /// store, nothing is left to plan, the trigger is used up and no
    /// occurrence of the revision is on its way: the second plan ends the
    /// schedule as spent, judged on the schedule the store holds then. No
    /// refill fault, and the schedule is not offered for a refill again.
    #[tokio::test]
    async fn a_refused_refill_with_a_used_up_trigger_ends_the_schedule_as_spent() {
        let request = every_ten_seconds_request();
        let TriggerSpec::Interval(mut interval) = request.trigger.clone() else {
            unreachable!("an interval trigger");
        };
        interval.end_at_utc = Some(interval.start_at_utc + Duration::seconds(65));
        let request = CreateScheduleRequest {
            name: Some("two-due-times".into()),
            trigger: TriggerSpec::Interval(interval),
            ..request
        };
        let (store, service, driver, schedule) =
            a_delivered_due_time_held_beyond_the_planning_cursor(
                request,
                &crate::ScheduleDefinitionOptions::default(),
            )
            .await;

        let tick = driver.tick_once().await.expect("second tick");
        assert_eq!(
            (tick.planned_occurrences, tick.refill_faults.len()),
            (0, 0),
            "{tick:?}"
        );
        let ended = service
            .get(&schedule.schedule_id)
            .await
            .expect("schedule")
            .ended()
            .expect("the second plan ended the schedule");
        assert_eq!(ended.reason, crate::ScheduleEndReason::Spent);
        assert_eq!(
            due_times_of(&service, &schedule.schedule_id).await.len(),
            2,
            "nothing was planned after the held due time"
        );
        let offered_again = store
            .read_due_refill_candidates(8)
            .await
            .expect("refill candidates")
            .candidates
            .iter()
            .any(|candidate| candidate.schedule.schedule_id == schedule.schedule_id);
        assert!(!offered_again, "an ended schedule owes no refill");
    }

    /// A refused refill that ends the schedule as expired. The schedule's
    /// expiry lies between its second due time and its third and has
    /// passed; the second due time is held beyond the planning cursor and
    /// already delivered. The refill's first plan is the held due time and
    /// the store refuses it. Planned again from the store, no due time at
    /// or before the expiry is left to plan: the second plan ends the
    /// schedule as expired, judged on the schedule and the store time it
    /// read. No refill fault, and the schedule is not offered again.
    #[tokio::test]
    async fn a_refused_refill_past_the_expiry_ends_the_schedule_as_expired() {
        let request = every_ten_seconds_request();
        let TriggerSpec::Interval(interval) = request.trigger.clone() else {
            unreachable!("an interval trigger");
        };
        // The create plans the due time fifty seconds after the start and
        // the held one is ten seconds later; the third would be at seventy.
        let expires_at_utc = interval.start_at_utc + Duration::seconds(65);
        let (store, service, driver, schedule) =
            a_delivered_due_time_held_beyond_the_planning_cursor(
                request,
                &crate::ScheduleDefinitionOptions::default()
                    .with_expiry(crate::ScheduleExpiryChange::Set(expires_at_utc)),
            )
            .await;
        assert_eq!(
            due_times_of(&service, &schedule.schedule_id).await,
            [
                interval.start_at_utc + Duration::seconds(50),
                interval.start_at_utc + Duration::seconds(60)
            ],
            "both due times lie before the expiry"
        );

        let tick = driver.tick_once().await.expect("second tick");
        assert_eq!(
            (tick.planned_occurrences, tick.refill_faults.len()),
            (0, 0),
            "{tick:?}"
        );
        let ended = service
            .get(&schedule.schedule_id)
            .await
            .expect("schedule")
            .ended()
            .expect("the second plan ended the schedule");
        assert_eq!(ended.reason, crate::ScheduleEndReason::Expired);
        assert_eq!(
            due_times_of(&service, &schedule.schedule_id).await.len(),
            2,
            "no due time after the expiry was planned"
        );
        let offered_again = store
            .read_due_refill_candidates(8)
            .await
            .expect("refill candidates")
            .candidates
            .iter()
            .any(|candidate| candidate.schedule.schedule_id == schedule.schedule_id);
        assert!(!offered_again, "an ended schedule owes no refill");
    }

    /// A store on which another writer wins every refill: each
    /// `commit_schedule_refill` is refused as a failed precondition and
    /// counted. Everything else is the inner store's.
    struct RefillRefusingStore {
        inner: Arc<dyn ScheduleStore>,
        refill_commits: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl ScheduleStore for RefillRefusingStore {
        fn kind(&self) -> crate::ScheduleStoreKind {
            self.inner.kind()
        }

        fn wake_mode(&self) -> crate::ScheduleStoreWakeMode {
            self.inner.wake_mode()
        }

        async fn wait_for_durable_wake(&self) -> Result<(), ScheduleStoreError> {
            self.inner.wait_for_durable_wake().await
        }

        async fn acquire_executor_lease(
            &self,
            request: crate::AcquireScheduleExecutorLeaseRequest,
        ) -> Result<crate::AcquireScheduleExecutorLeaseOutcome, ScheduleStoreError> {
            self.inner.acquire_executor_lease(request).await
        }

        async fn renew_executor_lease(
            &self,
            request: crate::RenewScheduleExecutorLeaseRequest,
        ) -> Result<crate::RenewScheduleExecutorLeaseOutcome, ScheduleStoreError> {
            self.inner.renew_executor_lease(request).await
        }

        async fn release_executor_lease(
            &self,
            lease: crate::ScheduleExecutorLease,
        ) -> Result<(), ScheduleStoreError> {
            self.inner.release_executor_lease(lease).await
        }

        async fn get_store_time_utc(&self) -> Result<DateTime<Utc>, ScheduleStoreError> {
            self.inner.get_store_time_utc().await
        }

        async fn next_action_time_utc(
            &self,
        ) -> Result<crate::ScheduleStoreActionTime, ScheduleStoreError> {
            self.inner.next_action_time_utc().await
        }

        async fn read_due_refill_candidates(
            &self,
            limit: usize,
        ) -> Result<crate::ScheduleRefillBatch, ScheduleStoreError> {
            self.inner.read_due_refill_candidates(limit).await
        }

        async fn commit_schedule_write(
            &self,
            write: crate::AuthorizedScheduleWrite,
        ) -> Result<crate::ScheduleTransitionCommit, ScheduleStoreError> {
            self.inner.commit_schedule_write(write).await
        }

        async fn get_schedule(
            &self,
            schedule_id: &crate::ScheduleId,
        ) -> Result<Option<crate::Schedule>, ScheduleStoreError> {
            self.inner.get_schedule(schedule_id).await
        }

        async fn list_schedules(
            &self,
            filter: crate::ScheduleFilter,
        ) -> Result<Vec<crate::Schedule>, ScheduleStoreError> {
            self.inner.list_schedules(filter).await
        }

        async fn commit_occurrence_write(
            &self,
            write: crate::AuthorizedOccurrenceWrite,
        ) -> Result<crate::OccurrenceTransitionCommit, ScheduleStoreError> {
            self.inner.commit_occurrence_write(write).await
        }

        async fn commit_occurrence_writes(
            &self,
            writes: Vec<crate::AuthorizedOccurrenceWrite>,
        ) -> Result<Vec<crate::OccurrenceTransitionCommit>, ScheduleStoreError> {
            self.inner.commit_occurrence_writes(writes).await
        }

        async fn commit_schedule_mutation(
            &self,
            schedule: crate::AuthorizedScheduleWrite,
            occurrences: Vec<crate::AuthorizedOccurrenceWrite>,
        ) -> Result<crate::ScheduleMutationCommit, ScheduleStoreError> {
            self.inner
                .commit_schedule_mutation(schedule, occurrences)
                .await
        }

        async fn commit_schedule_refill(
            &self,
            _schedule: crate::AuthorizedScheduleWrite,
            _occurrences: Vec<crate::AuthorizedOccurrenceWrite>,
            _next_refill_at_utc: Option<DateTime<Utc>>,
        ) -> Result<crate::ScheduleMutationCommit, ScheduleStoreError> {
            self.refill_commits.fetch_add(1, Ordering::SeqCst);
            Err(ScheduleStoreError::Concurrency(
                "another writer committed first".to_string(),
            ))
        }

        async fn record_refill_deadline_if_current(
            &self,
            schedule_id: &crate::ScheduleId,
            expected_revision: crate::ScheduleRevision,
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
            occurrence_id: &crate::OccurrenceId,
        ) -> Result<Option<Occurrence>, ScheduleStoreError> {
            self.inner.get_occurrence(occurrence_id).await
        }

        async fn list_occurrences(
            &self,
            filter: crate::OccurrenceFilter,
        ) -> Result<Vec<Occurrence>, ScheduleStoreError> {
            self.inner.list_occurrences(filter).await
        }

        async fn list_receipts(
            &self,
            occurrence_id: &crate::OccurrenceId,
        ) -> Result<Vec<DeliveryReceipt>, ScheduleStoreError> {
            self.inner.list_receipts(occurrence_id).await
        }

        async fn claim_due_occurrences(
            &self,
            lease: &crate::ScheduleExecutorLease,
            request: ClaimDueRequest,
        ) -> Result<crate::ClaimDueResult, ScheduleStoreError> {
            self.inner.claim_due_occurrences(lease, request).await
        }

        async fn renew_occurrence_lease_if_current(
            &self,
            request: crate::RenewOccurrenceLeaseRequest,
        ) -> Result<crate::RenewOccurrenceLeaseResult, ScheduleStoreError> {
            self.inner.renew_occurrence_lease_if_current(request).await
        }

        async fn transition_occurrence_if_current(
            &self,
            occurrence_id: &crate::OccurrenceId,
            expected_attempt: u32,
            expected_claim_token: Option<Uuid>,
            transition: OccurrenceLifecycleInput,
        ) -> Result<Option<crate::OccurrenceTransitionCommit>, ScheduleStoreError> {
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
            occurrence_id: &crate::OccurrenceId,
            expected_attempt: u32,
            expected_claim_token: Option<Uuid>,
            transition: OccurrenceLifecycleInput,
            runtime_outcome: Option<RuntimeDeliveryOutcome>,
        ) -> Result<Option<crate::OccurrenceTransitionCommit>, ScheduleStoreError> {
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

    /// One re-read, no loop. On a store that refuses every refill, a tick's
    /// refill commits its first plan, is refused, plans again from the store
    /// and commits once more; that second refusal is the schedule's refill
    /// fault in the tick's report, and the refill is not tried a third time.
    #[tokio::test]
    async fn a_refused_refill_refused_again_is_a_refill_fault_and_is_not_tried_a_third_time() {
        let memory: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::default());
        let created = ScheduleService::new(memory.clone())
            .create(every_ten_seconds_request())
            .await
            .expect("create schedule");
        let refill_commits = Arc::new(AtomicUsize::new(0));
        let store: Arc<dyn ScheduleStore> = Arc::new(RefillRefusingStore {
            inner: memory,
            refill_commits: Arc::clone(&refill_commits),
        });
        let service = ScheduleService::new(store.clone());
        let driver = completing_driver(store, Arc::new(CompletingDelivery::default()));

        // First tick: the first due time fires; no refill is owed before it.
        let tick = driver.tick_once().await.expect("first tick");
        assert_eq!(tick.claimed_occurrences, 1, "{tick:?}");
        assert_eq!(refill_commits.load(Ordering::SeqCst), 0, "{tick:?}");

        let tick = driver.tick_once().await.expect("second tick");
        assert_eq!(tick.planned_occurrences, 0, "{tick:?}");
        assert_eq!(tick.refill_faults.len(), 1, "{tick:?}");
        assert_eq!(tick.refill_faults[0].schedule_id, created.schedule_id);
        assert!(
            tick.refill_faults[0]
                .detail
                .contains("another writer committed first"),
            "{tick:?}"
        );
        assert_eq!(
            refill_commits.load(Ordering::SeqCst),
            2,
            "the first plan and one plan from the store, no third: {tick:?}"
        );
        assert_eq!(
            due_times_of(&service, &created.schedule_id).await.len(),
            1,
            "nothing was written for the refused refill"
        );
    }

    /// What a revise leaves of one due time: how many occurrences the store
    /// holds for it, and how many of them this driver delivered.
    async fn occurrences_and_deliveries_of(
        service: &ScheduleService,
        schedule_id: &crate::ScheduleId,
        due_at_utc: DateTime<Utc>,
        dispatched: &Mutex<Vec<crate::OccurrenceId>>,
    ) -> (usize, usize) {
        let of_the_due_time: Vec<_> = service
            .list_occurrences(schedule_id)
            .await
            .expect("occurrences")
            .into_iter()
            .filter(|occurrence| occurrence.due_at_utc == due_at_utc)
            .map(|occurrence| occurrence.occurrence_id)
            .collect();
        let dispatched = dispatched.lock().await;
        let delivered = of_the_due_time
            .iter()
            .filter(|occurrence_id| dispatched.contains(occurrence_id))
            .count();
        (of_the_due_time.len(), delivered)
    }

    /// A revise within a minute of a due time that already fired. The
    /// revise clears the planning cursor, and the new revision's walk starts
    /// one minute before now, so it reaches the due time the old revision
    /// already delivered. That due time is not planned again: it has its one
    /// occurrence, the old revision's, it was delivered once, and the new
    /// revision's first occurrence is the due time after it.
    #[tokio::test]
    async fn a_revise_plans_no_due_time_the_old_revision_already_fired() {
        let store: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::default());
        let service = ScheduleService::new(store.clone());
        let created = service
            .create(every_ten_seconds_request())
            .await
            .expect("create schedule");
        let schedule_id = created.schedule_id.clone();
        let fired_due_utc = due_times_of(&service, &schedule_id).await[0];
        let delivery = Arc::new(CompletingDelivery::default());
        let dispatched = Arc::clone(&delivery.dispatched_occurrences);
        let driver = completing_driver(store.clone(), delivery);

        let tick = driver.tick_once().await.expect("first tick");
        assert_eq!(tick.claimed_occurrences, 1, "{tick:?}");
        assert_eq!(
            occurrences_and_deliveries_of(&service, &schedule_id, fired_due_utc, &dispatched).await,
            (1, 1),
            "the first due time fired"
        );

        let revised = service
            .update(
                &schedule_id,
                UpdateScheduleRequest {
                    target: Some(materialize_on_demand_target("another prompt")),
                    ..UpdateScheduleRequest::default()
                },
            )
            .await
            .expect("revise");
        assert!(revised.revision > created.revision, "a new revision");

        let tick = driver.tick_once().await.expect("second tick");
        assert!(tick.refill_faults.is_empty(), "{tick:?}");
        assert_eq!(
            occurrences_and_deliveries_of(&service, &schedule_id, fired_due_utc, &dispatched).await,
            (1, 1),
            "the due time that fired has its one occurrence and was delivered once"
        );
        let planned_by_the_revise: Vec<_> = service
            .list_occurrences(&schedule_id)
            .await
            .expect("occurrences")
            .into_iter()
            .filter(|occurrence| occurrence.schedule_revision == revised.revision)
            .map(|occurrence| occurrence.due_at_utc)
            .collect();
        assert_eq!(
            planned_by_the_revise,
            [fired_due_utc + Duration::seconds(10)],
            "the new revision's first occurrence is the due time after the one that fired"
        );
    }

    /// The same for a schedule that is due once. Its one due time fired; a
    /// revise within the minute plans nothing, and nothing is delivered a
    /// second time.
    #[tokio::test]
    async fn a_revise_of_a_once_schedule_that_fired_plans_nothing() {
        let store: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::default());
        let service = ScheduleService::new(store.clone());
        let due_at_utc = DateTime::<Utc>::from_timestamp_millis(
            (Utc::now() - Duration::seconds(5)).timestamp_millis(),
        )
        .expect("a timestamp");
        let created = service
            .create(CreateScheduleRequest {
                name: Some("once".into()),
                trigger: TriggerSpec::Once { due_at_utc },
                ..every_ten_seconds_request()
            })
            .await
            .expect("create schedule");
        let schedule_id = created.schedule_id.clone();
        let delivery = Arc::new(CompletingDelivery::default());
        let dispatched = Arc::clone(&delivery.dispatched_occurrences);
        let driver = completing_driver(store.clone(), delivery);

        let tick = driver.tick_once().await.expect("first tick");
        assert_eq!(tick.claimed_occurrences, 1, "{tick:?}");
        assert_eq!(
            occurrences_and_deliveries_of(&service, &schedule_id, due_at_utc, &dispatched).await,
            (1, 1),
            "the one due time fired"
        );

        let revised = service
            .update(
                &schedule_id,
                UpdateScheduleRequest {
                    target: Some(materialize_on_demand_target("another prompt")),
                    ..UpdateScheduleRequest::default()
                },
            )
            .await
            .expect("revise");
        assert!(revised.revision > created.revision, "a new revision");

        let tick = driver.tick_once().await.expect("second tick");
        assert_eq!(
            occurrences_and_deliveries_of(&service, &schedule_id, due_at_utc, &dispatched).await,
            (1, 1),
            "the one due time has its one occurrence and was delivered once: {tick:?}"
        );
        assert_eq!(tick.claimed_occurrences, 0, "{tick:?}");
    }

    /// The revision, phase and dispatch mark of every occurrence the store
    /// holds for one due time of the schedule, in the store's order (the
    /// older revision first).
    async fn revisions_of_the_due_time(
        service: &ScheduleService,
        schedule_id: &crate::ScheduleId,
        due_at_utc: DateTime<Utc>,
    ) -> Vec<(crate::ScheduleRevision, OccurrencePhase, bool)> {
        service
            .list_occurrences(schedule_id)
            .await
            .expect("occurrences")
            .into_iter()
            .filter(|occurrence| occurrence.due_at_utc == due_at_utc)
            .map(|occurrence| {
                (
                    occurrence.schedule_revision,
                    occurrence.phase,
                    occurrence.dispatched_at_utc.is_some(),
                )
            })
            .collect()
    }

    /// The contrast: a revise of a schedule whose due time did not fire. The
    /// old revision's occurrence was still pending, so the revise supersedes
    /// it with no delivery started, and the new revision plans that same due
    /// time: it is delivered once, under the new revision. What a revise
    /// leaves out is a due time that fired, not every due time an earlier
    /// revision held.
    #[tokio::test]
    async fn a_revise_plans_again_a_due_time_the_old_revision_only_held_pending() {
        let store: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::default());
        let service = ScheduleService::new(store.clone());
        let created = service
            .create(every_ten_seconds_request())
            .await
            .expect("create schedule");
        let schedule_id = created.schedule_id.clone();
        let pending_due_utc = due_times_of(&service, &schedule_id).await[0];

        let revised = service
            .update(
                &schedule_id,
                UpdateScheduleRequest {
                    target: Some(materialize_on_demand_target("another prompt")),
                    ..UpdateScheduleRequest::default()
                },
            )
            .await
            .expect("revise");
        assert!(revised.revision > created.revision, "a new revision");
        assert_eq!(
            revisions_of_the_due_time(&service, &schedule_id, pending_due_utc).await,
            [
                (created.revision, OccurrencePhase::Superseded, false),
                (revised.revision, OccurrencePhase::Pending, false),
            ],
            "the old revision's occurrence is superseded with no delivery started, \
             and the new revision plans the same due time"
        );

        let delivery = Arc::new(CompletingDelivery::default());
        let dispatched = Arc::clone(&delivery.dispatched_occurrences);
        let driver = completing_driver(store.clone(), delivery);
        let tick = driver.tick_once().await.expect("tick");
        assert_eq!(tick.claimed_occurrences, 1, "{tick:?}");
        assert_eq!(
            occurrences_and_deliveries_of(&service, &schedule_id, pending_due_utc, &dispatched)
                .await,
            (2, 1),
            "the due time has one occurrence of each revision and was delivered once"
        );
        let delivery_started: Vec<_> =
            revisions_of_the_due_time(&service, &schedule_id, pending_due_utc)
                .await
                .into_iter()
                .map(|(revision, _phase, dispatched)| (revision, dispatched))
                .collect();
        assert_eq!(
            delivery_started,
            [(created.revision, false), (revised.revision, true)],
            "the delivery was the new revision's"
        );
    }

    /// A revise of a paused schedule, resumed within a minute of a due time
    /// that already fired. The revise plans nothing while the schedule is
    /// paused and clears the planning cursor, so the resume plans the new
    /// revision from one minute before now. The due time that fired is not
    /// planned again and nothing is delivered for it a second time: the new
    /// revision's first occurrence is the due time after it.
    #[tokio::test]
    async fn a_resume_after_a_revise_while_paused_plans_no_due_time_that_fired() {
        let store: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::default());
        let service = ScheduleService::new(store.clone());
        let created = service
            .create(every_ten_seconds_request())
            .await
            .expect("create schedule");
        let schedule_id = created.schedule_id.clone();
        let fired_due_utc = due_times_of(&service, &schedule_id).await[0];
        let delivery = Arc::new(CompletingDelivery::default());
        let dispatched = Arc::clone(&delivery.dispatched_occurrences);
        let driver = completing_driver(store.clone(), delivery);

        let tick = driver.tick_once().await.expect("first tick");
        assert_eq!(tick.claimed_occurrences, 1, "{tick:?}");
        assert_eq!(
            occurrences_and_deliveries_of(&service, &schedule_id, fired_due_utc, &dispatched).await,
            (1, 1),
            "the first due time fired"
        );

        let paused = service.pause(&schedule_id).await.expect("pause");
        assert_eq!(paused.phase, crate::types::SchedulePhase::Paused);
        let revised = service
            .update(
                &schedule_id,
                UpdateScheduleRequest {
                    target: Some(materialize_on_demand_target("another prompt")),
                    ..UpdateScheduleRequest::default()
                },
            )
            .await
            .expect("revise while paused");
        assert!(revised.revision > created.revision, "a new revision");
        assert_eq!(revised.phase, crate::types::SchedulePhase::Paused);
        assert_eq!(
            revised.planning_cursor_utc, None,
            "the revise cleared the planning cursor"
        );
        assert_eq!(
            due_times_of(&service, &schedule_id).await,
            [fired_due_utc],
            "the revise of a paused schedule plans nothing"
        );

        let resumed = service.resume(&schedule_id).await.expect("resume");
        assert_eq!(resumed.revision, revised.revision);
        assert_eq!(
            occurrences_and_deliveries_of(&service, &schedule_id, fired_due_utc, &dispatched).await,
            (1, 1),
            "the resume plans no occurrence for the due time that fired"
        );

        let tick = driver.tick_once().await.expect("second tick");
        assert!(tick.refill_faults.is_empty(), "{tick:?}");
        assert_eq!(
            occurrences_and_deliveries_of(&service, &schedule_id, fired_due_utc, &dispatched).await,
            (1, 1),
            "the due time that fired has its one occurrence and was delivered once"
        );
        let planned_by_the_resume: Vec<_> = service
            .list_occurrences(&schedule_id)
            .await
            .expect("occurrences")
            .into_iter()
            .filter(|occurrence| occurrence.schedule_revision == revised.revision)
            .map(|occurrence| occurrence.due_at_utc)
            .collect();
        assert_eq!(
            planned_by_the_resume,
            [fired_due_utc + Duration::seconds(10)],
            "the new revision's first occurrence is the due time after the one that fired"
        );
    }

    /// The refill's plan from the store after a revise. A refill candidate
    /// read before the revise holds the old revision; its batch is refused
    /// by this store (the revise wrote the schedule first), and the refill
    /// plans again from the store. The new revision has planned nothing, so
    /// that plan also starts one minute before now, and it also leaves out
    /// the due time that fired. The revise here makes the schedule due once,
    /// at the due time that fired, so the new revision has no other due time
    /// to plan.
    #[tokio::test]
    async fn a_refused_refill_after_a_revise_plans_no_due_time_that_fired() {
        let store: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::default());
        let service = ScheduleService::new(store.clone());
        let created = service
            .create(every_ten_seconds_request())
            .await
            .expect("create schedule");
        let schedule_id = created.schedule_id.clone();
        let fired_due_utc = due_times_of(&service, &schedule_id).await[0];
        let delivery = Arc::new(CompletingDelivery::default());
        let dispatched = Arc::clone(&delivery.dispatched_occurrences);
        let driver = completing_driver(store.clone(), delivery);

        let tick = driver.tick_once().await.expect("first tick");
        assert_eq!(tick.claimed_occurrences, 1, "{tick:?}");
        assert_eq!(
            occurrences_and_deliveries_of(&service, &schedule_id, fired_due_utc, &dispatched).await,
            (1, 1),
            "the first due time fired"
        );

        // The candidate is read before the revise: it holds the old revision.
        let read = store
            .read_due_refill_candidates(8)
            .await
            .expect("refill candidates");
        let candidate = read
            .candidates
            .into_iter()
            .find(|candidate| candidate.schedule.schedule_id == schedule_id)
            .expect("the schedule owes a refill");
        assert_eq!(candidate.schedule.revision, created.revision);

        let revised = service
            .update(
                &schedule_id,
                UpdateScheduleRequest {
                    trigger: Some(TriggerSpec::Once {
                        due_at_utc: fired_due_utc,
                    }),
                    ..UpdateScheduleRequest::default()
                },
            )
            .await
            .expect("revise");
        assert!(revised.revision > created.revision, "a new revision");
        assert_eq!(
            due_times_of(&service, &schedule_id).await,
            [fired_due_utc],
            "the revise plans nothing: its one due time fired"
        );

        let planned = service
            .refill_candidate(candidate, read.store_now_utc)
            .await
            .expect("a refill overtaken by a revise is no refill fault on this store");
        let planned_due_times: Vec<_> = planned
            .iter()
            .map(|occurrence| (occurrence.schedule_revision, occurrence.due_at_utc))
            .collect();
        assert!(
            planned_due_times.is_empty(),
            "the plan from the store leaves out the due time that fired: {planned_due_times:?}"
        );

        let tick = driver.tick_once().await.expect("second tick");
        assert_eq!(
            occurrences_and_deliveries_of(&service, &schedule_id, fired_due_utc, &dispatched).await,
            (1, 1),
            "the due time that fired has its one occurrence and was delivered once: {tick:?}"
        );
    }

    /// A due time that fired behind one the new revision plans again. The
    /// old revision held two due times of the last minute: the earlier one
    /// pending again, because its claim was given back before dispatch (it
    /// was never delivered), and the later one delivered. A revise plans the
    /// earlier one again, under the new revision, and no further: that due
    /// time is the new revision's planning cursor. The next refill's walk
    /// starts there, in the past, and reaches the later due time. That one
    /// fired, so the refill does not plan it again: it keeps its one
    /// occurrence, the old revision's, and its one delivery, and the earlier
    /// due time is delivered exactly once, under the new revision.
    #[tokio::test]
    async fn a_refill_after_a_revise_plans_no_fired_due_time_past_the_one_planned_again() {
        let store: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::default());
        let service = ScheduleService::new(store.clone());
        let created = service
            .create(every_ten_seconds_request())
            .await
            .expect("create schedule");
        let schedule_id = created.schedule_id.clone();
        let earlier_due_utc = due_times_of(&service, &schedule_id).await[0];
        let later_due_utc = earlier_due_utc + Duration::seconds(10);
        let delivery = Arc::new(CompletingDelivery::default());
        let dispatched = Arc::clone(&delivery.dispatched_occurrences);
        let driver = completing_driver(store.clone(), delivery.clone());

        // The earlier due time is claimed, and its handling has not started.
        let executor_lease = test_executor_lease(&store).await;
        let claimed = store
            .claim_due_occurrences(
                &executor_lease,
                ClaimDueRequest {
                    owner_id: "driver-owner".into(),
                    limit: 1,
                    lease_duration: Duration::seconds(30),
                },
            )
            .await
            .expect("claim the earlier due time");
        store
            .release_executor_lease(executor_lease)
            .await
            .expect("release the executor lease");
        let earlier = claimed
            .transitions
            .into_iter()
            .next()
            .expect("the earlier due time is claimed")
            .successor()
            .clone();
        assert_eq!(earlier.due_at_utc, earlier_due_utc);

        // While it is claimed the schedule is refilled, and the later due
        // time fires.
        let refilled: Vec<_> = service
            .refill_horizon(&schedule_id)
            .await
            .expect("refill")
            .into_iter()
            .map(|occurrence| occurrence.due_at_utc)
            .collect();
        assert_eq!(refilled, [later_due_utc]);
        let tick = driver.tick_once().await.expect("the later due time's tick");
        assert_eq!(tick.claimed_occurrences, 1, "{tick:?}");

        // The earlier due time's target probe fails: the driver gives its
        // claim back, and it is pending again with nothing delivered.
        let driver_whose_probe_fails = ScheduleDriver::new(
            ScheduleService::new(store.clone()),
            store.clone(),
            Arc::new(FailsOnceProbe::default()),
            delivery,
            "driver-owner",
            ScheduleDriverConfig {
                claim_limit: 8,
                lease_duration: Duration::seconds(30),
            },
        );
        let failed = driver_whose_probe_fails
            .handle_claimed_occurrence(earlier, claimed.store_now_utc, None)
            .await;
        assert!(
            matches!(&failed, Err(error) if error.to_string().contains("target probe failed")),
            "the driver reports the probe fault: {failed:?}"
        );
        assert_eq!(
            revisions_of_the_due_time(&service, &schedule_id, earlier_due_utc).await,
            [(created.revision, OccurrencePhase::Pending, false)],
            "the earlier due time's claim was given back"
        );
        assert_eq!(
            occurrences_and_deliveries_of(&service, &schedule_id, earlier_due_utc, &dispatched)
                .await,
            (1, 0),
            "the earlier due time was never delivered"
        );
        assert_eq!(
            occurrences_and_deliveries_of(&service, &schedule_id, later_due_utc, &dispatched).await,
            (1, 1),
            "the later due time fired"
        );

        let revised = service
            .update(
                &schedule_id,
                UpdateScheduleRequest {
                    target: Some(materialize_on_demand_target("another prompt")),
                    ..UpdateScheduleRequest::default()
                },
            )
            .await
            .expect("revise");
        assert!(revised.revision > created.revision, "a new revision");
        assert_eq!(
            revised.planning_cursor_utc,
            Some(earlier_due_utc),
            "the revise plans the earlier due time again, and no further"
        );

        // The new revision's occurrence of the earlier due time is delivered,
        // and the tick after it refills the schedule from that due time on.
        let tick = driver.tick_once().await.expect("the tick after the revise");
        assert!(tick.refill_faults.is_empty(), "{tick:?}");
        let tick = driver.tick_once().await.expect("the refill's tick");
        assert!(tick.refill_faults.is_empty(), "{tick:?}");

        assert_eq!(
            occurrences_and_deliveries_of(&service, &schedule_id, later_due_utc, &dispatched).await,
            (1, 1),
            "the later due time, which fired, has its one occurrence and was delivered once"
        );
        let later_delivery_started: Vec<_> =
            revisions_of_the_due_time(&service, &schedule_id, later_due_utc)
                .await
                .into_iter()
                .map(|(revision, _phase, dispatched)| (revision, dispatched))
                .collect();
        assert_eq!(
            later_delivery_started,
            [(created.revision, true)],
            "the later due time's one occurrence is the old revision's"
        );
        assert_eq!(
            occurrences_and_deliveries_of(&service, &schedule_id, earlier_due_utc, &dispatched)
                .await,
            (2, 1),
            "the earlier due time was delivered exactly once"
        );
        let earlier_delivery_started: Vec<_> =
            revisions_of_the_due_time(&service, &schedule_id, earlier_due_utc)
                .await
                .into_iter()
                .map(|(revision, _phase, dispatched)| (revision, dispatched))
                .collect();
        assert_eq!(
            earlier_delivery_started,
            [(created.revision, false), (revised.revision, true)],
            "the earlier due time's delivery was the new revision's"
        );
        let planned_by_the_new_revision: Vec<_> = service
            .list_occurrences(&schedule_id)
            .await
            .expect("occurrences")
            .into_iter()
            .filter(|occurrence| occurrence.schedule_revision == revised.revision)
            .map(|occurrence| occurrence.due_at_utc)
            .collect();
        assert_eq!(
            planned_by_the_new_revision,
            [earlier_due_utc, later_due_utc + Duration::seconds(10)],
            "the refill plans the due time after the one that fired"
        );
    }

    /// A delivery adapter fault on one claimed occurrence fails the tick only
    /// after the rest of the claimed batch is delivered: the other due
    /// occurrence still fires, and the tick returns the fault.
    #[tokio::test]
    async fn adapter_fault_on_one_claimed_occurrence_still_delivers_the_rest_of_the_batch()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let once = |name: &str, due_at_utc| CreateScheduleRequest {
            name: Some(name.into()),
            description: None,
            trigger: TriggerSpec::Once { due_at_utc },
            target: materialize_on_demand_target("scheduled prompt"),
            misfire_policy: MisfirePolicy::Skip,
            overlap_policy: OverlapPolicy::AllowConcurrent,
            missing_target_policy: MissingTargetPolicy::MarkMisfired,
            labels: BTreeMap::new(),
            planning_horizon_days: Some(1),
            planning_horizon_occurrences: Some(1),
        };
        // Due first, so claimed first.
        let faulty = service
            .create(once("faulty", Utc::now() - Duration::seconds(10)))
            .await?;
        let healthy = service
            .create(once("healthy", Utc::now() - Duration::seconds(1)))
            .await?;
        let faulty_occurrence = service
            .list_occurrences(&faulty.schedule_id)
            .await?
            .into_iter()
            .next()
            .expect("planned faulty occurrence");
        let delivery = Arc::new(CorrelationRewritingDelivery {
            faulty_schedule: faulty.schedule_id.clone(),
            completing: CompletingDelivery::default(),
        });
        let driver = ScheduleDriver::new(
            service.clone(),
            store,
            Arc::new(ReadyProbe),
            delivery.clone(),
            "driver-owner",
            ScheduleDriverConfig {
                claim_limit: 8,
                lease_duration: Duration::seconds(30),
            },
        );

        let tick = driver.tick_once().await;

        let dispatched = delivery
            .completing
            .dispatched_occurrences
            .lock()
            .await
            .clone();
        assert_eq!(
            dispatched.len(),
            2,
            "both claimed occurrences reach delivery: {dispatched:?}"
        );
        assert_eq!(dispatched[0], faulty_occurrence.occurrence_id);
        let fired =
            wait_for_occurrence_phase(&service, &healthy.schedule_id, OccurrencePhase::Completed)
                .await?;
        assert_eq!(dispatched[1], fired.occurrence_id);
        match tick {
            Err(ScheduleDomainError::Internal(detail)) => assert!(
                detail.contains(&faulty_occurrence.occurrence_id.to_string()),
                "the tick fails with the faulty occurrence's error: {detail}"
            ),
            other => panic!("the adapter fault must still fail the tick: {other:?}"),
        }
        let schedule = service.get(&faulty.schedule_id).await?;
        let occurrence = service
            .list_occurrences(&faulty.schedule_id)
            .await?
            .into_iter()
            .find(|row| row.occurrence_id == faulty_occurrence.occurrence_id)
            .expect("the faulty dispatch must remain observable");
        assert_eq!(schedule.target, faulty.target);
        assert_eq!(
            occurrence.target_snapshot,
            faulty_occurrence.target_snapshot
        );
        Ok(())
    }

    /// Full diagnostic fingerprints remain deterministic for callers that
    /// need exact fault-set comparison. Host rate limiting deliberately uses
    /// a stable class instead.
    #[test]
    fn fault_fingerprint_is_stable_for_identical_fault_sets() {
        let fault = crate::ScheduleStoreRowFault {
            schedule_id: Some("sched-1".to_string()),
            occurrence_id: Some("occ-1".to_string()),
            kind: crate::ScheduleStoreRowFaultKind::Deserialization,
            detail: "poisoned row".to_string(),
        };
        let refill = ScheduleRefillFault {
            schedule_id: crate::ScheduleId::new(),
            detail: "refill failed".to_string(),
        };
        let report_a = ScheduleTickReport {
            schedule_row_faults: vec![fault.clone()],
            occurrence_row_faults: vec![fault.clone()],
            refill_faults: vec![refill.clone()],
            ..ScheduleTickReport::default()
        };
        let report_b = ScheduleTickReport {
            schedule_row_faults: vec![fault.clone()],
            occurrence_row_faults: vec![fault.clone()],
            refill_faults: vec![refill],
            ..ScheduleTickReport::default()
        };
        assert_eq!(
            report_a.fault_fingerprint(),
            report_b.fault_fingerprint(),
            "identical fault sets must fingerprint identically across ticks"
        );

        let mut changed = ScheduleTickReport {
            schedule_row_faults: vec![fault],
            ..ScheduleTickReport::default()
        };
        changed.schedule_row_faults[0].detail = "different failure".to_string();
        assert_ne!(
            report_a.fault_fingerprint(),
            changed.fault_fingerprint(),
            "a changed fault set must change the fingerprint"
        );
    }

    #[test]
    fn bounded_fault_summary_caps_rows_and_payload_size() {
        let fault = crate::ScheduleStoreRowFault {
            schedule_id: Some("sched-1".to_string()),
            occurrence_id: Some("occ-1".to_string()),
            kind: crate::ScheduleStoreRowFaultKind::Deserialization,
            detail: "x".repeat(1_000),
        };
        let report = ScheduleTickReport {
            occurrence_row_faults: vec![fault.clone(), fault.clone(), fault],
            ..ScheduleTickReport::default()
        };

        let summary = report.bounded_fault_summary(2, 32);
        assert!(summary.contains("occ-1"), "{summary}");
        assert!(
            summary.contains("1 additional fault(s) omitted"),
            "{summary}"
        );
        assert!(summary.len() < 160, "summary was not bounded: {summary}");
    }

    struct StandaloneReceiptFailingStore {
        inner: Arc<dyn ScheduleStore>,
    }

    #[async_trait]
    impl ScheduleStore for StandaloneReceiptFailingStore {
        fn kind(&self) -> crate::ScheduleStoreKind {
            self.inner.kind()
        }

        fn wake_mode(&self) -> crate::ScheduleStoreWakeMode {
            self.inner.wake_mode()
        }

        async fn wait_for_durable_wake(&self) -> Result<(), ScheduleStoreError> {
            self.inner.wait_for_durable_wake().await
        }

        async fn acquire_executor_lease(
            &self,
            request: crate::AcquireScheduleExecutorLeaseRequest,
        ) -> Result<crate::AcquireScheduleExecutorLeaseOutcome, ScheduleStoreError> {
            self.inner.acquire_executor_lease(request).await
        }

        async fn renew_executor_lease(
            &self,
            request: crate::RenewScheduleExecutorLeaseRequest,
        ) -> Result<crate::RenewScheduleExecutorLeaseOutcome, ScheduleStoreError> {
            self.inner.renew_executor_lease(request).await
        }

        async fn release_executor_lease(
            &self,
            lease: crate::ScheduleExecutorLease,
        ) -> Result<(), ScheduleStoreError> {
            self.inner.release_executor_lease(lease).await
        }

        async fn get_store_time_utc(&self) -> Result<DateTime<Utc>, ScheduleStoreError> {
            self.inner.get_store_time_utc().await
        }

        async fn next_action_time_utc(
            &self,
        ) -> Result<crate::ScheduleStoreActionTime, ScheduleStoreError> {
            self.inner.next_action_time_utc().await
        }

        async fn read_due_refill_candidates(
            &self,
            limit: usize,
        ) -> Result<crate::ScheduleRefillBatch, ScheduleStoreError> {
            self.inner.read_due_refill_candidates(limit).await
        }

        async fn commit_schedule_write(
            &self,
            write: crate::AuthorizedScheduleWrite,
        ) -> Result<crate::ScheduleTransitionCommit, ScheduleStoreError> {
            self.inner.commit_schedule_write(write).await
        }

        async fn get_schedule(
            &self,
            schedule_id: &crate::ScheduleId,
        ) -> Result<Option<crate::Schedule>, ScheduleStoreError> {
            self.inner.get_schedule(schedule_id).await
        }

        async fn list_schedules(
            &self,
            filter: crate::ScheduleFilter,
        ) -> Result<Vec<crate::Schedule>, ScheduleStoreError> {
            self.inner.list_schedules(filter).await
        }

        async fn commit_occurrence_write(
            &self,
            write: crate::AuthorizedOccurrenceWrite,
        ) -> Result<crate::OccurrenceTransitionCommit, ScheduleStoreError> {
            self.inner.commit_occurrence_write(write).await
        }

        async fn commit_occurrence_writes(
            &self,
            writes: Vec<crate::AuthorizedOccurrenceWrite>,
        ) -> Result<Vec<crate::OccurrenceTransitionCommit>, ScheduleStoreError> {
            self.inner.commit_occurrence_writes(writes).await
        }

        async fn commit_schedule_mutation(
            &self,
            schedule: crate::AuthorizedScheduleWrite,
            occurrences: Vec<crate::AuthorizedOccurrenceWrite>,
        ) -> Result<crate::ScheduleMutationCommit, ScheduleStoreError> {
            self.inner
                .commit_schedule_mutation(schedule, occurrences)
                .await
        }

        async fn commit_schedule_refill(
            &self,
            schedule: crate::AuthorizedScheduleWrite,
            occurrences: Vec<crate::AuthorizedOccurrenceWrite>,
            next_refill_at_utc: Option<DateTime<Utc>>,
        ) -> Result<crate::ScheduleMutationCommit, ScheduleStoreError> {
            self.inner
                .commit_schedule_refill(schedule, occurrences, next_refill_at_utc)
                .await
        }

        async fn record_refill_deadline_if_current(
            &self,
            schedule_id: &crate::ScheduleId,
            expected_revision: crate::ScheduleRevision,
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
            occurrence_id: &crate::OccurrenceId,
        ) -> Result<Option<Occurrence>, ScheduleStoreError> {
            self.inner.get_occurrence(occurrence_id).await
        }

        async fn list_occurrences(
            &self,
            filter: crate::OccurrenceFilter,
        ) -> Result<Vec<Occurrence>, ScheduleStoreError> {
            self.inner.list_occurrences(filter).await
        }

        async fn list_receipts(
            &self,
            occurrence_id: &crate::OccurrenceId,
        ) -> Result<Vec<DeliveryReceipt>, ScheduleStoreError> {
            self.inner.list_receipts(occurrence_id).await
        }

        async fn claim_due_occurrences(
            &self,
            lease: &crate::ScheduleExecutorLease,
            request: ClaimDueRequest,
        ) -> Result<crate::ClaimDueResult, ScheduleStoreError> {
            self.inner.claim_due_occurrences(lease, request).await
        }

        async fn renew_occurrence_lease_if_current(
            &self,
            request: crate::RenewOccurrenceLeaseRequest,
        ) -> Result<crate::RenewOccurrenceLeaseResult, ScheduleStoreError> {
            self.inner.renew_occurrence_lease_if_current(request).await
        }

        async fn transition_occurrence_if_current(
            &self,
            occurrence_id: &crate::OccurrenceId,
            expected_attempt: u32,
            expected_claim_token: Option<Uuid>,
            transition: OccurrenceLifecycleInput,
        ) -> Result<Option<crate::OccurrenceTransitionCommit>, ScheduleStoreError> {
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
            occurrence_id: &crate::OccurrenceId,
            expected_attempt: u32,
            expected_claim_token: Option<Uuid>,
            transition: OccurrenceLifecycleInput,
            runtime_outcome: Option<RuntimeDeliveryOutcome>,
        ) -> Result<Option<crate::OccurrenceTransitionCommit>, ScheduleStoreError> {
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

    #[tokio::test]
    async fn memory_store_issues_one_complete_occurrence_transition_commit()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let schedule = service
            .create(CreateScheduleRequest {
                name: Some("transition-commit".to_string()),
                description: None,
                trigger: TriggerSpec::Once {
                    due_at_utc: Utc::now() - Duration::seconds(1),
                },
                target: materialize_on_demand_target("scheduled prompt"),
                misfire_policy: MisfirePolicy::Skip,
                overlap_policy: OverlapPolicy::AllowConcurrent,
                missing_target_policy: MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await?;
        let executor_lease = test_executor_lease(&store).await;
        let claim = store
            .claim_due_occurrences(
                &executor_lease,
                ClaimDueRequest {
                    owner_id: "transition-commit-owner".to_string(),
                    limit: 1,
                    lease_duration: Duration::seconds(30),
                },
            )
            .await?;
        store.release_executor_lease(executor_lease).await?;
        let claimed = claim
            .transitions
            .into_iter()
            .next()
            .ok_or_else(|| ScheduleDomainError::Internal("expected claimed occurrence".into()))?
            .successor()
            .clone();

        let dispatch_commit = store
            .transition_occurrence_if_current(
                &claimed.occurrence_id,
                claimed.attempt_count,
                claimed.claim_token(),
                OccurrenceLifecycleInput::DispatchStarted {
                    correlation_id: Some("transition-commit-correlation".to_string()),
                    at_utc: claim.store_now_utc,
                },
            )
            .await?
            .ok_or_else(|| ScheduleDomainError::Internal("dispatch CAS was stale".into()))?;
        dispatch_commit
            .prior()
            .check_current(Some(&claimed))
            .map_err(ScheduleDomainError::Internal)?;
        assert_eq!(
            dispatch_commit.successor().phase,
            OccurrencePhase::Dispatching
        );
        assert_eq!(
            dispatch_commit.effects(),
            &[OccurrenceLifecycleEffect::DispatchStarted]
        );
        assert!(dispatch_commit.supersession_acks().is_empty());

        let dispatching = dispatch_commit.successor().clone();
        let superseding_revision = crate::ScheduleRevision(schedule.revision.0 + 1);
        let supersede_commit = store
            .transition_occurrence_if_current(
                &dispatching.occurrence_id,
                dispatching.attempt_count,
                dispatching.claim_token(),
                OccurrenceLifecycleInput::Supersede {
                    superseded_by_revision: superseding_revision,
                    at_utc: Utc::now(),
                },
            )
            .await?
            .ok_or_else(|| ScheduleDomainError::Internal("supersession CAS was stale".into()))?;
        supersede_commit
            .prior()
            .check_current(Some(&dispatching))
            .map_err(ScheduleDomainError::Internal)?;
        assert_eq!(
            supersede_commit.successor().phase,
            OccurrencePhase::Superseded
        );
        assert!(supersede_commit.effects().iter().any(|effect| matches!(
            effect,
            OccurrenceLifecycleEffect::OccurrencesSuperseded {
                occurrence_id,
                superseding_revision: revision,
            } if occurrence_id == &dispatching.occurrence_id && *revision == superseding_revision
        )));
        assert_eq!(supersede_commit.supersession_acks().len(), 1);
        assert_eq!(
            supersede_commit.supersession_acks()[0].occurrence_id(),
            &dispatching.occurrence_id
        );

        let stale = store
            .transition_occurrence_if_current(
                &dispatching.occurrence_id,
                dispatching.attempt_count,
                Some(Uuid::now_v7()),
                OccurrenceLifecycleInput::AwaitCompletion { at_utc: Utc::now() },
            )
            .await?;
        assert!(stale.is_none(), "stale CAS must not mint a commit carrier");
        Ok(())
    }

    #[tokio::test]
    async fn target_probe_terminality_comes_from_occurrence_authority()
    -> Result<(), ScheduleDomainError> {
        let cases = [
            (
                TargetProbeOutcome::Busy {
                    detail: Some("target already running".to_string()),
                },
                OverlapPolicy::SkipIfRunning,
                MissingTargetPolicy::MarkMisfired,
                OccurrencePhase::Skipped,
                DeliveryReceiptStage::Skipped,
                OccurrenceFailureClass::TargetBusy,
            ),
            (
                TargetProbeOutcome::Missing {
                    detail: Some("target disappeared".to_string()),
                },
                OverlapPolicy::AllowConcurrent,
                MissingTargetPolicy::Skip,
                OccurrencePhase::Skipped,
                DeliveryReceiptStage::Skipped,
                OccurrenceFailureClass::TargetMissing,
            ),
            (
                TargetProbeOutcome::Missing {
                    detail: Some("target disappeared".to_string()),
                },
                OverlapPolicy::AllowConcurrent,
                MissingTargetPolicy::MarkMisfired,
                OccurrencePhase::Misfired,
                DeliveryReceiptStage::Misfired,
                OccurrenceFailureClass::TargetMissing,
            ),
        ];

        for (
            probe_outcome,
            overlap_policy,
            missing_target_policy,
            expected_phase,
            expected_stage,
            expected_failure_class,
        ) in cases
        {
            let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
            let service = ScheduleService::new(store.clone());
            let schedule = service
                .create(CreateScheduleRequest {
                    name: Some(format!("target-probe-{expected_phase:?}")),
                    description: None,
                    trigger: TriggerSpec::Once {
                        due_at_utc: Utc::now() - Duration::seconds(1),
                    },
                    target: materialize_on_demand_target("scheduled prompt"),
                    misfire_policy: MisfirePolicy::Skip,
                    overlap_policy,
                    missing_target_policy,
                    labels: BTreeMap::new(),
                    planning_horizon_days: Some(1),
                    planning_horizon_occurrences: Some(1),
                })
                .await?;
            let delivery = Arc::new(CompletingDelivery::default());
            let driver = ScheduleDriver::new(
                service.clone(),
                store.clone(),
                Arc::new(StaticProbe(probe_outcome)),
                delivery.clone(),
                "driver-owner",
                ScheduleDriverConfig {
                    claim_limit: 8,
                    lease_duration: Duration::seconds(30),
                },
            );

            let report = driver.tick_once().await?;
            assert_eq!(report.claimed_occurrences, 1);
            assert_eq!(report.terminalized_occurrences, 1);
            assert!(delivery.dispatched_occurrences.lock().await.is_empty());

            let occurrence =
                wait_for_occurrence_phase(&service, &schedule.schedule_id, expected_phase).await?;
            assert_eq!(occurrence.failure_class, Some(expected_failure_class));

            let receipts = store.list_receipts(&occurrence.occurrence_id).await?;
            let last_receipt = receipts.last().ok_or_else(|| {
                ScheduleDomainError::Internal(
                    "target probe terminality should emit a receipt".to_string(),
                )
            })?;
            assert_eq!(last_receipt.stage, expected_stage);
            assert_eq!(last_receipt.failure_class, Some(expected_failure_class));
        }

        Ok(())
    }

    #[tokio::test]
    async fn target_probe_busy_allow_concurrent_continues_to_delivery()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let schedule = service
            .create(CreateScheduleRequest {
                name: Some("target-busy-allowed".into()),
                description: None,
                trigger: TriggerSpec::Once {
                    due_at_utc: Utc::now() - Duration::seconds(1),
                },
                target: materialize_on_demand_target("scheduled prompt"),
                misfire_policy: MisfirePolicy::Skip,
                overlap_policy: OverlapPolicy::AllowConcurrent,
                missing_target_policy: MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await?;
        let delivery = Arc::new(CompletingDelivery::default());
        let driver = ScheduleDriver::new(
            service.clone(),
            store,
            Arc::new(StaticProbe(TargetProbeOutcome::Busy {
                detail: Some("target already running".to_string()),
            })),
            delivery.clone(),
            "driver-owner",
            ScheduleDriverConfig {
                claim_limit: 8,
                lease_duration: Duration::seconds(30),
            },
        );

        driver.tick_once().await?;

        let occurrence =
            wait_for_occurrence_phase(&service, &schedule.schedule_id, OccurrencePhase::Completed)
                .await?;
        assert_eq!(occurrence.failure_class, None);
        assert_eq!(delivery.dispatched_occurrences.lock().await.len(), 1);
        Ok(())
    }

    /// The conditions of a row's host: the one name it registered, the
    /// verdict it answers now and every check it was asked for.
    struct RowConditions {
        verdict: std::sync::Mutex<crate::ScheduleConditionVerdict>,
        checks: std::sync::Mutex<Vec<(String, crate::OccurrenceId)>>,
    }

    const ROW_CONDITION: &str = "business-hours";

    impl RowConditions {
        /// A host that registered [`ROW_CONDITION`] and answers `verdict`,
        /// attached to `service`. The service holds it weakly: the row
        /// keeps what this returns.
        fn attached(
            service: &ScheduleService,
            verdict: crate::ScheduleConditionVerdict,
        ) -> (Arc<Self>, Arc<dyn crate::ScheduleConditionHost>) {
            let conditions = Arc::new(Self {
                verdict: std::sync::Mutex::new(verdict),
                checks: std::sync::Mutex::new(Vec::new()),
            });
            let host: Arc<dyn crate::ScheduleConditionHost> = conditions.clone();
            service.attach_condition_host(&host);
            (conditions, host)
        }

        fn answer(&self, verdict: crate::ScheduleConditionVerdict) {
            *self.verdict.lock().expect("verdict lock") = verdict;
        }

        fn checks(&self) -> Vec<(String, crate::OccurrenceId)> {
            self.checks.lock().expect("checks lock").clone()
        }
    }

    #[async_trait]
    impl crate::ScheduleConditionHost for RowConditions {
        fn is_registered(&self, name: &crate::ScheduleConditionName) -> bool {
            name.as_str() == ROW_CONDITION
        }

        async fn check(
            &self,
            name: &crate::ScheduleConditionName,
            occurrence: &Occurrence,
        ) -> crate::ScheduleConditionVerdict {
            self.checks
                .lock()
                .expect("checks lock")
                .push((name.as_str().to_string(), occurrence.occurrence_id.clone()));
            *self.verdict.lock().expect("verdict lock")
        }
    }

    fn naming_the_condition(name: &str) -> crate::ScheduleDefinitionOptions {
        crate::ScheduleDefinitionOptions::default().with_condition(
            crate::ScheduleConditionChange::Set(crate::ScheduleConditionName::new(name)),
        )
    }

    /// An hourly schedule whose first occurrence is due now, as a create
    /// request: its second occurrence is an hour away.
    fn hourly_request(name: &str) -> CreateScheduleRequest {
        CreateScheduleRequest {
            name: Some(name.into()),
            description: None,
            trigger: TriggerSpec::Interval(crate::IntervalTriggerSpec {
                start_at_utc: Utc::now() - Duration::seconds(1),
                every_seconds: 3600,
                end_at_utc: None,
            }),
            target: materialize_on_demand_target("scheduled prompt"),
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

    fn condition_row_driver(
        service: &ScheduleService,
        store: Arc<dyn ScheduleStore>,
        delivery: &Arc<CompletingDelivery>,
    ) -> ScheduleDriver {
        ScheduleDriver::new(
            service.clone(),
            store,
            Arc::new(ReadyProbe),
            delivery.clone(),
            "driver-owner",
            ScheduleDriverConfig {
                claim_limit: 8,
                lease_duration: Duration::seconds(30),
            },
        )
    }

    /// The first occurrence of `schedule_id` by due time, as the store
    /// holds it now.
    async fn first_due_occurrence(
        service: &ScheduleService,
        schedule_id: &crate::ScheduleId,
    ) -> Result<Occurrence, ScheduleDomainError> {
        let mut occurrences = service.list_occurrences(schedule_id).await?;
        occurrences.sort_by_key(|occurrence| occurrence.due_at_utc);
        Ok(occurrences.remove(0))
    }

    /// A schedule names only a condition its host registered. Without a
    /// live host no condition can be named; with one, the registered name
    /// is taken and read back, and an unregistered, an empty and an
    /// over-long name are refused as an invalid schedule on a create and
    /// on an update, which leaves the schedule's condition as it was. A
    /// change of the condition is no redefinition, and clearing it leaves
    /// the schedule unconditional.
    #[tokio::test]
    async fn a_write_names_only_a_condition_its_host_registered() -> Result<(), ScheduleDomainError>
    {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store);
        let refused_for_its_condition = |result: &Result<crate::Schedule, ScheduleDomainError>| {
            matches!(
                result,
                Err(ScheduleDomainError::InvalidSchedule(reason)) if reason.contains("condition")
            )
        };

        let without_a_host = service
            .create_with_options(
                hourly_request("no-host"),
                &naming_the_condition(ROW_CONDITION),
            )
            .await;
        assert!(
            refused_for_its_condition(&without_a_host),
            "no host registers conditions here, so none can be named: {without_a_host:?}"
        );

        let (conditions, host) =
            RowConditions::attached(&service, crate::ScheduleConditionVerdict::Met);
        let created = service
            .create_with_options(
                hourly_request("registered"),
                &naming_the_condition(ROW_CONDITION),
            )
            .await?;
        assert_eq!(
            created
                .condition()
                .map(crate::ScheduleConditionName::as_str),
            Some(ROW_CONDITION)
        );
        let over_long = "n".repeat(crate::SCHEDULE_CONDITION_NAME_MAX_BYTES + 1);
        for refused_name in ["after-hours", "", over_long.as_str()] {
            let on_create = service
                .create_with_options(
                    hourly_request("refused"),
                    &naming_the_condition(refused_name),
                )
                .await;
            assert!(
                refused_for_its_condition(&on_create),
                "a create that names {refused_name:?} is refused: {on_create:?}"
            );
            let on_update = service
                .update_with_options(
                    &created.schedule_id,
                    UpdateScheduleRequest::default(),
                    &naming_the_condition(refused_name),
                )
                .await;
            assert!(
                refused_for_its_condition(&on_update),
                "an update that names {refused_name:?} is refused: {on_update:?}"
            );
        }
        let kept = service
            .update(
                &created.schedule_id,
                UpdateScheduleRequest {
                    name: Some("renamed".into()),
                    ..UpdateScheduleRequest::default()
                },
            )
            .await?;
        assert_eq!(
            kept.condition().map(crate::ScheduleConditionName::as_str),
            Some(ROW_CONDITION),
            "refused updates and an update that names none keep the condition"
        );
        let cleared = service
            .update_with_options(
                &created.schedule_id,
                UpdateScheduleRequest::default(),
                &crate::ScheduleDefinitionOptions::default()
                    .with_condition(crate::ScheduleConditionChange::Clear),
            )
            .await?;
        assert_eq!(cleared.condition(), None);
        assert_eq!(
            cleared.revision, created.revision,
            "a change of the condition is no redefinition"
        );

        // The host goes away: its conditions go with it.
        drop(host);
        drop(conditions);
        let after_the_host = service
            .create_with_options(
                hourly_request("host-gone"),
                &naming_the_condition(ROW_CONDITION),
            )
            .await;
        assert!(
            refused_for_its_condition(&after_the_host),
            "a host that is gone registers nothing: {after_the_host:?}"
        );
        assert_eq!(
            service.list().await?.len(),
            1,
            "a refused create stores no schedule"
        );
        Ok(())
    }

    /// An occurrence whose schedule's condition is not met when it is
    /// delivered ends skipped and never fires: no dispatch starts and the
    /// delivery seam is not called. The skip is typed (the occurrence says
    /// its condition was not met and carries no failure class), it has its
    /// skip receipt, the host was asked once and by the schedule's own
    /// condition, and the schedule's next occurrence stays planned.
    #[tokio::test]
    async fn an_occurrence_whose_condition_is_not_met_ends_skipped_and_never_fires()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let (conditions, _host) =
            RowConditions::attached(&service, crate::ScheduleConditionVerdict::NotMet);
        let schedule = service
            .create_with_options(
                hourly_request("not-met"),
                &naming_the_condition(ROW_CONDITION),
            )
            .await?;
        let due = first_due_occurrence(&service, &schedule.schedule_id).await?;
        let delivery = Arc::new(CompletingDelivery::default());
        let driver = condition_row_driver(&service, store.clone(), &delivery);

        driver.tick_once().await?;

        let skipped = first_due_occurrence(&service, &schedule.schedule_id).await?;
        assert_eq!(skipped.occurrence_id, due.occurrence_id);
        assert_eq!(skipped.phase, OccurrencePhase::Skipped);
        assert!(
            skipped.condition_not_met(),
            "the occurrence says its condition was why it was skipped"
        );
        assert_eq!(skipped.failure_class, None, "nothing failed");
        assert_eq!(skipped.dispatched_at_utc, None, "no dispatch started");
        assert!(
            delivery.dispatched_occurrences.lock().await.is_empty(),
            "the occurrence never fires"
        );
        let receipts = store.list_receipts(&skipped.occurrence_id).await?;
        assert_eq!(
            receipts
                .iter()
                .map(|receipt| (receipt.stage, receipt.failure_class))
                .collect::<Vec<_>>(),
            vec![(DeliveryReceiptStage::Skipped, None)],
            "the skip has its one receipt, with no failure class"
        );
        assert!(
            receipts[0]
                .detail
                .as_deref()
                .is_some_and(|detail| detail.contains(ROW_CONDITION)),
            "the receipt names the condition: {:?}",
            receipts[0].detail
        );
        assert_eq!(
            conditions.checks(),
            vec![(ROW_CONDITION.to_string(), skipped.occurrence_id.clone())],
            "the host was asked once, for the schedule's condition and this occurrence"
        );
        let occurrences = service.list_occurrences(&schedule.schedule_id).await?;
        assert!(
            occurrences.iter().any(|occurrence| {
                occurrence.phase == OccurrencePhase::Pending
                    && occurrence.due_at_utc > skipped.due_at_utc
            }),
            "the schedule's next occurrence stays planned"
        );
        Ok(())
    }

    /// An occurrence whose schedule's condition is met fires as an
    /// unconditional one does: the host is asked once, the delivery is
    /// made once and the occurrence completes with no condition recorded.
    #[tokio::test]
    async fn an_occurrence_whose_condition_is_met_fires() -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let (conditions, _host) =
            RowConditions::attached(&service, crate::ScheduleConditionVerdict::Met);
        let schedule = service
            .create_with_options(hourly_request("met"), &naming_the_condition(ROW_CONDITION))
            .await?;
        let delivery = Arc::new(CompletingDelivery::default());
        let driver = condition_row_driver(&service, store, &delivery);

        driver.tick_once().await?;

        let completed =
            wait_for_occurrence_phase(&service, &schedule.schedule_id, OccurrencePhase::Completed)
                .await?;
        assert!(!completed.condition_not_met());
        assert_eq!(
            *delivery.dispatched_occurrences.lock().await,
            vec![completed.occurrence_id.clone()]
        );
        assert_eq!(
            conditions.checks(),
            vec![(ROW_CONDITION.to_string(), completed.occurrence_id.clone())]
        );
        Ok(())
    }

    /// A redelivery of a recorded dispatch is not judged again. The
    /// condition was the first dispatch's to pass: once a dispatch start is
    /// recorded, a later executor that takes the occurrence over delivers
    /// it under its recorded identity without asking the host, also when
    /// the host would now answer that the condition is not met.
    #[tokio::test]
    async fn a_redelivery_of_a_recorded_dispatch_is_not_judged_again()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let (conditions, _host) =
            RowConditions::attached(&service, crate::ScheduleConditionVerdict::NotMet);
        let schedule = service
            .create_with_options(
                hourly_request("judged-once"),
                &naming_the_condition(ROW_CONDITION),
            )
            .await?;
        // Another process claimed the occurrence and recorded its dispatch
        // start, then died: its short lease runs out.
        let recorded =
            claim_and_start_dispatch_without_waiter(&store, Duration::milliseconds(25)).await?;
        assert_eq!(recorded.schedule_id, schedule.schedule_id);
        assert!(recorded.dispatched_at_utc.is_some());
        sleep(std::time::Duration::from_millis(35)).await;

        let delivery = Arc::new(CompletingDelivery::default());
        let driver = condition_row_driver(&service, store, &delivery);
        driver.tick_once().await?;
        assert_eq!(
            conditions.checks(),
            Vec::new(),
            "the host is not asked for a dispatch that was recorded"
        );

        let completed =
            wait_for_occurrence_phase(&service, &schedule.schedule_id, OccurrencePhase::Completed)
                .await?;
        assert_eq!(completed.occurrence_id, recorded.occurrence_id);
        assert_eq!(
            completed.attempt_count, 2,
            "the second attempt delivered it"
        );
        assert!(!completed.condition_not_met());
        assert_eq!(
            *delivery.dispatched_occurrences.lock().await,
            vec![recorded.occurrence_id.clone()],
            "the recorded dispatch is delivered"
        );
        assert_eq!(
            conditions.checks(),
            Vec::new(),
            "and the host was not asked afterwards either"
        );
        Ok(())
    }

    /// The control for the row above: a second attempt whose first one
    /// recorded no dispatch is judged. The first attempt's claim was given
    /// back because the host could not tell; the second asks again, and
    /// the verdict it gets then decides.
    #[tokio::test]
    async fn a_second_attempt_with_no_recorded_dispatch_is_judged()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let (conditions, _host) =
            RowConditions::attached(&service, crate::ScheduleConditionVerdict::Unavailable);
        let schedule = service
            .create_with_options(
                hourly_request("judged-at-the-second-attempt"),
                &naming_the_condition(ROW_CONDITION),
            )
            .await?;
        let due = first_due_occurrence(&service, &schedule.schedule_id).await?;
        let delivery = Arc::new(CompletingDelivery::default());
        let driver = condition_row_driver(&service, store, &delivery);

        let not_told = driver.tick_once().await;
        assert!(not_told.is_err(), "the first attempt could not be judged");
        conditions.answer(crate::ScheduleConditionVerdict::NotMet);
        driver.tick_once().await?;

        let skipped = first_due_occurrence(&service, &schedule.schedule_id).await?;
        assert_eq!(skipped.occurrence_id, due.occurrence_id);
        assert_eq!(skipped.attempt_count, 2, "it is the second attempt");
        assert_eq!(skipped.phase, OccurrencePhase::Skipped);
        assert!(skipped.condition_not_met());
        assert!(delivery.dispatched_occurrences.lock().await.is_empty());
        assert_eq!(
            conditions.checks(),
            vec![
                (ROW_CONDITION.to_string(), due.occurrence_id.clone()),
                (ROW_CONDITION.to_string(), due.occurrence_id.clone()),
            ],
            "the host is asked at each attempt"
        );
        Ok(())
    }

    /// Receipts that cannot be read at a second attempt are a fault before
    /// the dispatch start. The attempt cannot tell whether an earlier one
    /// recorded a dispatch, so it neither asks the host nor fires: the tick
    /// reports the store's fault and the claim is given back. The next
    /// attempt reads them, finds no recorded dispatch, asks the host and
    /// fires on its verdict.
    ///
    /// The give-back reads the receipts too. This row's store fails one
    /// read, so the give-back's own read succeeds. A store whose read fails
    /// both times sends no release, and the claim lapses with its lease
    /// (`a_failed_receipt_read_sends_no_release_and_leaves_the_claim_to_its_lease`);
    /// nothing fires in either case.
    #[tokio::test]
    async fn receipts_that_cannot_be_read_at_a_second_attempt_fire_nothing()
    -> Result<(), ScheduleDomainError> {
        let inner: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::new());
        let store = Arc::new(ReplyLossStore::new(Arc::clone(&inner)));
        let service = ScheduleService::new(store.clone());
        let (conditions, _host) =
            RowConditions::attached(&service, crate::ScheduleConditionVerdict::Unavailable);
        let schedule = service
            .create_with_options(
                hourly_request("receipts-unread"),
                &naming_the_condition(ROW_CONDITION),
            )
            .await?;
        let due = first_due_occurrence(&service, &schedule.schedule_id).await?;
        let delivery = Arc::new(CompletingDelivery::default());
        let driver = condition_row_driver(&service, store.clone(), &delivery);

        // The first attempt: the host cannot tell, the claim is given back.
        assert!(driver.tick_once().await.is_err());
        assert_eq!(conditions.checks().len(), 1);

        // The second attempt: the host would answer met, but the receipts
        // cannot be read.
        conditions.answer(crate::ScheduleConditionVerdict::Met);
        store.fail_next_receipt_read.store(true, Ordering::SeqCst);
        let unread = driver.tick_once().await;
        assert!(
            matches!(&unread, Err(error) if !error.to_string().contains(ROW_CONDITION)),
            "the tick reports the store's fault, not a verdict: {unread:?}"
        );
        assert!(
            !store.fail_next_receipt_read.load(Ordering::SeqCst),
            "the second attempt read the receipts"
        );
        assert_eq!(
            conditions.checks().len(),
            1,
            "the host is not asked by an attempt that cannot read the receipts"
        );
        assert!(delivery.dispatched_occurrences.lock().await.is_empty());
        let given_back = first_due_occurrence(&service, &schedule.schedule_id).await?;
        assert_eq!(given_back.occurrence_id, due.occurrence_id);
        assert_eq!(
            (
                given_back.phase,
                given_back.claimed_by.clone(),
                given_back.attempt_count
            ),
            (OccurrencePhase::Pending, None, 2),
            "the second attempt's claim is given back"
        );
        assert!(!given_back.condition_not_met());

        // The third attempt reads them and is judged.
        driver.tick_once().await?;
        let completed =
            wait_for_occurrence_phase(&service, &schedule.schedule_id, OccurrencePhase::Completed)
                .await?;
        assert_eq!(completed.occurrence_id, due.occurrence_id);
        assert_eq!(conditions.checks().len(), 2);
        assert_eq!(delivery.dispatched_occurrences.lock().await.len(), 1);
        Ok(())
    }

    /// An occurrence that ended skipped because its schedule's condition was
    /// not met says so in the tools' answer; one that fired does not hold
    /// the key.
    #[tokio::test]
    async fn the_tools_answer_which_occurrence_its_condition_skipped()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let (conditions, _host) =
            RowConditions::attached(&service, crate::ScheduleConditionVerdict::NotMet);
        let skipped_schedule = service
            .create_with_options(
                hourly_request("not-met"),
                &naming_the_condition(ROW_CONDITION),
            )
            .await?;
        let delivery = Arc::new(CompletingDelivery::default());
        let driver = condition_row_driver(&service, store, &delivery);
        driver.tick_once().await?;
        conditions.answer(crate::ScheduleConditionVerdict::Met);
        let fired_schedule = service
            .create_with_options(hourly_request("met"), &naming_the_condition(ROW_CONDITION))
            .await?;
        driver.tick_once().await?;
        wait_for_occurrence_phase(
            &service,
            &fired_schedule.schedule_id,
            OccurrencePhase::Completed,
        )
        .await?;

        let first_row = |answer: serde_json::Value| -> serde_json::Value {
            let mut rows = answer["occurrences"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            rows.sort_by_key(|row| row["due_at_utc"].as_str().map(str::to_string));
            rows.into_iter().next().unwrap_or_default()
        };
        let answer_for = |schedule_id: &crate::ScheduleId| {
            let service = service.clone();
            let arguments = serde_json::json!({ "schedule_id": schedule_id, "view": "full" });
            async move {
                crate::handle_schedule_tools_call(
                    &service,
                    "meerkat_schedule_occurrences",
                    &arguments,
                )
                .await
                .map_err(|error| ScheduleDomainError::Internal(format!("{error:?}")))
            }
        };
        let skipped = first_row(answer_for(&skipped_schedule.schedule_id).await?);
        assert_eq!(skipped["phase"], "skipped", "{skipped}");
        assert_eq!(skipped["condition_not_met"], true, "{skipped}");
        let fired = first_row(answer_for(&fired_schedule.schedule_id).await?);
        assert_eq!(fired["phase"], "completed", "{fired}");
        assert!(fired.get("condition_not_met").is_none(), "{fired}");
        Ok(())
    }

    /// A condition that cannot be checked fires nothing. While the host
    /// answers that it cannot tell, and while no host is alive at all, the
    /// occurrence is not delivered, the tick reports why, and the claim is
    /// given back so the occurrence is pending again inside its window.
    /// Once the host answers met, the same occurrence fires.
    #[tokio::test]
    async fn a_condition_that_cannot_be_checked_fires_nothing_and_gives_the_claim_back()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let (conditions, host) =
            RowConditions::attached(&service, crate::ScheduleConditionVerdict::Unavailable);
        let schedule = service
            .create_with_options(
                hourly_request("cannot-tell"),
                &naming_the_condition(ROW_CONDITION),
            )
            .await?;
        let due = first_due_occurrence(&service, &schedule.schedule_id).await?;
        let delivery = Arc::new(CompletingDelivery::default());
        let driver = condition_row_driver(&service, store, &delivery);

        let not_told = driver.tick_once().await;
        assert!(
            matches!(&not_told, Err(error) if error.to_string().contains(ROW_CONDITION)),
            "the tick reports that the condition could not be checked: {not_told:?}"
        );
        let given_back = first_due_occurrence(&service, &schedule.schedule_id).await?;
        assert_eq!(given_back.occurrence_id, due.occurrence_id);
        assert_eq!(
            (given_back.phase, given_back.claimed_by.clone()),
            (OccurrencePhase::Pending, None),
            "the claim is given back"
        );
        assert!(!given_back.condition_not_met());
        assert!(delivery.dispatched_occurrences.lock().await.is_empty());

        // No live host at all: the same.
        drop(host);
        let conditions_weak = Arc::downgrade(&conditions);
        drop(conditions);
        assert!(conditions_weak.upgrade().is_none(), "the host is gone");
        let no_host = driver.tick_once().await;
        assert!(
            matches!(&no_host, Err(error) if error.to_string().contains(ROW_CONDITION)),
            "the tick reports that no host answers for the condition: {no_host:?}"
        );
        assert_eq!(
            first_due_occurrence(&service, &schedule.schedule_id)
                .await?
                .phase,
            OccurrencePhase::Pending
        );
        assert!(delivery.dispatched_occurrences.lock().await.is_empty());

        // A host that answers met: the occurrence fires.
        let (_conditions, _host) =
            RowConditions::attached(&service, crate::ScheduleConditionVerdict::Met);
        driver.tick_once().await?;
        let completed =
            wait_for_occurrence_phase(&service, &schedule.schedule_id, OccurrencePhase::Completed)
                .await?;
        assert_eq!(completed.occurrence_id, due.occurrence_id);
        assert_eq!(delivery.dispatched_occurrences.lock().await.len(), 1);
        Ok(())
    }

    /// A store that does not implement the skip for a condition never
    /// fires a conditional occurrence. The driver cannot record that the
    /// condition was not met, so it delivers nothing, reports the store's
    /// refusal and gives the claim back. A verdict of met needs no such
    /// write, so an occurrence whose condition is met still fires there.
    #[tokio::test]
    async fn a_store_without_the_condition_skip_never_fires_a_conditional_occurrence()
    -> Result<(), ScheduleDomainError> {
        let inner = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        // Everything is the inner store's except the one provided method,
        // which this wrapper leaves at the trait's default.
        let store = Arc::new(ReplyLossStore::new(Arc::clone(&inner))) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let (conditions, _host) =
            RowConditions::attached(&service, crate::ScheduleConditionVerdict::NotMet);
        let conditional = service
            .create_with_options(
                hourly_request("on-an-older-store"),
                &naming_the_condition(ROW_CONDITION),
            )
            .await?;
        let delivery = Arc::new(CompletingDelivery::default());
        let driver = condition_row_driver(&service, store, &delivery);

        let refused = driver.tick_once().await;
        assert!(
            matches!(
                &refused,
                Err(ScheduleDomainError::Store(
                    crate::ScheduleStoreError::UnsupportedBackend { .. }
                ))
            ),
            "the tick reports the store's refusal: {refused:?}"
        );
        let given_back = first_due_occurrence(&service, &conditional.schedule_id).await?;
        assert_eq!(
            (given_back.phase, given_back.claimed_by.clone()),
            (OccurrencePhase::Pending, None),
            "the occurrence is neither fired nor ended, and its claim is given back"
        );
        assert!(delivery.dispatched_occurrences.lock().await.is_empty());
        assert_eq!(conditions.checks().len(), 1, "the host was asked");

        // Met needs no write of the store's: such an occurrence fires.
        conditions.answer(crate::ScheduleConditionVerdict::Met);
        driver.tick_once().await?;
        wait_for_occurrence_phase(
            &service,
            &conditional.schedule_id,
            OccurrencePhase::Completed,
        )
        .await?;
        assert_eq!(delivery.dispatched_occurrences.lock().await.len(), 1);
        Ok(())
    }

    /// The host of a row that is told of expiries: every telling it was
    /// asked to take, and whether it takes them now.
    struct RowExpiryHost {
        takes: std::sync::Mutex<bool>,
        asked: std::sync::Mutex<Vec<crate::ScheduleId>>,
    }

    impl RowExpiryHost {
        /// A host attached to `service` that takes a telling, or not. The
        /// service holds it weakly: the row keeps what this returns.
        fn attached(
            service: &ScheduleService,
            takes: bool,
        ) -> (Arc<Self>, Arc<dyn crate::ScheduleExpiryHost>) {
            let row_host = Arc::new(Self {
                takes: std::sync::Mutex::new(takes),
                asked: std::sync::Mutex::new(Vec::new()),
            });
            let host: Arc<dyn crate::ScheduleExpiryHost> = row_host.clone();
            service.attach_expiry_host(&host);
            (row_host, host)
        }

        fn take_from_now_on(&self) {
            *self.takes.lock().expect("takes lock") = true;
        }

        fn asked(&self) -> Vec<crate::ScheduleId> {
            self.asked.lock().expect("asked lock").clone()
        }
    }

    #[async_trait]
    impl crate::ScheduleExpiryHost for RowExpiryHost {
        async fn schedule_expired(
            &self,
            schedule: &crate::Schedule,
        ) -> Result<(), crate::ScheduleExpiryNotTold> {
            self.asked
                .lock()
                .expect("asked lock")
                .push(schedule.schedule_id.clone());
            if *self.takes.lock().expect("takes lock") {
                Ok(())
            } else {
                Err(crate::ScheduleExpiryNotTold::new(
                    "the host's fallback target cannot be woken now",
                ))
            }
        }
    }

    /// The new interval has two due times. Only the earlier one needs a
    /// delivery because the final one already fired under the old revision.
    async fn check_revised_fired_tail(expires: bool) -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let (host, _attached) = RowExpiryHost::attached(&service, true);
        let delivery = Arc::new(CompletingDelivery::default());
        let driver = condition_row_driver(&service, store.clone(), &delivery);
        let due_at_utc = DateTime::<Utc>::from_timestamp_millis(
            (store.get_store_time_utc().await? - Duration::seconds(1)).timestamp_millis(),
        )
        .expect("a millisecond timestamp");
        let created = service
            .create(CreateScheduleRequest {
                trigger: TriggerSpec::Once { due_at_utc },
                ..every_ten_seconds_request()
            })
            .await?;
        let id = &created.schedule_id;
        assert_eq!(driver.tick_once().await?.claimed_occurrences, 1);
        wait_for_occurrence_phase(&service, id, OccurrencePhase::Completed).await?;

        let earlier = due_at_utc - Duration::seconds(10);
        let mut options = crate::ScheduleDefinitionOptions::default();
        if expires {
            options = options.with_expiry(crate::ScheduleExpiryChange::Set(due_at_utc));
        }
        let revised = service
            .update_with_options(
                id,
                UpdateScheduleRequest {
                    trigger: Some(TriggerSpec::Interval(IntervalTriggerSpec {
                        start_at_utc: earlier,
                        every_seconds: 10,
                        end_at_utc: Some(due_at_utc),
                    })),
                    ..UpdateScheduleRequest::default()
                },
                &options,
            )
            .await?;
        assert_eq!(revised.planning_cursor_utc, Some(earlier));
        let tick = driver.tick_once().await?;
        assert!(tick.refill_faults.is_empty(), "{tick:?}");
        assert_eq!(tick.claimed_occurrences, 1, "{tick:?}");
        // Wait for the new occurrence itself. The old one is already terminal.
        tokio::time::timeout(FACT_WAIT, async {
            while first_due_occurrence(&service, id).await?.phase != OccurrencePhase::Completed {
                sleep(FACT_POLL).await;
            }
            Ok::<_, ScheduleDomainError>(())
        })
        .await
        .expect("the earlier occurrence completes")?;

        // A refill can record the end, a second can tell the host, and
        // another visit must neither dispatch again nor repeat the telling.
        for _ in 0..3 {
            let tick = driver.tick_once().await?;
            assert!(tick.refill_faults.is_empty(), "{tick:?}");
            assert_eq!(tick.claimed_occurrences, 0, "{tick:?}");
        }
        let schedule = service.get(id).await?;
        let end = schedule.ended().expect("no more due times need planning");
        if expires {
            assert_eq!(end.reason, crate::ScheduleEndReason::Expired);
            assert_eq!(host.asked(), [id.clone()]);
            assert!(schedule.expiry_told());
        } else {
            assert_eq!(end.reason, crate::ScheduleEndReason::Spent);
            assert!(host.asked().is_empty());
        }
        for due in [earlier, due_at_utc] {
            assert_eq!(
                occurrences_and_deliveries_of(&service, id, due, &delivery.dispatched_occurrences)
                    .await,
                (1, 1)
            );
        }
        assert_eq!(store.next_action_time_utc().await?.next_action_at_utc, None);
        Ok(())
    }

    #[tokio::test]
    async fn revised_fired_tail_is_spent_after_the_earlier_delivery()
    -> Result<(), ScheduleDomainError> {
        check_revised_fired_tail(false).await
    }

    #[tokio::test]
    async fn revised_fired_tail_expires_and_tells_its_host_once() -> Result<(), ScheduleDomainError>
    {
        check_revised_fired_tail(true).await
    }

    /// A watch: an hourly schedule whose first due time is an hour away and
    /// whose expiry is a moment away, so it expires with nothing fired.
    async fn expiring_watch(
        service: &ScheduleService,
        name: &str,
        options: crate::ScheduleDefinitionOptions,
    ) -> Result<crate::Schedule, ScheduleDomainError> {
        let now_utc = Utc::now();
        let mut request = hourly_request(name);
        request.trigger = TriggerSpec::Interval(crate::IntervalTriggerSpec {
            start_at_utc: now_utc + Duration::seconds(3600),
            every_seconds: 3600,
            end_at_utc: None,
        });
        service
            .create_with_options(
                request,
                &options.with_expiry(crate::ScheduleExpiryChange::Set(
                    now_utc + Duration::milliseconds(60),
                )),
            )
            .await
    }

    async fn until_the_expiry_has_passed() {
        sleep(std::time::Duration::from_millis(150)).await;
    }

    fn naming_the_successor(successor: &crate::ScheduleId) -> crate::ScheduleDefinitionOptions {
        crate::ScheduleDefinitionOptions::default()
            .with_successor(crate::ScheduleSuccessorChange::Set(successor.clone()))
    }

    /// An expired watch that names a successor answers it in its end and
    /// tells nobody: its host is asked for nothing at the visit that
    /// records the expiry and at later ones, no telling is recorded, and
    /// the successor is as it was.
    #[tokio::test]
    async fn an_expired_watch_that_names_a_successor_answers_it_and_tells_nobody()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let (row_host, _host) = RowExpiryHost::attached(&service, true);
        let successor = service.create(hourly_request("successor")).await?;
        let watch = expiring_watch(
            &service,
            "watch-with-a-successor",
            naming_the_successor(&successor.schedule_id),
        )
        .await?;
        assert_eq!(watch.successor(), Some(&successor.schedule_id));
        assert_eq!(watch.ended(), None);
        let delivery = Arc::new(CompletingDelivery::default());
        let driver = condition_row_driver(&service, store, &delivery);

        until_the_expiry_has_passed().await;
        for _visit in 0..3 {
            driver.tick_once().await?;
        }

        let expired = service.get(&watch.schedule_id).await?;
        let end = expired.ended().expect("the watch ended");
        assert_eq!(end.reason, crate::ScheduleEndReason::Expired);
        assert_eq!(
            end.successor.as_ref(),
            Some(&successor.schedule_id),
            "the end answers the successor the watch names"
        );
        assert!(row_host.asked().is_empty(), "nobody is told");
        assert!(!expired.expiry_told());
        let successor_now = service.get(&successor.schedule_id).await?;
        assert_eq!(
            (
                successor_now.phase,
                successor_now.revision,
                successor_now.ended()
            ),
            (successor.phase, successor.revision, None),
            "naming a successor changes nothing on it"
        );
        Ok(())
    }

    /// An expired watch that names no successor tells its host once: the
    /// host is asked for that schedule, the schedule authority records the
    /// telling, and later visits ask no more.
    #[tokio::test]
    async fn an_expired_watch_that_names_no_successor_tells_its_host_once()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let (row_host, _host) = RowExpiryHost::attached(&service, true);
        let watch = expiring_watch(
            &service,
            "watch",
            crate::ScheduleDefinitionOptions::default(),
        )
        .await?;
        let delivery = Arc::new(CompletingDelivery::default());
        let driver = condition_row_driver(&service, store, &delivery);

        until_the_expiry_has_passed().await;
        for _visit in 0..4 {
            driver.tick_once().await?;
        }

        let expired = service.get(&watch.schedule_id).await?;
        let end = expired.ended().expect("the watch ended");
        assert_eq!(end.reason, crate::ScheduleEndReason::Expired);
        assert_eq!(end.successor, None);
        assert_eq!(
            row_host.asked(),
            vec![watch.schedule_id.clone()],
            "the host is told once, of this schedule"
        );
        assert!(expired.expiry_told(), "the telling is recorded");
        Ok(())
    }

    /// With no host attached for expiries (what every stock host is), an
    /// expired watch that names no successor is recorded as ended and
    /// nobody is told: the telling stays unrecorded, and the expiry's write
    /// keeps no visit for it, so nothing visits the schedule again.
    #[tokio::test]
    async fn an_expired_watch_with_no_host_attached_is_recorded_and_tells_nobody()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        assert!(service.expiry_host().is_none(), "no host is attached");
        let watch = expiring_watch(
            &service,
            "watch",
            crate::ScheduleDefinitionOptions::default(),
        )
        .await?;
        let delivery = Arc::new(CompletingDelivery::default());
        let driver = condition_row_driver(&service, store.clone(), &delivery);

        until_the_expiry_has_passed().await;
        for _visit in 0..3 {
            driver.tick_once().await?;
        }

        let expired = service.get(&watch.schedule_id).await?;
        let end = expired.ended().expect("the watch ended");
        assert_eq!(end.reason, crate::ScheduleEndReason::Expired);
        assert_eq!(end.successor, None);
        assert!(!expired.expiry_told(), "nobody was told");
        let next = store.next_action_time_utc().await?;
        assert_eq!(
            next.next_action_at_utc, None,
            "no visit is kept for a telling nobody can take: {next:?}"
        );
        assert!(delivery.dispatched_occurrences.lock().await.is_empty());
        Ok(())
    }

    /// A telling that did not happen is made at a later visit. The expiry
    /// is committed and the process ends before its host was told: a new
    /// service over the same store, with its own host, is offered the
    /// schedule again by the store and tells that host, once.
    #[tokio::test]
    async fn an_expiry_recorded_before_a_restart_is_told_at_the_next_visit()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let first = ScheduleService::new(store.clone());
        let (first_host, first_attached) = RowExpiryHost::attached(&first, true);
        let watch =
            expiring_watch(&first, "watch", crate::ScheduleDefinitionOptions::default()).await?;
        until_the_expiry_has_passed().await;
        // The visit that records the expiry; the process ends there.
        first.refill_horizon(&watch.schedule_id).await?;
        let recorded = first.get(&watch.schedule_id).await?;
        assert!(recorded.ended().is_some(), "the expiry is recorded");
        assert!(!recorded.expiry_told());
        assert!(
            first_host.asked().is_empty(),
            "the telling is a later visit's, not the expiry's own write"
        );
        drop(first_attached);
        drop(first_host);
        drop(first);

        let second = ScheduleService::new(store.clone());
        let (second_host, _attached) = RowExpiryHost::attached(&second, true);
        let delivery = Arc::new(CompletingDelivery::default());
        let driver = condition_row_driver(&second, store, &delivery);
        for _visit in 0..3 {
            driver.tick_once().await?;
        }

        assert_eq!(
            second_host.asked(),
            vec![watch.schedule_id.clone()],
            "the store offered the schedule again and its host was told once"
        );
        assert!(second.get(&watch.schedule_id).await?.expiry_told());
        Ok(())
    }

    /// A host that does not take the telling leaves it owed: nothing is
    /// recorded, the schedule's next visit lies ahead and not at once, and
    /// a later visit at which the host takes it records it.
    #[tokio::test]
    async fn a_telling_the_host_did_not_take_stays_owed_and_is_asked_again_later()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let (row_host, _host) = RowExpiryHost::attached(&service, false);
        let watch = expiring_watch(
            &service,
            "watch",
            crate::ScheduleDefinitionOptions::default(),
        )
        .await?;
        let delivery = Arc::new(CompletingDelivery::default());
        let driver = condition_row_driver(&service, store.clone(), &delivery);

        until_the_expiry_has_passed().await;
        for _visit in 0..3 {
            driver.tick_once().await?;
        }

        assert_eq!(
            row_host.asked(),
            vec![watch.schedule_id.clone()],
            "the host was asked once and the ticks that followed did not ask again at once"
        );
        assert!(!service.get(&watch.schedule_id).await?.expiry_told());
        let next = store.next_action_time_utc().await?;
        assert!(
            next.next_action_at_utc
                .is_some_and(|at_utc| at_utc > next.store_now_utc),
            "the telling stays owed under a visit that lies ahead: {next:?}"
        );

        // A later visit, at which the host takes the telling.
        row_host.take_from_now_on();
        service.refill_horizon(&watch.schedule_id).await?;
        assert_eq!(row_host.asked().len(), 2);
        assert!(service.get(&watch.schedule_id).await?.expiry_told());
        Ok(())
    }

    /// A successor is a schedule the same store holds, and not the schedule
    /// itself. A create and an update that name an id no schedule holds, a
    /// deleted schedule or the schedule itself are refused as an invalid
    /// schedule and leave the name as it was; a named successor is read
    /// back, naming it is no redefinition, and clearing it removes it.
    #[tokio::test]
    async fn a_write_names_only_a_stored_schedule_as_its_successor()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store);
        let refused_for_its_successor = |result: &Result<crate::Schedule, ScheduleDomainError>| {
            matches!(
                result,
                Err(ScheduleDomainError::InvalidSchedule(reason)) if reason.contains("successor")
            )
        };
        let successor = service.create(hourly_request("successor")).await?;
        let deleted = service.create(hourly_request("deleted")).await?;
        service.delete(&deleted.schedule_id).await?;
        let watch = service.create(hourly_request("watch")).await?;

        for (what, named) in [
            ("an id no schedule holds", crate::ScheduleId::new()),
            ("a deleted schedule", deleted.schedule_id.clone()),
        ] {
            let on_create = service
                .create_with_options(hourly_request("refused"), &naming_the_successor(&named))
                .await;
            assert!(
                refused_for_its_successor(&on_create),
                "a create that names {what} is refused: {on_create:?}"
            );
            let on_update = service
                .update_with_options(
                    &watch.schedule_id,
                    UpdateScheduleRequest::default(),
                    &naming_the_successor(&named),
                )
                .await;
            assert!(
                refused_for_its_successor(&on_update),
                "an update that names {what} is refused: {on_update:?}"
            );
        }
        let itself = service
            .update_with_options(
                &watch.schedule_id,
                UpdateScheduleRequest::default(),
                &naming_the_successor(&watch.schedule_id),
            )
            .await;
        assert!(
            refused_for_its_successor(&itself),
            "a schedule is not its own successor: {itself:?}"
        );
        assert_eq!(service.get(&watch.schedule_id).await?.successor(), None);

        let named = service
            .update_with_options(
                &watch.schedule_id,
                UpdateScheduleRequest::default(),
                &naming_the_successor(&successor.schedule_id),
            )
            .await?;
        assert_eq!(named.successor(), Some(&successor.schedule_id));
        assert_eq!(
            named.revision, watch.revision,
            "naming a successor is no redefinition"
        );
        let cleared = service
            .update_with_options(
                &watch.schedule_id,
                UpdateScheduleRequest::default(),
                &crate::ScheduleDefinitionOptions::default()
                    .with_successor(crate::ScheduleSuccessorChange::Clear),
            )
            .await?;
        assert_eq!(cleared.successor(), None);
        Ok(())
    }

    /// Downstream-ask regression (schedule runaway): a one-shot whose occurrence
    /// went terminal (misfired here) must never regenerate. Pre-fix, the
    /// ns-precision due compared against the ms-precision machine cursor
    /// re-yielded the same due every tick (~1/sec, unbounded).
    #[tokio::test]
    async fn one_shot_misfire_must_not_regenerate() -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let schedule = service
            .create(CreateScheduleRequest {
                name: Some("one-shot-misfire-regen".into()),
                description: None,
                trigger: TriggerSpec::Once {
                    due_at_utc: Utc::now() - Duration::seconds(30),
                },
                target: materialize_on_demand_target("scheduled prompt"),
                misfire_policy: MisfirePolicy::CatchUpWithin { window_seconds: 5 },
                overlap_policy: OverlapPolicy::SkipIfRunning,
                missing_target_policy: MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await?;
        let delivery = Arc::new(CompletingDelivery::default());
        let driver = ScheduleDriver::new(
            service.clone(),
            store.clone(),
            Arc::new(ReadyProbe),
            delivery.clone(),
            "driver-owner",
            ScheduleDriverConfig {
                claim_limit: 8,
                lease_duration: Duration::seconds(30),
            },
        );
        let created = service.get(&schedule.schedule_id).await?;
        eprintln!(
            "post-create: cursor={:?} ordinal={:?} trigger_due 30s ago",
            created.planning_cursor_utc, created.next_occurrence_ordinal
        );
        for tick in 0..6 {
            let _ = driver.tick_once().await?;
            let all = store
                .list_occurrences(crate::OccurrenceFilter {
                    schedule_id: Some(schedule.schedule_id.clone()),
                    include_terminal: true,
                    ..crate::OccurrenceFilter::default()
                })
                .await?;
            let after = service.get(&schedule.schedule_id).await?;
            eprintln!(
                "tick {tick}: total={} cursor={:?} ordinal={:?}",
                all.len(),
                after.planning_cursor_utc,
                after.next_occurrence_ordinal
            );
        }
        let all = store
            .list_occurrences(crate::OccurrenceFilter {
                schedule_id: Some(schedule.schedule_id.clone()),
                include_terminal: true,
                ..crate::OccurrenceFilter::default()
            })
            .await?;
        assert_eq!(
            all.len(),
            1,
            "a one-shot must never regenerate after misfire"
        );
        Ok(())
    }

    #[tokio::test]
    async fn driver_misfires_long_overdue_skip_occurrence_without_dispatch()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let schedule = service
            .create(CreateScheduleRequest {
                name: Some("skip-misfire".into()),
                description: None,
                trigger: TriggerSpec::Interval(IntervalTriggerSpec {
                    start_at_utc: Utc::now() - Duration::minutes(2),
                    every_seconds: 61,
                    end_at_utc: None,
                }),
                target: materialize_on_demand_target("scheduled prompt"),
                misfire_policy: MisfirePolicy::Skip,
                overlap_policy: OverlapPolicy::SkipIfRunning,
                missing_target_policy: MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await?;
        let delivery = Arc::new(CompletingDelivery::default());
        let driver = ScheduleDriver::new(
            service.clone(),
            store.clone(),
            Arc::new(ReadyProbe),
            delivery.clone(),
            "driver-owner",
            ScheduleDriverConfig {
                claim_limit: 8,
                lease_duration: Duration::seconds(30),
            },
        );

        let report = driver.tick_once().await?;
        assert_eq!(report.claimed_occurrences, 0);
        assert_eq!(report.terminalized_occurrences, 0);
        assert!(
            delivery.dispatched_occurrences.lock().await.is_empty(),
            "skip policy should not dispatch materially late pending occurrences"
        );

        let occurrence =
            wait_for_occurrence_phase(&service, &schedule.schedule_id, OccurrencePhase::Misfired)
                .await?;
        assert_eq!(occurrence.attempt_count, 0);

        let receipts = store.list_receipts(&occurrence.occurrence_id).await?;
        let last_receipt = receipts.last().ok_or_else(|| {
            ScheduleDomainError::Internal("misfired occurrence should emit a receipt".to_string())
        })?;
        assert_eq!(last_receipt.stage, DeliveryReceiptStage::Misfired);
        assert!(
            last_receipt
                .detail
                .as_deref()
                .is_some_and(|detail| detail.contains("skip policy")),
            "misfire receipt should explain why overdue work was skipped"
        );
        Ok(())
    }

    #[tokio::test]
    async fn driver_catches_up_overdue_occurrence_within_window() -> Result<(), ScheduleDomainError>
    {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let schedule = service
            .create(CreateScheduleRequest {
                name: Some("catch-up-window".into()),
                description: None,
                trigger: TriggerSpec::Interval(IntervalTriggerSpec {
                    start_at_utc: Utc::now() - Duration::minutes(2),
                    every_seconds: 61,
                    end_at_utc: None,
                }),
                target: materialize_on_demand_target("scheduled prompt"),
                misfire_policy: MisfirePolicy::CatchUpWithin {
                    window_seconds: 120,
                },
                overlap_policy: OverlapPolicy::SkipIfRunning,
                missing_target_policy: MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await?;
        let delivery = Arc::new(CompletingDelivery::default());
        let driver = ScheduleDriver::new(
            service.clone(),
            store.clone(),
            Arc::new(ReadyProbe),
            delivery.clone(),
            "driver-owner",
            ScheduleDriverConfig {
                claim_limit: 8,
                lease_duration: Duration::seconds(30),
            },
        );

        let report = driver.tick_once().await?;
        assert_eq!(report.claimed_occurrences, 1);
        assert_eq!(delivery.dispatched_occurrences.lock().await.len(), 1);

        let occurrence =
            wait_for_occurrence_phase(&service, &schedule.schedule_id, OccurrencePhase::Completed)
                .await?;
        let receipts = store.list_receipts(&occurrence.occurrence_id).await?;
        assert_eq!(
            receipts.last().map(|receipt| receipt.stage),
            Some(DeliveryReceiptStage::Completed),
            "catch-up policy should still allow overdue work within its window"
        );
        Ok(())
    }

    #[tokio::test]
    async fn driver_misfires_overdue_occurrence_past_catch_up_window()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let schedule = service
            .create(CreateScheduleRequest {
                name: Some("catch-up-expired".into()),
                description: None,
                trigger: TriggerSpec::Interval(IntervalTriggerSpec {
                    start_at_utc: Utc::now() - Duration::minutes(2),
                    every_seconds: 61,
                    end_at_utc: None,
                }),
                target: materialize_on_demand_target("scheduled prompt"),
                misfire_policy: MisfirePolicy::CatchUpWithin { window_seconds: 30 },
                overlap_policy: OverlapPolicy::SkipIfRunning,
                missing_target_policy: MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await?;
        let delivery = Arc::new(CompletingDelivery::default());
        let driver = ScheduleDriver::new(
            service.clone(),
            store.clone(),
            Arc::new(ReadyProbe),
            delivery.clone(),
            "driver-owner",
            ScheduleDriverConfig {
                claim_limit: 8,
                lease_duration: Duration::seconds(30),
            },
        );

        let report = driver.tick_once().await?;
        assert_eq!(report.claimed_occurrences, 0);
        assert!(
            delivery.dispatched_occurrences.lock().await.is_empty(),
            "expired catch-up window should prevent stale dispatch"
        );

        let occurrence =
            wait_for_occurrence_phase(&service, &schedule.schedule_id, OccurrencePhase::Misfired)
                .await?;
        let receipts = store.list_receipts(&occurrence.occurrence_id).await?;
        let last_receipt = receipts.last().ok_or_else(|| {
            ScheduleDomainError::Internal("misfired occurrence should emit a receipt".to_string())
        })?;
        assert_eq!(last_receipt.stage, DeliveryReceiptStage::Misfired);
        assert!(
            last_receipt
                .detail
                .as_deref()
                .is_some_and(|detail| detail.contains("catch-up window")),
            "misfire receipt should explain the expired catch-up window"
        );
        Ok(())
    }

    #[tokio::test]
    async fn driver_preserves_target_materialization_failure_classification()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let schedule = service
            .create(CreateScheduleRequest {
                name: Some("materialize-now".into()),
                description: None,
                trigger: TriggerSpec::Once {
                    due_at_utc: Utc::now() - Duration::seconds(1),
                },
                target: materialize_on_demand_target("scheduled prompt"),
                misfire_policy: MisfirePolicy::Skip,
                overlap_policy: OverlapPolicy::SkipIfRunning,
                missing_target_policy: MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await?;

        let driver = ScheduleDriver::new(
            service.clone(),
            store.clone(),
            Arc::new(ReadyProbe),
            Arc::new(MaterializationFailureDelivery),
            "driver-owner",
            ScheduleDriverConfig {
                claim_limit: 8,
                lease_duration: Duration::seconds(30),
            },
        );

        let report = driver.tick_once().await?;
        assert_eq!(report.claimed_occurrences, 1);
        assert_eq!(report.terminalized_occurrences, 0);

        let occurrence = loop {
            let occurrences = service.list_occurrences(&schedule.schedule_id).await?;
            if let Some(occurrence) = occurrences
                .into_iter()
                .find(|occurrence| occurrence.phase == OccurrencePhase::DeliveryFailed)
            {
                break occurrence;
            }
            sleep(std::time::Duration::from_millis(10)).await;
        };

        assert_eq!(
            occurrence.failure_class,
            Some(OccurrenceFailureClass::TargetMaterializationFailed)
        );
        assert_eq!(
            occurrence.failure_detail.as_deref(),
            Some("session creation failed")
        );

        let last_receipt = loop {
            let receipts = store.list_receipts(&occurrence.occurrence_id).await?;
            if let Some(receipt) = receipts
                .last()
                .filter(|receipt| receipt.stage == DeliveryReceiptStage::DeliveryFailed)
            {
                break receipt.clone();
            }
            sleep(std::time::Duration::from_millis(10)).await;
        };
        assert_eq!(last_receipt.stage, DeliveryReceiptStage::DeliveryFailed);
        assert_eq!(
            last_receipt.failure_class,
            Some(OccurrenceFailureClass::TargetMaterializationFailed)
        );
        Ok(())
    }

    #[tokio::test]
    async fn driver_preserves_dispatch_receipt_on_in_flight_occurrence_projection()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let schedule = service
            .create(CreateScheduleRequest {
                name: Some("dispatch-receipt-projection".into()),
                description: None,
                trigger: TriggerSpec::Once {
                    due_at_utc: Utc::now() - Duration::seconds(1),
                },
                target: materialize_on_demand_target("scheduled prompt"),
                misfire_policy: MisfirePolicy::Skip,
                overlap_policy: OverlapPolicy::SkipIfRunning,
                missing_target_policy: MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await?;
        let delivery = Arc::new(ControlledCompletionDelivery::default());
        let driver = ScheduleDriver::new(
            service.clone(),
            store.clone(),
            Arc::new(ReadyProbe),
            delivery.clone(),
            "driver-owner",
            ScheduleDriverConfig {
                claim_limit: 8,
                lease_duration: Duration::seconds(30),
            },
        );

        let report = driver.tick_once().await?;
        assert_eq!(report.claimed_occurrences, 1);
        wait_for_sender_count(&delivery, 1).await;
        let observed = delivery.observed_dispatches.lock().await;
        let (adapter_occurrence, adapter_identity) =
            observed.first().expect("adapter must observe one dispatch");
        assert_eq!(adapter_occurrence.phase, OccurrencePhase::Dispatching);
        assert_eq!(
            adapter_occurrence
                .last_receipt
                .as_ref()
                .map(|receipt| receipt.stage),
            Some(DeliveryReceiptStage::DispatchStarted),
            "durable intent must be visible before the adapter can act"
        );
        assert_eq!(
            adapter_occurrence
                .last_receipt
                .as_ref()
                .and_then(|receipt| receipt.correlation_id.as_deref()),
            Some(adapter_identity.correlation_id.as_str())
        );
        drop(observed);

        let occurrence = wait_for_occurrence_phase(
            &service,
            &schedule.schedule_id,
            OccurrencePhase::AwaitingCompletion,
        )
        .await?;
        let last_receipt = occurrence.last_receipt.as_ref().ok_or_else(|| {
            ScheduleDomainError::Internal(
                "dispatch receipt should remain projected on in-flight occurrences".to_string(),
            )
        })?;
        assert_eq!(last_receipt.stage, DeliveryReceiptStage::DispatchAccepted);
        assert_eq!(
            last_receipt.correlation_id.as_deref(),
            Some(occurrence.occurrence_id.to_string().as_str())
        );
        assert_eq!(
            last_receipt.runtime_outcome,
            Some(RuntimeDeliveryOutcome::AdmissionAccepted)
        );
        let receipts = store.list_receipts(&occurrence.occurrence_id).await?;
        assert!(
            receipts.windows(2).any(
                |pair| pair[0].stage == DeliveryReceiptStage::DispatchStarted
                    && pair[1].stage == DeliveryReceiptStage::DispatchAccepted
            ),
            "pre-effect intent and post-effect acceptance must both survive"
        );
        Ok(())
    }

    #[tokio::test]
    async fn delivery_failed_without_generated_failure_reason_fails_closed()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let schedule = service
            .create(CreateScheduleRequest {
                name: Some("missing-failure-class".into()),
                description: None,
                trigger: TriggerSpec::Once {
                    due_at_utc: Utc::now() - Duration::seconds(1),
                },
                target: materialize_on_demand_target("scheduled prompt"),
                misfire_policy: MisfirePolicy::Skip,
                overlap_policy: OverlapPolicy::SkipIfRunning,
                missing_target_policy: MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await?;
        let delivery = Arc::new(ControlledCompletionDelivery::default());
        let driver = ScheduleDriver::new(
            service.clone(),
            store,
            Arc::new(ReadyProbe),
            delivery.clone(),
            "driver-owner",
            ScheduleDriverConfig {
                claim_limit: 8,
                lease_duration: Duration::seconds(30),
            },
        );

        driver.tick_once().await?;
        wait_for_sender_count(&delivery, 1).await;

        let occurrence = wait_for_occurrence_phase(
            &service,
            &schedule.schedule_id,
            OccurrencePhase::AwaitingCompletion,
        )
        .await?;

        let sender = delivery.senders.lock().await.remove(0);
        sender
            .send(DeliveryTerminal {
                phase: OccurrencePhase::DeliveryFailed,
                receipt: None,
                detail: Some("missing generated failure reason".into()),
                delivery_failure_reason: None,
                runtime_completion_outcome: None,
                runtime_outcome: None,
            })
            .expect("completion receiver should be open");
        sleep(std::time::Duration::from_millis(30)).await;

        let after = service
            .list_occurrences(&schedule.schedule_id)
            .await?
            .into_iter()
            .find(|candidate| candidate.occurrence_id == occurrence.occurrence_id)
            .ok_or_else(|| ScheduleDomainError::Internal("occurrence should exist".to_string()))?;
        assert_eq!(after.phase, OccurrencePhase::AwaitingCompletion);
        assert_eq!(after.failure_class, None);
        Ok(())
    }

    #[tokio::test]
    async fn completion_terminalizes_and_records_receipt_without_standalone_append()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let schedule = service
            .create(CreateScheduleRequest {
                name: Some("atomic-terminal-receipt".into()),
                description: None,
                trigger: TriggerSpec::Once {
                    due_at_utc: Utc::now() - Duration::seconds(1),
                },
                target: materialize_on_demand_target("scheduled prompt"),
                misfire_policy: MisfirePolicy::Skip,
                overlap_policy: OverlapPolicy::SkipIfRunning,
                missing_target_policy: MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await?;
        let delivery = Arc::new(ControlledCompletionDelivery::default());
        let driver = ScheduleDriver::new(
            service.clone(),
            store.clone(),
            Arc::new(ReadyProbe),
            delivery.clone(),
            "driver-owner",
            ScheduleDriverConfig {
                claim_limit: 8,
                lease_duration: Duration::seconds(30),
            },
        );

        driver.tick_once().await?;
        wait_for_sender_count(&delivery, 1).await;
        let awaiting = wait_for_occurrence_phase(
            &service,
            &schedule.schedule_id,
            OccurrencePhase::AwaitingCompletion,
        )
        .await?;

        let terminal_store = Arc::new(StandaloneReceiptFailingStore {
            inner: store.clone(),
        }) as Arc<dyn ScheduleStore>;
        let terminalized = terminalize_occurrence_inner(
            terminal_store,
            awaiting.clone(),
            OccurrenceLifecycleInput::Complete { at_utc: Utc::now() },
            None,
            None,
        )
        .await?;

        assert_eq!(
            terminalized,
            TerminalizeOutcome::Applied,
            "a genuine terminal completion must record its receipt atomically through the \
             claim-screened store seam; no standalone receipt-authority API exists"
        );
        let completed =
            wait_for_occurrence_phase(&service, &schedule.schedule_id, OccurrencePhase::Completed)
                .await?;
        let receipts = store.list_receipts(&completed.occurrence_id).await?;
        let last_receipt = receipts.last().ok_or_else(|| {
            ScheduleDomainError::Internal(
                "terminal completion should append generated receipt".to_string(),
            )
        })?;
        assert_eq!(last_receipt.stage, DeliveryReceiptStage::Completed);
        assert_eq!(
            completed
                .last_receipt
                .as_ref()
                .map(|receipt| receipt.receipt_id),
            Some(last_receipt.receipt_id)
        );
        Ok(())
    }

    #[tokio::test]
    async fn adapter_selected_terminal_skip_or_misfire_fails_closed()
    -> Result<(), ScheduleDomainError> {
        for phase in [OccurrencePhase::Skipped, OccurrencePhase::Misfired] {
            let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
            let service = ScheduleService::new(store.clone());
            let schedule = service
                .create(CreateScheduleRequest {
                    name: Some(format!("adapter-selected-{phase:?}")),
                    description: None,
                    trigger: TriggerSpec::Once {
                        due_at_utc: Utc::now() - Duration::seconds(1),
                    },
                    target: materialize_on_demand_target("scheduled prompt"),
                    misfire_policy: MisfirePolicy::Skip,
                    overlap_policy: OverlapPolicy::SkipIfRunning,
                    missing_target_policy: MissingTargetPolicy::MarkMisfired,
                    labels: BTreeMap::new(),
                    planning_horizon_days: Some(1),
                    planning_horizon_occurrences: Some(1),
                })
                .await?;
            let delivery = Arc::new(ControlledCompletionDelivery::default());
            let driver = ScheduleDriver::new(
                service.clone(),
                store,
                Arc::new(ReadyProbe),
                delivery.clone(),
                "driver-owner",
                ScheduleDriverConfig {
                    claim_limit: 8,
                    lease_duration: Duration::seconds(30),
                },
            );

            driver.tick_once().await?;
            wait_for_sender_count(&delivery, 1).await;

            let occurrence = wait_for_occurrence_phase(
                &service,
                &schedule.schedule_id,
                OccurrencePhase::AwaitingCompletion,
            )
            .await?;

            let sender = delivery.senders.lock().await.remove(0);
            sender
                .send(DeliveryTerminal {
                    phase,
                    receipt: None,
                    detail: Some("adapter-selected terminality".into()),
                    delivery_failure_reason: None,
                    runtime_completion_outcome: None,
                    runtime_outcome: None,
                })
                .expect("completion receiver should be open");
            sleep(std::time::Duration::from_millis(30)).await;

            let after = service
                .list_occurrences(&schedule.schedule_id)
                .await?
                .into_iter()
                .find(|candidate| candidate.occurrence_id == occurrence.occurrence_id)
                .ok_or_else(|| {
                    ScheduleDomainError::Internal("occurrence should exist".to_string())
                })?;
            assert_eq!(after.phase, OccurrencePhase::AwaitingCompletion);
            assert_eq!(after.failure_class, None);
        }
        Ok(())
    }

    #[tokio::test]
    async fn completion_future_failure_classification_comes_from_occurrence_authority()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let schedule = service
            .create(CreateScheduleRequest {
                name: Some("completion-future-failure".into()),
                description: None,
                trigger: TriggerSpec::Once {
                    due_at_utc: Utc::now() - Duration::seconds(1),
                },
                target: materialize_on_demand_target("scheduled prompt"),
                misfire_policy: MisfirePolicy::Skip,
                overlap_policy: OverlapPolicy::SkipIfRunning,
                missing_target_policy: MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await?;
        let delivery = Arc::new(ControlledCompletionDelivery::default());
        let driver = ScheduleDriver::new(
            service.clone(),
            store,
            Arc::new(ReadyProbe),
            delivery.clone(),
            "driver-owner",
            ScheduleDriverConfig {
                claim_limit: 8,
                lease_duration: Duration::seconds(30),
            },
        );

        driver.tick_once().await?;
        wait_for_sender_count(&delivery, 1).await;
        drop(delivery.senders.lock().await.remove(0));

        let after = wait_for_occurrence_phase(
            &service,
            &schedule.schedule_id,
            OccurrencePhase::DeliveryFailed,
        )
        .await?;
        assert_eq!(
            after.failure_class,
            Some(OccurrenceFailureClass::TransportError)
        );
        assert!(
            after
                .failure_detail
                .as_deref()
                .is_some_and(|detail| detail.contains("schedule driver stopped"))
        );
        Ok(())
    }

    #[tokio::test]
    async fn lease_renewal_retries_transient_store_faults_inside_lease_budget()
    -> Result<(), ScheduleDomainError> {
        let memory = Arc::new(MemoryScheduleStore::new());
        let durable_store = memory.clone() as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(durable_store.clone());
        let schedule = service
            .create(CreateScheduleRequest {
                name: Some("renew-transient-retry".into()),
                description: None,
                trigger: TriggerSpec::Once {
                    due_at_utc: Utc::now() - Duration::seconds(1),
                },
                target: materialize_on_demand_target("scheduled prompt"),
                misfire_policy: MisfirePolicy::Skip,
                overlap_policy: OverlapPolicy::SkipIfRunning,
                missing_target_policy: MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await?;
        let occurrence =
            claim_and_start_dispatch_without_waiter(&durable_store, Duration::milliseconds(400))
                .await?;
        let initial_expiry = occurrence
            .lease_expires_at_utc
            .expect("dispatch intent must retain its lease");
        let transient_remaining = Arc::new(AtomicUsize::new(2));
        let renewal_attempts = Arc::new(AtomicUsize::new(0));
        let retrying_store = Arc::new(RowFaultInjectingStore {
            inner: durable_store,
            refill_poisoned: schedule.schedule_id.clone(),
            transient_renewals_remaining: transient_remaining.clone(),
            renewal_attempts: renewal_attempts.clone(),
        }) as Arc<dyn ScheduleStore>;
        let (tx, rx) = oneshot::channel();
        let completion: DeliveryCompletion =
            Box::pin(async move { rx.await.map_err(|_| ScheduleDomainError::DriverStopped) });
        let renewal_occurrence = occurrence.clone();
        let renewal_task = crate::tokio::spawn(async move {
            run_completion_with_lease_renewal(
                &retrying_store,
                &renewal_occurrence,
                Duration::milliseconds(400),
                completion,
            )
            .await
        });

        for _ in 0..100 {
            if renewal_attempts.load(Ordering::SeqCst) >= 3 {
                break;
            }
            sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!(transient_remaining.load(Ordering::SeqCst), 0);
        assert!(
            renewal_attempts.load(Ordering::SeqCst) >= 3,
            "two transient faults must be retried before the successful renewal"
        );
        let renewed = memory
            .get_occurrence(&occurrence.occurrence_id)
            .await?
            .expect("renewed occurrence");
        assert!(
            renewed
                .lease_expires_at_utc
                .is_some_and(|at| at > initial_expiry),
            "successful retry must durably extend the lease"
        );
        tx.send(DeliveryTerminal::completed(None))
            .expect("renewal completion receiver");
        let terminal = renewal_task
            .await
            .map_err(|error| ScheduleDomainError::Internal(error.to_string()))??;
        assert_eq!(terminal.phase, OccurrencePhase::Completed);
        Ok(())
    }

    /// P0 2026-07 contract: a long-running delivery keeps its lease alive
    /// through machine-authorized renewal, so later ticks neither reclaim it
    /// (no attempt 2, no second dispatch) nor misfire it while the delivery
    /// remains unresolved. Pre-fix, this exact setup dispatched attempt 2
    /// while attempt 1 was still running.
    #[tokio::test]
    async fn lease_renewal_keeps_long_running_delivery_claimed_without_reclaim()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let schedule = service
            .create(CreateScheduleRequest {
                name: Some("renew-long-delivery".into()),
                description: None,
                trigger: TriggerSpec::Once {
                    due_at_utc: Utc::now() - Duration::seconds(1),
                },
                target: materialize_on_demand_target("scheduled prompt"),
                misfire_policy: MisfirePolicy::Skip,
                overlap_policy: OverlapPolicy::SkipIfRunning,
                missing_target_policy: MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await?;
        let delivery = Arc::new(ControlledCompletionDelivery::default());
        // A one-second lease, renewed at half of it: a host would have to
        // stall this test for about a lease between a read of the store and
        // a tick before the tick could reclaim the occurrence (with the
        // 25 ms lease this row had, a hundredth of a second did it). What
        // the row waits on are the store's own facts, never the time that
        // passed.
        let lease = Duration::seconds(1);
        let driver = ScheduleDriver::new(
            service.clone(),
            store.clone(),
            Arc::new(ReadyProbe),
            delivery.clone(),
            "driver-owner",
            ScheduleDriverConfig {
                claim_limit: 8,
                lease_duration: lease,
            },
        );

        driver.tick_once().await?;
        wait_for_sender_count(&delivery, 1).await;
        let dispatched = wait_for_occurrence_attempt(&service, &schedule.schedule_id, 1).await?;
        let initial_expiry = dispatched
            .lease_expires_at_utc
            .expect("dispatched occurrence must hold a lease");
        // The waiter's renewal loop (~lease/2 cadence) must extend the
        // machine-owned lease while the delivery is still running: the
        // stored expiry moves past the first one.
        let renewed =
            wait_for_lease_expiry_after(&service, &schedule.schedule_id, 1, initial_expiry).await?;
        assert_eq!(renewed.attempt_count, 1);

        // The delivery outlives several lease periods: the stored expiry
        // of attempt 1 moves two whole leases past the first one. Only a
        // renewal moves it, and a renewal stores the store's time plus the
        // lease, so the driver renewed when the delivery was more than two
        // leases old. It is not a count of renewals: an undisturbed run
        // gets there at about its fourth, and by the machine's guards one
        // late renewal would do. Then two ticks: no reclaim, no second
        // dispatch, no lease-expired receipt, attempt stays 1.
        wait_for_lease_expiry_after(
            &service,
            &schedule.schedule_id,
            1,
            initial_expiry + lease + lease,
        )
        .await?;
        driver.tick_once().await?;
        driver.tick_once().await?;
        let occurrence = wait_for_occurrence_attempt(&service, &schedule.schedule_id, 1).await?;
        assert_eq!(occurrence.attempt_count, 1, "no reclaim while renewing");
        assert_eq!(occurrence.phase, OccurrencePhase::AwaitingCompletion);
        assert_eq!(
            delivery.senders.lock().await.len(),
            1,
            "a live delivery must never be dispatched a second time"
        );
        let receipts = store.list_receipts(&occurrence.occurrence_id).await?;
        assert!(
            !receipts
                .iter()
                .any(|receipt| receipt.stage == DeliveryReceiptStage::LeaseExpired),
            "no lease-expired receipt may be minted while the deliverer is alive"
        );

        // Completion lands normally on attempt 1.
        let sender = delivery.senders.lock().await.remove(0);
        sender
            .send(DeliveryTerminal::completed(None))
            .expect("completion receiver should be open");
        let completed =
            wait_for_occurrence_phase(&service, &schedule.schedule_id, OccurrencePhase::Completed)
                .await?;
        assert_eq!(completed.attempt_count, 1);
        Ok(())
    }

    /// Holds its first admission call open until the row releases it, then
    /// admits like [`MaterializingDelivery`]: it materializes the session and
    /// completes at once. A later call admits without waiting, so a reclaim
    /// shows as a second call.
    #[derive(Default)]
    struct HeldAdmissionDelivery {
        calls: AtomicUsize,
        release: tokio::sync::Notify,
    }

    #[async_trait]
    impl ScheduleTargetDelivery for HeldAdmissionDelivery {
        async fn deliver_occurrence(
            &self,
            occurrence: &Occurrence,
            identity: &ScheduleDeliveryIdentity,
        ) -> Result<DeliveryDispatch, ScheduleDomainError> {
            if self.calls.fetch_add(1, Ordering::SeqCst) == 0 {
                self.release.notified().await;
            }
            let session_id = occurrence.materialized_session_id();
            let mut receipt = DeliveryReceipt::new(
                occurrence.occurrence_id.clone(),
                occurrence.attempt_count,
                DeliveryReceiptStage::DispatchAccepted,
            );
            receipt.correlation_id = Some(identity.correlation_id.clone());
            receipt.materialized_session_id = Some(session_id.clone());
            receipt.runtime_outcome = Some(RuntimeDeliveryOutcome::AdmissionAccepted);
            Ok(DeliveryDispatch {
                receipt,
                correlation_id: Some(identity.correlation_id.clone()),
                materialized_session_id: Some(session_id),
                completion: Box::pin(async { Ok(DeliveryTerminal::completed(None)) }),
            })
        }
    }

    /// The lease is renewed while the target admits the delivery, as it is
    /// while the delivery runs: an admission call held open for several lease
    /// periods keeps its claim (before, the lease stood still for the whole
    /// call). The dispatch's writes after the call start from the renewed
    /// occurrence, so recording the materialized session, a write against the
    /// occurrence's exact prior state, still commits. The occurrence completes
    /// at attempt 1 with one admission and no lease-expired receipt.
    #[tokio::test]
    async fn the_lease_is_renewed_while_the_target_admits_the_delivery()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let schedule = service
            .create(CreateScheduleRequest {
                name: Some("renew-during-admission".into()),
                description: None,
                trigger: TriggerSpec::Once {
                    due_at_utc: Utc::now() - Duration::seconds(1),
                },
                target: materialize_on_demand_target("scheduled prompt"),
                misfire_policy: MisfirePolicy::Skip,
                overlap_policy: OverlapPolicy::SkipIfRunning,
                missing_target_policy: MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await?;
        let delivery = Arc::new(HeldAdmissionDelivery::default());
        // A one-second lease, renewed at half of it: a host would have to
        // stall this test for about a lease before the lease could run
        // out. The row waits on the store's own facts, never on the time
        // that passed.
        let lease = Duration::seconds(1);
        let driver = ScheduleDriver::new(
            service.clone(),
            store.clone(),
            Arc::new(ReadyProbe),
            delivery.clone(),
            "driver-owner",
            ScheduleDriverConfig {
                claim_limit: 8,
                lease_duration: lease,
            },
        );

        let observe_open_admission = async {
            let opened = std::time::Instant::now() + FACT_WAIT;
            while delivery.calls.load(Ordering::SeqCst) < 1 && std::time::Instant::now() < opened {
                sleep(FACT_POLL).await;
            }
            assert_eq!(
                delivery.calls.load(Ordering::SeqCst),
                1,
                "the admission call is open"
            );
            let admitting = wait_for_occurrence_attempt(&service, &schedule.schedule_id, 1).await?;
            assert_eq!(admitting.phase, OccurrencePhase::Dispatching);
            let initial_expiry = admitting
                .lease_expires_at_utc
                .expect("a dispatching occurrence holds a lease");
            // Several lease periods pass while the call stays open: the
            // stored expiry moves two whole leases past the first one. Only
            // a renewal moves it, so the driver renewed when the open call
            // was more than two leases old.
            let current = wait_for_lease_expiry_after(
                &service,
                &schedule.schedule_id,
                1,
                initial_expiry + lease + lease,
            )
            .await?;
            assert_eq!(
                current.phase,
                OccurrencePhase::Dispatching,
                "the lease is renewed while the admission call is open"
            );
            delivery.release.notify_one();
            Ok::<_, ScheduleDomainError>(current.occurrence_id)
        };
        let (tick, observed) = tokio::join!(driver.tick_once(), observe_open_admission);
        tick?;
        let occurrence_id = observed?;

        let completed =
            wait_for_occurrence_phase(&service, &schedule.schedule_id, OccurrencePhase::Completed)
                .await?;
        assert_eq!(completed.occurrence_id, occurrence_id);
        assert_eq!(
            completed.attempt_count, 1,
            "no reclaim while the call was open"
        );
        assert_eq!(
            delivery.calls.load(Ordering::SeqCst),
            1,
            "the delivery is admitted once"
        );
        assert_eq!(
            crate::types::target_materialized_session_id(&completed.target_snapshot),
            Some(completed.materialized_session_id()),
            "the materialization recorded after the call commits on the renewed occurrence"
        );
        let receipts = store.list_receipts(&occurrence_id).await?;
        assert!(
            !receipts
                .iter()
                .any(|receipt| receipt.stage == DeliveryReceiptStage::LeaseExpired),
            "no lease-expired receipt while the admission call was open"
        );
        Ok(())
    }

    /// Crash-recovery semantics are unchanged: a genuinely dead deliverer
    /// (claimed + dispatched, but no renewal — as after a process crash) is
    /// reclaimed once its lease expires, in the same transaction as
    /// attempt+1, with the lease-expired receipt minted.
    #[tokio::test]
    async fn expired_lease_without_live_waiter_is_reclaimed() -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let schedule = service
            .create(CreateScheduleRequest {
                name: Some("dead-deliverer-reclaim".into()),
                description: None,
                trigger: TriggerSpec::Once {
                    due_at_utc: Utc::now() - Duration::seconds(1),
                },
                target: materialize_on_demand_target("scheduled prompt"),
                misfire_policy: MisfirePolicy::Skip,
                overlap_policy: OverlapPolicy::SkipIfRunning,
                missing_target_policy: MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await?;

        // Simulate a deliverer from a crashed process: claim + dispatch +
        // await through the store seams, with NO waiter task and NO renewal
        // in this process.
        let occurrence =
            claim_and_dispatch_without_waiter(&store, Duration::milliseconds(25)).await?;

        sleep(std::time::Duration::from_millis(35)).await;

        let delivery = Arc::new(ControlledCompletionDelivery::default());
        let driver = ScheduleDriver::new(
            service.clone(),
            store.clone(),
            Arc::new(ReadyProbe),
            delivery.clone(),
            "driver-owner",
            ScheduleDriverConfig {
                claim_limit: 8,
                lease_duration: Duration::seconds(30),
            },
        );
        driver.tick_once().await?;
        wait_for_sender_count(&delivery, 1).await;
        let reclaimed = wait_for_occurrence_attempt(&service, &schedule.schedule_id, 2).await?;
        assert_eq!(reclaimed.occurrence_id, occurrence.occurrence_id);
        assert_eq!(reclaimed.phase, OccurrencePhase::AwaitingCompletion);
        let receipts = store.list_receipts(&reclaimed.occurrence_id).await?;
        assert!(
            receipts
                .iter()
                .any(|receipt| receipt.stage == DeliveryReceiptStage::LeaseExpired),
            "reclaiming a dead deliverer must mint the lease-expired receipt"
        );
        Ok(())
    }

    #[tokio::test]
    async fn crash_after_durable_intent_before_effect_retries_same_delivery_identity()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let schedule = service
            .create(CreateScheduleRequest {
                name: Some("crash-before-effect".into()),
                description: None,
                trigger: TriggerSpec::Once {
                    due_at_utc: Utc::now() - Duration::seconds(1),
                },
                target: materialize_on_demand_target("scheduled prompt"),
                misfire_policy: MisfirePolicy::Skip,
                overlap_policy: OverlapPolicy::SkipIfRunning,
                missing_target_policy: MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await?;
        let intent =
            claim_and_start_dispatch_without_waiter(&store, Duration::milliseconds(25)).await?;
        let expected_identity = ScheduleDeliveryIdentity::for_occurrence(&intent);
        assert_eq!(
            intent.last_receipt.as_ref().map(|receipt| receipt.stage),
            Some(DeliveryReceiptStage::DispatchStarted)
        );

        sleep(std::time::Duration::from_millis(35)).await;
        let delivery = Arc::new(IdempotentDelivery::default());
        let driver = ScheduleDriver::new(
            service.clone(),
            store.clone(),
            Arc::new(ReadyProbe),
            delivery.clone(),
            "recovery-owner",
            ScheduleDriverConfig {
                claim_limit: 8,
                lease_duration: Duration::seconds(30),
            },
        );
        driver.tick_once().await?;
        wait_for_admission_count(&delivery, 1).await;

        assert_eq!(*delivery.external_effect_count.lock().await, 1);
        assert!(
            delivery
                .effect_keys
                .lock()
                .await
                .contains(&expected_identity.idempotency_key),
            "reclaim must reuse the durable occurrence identity"
        );
        let receipts = store.list_receipts(&intent.occurrence_id).await?;
        assert!(receipts.iter().any(|receipt| {
            receipt.stage == DeliveryReceiptStage::DispatchAccepted
                && receipt.runtime_outcome == Some(RuntimeDeliveryOutcome::AdmissionAccepted)
        }));
        let recovered = wait_for_occurrence_attempt(&service, &schedule.schedule_id, 2).await?;
        assert_eq!(recovered.occurrence_id, intent.occurrence_id);
        Ok(())
    }

    #[tokio::test]
    async fn deferred_delivery_repair_leaves_occurrence_reclaimable_and_nonterminal()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let schedule = service
            .create(CreateScheduleRequest {
                name: Some("repair-deferred".into()),
                description: None,
                trigger: TriggerSpec::Once {
                    due_at_utc: Utc::now() - Duration::seconds(1),
                },
                target: materialize_on_demand_target("scheduled prompt"),
                misfire_policy: MisfirePolicy::Skip,
                overlap_policy: OverlapPolicy::SkipIfRunning,
                missing_target_policy: MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await?;
        let delivery = Arc::new(RepairDeferredDelivery::default());
        let driver = ScheduleDriver::new(
            service.clone(),
            store,
            Arc::new(ReadyProbe),
            delivery.clone(),
            "repair-owner",
            ScheduleDriverConfig {
                claim_limit: 8,
                lease_duration: Duration::milliseconds(25),
            },
        );

        driver.tick_once().await?;
        for _ in 0..50 {
            if delivery.attempts.lock().await.len() == 1 {
                break;
            }
            sleep(std::time::Duration::from_millis(2)).await;
        }
        let first = wait_for_occurrence_attempt(&service, &schedule.schedule_id, 1).await?;
        assert_eq!(first.phase, OccurrencePhase::AwaitingCompletion);

        sleep(std::time::Duration::from_millis(35)).await;
        driver.tick_once().await?;
        for _ in 0..50 {
            if delivery.attempts.lock().await.len() == 2 {
                break;
            }
            sleep(std::time::Duration::from_millis(2)).await;
        }
        let reclaimed = wait_for_occurrence_attempt(&service, &schedule.schedule_id, 2).await?;
        assert_eq!(reclaimed.occurrence_id, first.occurrence_id);
        assert_eq!(reclaimed.phase, OccurrencePhase::AwaitingCompletion);
        assert_eq!(delivery.attempts.lock().await.as_slice(), &[1, 2]);
        Ok(())
    }

    /// The replay after a crash deduplicates at the target, and the
    /// occurrence then waits for the completion the replay returned instead
    /// of recording Completed at admission. This fake answers the replay
    /// with an unavailable completion authority, so the occurrence ends
    /// DeliveryFailed with the class that failure maps to, and the receipt
    /// history keeps the deduplicated admission without a Completed receipt.
    #[tokio::test]
    async fn crash_after_effect_before_observation_deduplicates_on_replay()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let schedule = service
            .create(CreateScheduleRequest {
                name: Some("crash-after-effect".into()),
                description: None,
                trigger: TriggerSpec::Once {
                    due_at_utc: Utc::now() - Duration::seconds(1),
                },
                target: materialize_on_demand_target("scheduled prompt"),
                misfire_policy: MisfirePolicy::Skip,
                overlap_policy: OverlapPolicy::SkipIfRunning,
                missing_target_policy: MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await?;
        let intent =
            claim_and_start_dispatch_without_waiter(&store, Duration::milliseconds(25)).await?;
        let identity = ScheduleDeliveryIdentity::for_occurrence(&intent);
        let delivery = Arc::new(IdempotentDelivery::default());

        // The external target applies the effect, then this process dies
        // before it can persist DispatchAccepted.
        let _unobserved = delivery.deliver_occurrence(&intent, &identity).await?;
        assert_eq!(*delivery.external_effect_count.lock().await, 1);

        sleep(std::time::Duration::from_millis(35)).await;
        let driver = ScheduleDriver::new(
            service.clone(),
            store.clone(),
            Arc::new(ReadyProbe),
            delivery.clone(),
            "recovery-owner",
            ScheduleDriverConfig {
                claim_limit: 8,
                lease_duration: Duration::seconds(30),
            },
        );
        driver.tick_once().await?;
        wait_for_admission_count(&delivery, 2).await;

        assert_eq!(
            *delivery.external_effect_count.lock().await,
            1,
            "stable target idempotency key must suppress the replayed effect"
        );
        assert_eq!(
            delivery.admissions.lock().await.as_slice(),
            &[
                RuntimeDeliveryOutcome::AdmissionAccepted,
                RuntimeDeliveryOutcome::AdmissionDeduplicated
            ]
        );
        let recovered = wait_for_occurrence_phase(
            &service,
            &schedule.schedule_id,
            OccurrencePhase::DeliveryFailed,
        )
        .await?;
        assert_eq!(recovered.occurrence_id, intent.occurrence_id);
        // RuntimeCompletionAuthorityUnavailable resolves through the generated
        // DeliveryCompletionFailureInternalError arm.
        assert_eq!(
            recovered.failure_class,
            Some(OccurrenceFailureClass::InternalError)
        );
        assert!(
            recovered
                .failure_detail
                .as_deref()
                .is_some_and(|detail| detail.contains("original completion channel")),
            "the failure keeps the completion's own detail: {:?}",
            recovered.failure_detail
        );
        assert_eq!(
            *delivery.external_effect_count.lock().await,
            1,
            "the failed replay must not repeat the external effect"
        );
        let receipts = store.list_receipts(&intent.occurrence_id).await?;
        assert!(
            receipts.iter().any(|receipt| {
                receipt.stage == DeliveryReceiptStage::DispatchAccepted
                    && receipt.runtime_outcome
                        == Some(RuntimeDeliveryOutcome::AdmissionDeduplicated)
            }),
            "the receipt history keeps the deduplicated admission: {receipts:?}"
        );
        assert!(
            receipts
                .iter()
                .all(|receipt| receipt.stage != DeliveryReceiptStage::Completed),
            "a deduplicated admission records no Completed receipt: {receipts:?}"
        );
        Ok(())
    }

    /// The control for the replay above: when the deduplicated replay's
    /// completion answers with the original effect's own Completed terminal,
    /// the occurrence ends Completed from that terminal, after a
    /// DispatchAccepted receipt that keeps the deduplicated admission.
    #[tokio::test]
    async fn crash_after_effect_replay_completes_from_the_original_terminal()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let schedule = service
            .create(CreateScheduleRequest {
                name: Some("crash-after-effect-original-completion".into()),
                description: None,
                trigger: TriggerSpec::Once {
                    due_at_utc: Utc::now() - Duration::seconds(1),
                },
                target: materialize_on_demand_target("scheduled prompt"),
                misfire_policy: MisfirePolicy::Skip,
                overlap_policy: OverlapPolicy::SkipIfRunning,
                missing_target_policy: MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await?;
        let intent =
            claim_and_start_dispatch_without_waiter(&store, Duration::milliseconds(25)).await?;
        let identity = ScheduleDeliveryIdentity::for_occurrence(&intent);
        let delivery = Arc::new(IdempotentDelivery {
            replay_answers_original_completion: true,
            ..IdempotentDelivery::default()
        });

        // The external target applies the effect, then this process dies
        // before it can persist DispatchAccepted.
        let _unobserved = delivery.deliver_occurrence(&intent, &identity).await?;

        sleep(std::time::Duration::from_millis(35)).await;
        let driver = ScheduleDriver::new(
            service.clone(),
            store.clone(),
            Arc::new(ReadyProbe),
            delivery.clone(),
            "recovery-owner",
            ScheduleDriverConfig {
                claim_limit: 8,
                lease_duration: Duration::seconds(30),
            },
        );
        driver.tick_once().await?;
        wait_for_admission_count(&delivery, 2).await;

        let recovered =
            wait_for_occurrence_phase(&service, &schedule.schedule_id, OccurrencePhase::Completed)
                .await?;
        assert_eq!(recovered.occurrence_id, intent.occurrence_id);
        assert_eq!(recovered.failure_class, None);
        assert_eq!(*delivery.external_effect_count.lock().await, 1);
        assert_eq!(
            delivery.admissions.lock().await.as_slice(),
            &[
                RuntimeDeliveryOutcome::AdmissionAccepted,
                RuntimeDeliveryOutcome::AdmissionDeduplicated
            ]
        );
        let receipts = store.list_receipts(&intent.occurrence_id).await?;
        let accepted_at = receipts
            .iter()
            .position(|receipt| {
                receipt.stage == DeliveryReceiptStage::DispatchAccepted
                    && receipt.runtime_outcome
                        == Some(RuntimeDeliveryOutcome::AdmissionDeduplicated)
            })
            .expect("the receipt history keeps the deduplicated admission");
        let completed_at = receipts
            .iter()
            .position(|receipt| receipt.stage == DeliveryReceiptStage::Completed)
            .expect("the original terminal records a Completed receipt");
        assert!(
            accepted_at < completed_at,
            "Completed follows the deduplicated admission: {receipts:?}"
        );
        Ok(())
    }

    /// Dispatch, process restart, reclaim, deduplicated redelivery: the first
    /// process admitted the input and died before it recorded the admission.
    /// A new driver reclaims the occurrence (attempt 2), the redelivery
    /// deduplicates onto the existing input, and the occurrence waits for
    /// that input's own terminal. Returns the waiting occurrence.
    async fn reclaim_onto_a_pending_existing_input(
        store: &Arc<dyn ScheduleStore>,
        service: &ScheduleService,
        delivery: &Arc<KeyedInputDelivery>,
        name: &str,
    ) -> Result<(crate::ScheduleId, ScheduleDeliveryIdentity, Occurrence), ScheduleDomainError>
    {
        let schedule = service
            .create(CreateScheduleRequest {
                name: Some(name.into()),
                description: None,
                trigger: TriggerSpec::Once {
                    due_at_utc: Utc::now() - Duration::seconds(1),
                },
                target: materialize_on_demand_target("scheduled prompt"),
                misfire_policy: MisfirePolicy::Skip,
                overlap_policy: OverlapPolicy::SkipIfRunning,
                missing_target_policy: MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await?;
        let intent =
            claim_and_start_dispatch_without_waiter(store, Duration::milliseconds(25)).await?;
        let identity = ScheduleDeliveryIdentity::for_occurrence(&intent);

        // The first process admits the input, then dies with its completion
        // waiter before it records DispatchAccepted. The input stays pending
        // at the target.
        drop(delivery.deliver_occurrence(&intent, &identity).await?);

        // The restarted process reclaims the lapsed lease well inside the
        // Skip grace window and redelivers under the same stable identity.
        sleep(std::time::Duration::from_millis(35)).await;
        let driver = ScheduleDriver::new(
            service.clone(),
            store.clone(),
            Arc::new(ReadyProbe),
            delivery.clone(),
            "restarted-owner",
            ScheduleDriverConfig {
                claim_limit: 8,
                lease_duration: Duration::seconds(30),
            },
        );
        driver.tick_once().await?;
        delivery.wait_for_admission_count(2).await;
        assert_eq!(
            delivery.admissions.lock().await.as_slice(),
            &[
                RuntimeDeliveryOutcome::AdmissionAccepted,
                RuntimeDeliveryOutcome::AdmissionDeduplicated
            ]
        );

        let waiting = wait_for_occurrence_phase(
            service,
            &schedule.schedule_id,
            OccurrencePhase::AwaitingCompletion,
        )
        .await?;
        assert_eq!(waiting.occurrence_id, intent.occurrence_id);
        assert_eq!(waiting.attempt_count, 2);
        // The deduplicated admission is no terminal: while the existing input
        // is still pending, the occurrence keeps waiting for it.
        sleep(std::time::Duration::from_millis(30)).await;
        let still_waiting = service
            .list_occurrences(&schedule.schedule_id)
            .await?
            .into_iter()
            .find(|occurrence| occurrence.occurrence_id == intent.occurrence_id)
            .expect("the reclaimed occurrence is listed");
        assert_eq!(
            still_waiting.phase,
            OccurrencePhase::AwaitingCompletion,
            "a deduplicated admission must wait for the existing input's outcome"
        );
        assert_eq!(still_waiting.attempt_count, 2);
        Ok((schedule.schedule_id, identity, still_waiting))
    }

    /// Failure case: the existing input behind a reclaimed,
    /// deduplicated redelivery fails, and the occurrence records that
    /// input's failure class instead of Completed. Before the dedup arm
    /// waited, the occurrence recorded Completed at the deduplicated
    /// admission; restoring that (`to Completed` in
    /// DispatchDeduplicatedFromDispatching) fails this test.
    #[tokio::test]
    async fn reclaimed_dedup_admission_records_the_existing_inputs_failure()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let delivery = Arc::new(KeyedInputDelivery::default());
        let (schedule_id, identity, waiting) = reclaim_onto_a_pending_existing_input(
            &store,
            &service,
            &delivery,
            "reclaimed-dedup-failure",
        )
        .await?;

        delivery
            .settle(
                &identity.idempotency_key,
                DeliveryTerminal::runtime_completion(
                    RuntimeCompletionOutcome::Abandoned,
                    Some("the existing input was abandoned".to_string()),
                    None,
                ),
            )
            .await;

        let failed =
            wait_for_occurrence_phase(&service, &schedule_id, OccurrencePhase::DeliveryFailed)
                .await?;
        assert_eq!(failed.occurrence_id, waiting.occurrence_id);
        assert_eq!(failed.attempt_count, 2);
        // An abandoned runtime completion resolves through the generated
        // RuntimeCompletionRuntimeRejected arm.
        assert_eq!(
            failed.failure_class,
            Some(OccurrenceFailureClass::RuntimeRejected)
        );
        let receipts = store.list_receipts(&waiting.occurrence_id).await?;
        assert!(
            receipts
                .iter()
                .all(|receipt| receipt.stage != DeliveryReceiptStage::Completed),
            "the failed existing input records no Completed receipt: {receipts:?}"
        );
        Ok(())
    }

    /// Success case: the existing input behind a reclaimed,
    /// deduplicated redelivery completes, and the occurrence ends Completed
    /// from that input's own terminal.
    #[tokio::test]
    async fn reclaimed_dedup_admission_records_the_existing_inputs_completion()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let delivery = Arc::new(KeyedInputDelivery::default());
        let (schedule_id, identity, waiting) = reclaim_onto_a_pending_existing_input(
            &store,
            &service,
            &delivery,
            "reclaimed-dedup-completion",
        )
        .await?;

        delivery
            .settle(
                &identity.idempotency_key,
                DeliveryTerminal::runtime_completion(
                    RuntimeCompletionOutcome::Completed,
                    None,
                    None,
                ),
            )
            .await;

        let completed =
            wait_for_occurrence_phase(&service, &schedule_id, OccurrencePhase::Completed).await?;
        assert_eq!(completed.occurrence_id, waiting.occurrence_id);
        assert_eq!(completed.attempt_count, 2);
        assert_eq!(completed.failure_class, None);
        Ok(())
    }

    /// A keyed target that decides a redelivery inside its admission: an
    /// existing input under the stable key is replayed (deduplicated), and
    /// without one an admitted redelivery fails and an unproven late one
    /// answers that the target never admitted it. Nothing is admitted fresh
    /// on either path.
    #[derive(Default)]
    struct ExistingOnlyKeyedDelivery {
        keyed: KeyedInputDelivery,
        existing_calls: Mutex<Vec<ExistingDelivery>>,
    }

    #[async_trait]
    impl ScheduleTargetDelivery for ExistingOnlyKeyedDelivery {
        async fn deliver_occurrence(
            &self,
            occurrence: &Occurrence,
            identity: &ScheduleDeliveryIdentity,
        ) -> Result<DeliveryDispatch, ScheduleDomainError> {
            self.keyed.deliver_occurrence(occurrence, identity).await
        }

        async fn deliver_existing_occurrence(
            &self,
            occurrence: &Occurrence,
            identity: &ScheduleDeliveryIdentity,
            existing: ExistingDelivery,
        ) -> Result<ExistingDeliveryAnswer, ScheduleDomainError> {
            self.existing_calls.lock().await.push(existing);
            let admitted = self
                .keyed
                .inputs
                .lock()
                .await
                .contains_key(&identity.idempotency_key);
            if admitted {
                return self
                    .keyed
                    .deliver_occurrence(occurrence, identity)
                    .await
                    .map(ExistingDeliveryAnswer::Dispatch);
            }
            match existing {
                ExistingDelivery::Admitted => Err(ScheduleDomainError::DeliveryFailed {
                    occurrence_id: occurrence.occurrence_id.clone(),
                    reason: "the admitted input is no longer known".to_string(),
                }),
                ExistingDelivery::UnprovenBusy => Ok(ExistingDeliveryAnswer::NotAdmittedWhileBusy),
                _ => Ok(ExistingDeliveryAnswer::NotAdmittedPastDeadline),
            }
        }
    }

    /// How far the first attempt got before its process died.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum FirstAttemptEnd {
        /// The dispatch start was recorded and the target never saw it.
        DispatchStarted,
        /// The target admitted the input; its admission was not recorded.
        AdmittedUnrecorded,
        /// The target admitted the input and DispatchAccepted was recorded.
        AdmissionRecorded,
    }

    /// One occurrence under a one-second catch-up window whose first attempt
    /// ended as `end` and whose executor then died: its 25 ms lease lapses
    /// and the misfire deadline passes before a restarted driver ticks.
    async fn first_attempt_died_past_the_deadline(
        store: &Arc<dyn ScheduleStore>,
        service: &ScheduleService,
        keyed: &KeyedInputDelivery,
        end: FirstAttemptEnd,
        name: &str,
    ) -> Result<(crate::ScheduleId, ScheduleDeliveryIdentity), ScheduleDomainError> {
        first_attempt_died_past_the_deadline_under(
            store,
            service,
            keyed,
            end,
            name,
            MissingTargetPolicy::MarkMisfired,
        )
        .await
    }

    /// [`first_attempt_died_past_the_deadline`] for a schedule with
    /// `missing_target_policy`.
    async fn first_attempt_died_past_the_deadline_under(
        store: &Arc<dyn ScheduleStore>,
        service: &ScheduleService,
        keyed: &KeyedInputDelivery,
        end: FirstAttemptEnd,
        name: &str,
        missing_target_policy: MissingTargetPolicy,
    ) -> Result<(crate::ScheduleId, ScheduleDeliveryIdentity), ScheduleDomainError> {
        let schedule = service
            .create(CreateScheduleRequest {
                name: Some(name.into()),
                description: None,
                trigger: TriggerSpec::Once {
                    due_at_utc: Utc::now() - Duration::milliseconds(200),
                },
                target: materialize_on_demand_target("scheduled prompt"),
                misfire_policy: MisfirePolicy::CatchUpWithin { window_seconds: 1 },
                overlap_policy: OverlapPolicy::SkipIfRunning,
                missing_target_policy,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await?;
        let intent =
            claim_and_start_dispatch_without_waiter(store, Duration::milliseconds(25)).await?;
        let identity = ScheduleDeliveryIdentity::for_occurrence(&intent);
        if end != FirstAttemptEnd::DispatchStarted {
            drop(keyed.deliver_occurrence(&intent, &identity).await?);
        }
        if end == FirstAttemptEnd::AdmissionRecorded {
            let _accepted = store
                .transition_occurrence_with_receipt_if_current(
                    &intent.occurrence_id,
                    intent.attempt_count,
                    intent.claim_token(),
                    OccurrenceLifecycleInput::DispatchAccepted {
                        admission_outcome: DeliveryAdmissionOutcome::Accepted,
                        at_utc: Utc::now(),
                    },
                    Some(RuntimeDeliveryOutcome::AdmissionAccepted),
                )
                .await?
                .ok_or_else(|| {
                    ScheduleDomainError::Internal("the first claim went stale".to_string())
                })?;
        }
        // The process dies: the lease lapses and the misfire deadline (one
        // second after due) passes.
        sleep(std::time::Duration::from_millis(1_200)).await;
        Ok((schedule.schedule_id, identity))
    }

    fn restarted_driver(
        service: &ScheduleService,
        store: &Arc<dyn ScheduleStore>,
        delivery: Arc<dyn ScheduleTargetDelivery>,
    ) -> ScheduleDriver {
        ScheduleDriver::new(
            service.clone(),
            store.clone(),
            Arc::new(ReadyProbe),
            delivery,
            "restarted-owner",
            ScheduleDriverConfig {
                claim_limit: 8,
                lease_duration: Duration::seconds(30),
            },
        )
    }

    /// An admitted delivery whose executor died, reclaimed past its misfire
    /// deadline: the reclaim is not refused, the redelivery replays the
    /// admitted input without a fresh admission, and the occurrence ends with
    /// that input's own outcome, with no row fault. Before the recorded
    /// admission exempted the reclaim from the misfire deadline it ended
    /// Misfired.
    #[tokio::test]
    async fn admitted_delivery_reclaimed_past_its_misfire_deadline_ends_with_its_input()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let delivery = Arc::new(ExistingOnlyKeyedDelivery::default());
        let (schedule_id, identity) = first_attempt_died_past_the_deadline(
            &store,
            &service,
            &delivery.keyed,
            FirstAttemptEnd::AdmissionRecorded,
            "admitted-reclaim-past-deadline",
        )
        .await?;

        let driver = restarted_driver(&service, &store, delivery.clone());
        let report = driver.tick_once().await?;
        assert_eq!(report.fault_count(), 0, "the reclaim is not refused");
        let waiting =
            wait_for_occurrence_phase(&service, &schedule_id, OccurrencePhase::AwaitingCompletion)
                .await?;
        assert_eq!(waiting.attempt_count, 2);
        assert_eq!(
            delivery.existing_calls.lock().await.as_slice(),
            &[ExistingDelivery::Admitted]
        );
        assert_eq!(
            delivery.keyed.admissions.lock().await.as_slice(),
            &[
                RuntimeDeliveryOutcome::AdmissionAccepted,
                RuntimeDeliveryOutcome::AdmissionDeduplicated
            ],
            "the redelivery replays the first admission"
        );

        delivery
            .keyed
            .settle(
                &identity.idempotency_key,
                DeliveryTerminal::runtime_completion(
                    RuntimeCompletionOutcome::Completed,
                    None,
                    None,
                ),
            )
            .await;
        let completed =
            wait_for_occurrence_phase(&service, &schedule_id, OccurrencePhase::Completed).await?;
        assert_eq!(completed.attempt_count, 2);
        Ok(())
    }

    /// Only the dispatch start was recorded, and the target never admitted
    /// the delivery: the reclaim past the deadline asks the target, which
    /// answers not admitted, and the occurrence ends Misfired with nothing
    /// admitted.
    #[tokio::test]
    async fn unproven_late_redelivery_the_target_never_admitted_ends_misfired()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let delivery = Arc::new(ExistingOnlyKeyedDelivery::default());
        let (schedule_id, _identity) = first_attempt_died_past_the_deadline(
            &store,
            &service,
            &delivery.keyed,
            FirstAttemptEnd::DispatchStarted,
            "unproven-late-not-admitted",
        )
        .await?;

        let driver = restarted_driver(&service, &store, delivery.clone());
        let report = driver.tick_once().await?;
        assert_eq!(report.fault_count(), 0);
        let misfired =
            wait_for_occurrence_phase(&service, &schedule_id, OccurrencePhase::Misfired).await?;
        assert_eq!(misfired.attempt_count, 2);
        assert_eq!(
            delivery.existing_calls.lock().await.as_slice(),
            &[ExistingDelivery::UnprovenLate]
        );
        assert!(
            delivery.keyed.admissions.lock().await.is_empty(),
            "nothing is admitted"
        );
        Ok(())
    }

    /// Only the dispatch start was recorded, but the target did admit the
    /// input: the late reclaim finds that admission, and the occurrence ends
    /// with the input's own outcome. Before the reclaim asked the target, it
    /// ended Misfired.
    #[tokio::test]
    async fn unproven_late_redelivery_the_target_admitted_ends_with_its_input()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let delivery = Arc::new(ExistingOnlyKeyedDelivery::default());
        let (schedule_id, identity) = first_attempt_died_past_the_deadline(
            &store,
            &service,
            &delivery.keyed,
            FirstAttemptEnd::AdmittedUnrecorded,
            "unproven-late-admitted",
        )
        .await?;

        let driver = restarted_driver(&service, &store, delivery.clone());
        driver.tick_once().await?;
        let waiting =
            wait_for_occurrence_phase(&service, &schedule_id, OccurrencePhase::AwaitingCompletion)
                .await?;
        assert_eq!(waiting.attempt_count, 2);
        assert_eq!(
            delivery.existing_calls.lock().await.as_slice(),
            &[ExistingDelivery::UnprovenLate]
        );
        delivery
            .keyed
            .settle(
                &identity.idempotency_key,
                DeliveryTerminal::runtime_completion(
                    RuntimeCompletionOutcome::Abandoned,
                    Some("the admitted input failed".to_string()),
                    None,
                ),
            )
            .await;
        let failed =
            wait_for_occurrence_phase(&service, &schedule_id, OccurrencePhase::DeliveryFailed)
                .await?;
        assert_eq!(
            failed.failure_class,
            Some(OccurrenceFailureClass::RuntimeRejected)
        );
        Ok(())
    }

    /// A driver restarted after the executor died whose target probe answers
    /// Busy: the earlier attempt's input is still running on the target.
    fn restarted_driver_onto_a_busy_target(
        service: &ScheduleService,
        store: &Arc<dyn ScheduleStore>,
        delivery: Arc<dyn ScheduleTargetDelivery>,
    ) -> ScheduleDriver {
        ScheduleDriver::new(
            service.clone(),
            store.clone(),
            Arc::new(StaticProbe(TargetProbeOutcome::Busy {
                detail: Some("the earlier attempt's input is still running".to_string()),
            })),
            delivery,
            "restarted-owner",
            ScheduleDriverConfig {
                claim_limit: 8,
                lease_duration: Duration::seconds(30),
            },
        )
    }

    /// The one occurrence of `schedule_id`, read right after a tick.
    async fn the_occurrence(
        service: &ScheduleService,
        schedule_id: &crate::ScheduleId,
    ) -> Result<Occurrence, ScheduleDomainError> {
        let mut occurrences = service.list_occurrences(schedule_id).await?;
        assert_eq!(occurrences.len(), 1, "one occurrence: {occurrences:?}");
        Ok(occurrences.remove(0))
    }

    /// An admitted delivery reclaimed while its input still runs, under
    /// skip_if_running: the probe answers Busy, but the redelivery starts no
    /// new run, so the overlap policy does not end it. It replays the
    /// admitted input, and the occurrence ends with that input's outcome.
    /// Before the probe resolution knew the claim's redelivery it ended
    /// Skipped with target_busy.
    #[tokio::test]
    async fn admitted_reclaim_onto_a_busy_target_ends_with_its_input()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let delivery = Arc::new(ExistingOnlyKeyedDelivery::default());
        let (schedule_id, identity) = first_attempt_died_past_the_deadline(
            &store,
            &service,
            &delivery.keyed,
            FirstAttemptEnd::AdmissionRecorded,
            "admitted-reclaim-busy-target",
        )
        .await?;

        let driver = restarted_driver_onto_a_busy_target(&service, &store, delivery.clone());
        let report = driver.tick_once().await?;
        assert_eq!(report.fault_count(), 0);
        let reclaimed = the_occurrence(&service, &schedule_id).await?;
        assert!(
            !matches!(
                reclaimed.phase,
                OccurrencePhase::Skipped | OccurrencePhase::Misfired
            ),
            "a busy target must not end an admitted redelivery: {:?} {:?}",
            reclaimed.phase,
            reclaimed.failure_class
        );
        let waiting =
            wait_for_occurrence_phase(&service, &schedule_id, OccurrencePhase::AwaitingCompletion)
                .await?;
        assert_eq!(waiting.attempt_count, 2);
        assert_eq!(
            delivery.existing_calls.lock().await.as_slice(),
            &[ExistingDelivery::Admitted]
        );
        assert_eq!(
            delivery.keyed.admissions.lock().await.as_slice(),
            &[
                RuntimeDeliveryOutcome::AdmissionAccepted,
                RuntimeDeliveryOutcome::AdmissionDeduplicated
            ],
            "the redelivery replays the first admission"
        );

        delivery
            .keyed
            .settle(
                &identity.idempotency_key,
                DeliveryTerminal::runtime_completion(
                    RuntimeCompletionOutcome::Completed,
                    None,
                    None,
                ),
            )
            .await;
        let completed =
            wait_for_occurrence_phase(&service, &schedule_id, OccurrencePhase::Completed).await?;
        assert_eq!(completed.attempt_count, 2);
        assert_eq!(completed.failure_class, None);
        Ok(())
    }

    #[tokio::test]
    async fn in_window_busy_reclaim_retries_only_the_lookup_after_a_deferral()
    -> Result<(), ScheduleDomainError> {
        let store: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::new());
        let service = ScheduleService::new(store.clone());
        let mut request = skip_once_request("busy-lookup", Duration::seconds(1));
        request.overlap_policy = OverlapPolicy::SkipIfRunning;
        let schedule = service.create(request).await?;
        let _first = claim_and_start_dispatch_without_waiter(&store, Duration::zero()).await?;
        let delivery = Arc::new(DeferringDelivery::deferring(0, 1));
        let driver = restarted_driver_onto_a_busy_target(&service, &store, delivery.clone());
        driver.tick_once().await?;
        let skipped =
            wait_for_occurrence_phase(&service, &schedule.schedule_id, OccurrencePhase::Skipped)
                .await?;
        assert_eq!(skipped.attempt_count, 2);
        assert_eq!(
            skipped.failure_class,
            Some(OccurrenceFailureClass::TargetBusy)
        );
        assert_eq!(delivery.existing_asks.load(Ordering::SeqCst), 2);
        assert!(delivery.fresh_asks().is_empty());
        Ok(())
    }

    // A pin is recorded before target admission. A restart can find the
    // same session running unrelated work even though this key never ran.
    #[tokio::test]
    async fn in_window_busy_reclaim_never_submits_fresh_to_the_pinned_session()
    -> Result<(), ScheduleDomainError> {
        let store: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::new());
        let service = ScheduleService::new(store.clone());
        let delivery = Arc::new(ExistingOnlyKeyedDelivery::default());
        let schedule = service
            .create(resident_probe_request(MissingTargetPolicy::Skip))
            .await?;
        let first =
            claim_and_start_dispatch_without_waiter(&store, Duration::milliseconds(1)).await?;
        let at = first.dispatched_at_utc.expect("first dispatch");
        let token = first.claim_token().expect("live dispatch");
        let pin = first
            .resolve_resident_session(token, Some(&SessionId::new()), false, at)
            .expect("pin before admission")
            .into_authorized_write();
        let _ = store.commit_occurrence_write(pin).await?;
        // Only the first lease needs to elapse. Its owner made no submission.
        sleep(std::time::Duration::from_millis(2)).await;
        let driver = restarted_driver_onto_a_busy_target(&service, &store, delivery.clone());
        driver.tick_once().await?;
        let row = the_occurrence(&service, &schedule.schedule_id).await?;
        assert!(row.has_resident_session());
        assert!(delivery.keyed.admissions.lock().await.is_empty());
        assert_eq!(row.phase, OccurrencePhase::Skipped);
        assert_eq!(row.failure_class, Some(OccurrenceFailureClass::TargetBusy));
        Ok(())
    }

    // The process lost the admission reply. The active input can be this
    // occurrence's own input, or unrelated work. Only the target can tell.
    #[tokio::test]
    async fn in_window_busy_reclaim_checks_the_original_input_before_skipping()
    -> Result<(), ScheduleDomainError> {
        for admitted in [true, false] {
            let store: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::new());
            let service = ScheduleService::new(store.clone());
            let delivery = Arc::new(ExistingOnlyKeyedDelivery::default());
            let mut request = skip_once_request("busy-reclaim", Duration::seconds(1));
            request.misfire_policy = MisfirePolicy::CatchUpWithin {
                window_seconds: 300,
            };
            request.overlap_policy = OverlapPolicy::SkipIfRunning;
            let TargetBinding::Session(binding) = &request.target else {
                panic!("prompt fixture")
            };
            request.target = TargetBinding::session(SessionTargetBinding::ExactSession {
                session_id: SessionId::new(),
                action: binding.action().clone(),
            });
            let schedule = service.create(request).await?;
            // Expire the lease at claim time so recovery needs no wall-clock sleep.
            let first = claim_and_start_dispatch_without_waiter(&store, Duration::zero()).await?;
            let identity = ScheduleDeliveryIdentity::for_occurrence(&first);
            if admitted {
                drop(delivery.keyed.deliver_occurrence(&first, &identity).await?);
            }

            let driver = restarted_driver_onto_a_busy_target(&service, &store, delivery.clone());
            let report = driver.tick_once().await?;
            assert_eq!(report.fault_count(), 0);
            let reclaimed = the_occurrence(&service, &schedule.schedule_id).await?;
            assert_eq!(reclaimed.attempt_count, 2);
            assert_eq!(
                delivery.existing_calls.lock().await.as_slice(),
                &[ExistingDelivery::UnprovenBusy]
            );
            if !admitted {
                assert_eq!(reclaimed.phase, OccurrencePhase::Skipped);
                assert_eq!(
                    reclaimed.failure_class,
                    Some(OccurrenceFailureClass::TargetBusy)
                );
                assert!(delivery.keyed.admissions.lock().await.is_empty());
                continue;
            }
            assert_eq!(reclaimed.phase, OccurrencePhase::AwaitingCompletion);
            assert_eq!(
                delivery.keyed.admissions.lock().await.as_slice(),
                &[
                    RuntimeDeliveryOutcome::AdmissionAccepted,
                    RuntimeDeliveryOutcome::AdmissionDeduplicated
                ]
            );
            delivery
                .keyed
                .settle(
                    &identity.idempotency_key,
                    DeliveryTerminal::runtime_completion(
                        RuntimeCompletionOutcome::Completed,
                        None,
                        None,
                    ),
                )
                .await;
            wait_for_occurrence_phase(&service, &schedule.schedule_id, OccurrencePhase::Completed)
                .await?;
        }
        Ok(())
    }

    /// Only the dispatch start was recorded, the target did admit the input,
    /// and that input still runs: the late reclaim's probe answers Busy, the
    /// redelivery finds the admission, and the occurrence ends with the
    /// input's outcome. Before the probe resolution knew the claim's
    /// redelivery it ended Skipped with target_busy.
    #[tokio::test]
    async fn unproven_late_reclaim_onto_a_busy_target_ends_with_its_input()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let delivery = Arc::new(ExistingOnlyKeyedDelivery::default());
        let (schedule_id, identity) = first_attempt_died_past_the_deadline(
            &store,
            &service,
            &delivery.keyed,
            FirstAttemptEnd::AdmittedUnrecorded,
            "unproven-late-busy-target",
        )
        .await?;

        let driver = restarted_driver_onto_a_busy_target(&service, &store, delivery.clone());
        let report = driver.tick_once().await?;
        assert_eq!(report.fault_count(), 0);
        let reclaimed = the_occurrence(&service, &schedule_id).await?;
        assert!(
            !matches!(
                reclaimed.phase,
                OccurrencePhase::Skipped | OccurrencePhase::Misfired
            ),
            "a busy target must not end an unproven late redelivery the target admitted: {:?} {:?}",
            reclaimed.phase,
            reclaimed.failure_class
        );
        let waiting =
            wait_for_occurrence_phase(&service, &schedule_id, OccurrencePhase::AwaitingCompletion)
                .await?;
        assert_eq!(waiting.attempt_count, 2);
        assert_eq!(
            delivery.existing_calls.lock().await.as_slice(),
            &[ExistingDelivery::UnprovenLate]
        );
        assert_eq!(
            delivery.keyed.admissions.lock().await.as_slice(),
            &[
                RuntimeDeliveryOutcome::AdmissionAccepted,
                RuntimeDeliveryOutcome::AdmissionDeduplicated
            ],
            "the redelivery replays the first admission"
        );

        delivery
            .keyed
            .settle(
                &identity.idempotency_key,
                DeliveryTerminal::runtime_completion(
                    RuntimeCompletionOutcome::Completed,
                    None,
                    None,
                ),
            )
            .await;
        let completed =
            wait_for_occurrence_phase(&service, &schedule_id, OccurrencePhase::Completed).await?;
        assert_eq!(completed.attempt_count, 2);
        Ok(())
    }

    /// Only the dispatch start was recorded, the target never admitted the
    /// delivery, and it is busy with other work: the late reclaim still asks
    /// the target rather than skipping, and the occurrence ends Misfired
    /// with nothing admitted, as with a ready target. Before the probe
    /// resolution knew the claim's redelivery it ended Skipped with
    /// target_busy.
    #[tokio::test]
    async fn unproven_late_reclaim_onto_a_busy_target_that_never_admitted_it_misfires()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let delivery = Arc::new(ExistingOnlyKeyedDelivery::default());
        let (schedule_id, _identity) = first_attempt_died_past_the_deadline(
            &store,
            &service,
            &delivery.keyed,
            FirstAttemptEnd::DispatchStarted,
            "unproven-late-busy-not-admitted",
        )
        .await?;

        let driver = restarted_driver_onto_a_busy_target(&service, &store, delivery.clone());
        let report = driver.tick_once().await?;
        assert_eq!(report.fault_count(), 0);
        let ended = the_occurrence(&service, &schedule_id).await?;
        assert_eq!(
            (ended.phase, ended.failure_class),
            (OccurrencePhase::Misfired, None),
            "the redelivery asks the target and misfires, never skips as busy"
        );
        assert_eq!(ended.attempt_count, 2);
        assert_eq!(
            delivery.existing_calls.lock().await.as_slice(),
            &[ExistingDelivery::UnprovenLate]
        );
        assert!(
            delivery.keyed.admissions.lock().await.is_empty(),
            "nothing is admitted"
        );
        Ok(())
    }

    /// A redelivery claimed after the first attempt ended as `end`, onto a
    /// target whose probe answers Missing, under `missing_target_policy`: one
    /// restarted tick. Returns the ended occurrence, the stages of its
    /// receipts, and the delivery.
    async fn redelivery_onto_a_missing_target(
        end: FirstAttemptEnd,
        missing_target_policy: MissingTargetPolicy,
        name: &str,
    ) -> Result<
        (
            Occurrence,
            Vec<DeliveryReceiptStage>,
            Arc<ExistingOnlyKeyedDelivery>,
        ),
        ScheduleDomainError,
    > {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let delivery = Arc::new(ExistingOnlyKeyedDelivery::default());
        let (schedule_id, _identity) = first_attempt_died_past_the_deadline_under(
            &store,
            &service,
            &delivery.keyed,
            end,
            name,
            missing_target_policy,
        )
        .await?;

        let driver = ScheduleDriver::new(
            service.clone(),
            store.clone(),
            Arc::new(StaticProbe(TargetProbeOutcome::Missing {
                detail: Some("the target session is gone".to_string()),
            })),
            delivery.clone(),
            "restarted-owner",
            ScheduleDriverConfig {
                claim_limit: 8,
                lease_duration: Duration::seconds(30),
            },
        );
        let report = driver.tick_once().await?;
        assert_eq!(report.fault_count(), 0);
        let ended = the_occurrence(&service, &schedule_id).await?;
        let stages = store
            .list_receipts(&ended.occurrence_id)
            .await?
            .into_iter()
            .map(|receipt| receipt.stage)
            .collect();
        Ok((ended, stages, delivery))
    }

    /// An admitted redelivery whose target is gone follows the missing-target
    /// policy, as any claim does: skip ends it Skipped and mark_misfired ends
    /// it Misfired, both with target_missing, and the target is never asked
    /// for the earlier admission. The receipts keep the first attempt's
    /// admission, so a Skipped ending does not read as a delivery that never
    /// ran.
    #[tokio::test]
    async fn an_admitted_redelivery_onto_a_missing_target_follows_the_missing_target_policy()
    -> Result<(), ScheduleDomainError> {
        for (policy, phase) in [
            (MissingTargetPolicy::Skip, OccurrencePhase::Skipped),
            (MissingTargetPolicy::MarkMisfired, OccurrencePhase::Misfired),
        ] {
            let (ended, stages, delivery) = redelivery_onto_a_missing_target(
                FirstAttemptEnd::AdmissionRecorded,
                policy.clone(),
                &format!("admitted-redelivery-missing-target-{policy:?}"),
            )
            .await?;
            assert_eq!(
                (ended.phase, ended.failure_class),
                (phase, Some(OccurrenceFailureClass::TargetMissing)),
                "{policy:?}"
            );
            assert_eq!(ended.attempt_count, 2, "{policy:?}");
            assert!(
                delivery.existing_calls.lock().await.is_empty(),
                "{policy:?}: the probe ends the redelivery before the target is asked"
            );
            assert_eq!(
                delivery.keyed.admissions.lock().await.as_slice(),
                &[RuntimeDeliveryOutcome::AdmissionAccepted],
                "{policy:?}: only the first attempt was admitted"
            );
            assert!(
                stages.contains(&DeliveryReceiptStage::DispatchAccepted),
                "{policy:?}: the receipts keep the first attempt's admission: {stages:?}"
            );
        }
        Ok(())
    }

    /// An unproven late redelivery whose target is gone follows the
    /// missing-target policy too: under skip it ends Skipped with
    /// target_missing, not Misfired as a target that answers not admitted
    /// would end it. Nothing is admitted.
    #[tokio::test]
    async fn an_unproven_late_redelivery_onto_a_missing_target_follows_the_missing_target_policy()
    -> Result<(), ScheduleDomainError> {
        for (policy, phase) in [
            (MissingTargetPolicy::Skip, OccurrencePhase::Skipped),
            (MissingTargetPolicy::MarkMisfired, OccurrencePhase::Misfired),
        ] {
            let (ended, stages, delivery) = redelivery_onto_a_missing_target(
                FirstAttemptEnd::DispatchStarted,
                policy.clone(),
                &format!("unproven-late-missing-target-{policy:?}"),
            )
            .await?;
            assert_eq!(
                (ended.phase, ended.failure_class),
                (phase, Some(OccurrenceFailureClass::TargetMissing)),
                "{policy:?}"
            );
            assert_eq!(ended.attempt_count, 2, "{policy:?}");
            assert!(
                delivery.existing_calls.lock().await.is_empty(),
                "{policy:?}: the probe ends the redelivery before the target is asked"
            );
            assert!(
                delivery.keyed.admissions.lock().await.is_empty(),
                "{policy:?}: nothing is admitted"
            );
            assert!(
                stages.contains(&DeliveryReceiptStage::DispatchStarted)
                    && !stages.contains(&DeliveryReceiptStage::DispatchAccepted),
                "{policy:?}: {stages:?}"
            );
        }
        Ok(())
    }

    /// An implementation that keeps the trait's default never delivers an
    /// unproven late occurrence fresh: the default answers not admitted, and
    /// the occurrence ends Misfired as before, with no second delivery. A
    /// default that called `deliver_occurrence` here would admit it.
    #[tokio::test]
    async fn default_existing_delivery_never_delivers_an_unproven_late_occurrence()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let delivery = Arc::new(KeyedInputDelivery::default());
        let (schedule_id, _identity) = first_attempt_died_past_the_deadline(
            &store,
            &service,
            &delivery,
            FirstAttemptEnd::DispatchStarted,
            "default-unproven-late",
        )
        .await?;

        let driver = restarted_driver(&service, &store, delivery.clone());
        driver.tick_once().await?;
        let misfired =
            wait_for_occurrence_phase(&service, &schedule_id, OccurrencePhase::Misfired).await?;
        assert_eq!(misfired.attempt_count, 2);
        assert!(
            delivery.admissions.lock().await.is_empty(),
            "the default delivers nothing"
        );
        Ok(())
    }

    /// No dispatch was recorded at all: past the deadline the misfire policy
    /// decides as before, and nothing is reclaimed.
    #[tokio::test]
    async fn a_claim_without_a_recorded_dispatch_still_misfires_past_the_deadline()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let schedule = service
            .create(CreateScheduleRequest {
                name: Some("no-recorded-dispatch".into()),
                description: None,
                trigger: TriggerSpec::Once {
                    due_at_utc: Utc::now() - Duration::milliseconds(200),
                },
                target: materialize_on_demand_target("scheduled prompt"),
                misfire_policy: MisfirePolicy::CatchUpWithin { window_seconds: 1 },
                overlap_policy: OverlapPolicy::SkipIfRunning,
                missing_target_policy: MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await?;
        let executor_lease = test_executor_lease(&store).await;
        let claimed = store
            .claim_due_occurrences(
                &executor_lease,
                ClaimDueRequest {
                    owner_id: "dying-process".into(),
                    limit: 1,
                    lease_duration: Duration::milliseconds(25),
                },
            )
            .await?;
        store.release_executor_lease(executor_lease).await?;
        assert_eq!(claimed.transitions.len(), 1);
        sleep(std::time::Duration::from_millis(1_200)).await;

        let delivery = Arc::new(ExistingOnlyKeyedDelivery::default());
        let driver = restarted_driver(&service, &store, delivery.clone());
        driver.tick_once().await?;
        driver.tick_once().await?;
        let misfired =
            wait_for_occurrence_phase(&service, &schedule.schedule_id, OccurrencePhase::Misfired)
                .await?;
        assert_eq!(misfired.attempt_count, 1, "no reclaim");
        assert!(delivery.existing_calls.lock().await.is_empty());
        assert!(delivery.keyed.admissions.lock().await.is_empty());
        Ok(())
    }

    /// An admitted delivery whose executors keep dying is reclaimed past its
    /// misfire deadline until its attempts reach the cap. The tick that
    /// expires the last lapsed lease ends it delivery_failed with lease_lost
    /// and reports no fault. Before, that tick reported the refused reclaim
    /// as a row fault, and the next tick failed: its claim scan returned the
    /// exhausted occurrence's DeliveryFailed successor, which the driver took
    /// for a broken store contract, leaving the rest of that tick's claims
    /// undelivered.
    #[tokio::test]
    async fn an_admitted_delivery_that_used_up_its_reclaims_ends_lease_lost_in_one_clean_tick()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let delivery = Arc::new(ExistingOnlyKeyedDelivery::default());
        let (schedule_id, _identity) = first_attempt_died_past_the_deadline(
            &store,
            &service,
            &delivery.keyed,
            FirstAttemptEnd::AdmissionRecorded,
            "admitted-reclaims-used-up",
        )
        .await?;
        // Every later executor dies too: each reclaim up to the cap lapses.
        for attempt in 2..=crate::lifecycle::ADMITTED_RECLAIM_ATTEMPT_CAP {
            let executor_lease = test_executor_lease(&store).await;
            let reclaimed = store
                .claim_due_occurrences(
                    &executor_lease,
                    ClaimDueRequest {
                        owner_id: "dying-process".into(),
                        limit: 1,
                        lease_duration: Duration::milliseconds(25),
                    },
                )
                .await?;
            store.release_executor_lease(executor_lease).await?;
            assert!(
                reclaimed.row_faults.is_empty(),
                "{:?}",
                reclaimed.row_faults
            );
            assert_eq!(
                the_occurrence(&service, &schedule_id).await?.attempt_count,
                attempt
            );
            sleep(std::time::Duration::from_millis(50)).await;
        }

        let driver = restarted_driver(&service, &store, delivery.clone());
        let report = driver.tick_once().await?;
        assert_eq!(
            report.fault_count(),
            0,
            "the refused reclaim at the cap is no incident"
        );
        let ended = the_occurrence(&service, &schedule_id).await?;
        assert_eq!(
            (ended.phase, ended.failure_class),
            (
                OccurrencePhase::DeliveryFailed,
                Some(OccurrenceFailureClass::LeaseLost)
            )
        );
        assert_eq!(
            ended.attempt_count,
            crate::lifecycle::ADMITTED_RECLAIM_ATTEMPT_CAP
        );
        assert!(
            delivery.existing_calls.lock().await.is_empty(),
            "nothing is redelivered past the cap"
        );
        assert_eq!(
            delivery.keyed.admissions.lock().await.as_slice(),
            &[RuntimeDeliveryOutcome::AdmissionAccepted],
            "only the first attempt was admitted"
        );
        Ok(())
    }

    /// Commit only the pre-effect intent-bearing occurrence state, with no
    /// adapter call or live completion waiter. This is the exact durable
    /// crash boundary between intent and target effect.
    async fn claim_and_start_dispatch_without_waiter(
        store: &Arc<dyn ScheduleStore>,
        lease_duration: Duration,
    ) -> Result<Occurrence, ScheduleDomainError> {
        let executor_lease = test_executor_lease(store).await;
        let claimed = store
            .claim_due_occurrences(
                &executor_lease,
                ClaimDueRequest {
                    owner_id: "other-process".into(),
                    limit: 1,
                    lease_duration,
                },
            )
            .await?;
        store.release_executor_lease(executor_lease).await?;
        let occurrence = claimed
            .transitions
            .into_iter()
            .next()
            .ok_or_else(|| ScheduleDomainError::Internal("expected a claim".to_string()))?
            .successor()
            .clone();
        let identity = ScheduleDeliveryIdentity::for_occurrence(&occurrence);
        let commit = store
            .transition_occurrence_with_receipt_if_current(
                &occurrence.occurrence_id,
                occurrence.attempt_count,
                occurrence.claim_token(),
                OccurrenceLifecycleInput::DispatchStarted {
                    correlation_id: Some(identity.correlation_id),
                    at_utc: claimed.store_now_utc,
                },
                None,
            )
            .await?
            .ok_or_else(|| {
                ScheduleDomainError::Internal(
                    "claim evidence went stale before dispatch intent".to_string(),
                )
            })?;
        Ok(commit.successor().clone())
    }

    /// Claim an occurrence through the store and drive it to
    /// AwaitingCompletion through the occurrence authority without spawning
    /// a waiter task — the durable footprint of a deliverer that crashed (or
    /// lives in another process).
    async fn claim_and_dispatch_without_waiter(
        store: &Arc<dyn ScheduleStore>,
        lease_duration: Duration,
    ) -> Result<Occurrence, ScheduleDomainError> {
        let executor_lease = test_executor_lease(store).await;
        let claimed = store
            .claim_due_occurrences(
                &executor_lease,
                ClaimDueRequest {
                    owner_id: "other-process".into(),
                    limit: 1,
                    lease_duration,
                },
            )
            .await?;
        store.release_executor_lease(executor_lease).await?;
        let occurrence = claimed
            .transitions
            .into_iter()
            .next()
            .ok_or_else(|| ScheduleDomainError::Internal("expected a claim".to_string()))?
            .successor()
            .clone();
        let dispatch_mutator = occurrence
            .apply(OccurrenceLifecycleInput::DispatchStarted {
                correlation_id: Some("other-process-dispatch".into()),
                at_utc: claimed.store_now_utc,
            })
            .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?;
        let dispatch_commit = store
            .commit_occurrence_write(dispatch_mutator.into_authorized_write())
            .await?;
        assert_eq!(
            dispatch_commit.effects(),
            &[OccurrenceLifecycleEffect::DispatchStarted]
        );
        let await_mutator = dispatch_commit
            .successor()
            .clone()
            .apply(OccurrenceLifecycleInput::AwaitCompletion {
                at_utc: claimed.store_now_utc,
            })
            .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?;
        let await_commit = store
            .commit_occurrence_write(await_mutator.into_authorized_write())
            .await?;
        assert_eq!(
            await_commit.effects(),
            &[OccurrenceLifecycleEffect::AwaitingCompletion]
        );
        Ok(await_commit.successor().clone())
    }

    /// Stale-completion FENCING still holds under the renewal contract: when
    /// a genuinely dead deliverer's attempt (no live waiter in this process)
    /// is reclaimed, a late completion arriving with the expired attempt's
    /// claim evidence must not overwrite the reclaimed attempt.
    #[tokio::test]
    async fn late_completion_from_expired_attempt_does_not_overwrite_reclaimed_attempt()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let schedule = service
            .create(CreateScheduleRequest {
                name: Some("late-completion".into()),
                description: None,
                trigger: TriggerSpec::Once {
                    due_at_utc: Utc::now() - Duration::seconds(1),
                },
                target: materialize_on_demand_target("scheduled prompt"),
                misfire_policy: MisfirePolicy::Skip,
                overlap_policy: OverlapPolicy::SkipIfRunning,
                missing_target_policy: MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await?;

        // Attempt 1 belongs to a "crashed" deliverer: dispatched durably,
        // but with no live waiter and no renewal in this process. Keep its
        // stale snapshot to replay the zombie completion later.
        let stale_attempt =
            claim_and_dispatch_without_waiter(&store, Duration::milliseconds(25)).await?;
        sleep(std::time::Duration::from_millis(35)).await;

        // The driver reclaims the expired attempt and dispatches attempt 2.
        let delivery = Arc::new(ControlledCompletionDelivery::default());
        let driver = ScheduleDriver::new(
            service.clone(),
            store.clone(),
            Arc::new(ReadyProbe),
            delivery.clone(),
            "driver-owner",
            ScheduleDriverConfig {
                claim_limit: 8,
                lease_duration: Duration::seconds(30),
            },
        );
        driver.tick_once().await?;
        wait_for_sender_count(&delivery, 1).await;
        wait_for_occurrence_attempt(&service, &schedule.schedule_id, 2).await?;

        // The zombie deliverer's completion arrives bearing attempt 1's
        // claim evidence; the store screen must reject it.
        complete_dispatched_occurrence(
            store.clone(),
            stale_attempt,
            Ok(DeliveryTerminal::completed(None)),
        )
        .await?;

        let after_stale_completion = service
            .list_occurrences(&schedule.schedule_id)
            .await?
            .into_iter()
            .next()
            .ok_or_else(|| ScheduleDomainError::Internal("occurrence should exist".to_string()))?;
        assert_eq!(after_stale_completion.attempt_count, 2);
        assert_eq!(
            after_stale_completion.phase,
            OccurrencePhase::AwaitingCompletion
        );

        let second_attempt = delivery.senders.lock().await.remove(0);
        second_attempt
            .send(DeliveryTerminal::completed(None))
            .expect("second attempt sender should be open");

        let completed =
            wait_for_occurrence_phase(&service, &schedule.schedule_id, OccurrencePhase::Completed)
                .await?;
        assert_eq!(completed.attempt_count, 2);
        let receipts = store.list_receipts(&completed.occurrence_id).await?;
        assert_eq!(
            receipts.last().map(|receipt| receipt.attempt),
            Some(2),
            "late completion from the expired lease must not overwrite the reclaimed attempt"
        );
        Ok(())
    }

    #[tokio::test]
    async fn paused_claimed_occurrence_is_released_before_probe_or_delivery()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let schedule = service
            .create(CreateScheduleRequest {
                name: Some("pause-claimed".into()),
                description: None,
                trigger: TriggerSpec::Once {
                    due_at_utc: Utc::now() - Duration::seconds(1),
                },
                target: materialize_on_demand_target("scheduled prompt"),
                misfire_policy: MisfirePolicy::Skip,
                overlap_policy: OverlapPolicy::SkipIfRunning,
                missing_target_policy: MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await?;
        let probe = Arc::new(CountingProbe::default());
        let delivery = Arc::new(CountingDelivery::default());
        let driver = ScheduleDriver::new(
            service.clone(),
            store.clone(),
            probe.clone(),
            delivery.clone(),
            "driver-owner",
            ScheduleDriverConfig {
                claim_limit: 8,
                lease_duration: Duration::seconds(30),
            },
        );
        let executor_lease = test_executor_lease(&store).await;
        let claimed = store
            .claim_due_occurrences(
                &executor_lease,
                ClaimDueRequest {
                    owner_id: "driver-owner".into(),
                    limit: 1,
                    lease_duration: Duration::seconds(30),
                },
            )
            .await?;
        store.release_executor_lease(executor_lease).await?;
        let occurrence = claimed
            .transitions
            .into_iter()
            .next()
            .expect("claimed occurrence")
            .successor()
            .clone();
        service.pause(&schedule.schedule_id).await?;

        let terminalized = driver
            .handle_claimed_occurrence(occurrence.clone(), claimed.store_now_utc, None)
            .await?;
        let current = service
            .list_occurrences(&schedule.schedule_id)
            .await?
            .into_iter()
            .find(|item| item.occurrence_id == occurrence.occurrence_id)
            .expect("occurrence should still exist");

        assert!(!terminalized, "paused claimed work should be frozen");
        assert_eq!(current.phase, OccurrencePhase::Pending);
        assert_eq!(*probe.calls.lock().await, 0, "pause should block probes");
        assert_eq!(
            *delivery.calls.lock().await,
            0,
            "pause should block delivery"
        );
        let receipts = store.list_receipts(&current.occurrence_id).await?;
        assert!(
            receipts
                .iter()
                .any(|receipt| receipt.stage == DeliveryReceiptStage::LeaseExpired),
            "pause should release the claim immediately"
        );
        Ok(())
    }

    /// The receipt detail the occurrence machine writes for a claim given back
    /// before its dispatch start was recorded.
    const CLAIM_RELEASE_DETAIL: &str = "claim released because dispatch could not start";

    /// A one-shot schedule under the default `skip` policy (30 s grace) that
    /// came due `overdue` ago.
    fn skip_once_request(name: &str, overdue: Duration) -> CreateScheduleRequest {
        CreateScheduleRequest {
            name: Some(name.into()),
            description: None,
            trigger: TriggerSpec::Once {
                due_at_utc: Utc::now() - overdue,
            },
            target: materialize_on_demand_target("scheduled prompt"),
            misfire_policy: MisfirePolicy::Skip,
            overlap_policy: OverlapPolicy::AllowConcurrent,
            missing_target_policy: MissingTargetPolicy::MarkMisfired,
            labels: BTreeMap::new(),
            planning_horizon_days: Some(1),
            planning_horizon_occurrences: Some(1),
        }
    }

    fn resident_probe_request(missing: MissingTargetPolicy) -> CreateScheduleRequest {
        let mut request = skip_once_request("resident-probe", Duration::seconds(1));
        request.missing_target_policy = missing;
        request.overlap_policy = OverlapPolicy::SkipIfRunning;
        let TargetBinding::Session(binding) = &request.target else {
            panic!("prompt fixture")
        };
        request.target = TargetBinding::identity(crate::IdentityTargetBinding::resumable(
            r#"mob_member:{"schema":"meerkat.schedule.mob_member_identity.v2","mob_id":"crew","member":"scout"}"#,
            binding.action().clone(),
        ));
        request
    }

    #[tokio::test]
    async fn fast_resident_rejection_survives_the_session_binding_commit()
    -> Result<(), ScheduleDomainError> {
        struct RejectResident {
            store: Arc<dyn ScheduleStore>,
            calls: AtomicUsize,
        }

        #[async_trait]
        impl ScheduleTargetDelivery for RejectResident {
            async fn deliver_occurrence(
                &self,
                occurrence: &Occurrence,
                identity: &ScheduleDeliveryIdentity,
            ) -> Result<DeliveryDispatch, ScheduleDomainError> {
                self.calls.fetch_add(1, Ordering::SeqCst);
                assert!(!occurrence.has_resident_session());
                // Like the resident adapter, commit the session before asking
                // the runtime. The rejection arrives before any lease renewal.
                let write = occurrence
                    .clone()
                    .resolve_resident_session(
                        occurrence.claim_token().expect("active dispatch"),
                        Some(&SessionId::new()),
                        false,
                        self.store.get_store_time_utc().await?,
                    )
                    .expect("first resident binding")
                    .into_authorized_write();
                let bound = self.store.commit_occurrence_write(write).await?;
                assert!(bound.successor().has_resident_session());

                let mut receipt = DeliveryReceipt::new(
                    occurrence.occurrence_id.clone(),
                    occurrence.attempt_count,
                    DeliveryReceiptStage::DispatchStarted,
                );
                receipt.correlation_id = Some(identity.correlation_id.clone());
                Ok(DeliveryDispatch {
                    receipt,
                    correlation_id: Some(identity.correlation_id.clone()),
                    materialized_session_id: None,
                    completion: Box::pin(async {
                        Ok(DeliveryTerminal::delivery_failed(
                            "resident refused the input",
                            DeliveryFailureReason::RuntimeRejected,
                        ))
                    }),
                })
            }
        }

        let store: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::new());
        let service = ScheduleService::new(store.clone());
        let schedule = service
            .create(resident_probe_request(MissingTargetPolicy::Skip))
            .await?;
        let delivery = Arc::new(RejectResident {
            store: store.clone(),
            calls: AtomicUsize::new(0),
        });
        let driver = default_config_driver(
            &service,
            store.clone(),
            Arc::new(ReadyProbe),
            delivery.clone(),
        );
        let report = driver.tick_once().await?;
        assert_eq!(report.claimed_occurrences, 1);
        assert_eq!(report.fault_count(), 0);
        let failed = wait_for_occurrence_phase(
            &service,
            &schedule.schedule_id,
            OccurrencePhase::DeliveryFailed,
        )
        .await?;
        assert!(failed.has_resident_session());
        assert_eq!(failed.attempt_count, 1);
        assert_eq!(
            failed.failure_class,
            Some(OccurrenceFailureClass::RuntimeRejected)
        );
        assert_eq!(
            failed.failure_detail.as_deref(),
            Some("resident refused the input")
        );
        let receipts = store.list_receipts(&failed.occurrence_id).await?;
        assert!(
            receipts
                .iter()
                .all(|r| r.stage != DeliveryReceiptStage::DispatchAccepted)
        );
        assert_eq!(
            receipts.last().map(|r| &r.stage),
            Some(&DeliveryReceiptStage::DeliveryFailed)
        );
        assert_eq!(driver.tick_once().await?.claimed_occurrences, 0);
        assert_eq!(delivery.calls.load(Ordering::SeqCst), 1);
        Ok(())
    }

    // A legacy dispatch may have reached the runtime before its resident
    // session was pinned. The missing member cannot settle it on any retry.
    // At exhaustion the outcome describes the scheduler's evidence only.
    #[tokio::test]
    async fn missing_resident_keeps_uncertain_and_recorded_dispatch_until_reclaim_cap()
    -> Result<(), ScheduleDomainError> {
        let cap = crate::lifecycle::ADMITTED_RECLAIM_ATTEMPT_CAP;
        for recorded in [false, true] {
            let store: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::new());
            let service = ScheduleService::new(store.clone());
            let mut request = resident_probe_request(MissingTargetPolicy::Skip);
            request.trigger = TriggerSpec::Once {
                due_at_utc: Utc::now() - Duration::milliseconds(200),
            };
            request.misfire_policy = MisfirePolicy::CatchUpWithin { window_seconds: 1 };
            let schedule = service.create(request).await?;
            let delivery = Arc::new(ExistingOnlyKeyedDelivery::default());
            let driver = default_config_driver(
                &service,
                store.clone(),
                Arc::new(StaticProbe(TargetProbeOutcome::Missing { detail: None })),
                delivery.clone(),
            );
            let lease_duration = Duration::milliseconds(100);
            let first = claim_and_start_dispatch_without_waiter(&store, lease_duration).await?;
            let identity = ScheduleDeliveryIdentity::for_occurrence(&first);
            drop(delivery.keyed.deliver_occurrence(&first, &identity).await?);
            if recorded {
                let _accepted = store
                    .transition_occurrence_with_receipt_if_current(
                        &first.occurrence_id,
                        first.attempt_count,
                        first.claim_token(),
                        OccurrenceLifecycleInput::DispatchAccepted {
                            admission_outcome: DeliveryAdmissionOutcome::Accepted,
                            at_utc: Utc::now(),
                        },
                        Some(RuntimeDeliveryOutcome::AdmissionAccepted),
                    )
                    .await?
                    .expect("record first admission");
            }
            sleep(std::time::Duration::from_millis(1_200)).await;
            for attempt in 2..=cap {
                let lease = test_executor_lease(&store).await;
                let scan = store
                    .claim_due_occurrences(
                        &lease,
                        ClaimDueRequest {
                            owner_id: "restarted".into(),
                            limit: 1,
                            lease_duration,
                        },
                    )
                    .await?;
                store.release_executor_lease(lease).await?;
                assert!(scan.row_faults.is_empty(), "{:?}", scan.row_faults);
                let claim = scan
                    .transitions
                    .iter()
                    .find(|commit| commit.successor().phase == OccurrencePhase::Claimed)
                    .expect("reclaimed before exhaustion");
                let (effect, existing) = if recorded {
                    (
                        OccurrenceLifecycleEffect::ReclaimedAfterAdmission,
                        ExistingDelivery::Admitted,
                    )
                } else {
                    (
                        OccurrenceLifecycleEffect::ReclaimedAfterUnprovenDispatch,
                        ExistingDelivery::UnprovenLate,
                    )
                };
                assert!(claim.effects().contains(&effect));
                let result = driver
                    .start_claimed_dispatch(
                        claim.successor().clone(),
                        scan.store_now_utc,
                        Some(existing),
                    )
                    .await?;
                assert!(matches!(result, ClaimedDispatchStart::Started { .. }));
                let stored = only_occurrence(&service, &schedule.schedule_id).await?;
                assert_eq!(stored.attempt_count, attempt);
                assert_eq!(stored.phase, OccurrencePhase::Dispatching);
                assert!(!stored.has_resident_session());
                assert_eq!(
                    ScheduleDeliveryIdentity::for_occurrence(&stored).idempotency_key,
                    identity.idempotency_key
                );
                // Crash after the missing probe, before the existing input can be recovered.
                sleep(std::time::Duration::from_millis(150)).await;
            }
            let report = driver.tick_once().await?;
            assert_eq!(report.fault_count(), 0);
            assert_eq!(report.claimed_occurrences, 0);
            let ended = only_occurrence(&service, &schedule.schedule_id).await?;
            assert_eq!(ended.attempt_count, cap);
            if recorded {
                assert_eq!(ended.phase, OccurrencePhase::DeliveryFailed);
                assert_eq!(ended.failure_class, Some(OccurrenceFailureClass::LeaseLost));
            } else {
                assert_eq!(ended.phase, OccurrencePhase::Misfired);
            }
            assert!(delivery.existing_calls.lock().await.is_empty());
            assert_eq!(
                delivery.keyed.admissions.lock().await.as_slice(),
                &[RuntimeDeliveryOutcome::AdmissionAccepted]
            );
        }
        Ok(())
    }

    /// A pre-pin dispatch can have a durable start or acceptance but no
    /// session. Exercise the driver's real probe before asking the owner
    /// whether this claim can bind today's session.
    #[tokio::test]
    async fn resident_probe_preserves_unpinned_prior_dispatch_and_fresh_policy()
    -> Result<(), ScheduleDomainError> {
        use crate::AdmissionEvidence;
        for (probe, missing, fresh_phase) in [
            (
                TargetProbeOutcome::Missing { detail: None },
                MissingTargetPolicy::Skip,
                OccurrencePhase::Skipped,
            ),
            (
                TargetProbeOutcome::Missing { detail: None },
                MissingTargetPolicy::MarkMisfired,
                OccurrencePhase::Misfired,
            ),
            (
                TargetProbeOutcome::Busy { detail: None },
                MissingTargetPolicy::Skip,
                OccurrencePhase::Skipped,
            ),
        ] {
            for evidence in [
                AdmissionEvidence::None,
                AdmissionEvidence::Started,
                AdmissionEvidence::Accepted,
            ] {
                let store: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::new());
                let service = ScheduleService::new(store.clone());
                let request = resident_probe_request(missing.clone());
                let schedule = service.create(request).await?;
                if evidence != AdmissionEvidence::None {
                    let first =
                        claim_and_start_dispatch_without_waiter(&store, Duration::milliseconds(25))
                            .await?;
                    if evidence == AdmissionEvidence::Accepted {
                        let _accepted = store
                            .transition_occurrence_with_receipt_if_current(
                                &first.occurrence_id,
                                first.attempt_count,
                                first.claim_token(),
                                OccurrenceLifecycleInput::DispatchAccepted {
                                    admission_outcome: DeliveryAdmissionOutcome::Accepted,
                                    at_utc: Utc::now(),
                                },
                                Some(RuntimeDeliveryOutcome::AdmissionAccepted),
                            )
                            .await?
                            .expect("record first admission");
                    }
                    sleep(std::time::Duration::from_millis(40)).await;
                }
                let lease = test_executor_lease(&store).await;
                let scan = store
                    .claim_due_occurrences(
                        &lease,
                        ClaimDueRequest {
                            owner_id: "restarted".into(),
                            limit: 1,
                            lease_duration: Duration::seconds(30),
                        },
                    )
                    .await?;
                store.release_executor_lease(lease).await?;
                let claim = scan
                    .transitions
                    .iter()
                    .find(|commit| commit.successor().phase == OccurrencePhase::Claimed)
                    .expect("live claim");
                let existing = claim
                    .effects()
                    .contains(&OccurrenceLifecycleEffect::ReclaimedAfterAdmission)
                    .then_some(ExistingDelivery::Admitted);
                assert_eq!(existing.is_some(), evidence == AdmissionEvidence::Accepted);
                let driver = default_config_driver(
                    &service,
                    store.clone(),
                    Arc::new(StaticProbe(probe.clone())),
                    Arc::new(CompletingDelivery::default()),
                );
                let result = driver
                    .start_claimed_dispatch(claim.successor().clone(), scan.store_now_utc, existing)
                    .await?;
                let stored = only_occurrence(&service, &schedule.schedule_id).await?;
                if evidence == AdmissionEvidence::None {
                    assert!(matches!(
                        result,
                        ClaimedDispatchStart::Ended { terminalized: true }
                    ));
                    assert_eq!(stored.phase, fresh_phase);
                    continue;
                }
                let ClaimedDispatchStart::Started { existing, .. } = result else {
                    panic!("dispatch expected for {probe:?} {evidence:?}")
                };
                if evidence == AdmissionEvidence::Started
                    && matches!(probe, TargetProbeOutcome::Busy { .. })
                {
                    assert_eq!(existing, Some(ExistingDelivery::UnprovenBusy));
                }
                assert_eq!(stored.phase, OccurrencePhase::Dispatching);
                assert!(!stored.has_resident_session());
                let token = stored.claim_token().expect("live dispatch token");
                assert!(
                    stored
                        .resolve_resident_session(
                            token,
                            Some(&meerkat_core::SessionId::new()),
                            existing.is_some(),
                            scan.store_now_utc
                        )
                        .is_err(),
                    "no replacement can acquire the legacy delivery"
                );
            }
        }
        Ok(())
    }

    /// A driver with the shipped defaults: a 60 s claim lease, which outlasts
    /// the 30 s `skip` grace.
    fn default_config_driver(
        service: &ScheduleService,
        store: Arc<dyn ScheduleStore>,
        probe: Arc<dyn ScheduleTargetProbe>,
        delivery: Arc<dyn ScheduleTargetDelivery>,
    ) -> ScheduleDriver {
        ScheduleDriver::new(
            service.clone(),
            store,
            probe,
            delivery,
            "driver-owner",
            ScheduleDriverConfig::default(),
        )
    }

    async fn only_occurrence(
        service: &ScheduleService,
        schedule_id: &crate::ScheduleId,
    ) -> Result<Occurrence, ScheduleDomainError> {
        let mut occurrences = service.list_occurrences(schedule_id).await?;
        assert_eq!(occurrences.len(), 1, "one occurrence was planned");
        Ok(occurrences.remove(0))
    }

    /// The receipts of stage `lease_expired`: a lapse, or a claim given back.
    async fn lease_expired_receipts(
        store: &Arc<dyn ScheduleStore>,
        occurrence_id: &crate::OccurrenceId,
    ) -> Result<Vec<DeliveryReceipt>, ScheduleDomainError> {
        Ok(store
            .list_receipts(occurrence_id)
            .await?
            .into_iter()
            .filter(|receipt| receipt.stage == DeliveryReceiptStage::LeaseExpired)
            .collect())
    }

    /// The occurrence was given back once: it is pending again after its
    /// first attempt, with the one receipt that says why, and nothing was
    /// delivered.
    async fn expect_claim_given_back(
        service: &ScheduleService,
        store: &Arc<dyn ScheduleStore>,
        schedule_id: &crate::ScheduleId,
    ) -> Result<Occurrence, ScheduleDomainError> {
        let given_back = only_occurrence(service, schedule_id).await?;
        assert_eq!(
            given_back.phase,
            OccurrencePhase::Pending,
            "the claim is given back instead of outlasting the misfire window"
        );
        assert_eq!(given_back.attempt_count, 1);
        let released = lease_expired_receipts(store, &given_back.occurrence_id).await?;
        assert_eq!(released.len(), 1, "one receipt records the release");
        assert_eq!(released[0].detail.as_deref(), Some(CLAIM_RELEASE_DETAIL));
        assert_eq!(
            released[0].failure_class,
            Some(OccurrenceFailureClass::LeaseLost)
        );
        Ok(given_back)
    }

    /// The occurrence was delivered exactly once, by the claim that followed
    /// the release, and never misfired.
    async fn expect_delivered_by_the_second_claim(
        service: &ScheduleService,
        store: &Arc<dyn ScheduleStore>,
        schedule_id: &crate::ScheduleId,
        delivery: &CompletingDelivery,
    ) -> Result<(), ScheduleDomainError> {
        let completed =
            wait_for_occurrence_phase(service, schedule_id, OccurrencePhase::Completed).await?;
        assert_eq!(
            completed.attempt_count, 2,
            "delivered by the claim that followed the release"
        );
        assert_eq!(
            delivery.dispatched_occurrences.lock().await.as_slice(),
            std::slice::from_ref(&completed.occurrence_id),
            "delivered exactly once"
        );
        let receipts = store.list_receipts(&completed.occurrence_id).await?;
        assert!(
            receipts
                .iter()
                .all(|receipt| receipt.stage != DeliveryReceiptStage::Misfired),
            "the occurrence never misfired: {receipts:?}"
        );
        Ok(())
    }

    /// Under the shipped defaults a claim that lapses is always past its
    /// misfire deadline (60 s lease, 30 s `skip` grace). One transient store
    /// fault on the write that records the dispatch start must not cost the
    /// occurrence: the driver gives the claim back, and the next tick inside
    /// the window claims and delivers it.
    #[tokio::test]
    async fn a_failed_dispatch_start_write_gives_the_claim_back_inside_the_misfire_window()
    -> Result<(), ScheduleDomainError> {
        let inner: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::new());
        let store = Arc::new(ReplyLossStore::new(Arc::clone(&inner)));
        let service = ScheduleService::new(store.clone());
        let schedule = service
            .create(skip_once_request(
                "dispatch-start-fault",
                Duration::seconds(1),
            ))
            .await?;
        let delivery = Arc::new(CompletingDelivery::default());
        let driver = default_config_driver(
            &service,
            store.clone(),
            Arc::new(ReadyProbe),
            delivery.clone(),
        );

        store
            .fail_next_dispatch_start_write
            .store(true, Ordering::SeqCst);
        let failed = driver.tick_once().await;
        assert!(
            matches!(&failed, Err(error) if error.to_string().contains("dispatch start write failed")),
            "the tick reports the store fault: {failed:?}"
        );
        expect_claim_given_back(&service, &inner, &schedule.schedule_id).await?;
        assert!(delivery.dispatched_occurrences.lock().await.is_empty());

        driver.tick_once().await?;
        expect_delivered_by_the_second_claim(&service, &inner, &schedule.schedule_id, &delivery)
            .await
    }

    /// A probe that fails once and then finds the target ready.
    #[derive(Default)]
    struct FailsOnceProbe {
        failed: std::sync::atomic::AtomicBool,
    }

    #[async_trait]
    impl ScheduleTargetProbe for FailsOnceProbe {
        async fn probe_target(
            &self,
            _occurrence: &Occurrence,
        ) -> Result<TargetProbeOutcome, ScheduleDomainError> {
            if self.failed.swap(true, Ordering::SeqCst) {
                Ok(TargetProbeOutcome::Ready)
            } else {
                Err(ScheduleDomainError::Internal(
                    "injected: target probe failed".to_string(),
                ))
            }
        }
    }

    /// The same rule when the target probe fails: the row is claimed with
    /// nothing in flight, so the claim is given back.
    #[tokio::test]
    async fn a_failed_target_probe_gives_the_claim_back_inside_the_misfire_window()
    -> Result<(), ScheduleDomainError> {
        let store: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::new());
        let service = ScheduleService::new(store.clone());
        let schedule = service
            .create(skip_once_request("probe-fault", Duration::seconds(1)))
            .await?;
        let delivery = Arc::new(CompletingDelivery::default());
        let driver = default_config_driver(
            &service,
            store.clone(),
            Arc::new(FailsOnceProbe::default()),
            delivery.clone(),
        );

        let failed = driver.tick_once().await;
        assert!(
            matches!(&failed, Err(error) if error.to_string().contains("target probe failed")),
            "the tick reports the probe fault: {failed:?}"
        );
        expect_claim_given_back(&service, &store, &schedule.schedule_id).await?;
        assert!(delivery.dispatched_occurrences.lock().await.is_empty());

        driver.tick_once().await?;
        expect_delivered_by_the_second_claim(&service, &store, &schedule.schedule_id, &delivery)
            .await
    }

    /// The same rule when the schedule cannot be read before dispatch.
    #[tokio::test]
    async fn a_failed_schedule_read_before_dispatch_gives_the_claim_back()
    -> Result<(), ScheduleDomainError> {
        let inner: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::new());
        let store = Arc::new(ReplyLossStore::new(Arc::clone(&inner)));
        let service = ScheduleService::new(store.clone());
        let schedule = service
            .create(skip_once_request(
                "schedule-read-fault",
                Duration::seconds(1),
            ))
            .await?;
        let delivery = Arc::new(CompletingDelivery::default());
        let driver = default_config_driver(
            &service,
            store.clone(),
            Arc::new(ReadyProbe),
            delivery.clone(),
        );
        let executor_lease = test_executor_lease(&inner).await;
        let claimed = inner
            .claim_due_occurrences(
                &executor_lease,
                ClaimDueRequest {
                    owner_id: "driver-owner".into(),
                    limit: 1,
                    lease_duration: ScheduleDriverConfig::default().lease_duration,
                },
            )
            .await?;
        inner.release_executor_lease(executor_lease).await?;
        let occurrence = claimed
            .transitions
            .into_iter()
            .next()
            .expect("claimed occurrence")
            .successor()
            .clone();

        store.fail_next_schedule_read.store(true, Ordering::SeqCst);
        let failed = driver
            .handle_claimed_occurrence(occurrence, claimed.store_now_utc, None)
            .await;
        assert!(
            matches!(&failed, Err(error) if error.to_string().contains("schedule read failed")),
            "the driver reports the store fault: {failed:?}"
        );
        expect_claim_given_back(&service, &inner, &schedule.schedule_id).await?;
        assert!(delivery.dispatched_occurrences.lock().await.is_empty());

        driver.tick_once().await?;
        expect_delivered_by_the_second_claim(&service, &inner, &schedule.schedule_id, &delivery)
            .await
    }

    /// The store is still down when the driver gives the claim back: the
    /// driver tries once, reports the first fault, and leaves the row to its
    /// lease. It remembers nothing and retries nothing.
    #[tokio::test]
    async fn a_release_that_fails_too_reports_the_first_fault_and_leaves_the_claim_to_its_lease()
    -> Result<(), ScheduleDomainError> {
        let inner: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::new());
        let store = Arc::new(ReplyLossStore::new(Arc::clone(&inner)));
        let service = ScheduleService::new(store.clone());
        let schedule = service
            .create(skip_once_request("release-fault", Duration::seconds(1)))
            .await?;
        let delivery = Arc::new(CompletingDelivery::default());
        let driver = default_config_driver(
            &service,
            store.clone(),
            Arc::new(ReadyProbe),
            delivery.clone(),
        );

        store
            .fail_next_dispatch_start_write
            .store(true, Ordering::SeqCst);
        store
            .fail_other_transition_writes
            .store(1, Ordering::SeqCst);
        let failed = driver.tick_once().await;
        assert!(
            matches!(&failed, Err(error) if error.to_string().contains("dispatch start write failed")),
            "the tick reports the first fault, not the failed release: {failed:?}"
        );
        assert_eq!(
            store.fail_other_transition_writes.load(Ordering::SeqCst),
            0,
            "the driver tried to give the claim back"
        );
        let claimed = only_occurrence(&service, &schedule.schedule_id).await?;
        assert_eq!(
            claimed.phase,
            OccurrencePhase::Claimed,
            "the claim stays and lapses with its lease"
        );
        assert_eq!(claimed.attempt_count, 1);
        assert!(
            lease_expired_receipts(&inner, &claimed.occurrence_id)
                .await?
                .is_empty()
        );

        // Nothing is retried: the next tick finds a live claim and leaves it.
        driver.tick_once().await?;
        assert_eq!(
            only_occurrence(&service, &schedule.schedule_id)
                .await?
                .phase,
            OccurrencePhase::Claimed
        );
        assert!(delivery.dispatched_occurrences.lock().await.is_empty());
        Ok(())
    }

    /// The release carries what the receipt history proves, so a history
    /// that cannot be read proves nothing: the driver sends no release (a
    /// failed read is never taken for an empty history), reports the first
    /// fault, and leaves the claim to its lease.
    #[tokio::test]
    async fn a_failed_receipt_read_sends_no_release_and_leaves_the_claim_to_its_lease()
    -> Result<(), ScheduleDomainError> {
        let inner: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::new());
        let store = Arc::new(ReplyLossStore::new(Arc::clone(&inner)));
        let service = ScheduleService::new(store.clone());
        let schedule = service
            .create(skip_once_request(
                "receipt-read-fault",
                Duration::seconds(1),
            ))
            .await?;
        let delivery = Arc::new(CompletingDelivery::default());
        let driver = default_config_driver(
            &service,
            store.clone(),
            Arc::new(FailsOnceProbe::default()),
            delivery.clone(),
        );

        store.fail_next_receipt_read.store(true, Ordering::SeqCst);
        let failed = driver.tick_once().await;
        assert!(
            matches!(&failed, Err(error) if error.to_string().contains("target probe failed")),
            "the tick reports the probe fault, not the failed read: {failed:?}"
        );
        assert!(
            !store.fail_next_receipt_read.load(Ordering::SeqCst),
            "the driver read the receipt history before it would give the claim back"
        );
        assert_eq!(
            store.release_writes.load(Ordering::SeqCst),
            0,
            "no release is sent on a receipt history that could not be read"
        );
        let claimed = only_occurrence(&service, &schedule.schedule_id).await?;
        assert_eq!(
            claimed.phase,
            OccurrencePhase::Claimed,
            "the claim stays and lapses with its lease"
        );
        assert_eq!(claimed.attempt_count, 1);
        assert!(
            lease_expired_receipts(&inner, &claimed.occurrence_id)
                .await?
                .is_empty()
        );
        assert!(delivery.dispatched_occurrences.lock().await.is_empty());
        Ok(())
    }

    /// Giving a claim back is for a claim with nothing recorded. A reclaim of
    /// an occurrence whose earlier attempt recorded its dispatch keeps its
    /// claim when its dispatch cannot start: its attempts are spent one per
    /// claim lease, as before, never one per failed tick.
    #[tokio::test]
    async fn a_reclaim_of_a_recorded_dispatch_keeps_its_claim_when_its_dispatch_cannot_start()
    -> Result<(), ScheduleDomainError> {
        let store: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::new());
        let service = ScheduleService::new(store.clone());
        let schedule = service
            .create(skip_once_request(
                "recorded-dispatch-fault",
                Duration::seconds(1),
            ))
            .await?;
        // The first attempt records its dispatch start and loses its executor.
        let intent =
            claim_and_start_dispatch_without_waiter(&store, Duration::milliseconds(25)).await?;
        assert_eq!(intent.attempt_count, 1);
        sleep(std::time::Duration::from_millis(35)).await;

        let delivery = Arc::new(CompletingDelivery::default());
        let driver = default_config_driver(
            &service,
            store.clone(),
            Arc::new(FailsOnceProbe::default()),
            delivery.clone(),
        );
        // The reclaim (attempt 2) fails before its dispatch start.
        let failed = driver.tick_once().await;
        assert!(
            matches!(&failed, Err(error) if error.to_string().contains("target probe failed")),
            "the tick reports the probe fault: {failed:?}"
        );
        let kept = only_occurrence(&service, &schedule.schedule_id).await?;
        assert_eq!(
            kept.phase,
            OccurrencePhase::Claimed,
            "a reclaim of a recorded dispatch is not given back"
        );
        assert_eq!(kept.attempt_count, 2);

        // Later ticks find a live claim: no attempt is spent at tick pace.
        driver.tick_once().await?;
        driver.tick_once().await?;
        let kept = only_occurrence(&service, &schedule.schedule_id).await?;
        assert_eq!(kept.phase, OccurrencePhase::Claimed);
        assert_eq!(kept.attempt_count, 2, "attempts follow the claim lease");
        assert!(delivery.dispatched_occurrences.lock().await.is_empty());
        let lapses = lease_expired_receipts(&store, &kept.occurrence_id).await?;
        assert_eq!(
            lapses.len(),
            1,
            "only the first attempt's lapse: {lapses:?}"
        );
        assert_ne!(lapses[0].detail.as_deref(), Some(CLAIM_RELEASE_DETAIL));
        Ok(())
    }

    /// Once the dispatch start is recorded nothing gives the claim back: a
    /// fault after it leaves the occurrence dispatching, for the expiry and
    /// reclaim rules.
    #[tokio::test]
    async fn a_fault_after_the_dispatch_start_gives_no_claim_back()
    -> Result<(), ScheduleDomainError> {
        let inner: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::new());
        let store = Arc::new(ReplyLossStore::new(Arc::clone(&inner)));
        let service = ScheduleService::new(store.clone());
        let schedule = service
            .create(skip_once_request(
                "fault-after-dispatch-start",
                Duration::seconds(1),
            ))
            .await?;
        let delivery = Arc::new(CompletingDelivery::default());
        let driver = default_config_driver(
            &service,
            store.clone(),
            Arc::new(ReadyProbe),
            delivery.clone(),
        );

        // The dispatch start commits; the write that records the admission fails.
        store
            .fail_other_transition_writes
            .store(1, Ordering::SeqCst);
        let failed = driver.tick_once().await;
        assert!(
            matches!(&failed, Err(error) if error.to_string().contains("occurrence write failed")),
            "the tick reports the store fault: {failed:?}"
        );
        assert_eq!(
            store.release_writes.load(Ordering::SeqCst),
            0,
            "no release is sent once the dispatch start is recorded"
        );
        let dispatching = only_occurrence(&service, &schedule.schedule_id).await?;
        assert_eq!(dispatching.phase, OccurrencePhase::Dispatching);
        assert_eq!(dispatching.attempt_count, 1);
        assert!(
            lease_expired_receipts(&inner, &dispatching.occurrence_id)
                .await?
                .is_empty()
        );
        Ok(())
    }

    /// What the injected deferral says.
    const INJECTED_DEFERRAL: &str = "injected: the target is not ready";

    /// One fresh delivery a target was asked for.
    #[derive(Clone)]
    struct FreshAsk {
        idempotency_key: String,
        attempt: u32,
        at: std::time::Instant,
    }

    /// A target that defers deliveries (`DeliveryRepairDeferred`: it admitted
    /// nothing): the first `fresh_deferrals` fresh deliveries and the first
    /// `late_deferrals` redeliveries it is asked for. After that a fresh
    /// delivery completes at once, and a redelivery past the deadline finds
    /// no admission, as the trait's default answers.
    struct DeferringDelivery {
        fresh_deferrals_left: AtomicUsize,
        late_deferrals_left: AtomicUsize,
        fresh_asks: std::sync::Mutex<Vec<FreshAsk>>,
        existing_asks: AtomicUsize,
        /// The target admitted the delivery and its reply was lost: it holds
        /// an admission the driver has no receipt of, which a late question
        /// finds.
        admitted_behind_a_lost_reply: bool,
        accepted_pause: RedrivePause,
        completing: CompletingDelivery,
    }

    impl DeferringDelivery {
        fn deferring(fresh_deferrals: usize, late_deferrals: usize) -> Self {
            Self {
                fresh_deferrals_left: AtomicUsize::new(fresh_deferrals),
                late_deferrals_left: AtomicUsize::new(late_deferrals),
                fresh_asks: std::sync::Mutex::new(Vec::new()),
                existing_asks: AtomicUsize::new(0),
                admitted_behind_a_lost_reply: false,
                accepted_pause: RedrivePause::default(),
                completing: CompletingDelivery::default(),
            }
        }

        /// A target that cannot say whether it admitted the delivery for as
        /// long as it is asked afresh, and that does hold the admission.
        fn admitted_behind_a_lost_reply() -> Self {
            Self {
                admitted_behind_a_lost_reply: true,
                ..Self::deferring(usize::MAX, 0)
            }
        }

        fn defers_this_ask(left: &AtomicUsize) -> bool {
            left.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                left.checked_sub(1)
            })
            .is_ok()
        }

        fn deferred() -> ScheduleDomainError {
            ScheduleDomainError::DeliveryRepairDeferred {
                detail: INJECTED_DEFERRAL.to_string(),
            }
        }

        /// The fresh deliveries the target was asked for so far, in order.
        fn fresh_asks(&self) -> Vec<FreshAsk> {
            self.fresh_asks
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone()
        }
    }

    #[async_trait]
    impl ScheduleTargetDelivery for DeferringDelivery {
        async fn deliver_occurrence(
            &self,
            occurrence: &Occurrence,
            identity: &ScheduleDeliveryIdentity,
        ) -> Result<DeliveryDispatch, ScheduleDomainError> {
            self.fresh_asks
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(FreshAsk {
                    idempotency_key: identity.idempotency_key.clone(),
                    attempt: occurrence.attempt_count,
                    at: std::time::Instant::now(),
                });
            if Self::defers_this_ask(&self.fresh_deferrals_left) {
                return Err(Self::deferred());
            }
            let dispatch = self
                .completing
                .deliver_occurrence(occurrence, identity)
                .await?;
            self.accepted_pause.pause_if_armed().await;
            Ok(dispatch)
        }

        async fn deliver_existing_occurrence(
            &self,
            occurrence: &Occurrence,
            identity: &ScheduleDeliveryIdentity,
            existing: ExistingDelivery,
        ) -> Result<ExistingDeliveryAnswer, ScheduleDomainError> {
            self.existing_asks.fetch_add(1, Ordering::SeqCst);
            if Self::defers_this_ask(&self.late_deferrals_left) {
                return Err(Self::deferred());
            }
            match existing {
                ExistingDelivery::Admitted => self
                    .completing
                    .deliver_occurrence(occurrence, identity)
                    .await
                    .map(ExistingDeliveryAnswer::Dispatch),
                ExistingDelivery::UnprovenLate | ExistingDelivery::UnprovenBusy
                    if self.admitted_behind_a_lost_reply =>
                {
                    self.completing
                        .deliver_occurrence(occurrence, identity)
                        .await
                        .map(ExistingDeliveryAnswer::Dispatch)
                }
                ExistingDelivery::UnprovenBusy => Ok(ExistingDeliveryAnswer::NotAdmittedWhileBusy),
                ExistingDelivery::UnprovenLate => {
                    Ok(ExistingDeliveryAnswer::NotAdmittedPastDeadline)
                }
            }
        }
    }

    /// Every fresh delivery the target was asked for carried the occurrence's
    /// one delivery identity under its first attempt, so the target can
    /// answer a repeat as a repeat.
    fn expect_one_identity_under_the_first_attempt(asks: &[FreshAsk], occurrence: &Occurrence) {
        let identity = ScheduleDeliveryIdentity::for_occurrence(occurrence);
        for (index, ask) in asks.iter().enumerate() {
            assert_eq!(
                ask.idempotency_key, identity.idempotency_key,
                "ask {index} carried another delivery identity"
            );
            assert_eq!(
                ask.attempt, 1,
                "ask {index} came under another attempt than the first claim's"
            );
        }
    }

    /// Tick until the schedule's one occurrence reaches `phase`. Every tick
    /// must succeed; the number of ticks is returned with the occurrence.
    async fn tick_until_phase(
        driver: &ScheduleDriver,
        service: &ScheduleService,
        schedule_id: &crate::ScheduleId,
        phase: OccurrencePhase,
    ) -> Result<(Occurrence, u32), ScheduleDomainError> {
        let give_up = std::time::Instant::now() + FACT_WAIT;
        let mut ticks = 0_u32;
        loop {
            driver.tick_once().await?;
            ticks += 1;
            let occurrence = only_occurrence(service, schedule_id).await?;
            if occurrence.phase == phase {
                return Ok((occurrence, ticks));
            }
            assert!(
                std::time::Instant::now() < give_up,
                "the occurrence never reached {phase:?}: {occurrence:?}"
            );
            sleep(FACT_POLL).await;
        }
    }

    /// How many receipts of the occurrence say it misfired.
    fn misfired_receipts(receipts: &[DeliveryReceipt]) -> usize {
        receipts
            .iter()
            .filter(|receipt| receipt.stage == DeliveryReceiptStage::Misfired)
            .count()
    }

    /// The target becomes ready immediately after deferring once. The
    /// preflight or the renewal can cross the deadline while the original
    /// lease is still live.
    async fn redrive_at_renewal_time(
        preflight_offset: Duration,
        renewal_offset: Duration,
    ) -> Result<(), ScheduleDomainError> {
        let store = Arc::new(ReplyLossStore::new(Arc::new(MemoryScheduleStore::new())));
        let service = ScheduleService::new(store.clone());
        let schedule = service
            .create(skip_once_request("deferred-renewal", Duration::seconds(1)))
            .await?;
        let delivery = Arc::new(DeferringDelivery::deferring(1, 0));
        let driver = default_config_driver(
            &service,
            store.clone(),
            Arc::new(ReadyProbe),
            delivery.clone(),
        );
        let TriggerSpec::Once { due_at_utc } = schedule.trigger else {
            panic!("a one-shot schedule")
        };
        let deadline = schedule
            .misfire_policy
            .misfire_deadline_utc(due_at_utc)
            .expect("skip deadline");
        let renewal = deadline + renewal_offset;
        *store.redrive_clock.lock().await = Some((deadline + preflight_offset, renewal));
        driver.tick_once().await?;
        let deferred = only_occurrence(&service, &schedule.schedule_id).await?;
        assert!(renewal < deferred.lease_expires_at_utc.expect("live lease"));
        if preflight_offset > Duration::zero() {
            assert!(
                driver.dispatcher.redrives.claims().is_empty(),
                "no task after the first delivery consumed the window"
            );
            assert_eq!(delivery.fresh_asks().len(), 1);
            assert_eq!(deferred.phase, OccurrencePhase::Dispatching);
            return Ok(());
        }
        wait_for_no_redrive(&driver.dispatcher.redrives).await;
        let asks = delivery.fresh_asks();
        expect_one_identity_under_the_first_attempt(&asks, &deferred);
        assert_eq!(delivery.existing_asks.load(Ordering::SeqCst), 0);
        if renewal_offset == Duration::zero() {
            assert_eq!(asks.len(), 2, "the deadline millisecond permits one retry");
            let completed = wait_for_occurrence_phase(
                &service,
                &schedule.schedule_id,
                OccurrencePhase::Completed,
            )
            .await?;
            assert_eq!(completed.attempt_count, 1);
        } else {
            assert_eq!(
                asks.len(),
                1,
                "no fresh delivery after renewal crossed the deadline"
            );
            let current = only_occurrence(&service, &schedule.schedule_id).await?;
            assert_eq!(current.phase, OccurrencePhase::Dispatching);
            assert_eq!(current.claim_token(), deferred.claim_token());
            assert_eq!(current.attempt_count, 1);
            assert_eq!(
                current
                    .lease_expires_at_utc
                    .expect("renewed lease")
                    .timestamp_millis(),
                (renewal + driver.dispatcher.lease_duration).timestamp_millis(),
                "the lease renewal committed before the driver stopped"
            );
            assert!(
                store
                    .list_receipts(&current.occurrence_id)
                    .await?
                    .iter()
                    .all(|receipt| receipt.stage != DeliveryReceiptStage::DispatchAccepted)
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn deferred_redrive_renewal_at_the_deadline_repeats_once()
    -> Result<(), ScheduleDomainError> {
        redrive_at_renewal_time(Duration::zero(), Duration::zero()).await
    }

    #[tokio::test]
    async fn deferred_redrive_renewal_past_the_deadline_stops_before_delivery()
    -> Result<(), ScheduleDomainError> {
        redrive_at_renewal_time(Duration::zero(), Duration::milliseconds(1)).await
    }

    #[tokio::test]
    async fn deferred_redrive_rereads_the_clock_after_the_first_delivery()
    -> Result<(), ScheduleDomainError> {
        redrive_at_renewal_time(Duration::milliseconds(1), Duration::milliseconds(1)).await
    }

    /// Under the shipped defaults (60 s lease, 30 s `skip` grace) a claim
    /// that lapses is always past its misfire deadline. A target that defers
    /// one delivery after its dispatch start was recorded (it is not ready
    /// yet, and admitted nothing) must not cost the occurrence: the claim
    /// that met the deferral asks again half a second later, with the same
    /// delivery identity under the same attempt, and the occurrence is
    /// delivered once. No second claim is taken and no further tick is
    /// needed. The tick that met the deferral succeeds.
    #[tokio::test]
    async fn a_delivery_deferred_once_is_asked_again_by_its_claim_and_delivered_once()
    -> Result<(), ScheduleDomainError> {
        let store: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::new());
        let service = ScheduleService::new(store.clone());
        let schedule = service
            .create(skip_once_request("deferred-once", Duration::seconds(1)))
            .await?;
        let delivery = Arc::new(DeferringDelivery::deferring(1, 0));
        let driver = default_config_driver(
            &service,
            store.clone(),
            Arc::new(ReadyProbe),
            delivery.clone(),
        );

        driver.tick_once().await?;
        let deferred = only_occurrence(&service, &schedule.schedule_id).await?;
        assert_eq!(deferred.phase, OccurrencePhase::Dispatching);
        assert_eq!(deferred.attempt_count, 1);

        let completed =
            wait_for_occurrence_phase(&service, &schedule.schedule_id, OccurrencePhase::Completed)
                .await?;
        assert_eq!(
            completed.attempt_count, 1,
            "delivered by the claim that met the deferral"
        );
        assert_eq!(
            delivery
                .completing
                .dispatched_occurrences
                .lock()
                .await
                .as_slice(),
            std::slice::from_ref(&completed.occurrence_id),
            "delivered exactly once"
        );
        let receipts = store.list_receipts(&completed.occurrence_id).await?;
        assert!(
            receipts.iter().all(|receipt| !matches!(
                receipt.stage,
                DeliveryReceiptStage::Misfired | DeliveryReceiptStage::LeaseExpired
            )),
            "the claim neither lapsed nor misfired: {receipts:?}"
        );
        let asks = delivery.fresh_asks();
        assert_eq!(asks.len(), 2, "the deferral and the repeat that was taken");
        expect_one_identity_under_the_first_attempt(&asks, &completed);
        assert!(
            asks[1].at.duration_since(asks[0].at) >= std::time::Duration::from_millis(500),
            "the repeat waits half a second"
        );
        assert_eq!(delivery.existing_asks.load(Ordering::SeqCst), 0);
        Ok(())
    }

    /// A pause does not end a delivery whose dispatch has started, and a
    /// delivery its target deferred is one: it is asked again under the
    /// paused schedule and delivered once.
    #[tokio::test]
    async fn a_deferred_delivery_is_asked_again_under_a_schedule_paused_meanwhile()
    -> Result<(), ScheduleDomainError> {
        let store: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::new());
        let service = ScheduleService::new(store.clone());
        let schedule = service
            .create(skip_once_request(
                "deferred-then-paused",
                Duration::seconds(1),
            ))
            .await?;
        let delivery = Arc::new(DeferringDelivery::deferring(1, 0));
        let driver = default_config_driver(
            &service,
            store.clone(),
            Arc::new(ReadyProbe),
            delivery.clone(),
        );

        driver.tick_once().await?;
        service.pause(&schedule.schedule_id).await?;

        let completed =
            wait_for_occurrence_phase(&service, &schedule.schedule_id, OccurrencePhase::Completed)
                .await?;
        assert_eq!(completed.attempt_count, 1);
        assert_eq!(
            delivery
                .completing
                .dispatched_occurrences
                .lock()
                .await
                .as_slice(),
            std::slice::from_ref(&completed.occurrence_id),
            "delivered exactly once"
        );
        assert_eq!(delivery.fresh_asks().len(), 2);
        Ok(())
    }

    /// A schedule that came due 26 s ago under the 30 s grace (the misfire
    /// window stays open for 4 s) and a driver whose 5 s claim lease
    /// outlasts that window, as the shipped lease outlasts the shipped grace.
    /// The driver ticks until the occurrence has ended.
    async fn deferred_through_a_whole_window(
        name: &str,
        delivery: Arc<DeferringDelivery>,
    ) -> Result<(Occurrence, Vec<DeliveryReceipt>), ScheduleDomainError> {
        let store: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::new());
        let service = ScheduleService::new(store.clone());
        let schedule = service
            .create(skip_once_request(name, Duration::seconds(26)))
            .await?;
        let driver = ScheduleDriver::new(
            service.clone(),
            store.clone(),
            Arc::new(ReadyProbe),
            delivery,
            "driver-owner",
            ScheduleDriverConfig {
                claim_limit: 32,
                lease_duration: Duration::seconds(5),
            },
        );
        let give_up = std::time::Instant::now() + FACT_WAIT + FACT_WAIT;
        let ended = loop {
            driver.tick_once().await?;
            let occurrence = only_occurrence(&service, &schedule.schedule_id).await?;
            if occurrence.is_terminal() {
                break occurrence;
            }
            assert!(
                std::time::Instant::now() < give_up,
                "the occurrence never ended: {occurrence:?}"
            );
            sleep(FACT_POLL).await;
        };
        let receipts = store.list_receipts(&ended.occurrence_id).await?;
        Ok((ended, receipts))
    }

    /// What both rows over a whole window of deferrals show of the window:
    /// the first claim asked the target again through it, and after it the
    /// second claim, the first one past the deadline, asked the late
    /// question once.
    fn expect_redriven_through_the_window_then_asked_late(
        delivery: &DeferringDelivery,
        ended: &Occurrence,
    ) {
        let asks = delivery.fresh_asks();
        assert!(
            asks.len() >= 3,
            "the target was asked afresh through the window: {} times",
            asks.len()
        );
        expect_one_identity_under_the_first_attempt(&asks, ended);
        assert_eq!(
            delivery.existing_asks.load(Ordering::SeqCst),
            1,
            "after the window the target is asked the late question, once"
        );
        assert_eq!(
            ended.attempt_count, 2,
            "the late claim is the occurrence's second: asking again took none"
        );
    }

    /// A target that cannot say whether it admitted the delivery for the
    /// whole misfire window, and that did admit it (its reply was lost). The
    /// first claim asks it again through the window. Asking again takes no
    /// claim, so the claims an occurrence has past its misfire deadline are
    /// all still there: after the window the target is asked the late
    /// question, the admission is found, and the occurrence records that
    /// input's outcome.
    #[tokio::test]
    async fn an_admission_behind_a_lost_reply_is_found_by_the_late_question_after_a_window_of_deferrals()
    -> Result<(), ScheduleDomainError> {
        let delivery = Arc::new(DeferringDelivery::admitted_behind_a_lost_reply());
        let (ended, receipts) =
            deferred_through_a_whole_window("admitted-behind-a-lost-reply", delivery.clone())
                .await?;

        expect_redriven_through_the_window_then_asked_late(&delivery, &ended);
        assert_eq!(
            ended.phase,
            OccurrencePhase::Completed,
            "the admission is found and its outcome recorded: {receipts:?}"
        );
        assert_eq!(
            misfired_receipts(&receipts),
            0,
            "the occurrence never misfired: {receipts:?}"
        );
        assert_eq!(
            delivery
                .completing
                .dispatched_occurrences
                .lock()
                .await
                .as_slice(),
            std::slice::from_ref(&ended.occurrence_id),
            "the admission is answered once"
        );
        Ok(())
    }

    /// The same window of deferrals for a target that admitted nothing: it
    /// is still asked the late question after the window, and only its
    /// answer that it holds no admission ends the occurrence misfired, once.
    #[tokio::test]
    async fn a_target_deferring_through_the_window_is_asked_late_before_the_occurrence_misfires()
    -> Result<(), ScheduleDomainError> {
        let delivery = Arc::new(DeferringDelivery::deferring(usize::MAX, 0));
        let (ended, receipts) =
            deferred_through_a_whole_window("deferred-through-the-window", delivery.clone())
                .await?;

        expect_redriven_through_the_window_then_asked_late(&delivery, &ended);
        assert_eq!(ended.phase, OccurrencePhase::Misfired, "{receipts:?}");
        assert_eq!(
            misfired_receipts(&receipts),
            1,
            "the occurrence misfired once: {receipts:?}"
        );
        assert!(
            delivery
                .completing
                .dispatched_occurrences
                .lock()
                .await
                .is_empty(),
            "nothing was delivered"
        );
        Ok(())
    }

    /// A pause for a target that defers through the whole window. The target
    /// is asked again inside the window, under the paused schedule. Past the
    /// window the pause changes nothing of the late rules: a paused
    /// schedule's occurrence is not claimed, and the claim that follows the
    /// resume asks the late question, as it does without a pause.
    #[tokio::test]
    async fn a_delivery_deferred_through_the_window_under_a_pause_is_asked_late_after_the_resume()
    -> Result<(), ScheduleDomainError> {
        let store: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::new());
        let service = ScheduleService::new(store.clone());
        // Due 26 s ago under the 30 s grace: the window stays open for 4 s.
        let schedule = service
            .create(skip_once_request(
                "deferred-and-paused-through-the-window",
                Duration::seconds(26),
            ))
            .await?;
        let delivery = Arc::new(DeferringDelivery::deferring(usize::MAX, 0));
        let driver = ScheduleDriver::new(
            service.clone(),
            store.clone(),
            Arc::new(ReadyProbe),
            delivery.clone(),
            "driver-owner",
            ScheduleDriverConfig {
                claim_limit: 32,
                lease_duration: Duration::seconds(5),
            },
        );

        driver.tick_once().await?;
        service.pause(&schedule.schedule_id).await?;

        // Tick through the window and on, until the claim's lease has lapsed.
        let give_up = std::time::Instant::now() + FACT_WAIT + FACT_WAIT;
        loop {
            driver.tick_once().await?;
            let occurrence = only_occurrence(&service, &schedule.schedule_id).await?;
            let store_now_utc = store.get_store_time_utc().await?;
            if occurrence
                .lease_expires_at_utc
                .is_some_and(|lease_end| lease_end < store_now_utc)
            {
                break;
            }
            assert!(
                std::time::Instant::now() < give_up,
                "the claim's lease never lapsed: {occurrence:?}"
            );
            sleep(FACT_POLL).await;
        }
        driver.tick_once().await?;
        let lapsed = only_occurrence(&service, &schedule.schedule_id).await?;
        assert_eq!(
            lapsed.phase,
            OccurrencePhase::Dispatching,
            "a paused schedule's occurrence is not claimed"
        );
        assert_eq!(lapsed.attempt_count, 1);
        let asks = delivery.fresh_asks();
        assert!(
            asks.len() >= 2,
            "the target was asked again inside the window, under the pause"
        );
        expect_one_identity_under_the_first_attempt(&asks, &lapsed);
        assert_eq!(delivery.existing_asks.load(Ordering::SeqCst), 0);

        service.resume(&schedule.schedule_id).await?;
        let (misfired, _ticks) = tick_until_phase(
            &driver,
            &service,
            &schedule.schedule_id,
            OccurrencePhase::Misfired,
        )
        .await?;
        assert_eq!(
            delivery.existing_asks.load(Ordering::SeqCst),
            1,
            "the claim after the resume asks the late question, once"
        );
        assert_eq!(misfired.attempt_count, 2);
        assert_eq!(delivery.fresh_asks().len(), asks.len());
        let receipts = store.list_receipts(&misfired.occurrence_id).await?;
        assert_eq!(
            misfired_receipts(&receipts),
            1,
            "the occurrence misfired once: {receipts:?}"
        );
        assert!(
            delivery
                .completing
                .dispatched_occurrences
                .lock()
                .await
                .is_empty(),
            "nothing was delivered"
        );
        Ok(())
    }

    /// A target that defers every delivery, fresh and late, under a 1 s
    /// claim lease, until the occurrence has used up the claims it has past
    /// its misfire deadline. With `first_driver_ends_after_the_deferral` the
    /// driver that met the first deferral ends at once, as a process that
    /// dies there, and a second driver ticks once the occurrence's misfire
    /// window has closed.
    async fn deferred_until_the_late_claims_run_out(
        name: &str,
        overdue: Duration,
        first_driver_ends_after_the_deferral: bool,
    ) -> Result<(Occurrence, Vec<DeliveryReceipt>, Arc<DeferringDelivery>), ScheduleDomainError>
    {
        let store: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::new());
        let service = ScheduleService::new(store.clone());
        let schedule = service.create(skip_once_request(name, overdue)).await?;
        let delivery = Arc::new(DeferringDelivery::deferring(usize::MAX, usize::MAX));
        let new_driver = || {
            ScheduleDriver::new(
                service.clone(),
                store.clone(),
                Arc::new(ReadyProbe),
                delivery.clone(),
                "driver-owner",
                ScheduleDriverConfig {
                    claim_limit: 32,
                    lease_duration: Duration::seconds(1),
                },
            )
        };
        let mut driver = new_driver();
        driver.tick_once().await?;
        if first_driver_ends_after_the_deferral {
            // The driver ends before anything else runs: its executor lease
            // is taken out and the driver dropped with no await in between.
            let executor_lease = driver
                .executor_lease
                .try_lock()
                .ok()
                .and_then(|mut held| held.take());
            drop(driver);
            if let Some(executor_lease) = executor_lease {
                store.release_executor_lease(executor_lease).await?;
            }
            // The second driver's first claim is a late one.
            let deferred = only_occurrence(&service, &schedule.schedule_id).await?;
            let deadline_ms = deferred
                .misfire_policy
                .misfire_deadline_utc(deferred.due_at_utc)
                .expect("a skip policy has a misfire deadline")
                .timestamp_millis();
            // The occurrence machine accepts the entire deadline millisecond.
            while store.get_store_time_utc().await?.timestamp_millis() <= deadline_ms {
                sleep(FACT_POLL).await;
            }
            driver = new_driver();
        }
        let (misfired, _ticks) = tick_until_phase(
            &driver,
            &service,
            &schedule.schedule_id,
            OccurrencePhase::Misfired,
        )
        .await?;
        let receipts = store.list_receipts(&misfired.occurrence_id).await?;
        Ok((misfired, receipts, delivery))
    }

    /// An occurrence whose dispatch start is recorded has four claims past
    /// its misfire deadline, each of which asks the target the late
    /// question. Asking a deferring target again inside the window takes
    /// none of them: an occurrence asked again through a 3 s window gets as
    /// many late questions as one that was never asked again, whose driver
    /// ended at the first deferral and whose next driver came after the
    /// window (there the claim lapses with its lease and the late question
    /// is asked, as it always was).
    #[tokio::test]
    async fn asking_again_inside_the_window_leaves_the_late_claims_as_they_were()
    -> Result<(), ScheduleDomainError> {
        let (
            (asked_again, asked_again_receipts, asked_again_delivery),
            (never_again, never_again_receipts, never_again_delivery),
        ) = tokio::try_join!(
            deferred_until_the_late_claims_run_out(
                "asked-again-then-late",
                Duration::seconds(27),
                false
            ),
            deferred_until_the_late_claims_run_out(
                "late-and-never-asked-again",
                Duration::seconds(27),
                true
            ),
        )?;

        let asks = asked_again_delivery.fresh_asks();
        assert!(
            asks.len() >= 2,
            "the first claim asked the target again inside the window"
        );
        expect_one_identity_under_the_first_attempt(&asks, &asked_again);
        assert_eq!(
            never_again_delivery.fresh_asks().len(),
            1,
            "the driver that ended asked once"
        );

        let late_questions = never_again_delivery.existing_asks.load(Ordering::SeqCst);
        assert_eq!(
            late_questions, 4,
            "an occurrence has four claims past its misfire deadline"
        );
        assert_eq!(
            asked_again_delivery.existing_asks.load(Ordering::SeqCst),
            late_questions,
            "asking again {} times inside the window took none of them",
            asks.len() - 1
        );
        assert_eq!(asked_again.attempt_count, 5);
        assert_eq!(never_again.attempt_count, 5);
        assert_eq!(misfired_receipts(&asked_again_receipts), 1);
        assert_eq!(misfired_receipts(&never_again_receipts), 1);
        Ok(())
    }

    /// A target that defers every delivery of one schedule and takes every
    /// other.
    struct DefersOneScheduleDelivery {
        deferring: crate::ScheduleId,
        deferred_asks: AtomicUsize,
        completing: CompletingDelivery,
    }

    #[async_trait]
    impl ScheduleTargetDelivery for DefersOneScheduleDelivery {
        async fn deliver_occurrence(
            &self,
            occurrence: &Occurrence,
            identity: &ScheduleDeliveryIdentity,
        ) -> Result<DeliveryDispatch, ScheduleDomainError> {
            if occurrence.schedule_id == self.deferring {
                self.deferred_asks.fetch_add(1, Ordering::SeqCst);
                return Err(DeferringDelivery::deferred());
            }
            self.completing
                .deliver_occurrence(occurrence, identity)
                .await
        }
    }

    /// One schedule whose target defers every delivery does not hold up
    /// another. A deferral never fails the tick, so the host's loop is not
    /// slowed for the schedules beside it: an occurrence of a second
    /// schedule that comes due while the first is being asked again is
    /// claimed and delivered at its due time.
    #[tokio::test]
    async fn a_schedule_due_while_another_is_deferred_is_delivered_on_time()
    -> Result<(), ScheduleDomainError> {
        let store: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::new());
        let service = ScheduleService::new(store.clone());
        let deferring = service
            .create(skip_once_request("always-deferred", Duration::seconds(1)))
            .await?;
        let due_at_utc = Utc::now() + Duration::milliseconds(700);
        let beside = service
            .create(CreateScheduleRequest {
                trigger: TriggerSpec::Once { due_at_utc },
                ..skip_once_request("beside-the-deferred", Duration::zero())
            })
            .await?;
        let delivery = Arc::new(DefersOneScheduleDelivery {
            deferring: deferring.schedule_id.clone(),
            deferred_asks: AtomicUsize::new(0),
            completing: CompletingDelivery::default(),
        });
        let driver = default_config_driver(
            &service,
            store.clone(),
            Arc::new(ReadyProbe),
            delivery.clone(),
        );

        let (completed, _ticks) = tick_until_phase(
            &driver,
            &service,
            &beside.schedule_id,
            OccurrencePhase::Completed,
        )
        .await?;
        assert_eq!(completed.attempt_count, 1);
        let completed_at = completed
            .completed_at_utc
            .expect("a completed occurrence records its completion time");
        // The bound leaves room for a loaded host and is far below the first
        // schedule's claim lease (60 s).
        assert!(
            completed_at - completed.due_at_utc <= Duration::seconds(5),
            "the second schedule's occurrence is claimed and delivered at its due time: it \
             completed {} ms after it",
            (completed_at - completed.due_at_utc).num_milliseconds()
        );
        assert_eq!(
            delivery
                .completing
                .dispatched_occurrences
                .lock()
                .await
                .as_slice(),
            std::slice::from_ref(&completed.occurrence_id),
            "only the second schedule's occurrence was delivered"
        );
        assert!(
            delivery.deferred_asks.load(Ordering::SeqCst) >= 1,
            "the first schedule's delivery was being deferred meanwhile"
        );
        let still_deferred = only_occurrence(&service, &deferring.schedule_id).await?;
        assert_eq!(still_deferred.phase, OccurrencePhase::Dispatching);
        assert_eq!(
            still_deferred.attempt_count, 1,
            "the first schedule's occurrence is still its first claim's"
        );
        Ok(())
    }

    /// Wait until no task is asking a deferred delivery again.
    async fn wait_for_no_redrive(redrives: &DeferredRedrives) {
        let give_up = std::time::Instant::now() + FACT_WAIT;
        while !redrives.claims().is_empty() {
            assert!(
                std::time::Instant::now() < give_up,
                "a task is still asking a deferred delivery again"
            );
            sleep(FACT_POLL).await;
        }
    }

    /// A claim that is lost while its deferred delivery waits to be asked
    /// again is asked nothing more: the task proves the claim before each
    /// try and ends without it. Here the schedule is deleted, which
    /// supersedes the occurrence and ends its claim.
    #[tokio::test]
    async fn a_claim_lost_while_its_delivery_is_deferred_is_asked_nothing_more()
    -> Result<(), ScheduleDomainError> {
        let store: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::new());
        let service = ScheduleService::new(store.clone());
        let schedule = service
            .create(skip_once_request(
                "deferred-then-deleted",
                Duration::seconds(1),
            ))
            .await?;
        let delivery = Arc::new(DeferringDelivery::deferring(usize::MAX, 0));
        let driver = default_config_driver(
            &service,
            store.clone(),
            Arc::new(ReadyProbe),
            delivery.clone(),
        );

        driver.tick_once().await?;
        assert_eq!(
            driver.dispatcher.redrives.claims().len(),
            1,
            "the deferred delivery has its task"
        );
        service.delete(&schedule.schedule_id).await?;
        // Asked before the delete or not, nothing is asked after it.
        let asks_when_the_claim_was_lost = delivery.fresh_asks().len();

        wait_for_no_redrive(&driver.dispatcher.redrives).await;
        assert_eq!(
            delivery.fresh_asks().len(),
            asks_when_the_claim_was_lost,
            "the target was asked nothing after the claim was lost"
        );
        let superseded = only_occurrence(&service, &schedule.schedule_id).await?;
        assert_eq!(superseded.phase, OccurrencePhase::Superseded);
        assert!(
            delivery
                .completing
                .dispatched_occurrences
                .lock()
                .await
                .is_empty(),
            "nothing was delivered"
        );
        Ok(())
    }

    /// The task that asks a deferred delivery again ends with its driver:
    /// once the driver is dropped the target is asked nothing more, and the
    /// claim is left to its lease.
    #[tokio::test]
    async fn dropping_the_driver_ends_the_asking_of_a_deferred_delivery()
    -> Result<(), ScheduleDomainError> {
        let store: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::new());
        let service = ScheduleService::new(store.clone());
        let schedule = service
            .create(skip_once_request(
                "deferred-then-driver-dropped",
                Duration::seconds(1),
            ))
            .await?;
        let delivery = Arc::new(DeferringDelivery::deferring(usize::MAX, 0));
        let driver = default_config_driver(
            &service,
            store.clone(),
            Arc::new(ReadyProbe),
            delivery.clone(),
        );

        driver.tick_once().await?;
        let redrives = Arc::clone(&driver.dispatcher.redrives);
        assert_eq!(
            redrives.claims().len(),
            1,
            "the deferred delivery has its task"
        );
        drop(driver);

        wait_for_no_redrive(&redrives).await;
        assert_eq!(
            delivery.fresh_asks().len(),
            1,
            "the target was asked nothing after the driver was dropped"
        );
        let left = only_occurrence(&service, &schedule.schedule_id).await?;
        assert_eq!(left.phase, OccurrencePhase::Dispatching);
        assert_eq!(left.attempt_count, 1);
        assert!(
            left.lease_expires_at_utc.is_some(),
            "the claim is left to its lease"
        );
        Ok(())
    }

    enum RedriveDropPoint {
        ClockRead,
        Renewal,
        AcceptedReply,
    }

    async fn drop_during_redrive(point: RedriveDropPoint) -> Result<(), ScheduleDomainError> {
        let store = Arc::new(ReplyLossStore::new(Arc::new(MemoryScheduleStore::new())));
        let service = ScheduleService::new(store.clone());
        let schedule = service
            .create(skip_once_request(
                "drop-during-redrive",
                Duration::seconds(1),
            ))
            .await?;
        let delivery = Arc::new(DeferringDelivery::deferring(1, 0));
        let driver = default_config_driver(
            &service,
            store.clone(),
            Arc::new(ReadyProbe),
            delivery.clone(),
        );
        let redrives = Arc::clone(&driver.dispatcher.redrives);
        let pause = match point {
            RedriveDropPoint::ClockRead => &store.clock_pause,
            RedriveDropPoint::Renewal => &store.renewal_pause,
            RedriveDropPoint::AcceptedReply => &delivery.accepted_pause,
        };

        // The first ask and its inline preflight have returned. Pause the
        // detached task at the chosen boundary on the same claim.
        driver.tick_once().await?;
        pause.armed.store(true, Ordering::SeqCst);
        tokio::time::timeout(FACT_WAIT, pause.entered.notified())
            .await
            .expect("the deferred task reached the selected boundary");
        let before_drop = only_occurrence(&service, &schedule.schedule_id).await?;
        assert_eq!(before_drop.phase, OccurrencePhase::Dispatching);
        drop(driver);
        pause.resume.notify_one();
        wait_for_no_redrive(&redrives).await;

        let accepted = matches!(point, RedriveDropPoint::AcceptedReply);
        let asks = delivery.fresh_asks();
        assert_eq!(asks.len(), if accepted { 2 } else { 1 });
        expect_one_identity_under_the_first_attempt(&asks, &before_drop);
        assert_eq!(delivery.existing_asks.load(Ordering::SeqCst), 0);
        let current = if accepted {
            wait_for_occurrence_phase(&service, &schedule.schedule_id, OccurrencePhase::Completed)
                .await?
        } else {
            let left = only_occurrence(&service, &schedule.schedule_id).await?;
            assert_eq!(left.phase, OccurrencePhase::Dispatching);
            assert_eq!(left.claim_token(), before_drop.claim_token());
            if matches!(point, RedriveDropPoint::ClockRead) {
                assert_eq!(
                    left.lease_expires_at_utc, before_drop.lease_expires_at_utc,
                    "a clock reply after shutdown must not start a renewal"
                );
            } else {
                assert!(
                    left.lease_expires_at_utc > before_drop.lease_expires_at_utc,
                    "a renewal already in flight can commit"
                );
            }
            left
        };
        assert_eq!(current.attempt_count, 1);
        let receipts = store.list_receipts(&current.occurrence_id).await?;
        assert_eq!(
            receipts
                .iter()
                .filter(|r| r.stage == DeliveryReceiptStage::DispatchAccepted)
                .count(),
            usize::from(accepted),
            "an admission in flight must still be recorded exactly once"
        );
        Ok(())
    }

    #[tokio::test]
    async fn deferred_redrive_drop_during_clock_read_skips_renewal()
    -> Result<(), ScheduleDomainError> {
        drop_during_redrive(RedriveDropPoint::ClockRead).await
    }

    #[tokio::test]
    async fn deferred_redrive_drop_during_renewal_skips_delivery() -> Result<(), ScheduleDomainError>
    {
        drop_during_redrive(RedriveDropPoint::Renewal).await
    }

    #[tokio::test]
    async fn deferred_redrive_drop_after_admission_records_the_reply()
    -> Result<(), ScheduleDomainError> {
        drop_during_redrive(RedriveDropPoint::AcceptedReply).await
    }

    /// A claim has one task that asks its deferred delivery again, however
    /// often the deferral is reported for it. One task asks after each of
    /// its waits (half a second, then a second); a second task would ask
    /// beside it.
    #[tokio::test]
    async fn a_claim_has_one_task_asking_its_deferred_delivery_again()
    -> Result<(), ScheduleDomainError> {
        let store: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::new());
        let service = ScheduleService::new(store.clone());
        let schedule = service
            .create(skip_once_request("deferred-twice", Duration::seconds(1)))
            .await?;
        let delivery = Arc::new(DeferringDelivery::deferring(2, 0));
        let driver = default_config_driver(
            &service,
            store.clone(),
            Arc::new(ReadyProbe),
            delivery.clone(),
        );

        driver.tick_once().await?;
        let deferred = only_occurrence(&service, &schedule.schedule_id).await?;
        let identity = ScheduleDeliveryIdentity::for_occurrence(&deferred);
        driver
            .dispatcher
            .redrive_deferred(deferred, identity, None, INJECTED_DEFERRAL)
            .await;
        assert_eq!(
            driver.dispatcher.redrives.claims().len(),
            1,
            "the claim is entered once"
        );

        let completed =
            wait_for_occurrence_phase(&service, &schedule.schedule_id, OccurrencePhase::Completed)
                .await?;
        wait_for_no_redrive(&driver.dispatcher.redrives).await;
        assert_eq!(completed.attempt_count, 1);
        let asks = delivery.fresh_asks();
        assert_eq!(asks.len(), 3, "two deferrals and the repeat that was taken");
        expect_one_identity_under_the_first_attempt(&asks, &completed);
        assert!(
            asks[1].at.duration_since(asks[0].at) >= std::time::Duration::from_millis(500),
            "the first repeat waits half a second"
        );
        assert!(
            asks[2].at.duration_since(asks[1].at) >= std::time::Duration::from_secs(1),
            "the second repeat waits a second after the first: one task asks, not two"
        );
        assert_eq!(
            delivery
                .completing
                .dispatched_occurrences
                .lock()
                .await
                .as_slice(),
            std::slice::from_ref(&completed.occurrence_id),
            "delivered exactly once"
        );
        Ok(())
    }

    /// The wait before a deferred delivery is asked again: half a second,
    /// doubled with each try, never longer than the claim lease. Under the
    /// shipped defaults five repeats start inside the 30 s `skip` grace
    /// (0.5 s, 1.5 s, 3.5 s, 7.5 s and 15.5 s after the first ask); the
    /// sixth would start past it.
    #[test]
    fn the_wait_before_a_deferred_delivery_is_asked_again_doubles_up_to_the_claim_lease() {
        let lease = ScheduleDriverConfig::default().lease_duration;
        let waits_ms: Vec<i64> = (1..=9)
            .map(|redrive| deferred_redrive_wait(redrive, lease).num_milliseconds())
            .collect();
        assert_eq!(
            waits_ms,
            vec![
                500, 1_000, 2_000, 4_000, 8_000, 16_000, 32_000, 60_000, 60_000
            ]
        );
        let grace_ms = 30_000;
        let mut repeat_starts_ms = 0;
        let repeats_inside_the_grace = waits_ms
            .iter()
            .take_while(|wait_ms| {
                repeat_starts_ms += **wait_ms;
                repeat_starts_ms <= grace_ms
            })
            .count();
        assert_eq!(repeats_inside_the_grace, 5);

        assert_eq!(deferred_redrive_wait(0, lease).num_milliseconds(), 500);
        assert_eq!(deferred_redrive_wait(u32::MAX, lease), lease);
        let short = Duration::milliseconds(300);
        assert_eq!(deferred_redrive_wait(1, short), short);
    }

    #[tokio::test]
    async fn deleted_claimed_occurrence_is_superseded_before_delivery()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let schedule = service
            .create(CreateScheduleRequest {
                name: Some("delete-claimed".into()),
                description: None,
                trigger: TriggerSpec::Once {
                    due_at_utc: Utc::now() - Duration::seconds(1),
                },
                target: materialize_on_demand_target("scheduled prompt"),
                misfire_policy: MisfirePolicy::Skip,
                overlap_policy: OverlapPolicy::SkipIfRunning,
                missing_target_policy: MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await?;
        let probe = Arc::new(CountingProbe::default());
        let delivery = Arc::new(CountingDelivery::default());
        let driver = ScheduleDriver::new(
            service.clone(),
            store.clone(),
            probe.clone(),
            delivery.clone(),
            "driver-owner",
            ScheduleDriverConfig {
                claim_limit: 8,
                lease_duration: Duration::seconds(30),
            },
        );
        let executor_lease = test_executor_lease(&store).await;
        let claimed = store
            .claim_due_occurrences(
                &executor_lease,
                ClaimDueRequest {
                    owner_id: "driver-owner".into(),
                    limit: 1,
                    lease_duration: Duration::seconds(30),
                },
            )
            .await?;
        store.release_executor_lease(executor_lease).await?;
        let occurrence = claimed
            .transitions
            .into_iter()
            .next()
            .expect("claimed occurrence")
            .successor()
            .clone();
        service.delete(&schedule.schedule_id).await?;

        let swept = store.list_receipts(&occurrence.occurrence_id).await?;
        assert_eq!(
            swept
                .iter()
                .filter(|r| r.stage == DeliveryReceiptStage::Superseded)
                .count(),
            1
        );
        let terminalized = driver
            .handle_claimed_occurrence(occurrence.clone(), claimed.store_now_utc, None)
            .await?;
        let current = service
            .list_occurrences(&schedule.schedule_id)
            .await?
            .into_iter()
            .find(|item| item.occurrence_id == occurrence.occurrence_id)
            .expect("occurrence should still exist");

        assert!(
            !terminalized,
            "the delete sweep already terminalized the claim"
        );
        assert_eq!(store.list_receipts(&occurrence.occurrence_id).await?, swept);
        assert_eq!(current.phase, OccurrencePhase::Superseded);
        assert_eq!(*probe.calls.lock().await, 0, "delete should block probes");
        assert_eq!(
            *delivery.calls.lock().await,
            0,
            "delete should block delivery"
        );
        Ok(())
    }

    #[tokio::test]
    async fn stale_revision_claimed_occurrence_is_superseded_before_delivery()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let schedule = service
            .create(CreateScheduleRequest {
                name: Some("stale-claimed".into()),
                description: None,
                trigger: TriggerSpec::Once {
                    due_at_utc: Utc::now() - Duration::seconds(1),
                },
                target: materialize_on_demand_target("scheduled prompt"),
                misfire_policy: MisfirePolicy::Skip,
                overlap_policy: OverlapPolicy::SkipIfRunning,
                missing_target_policy: MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await?;
        let probe = Arc::new(CountingProbe::default());
        let delivery = Arc::new(CountingDelivery::default());
        let driver = ScheduleDriver::new(
            service.clone(),
            store.clone(),
            probe.clone(),
            delivery.clone(),
            "driver-owner",
            ScheduleDriverConfig {
                claim_limit: 8,
                lease_duration: Duration::seconds(30),
            },
        );
        let executor_lease = test_executor_lease(&store).await;
        let claimed = store
            .claim_due_occurrences(
                &executor_lease,
                ClaimDueRequest {
                    owner_id: "driver-owner".into(),
                    limit: 1,
                    lease_duration: Duration::seconds(30),
                },
            )
            .await?;
        store.release_executor_lease(executor_lease).await?;
        let occurrence = claimed
            .transitions
            .into_iter()
            .next()
            .expect("claimed occurrence")
            .successor()
            .clone();
        let updated = service
            .update(
                &schedule.schedule_id,
                UpdateScheduleRequest {
                    expected_revision: Some(schedule.revision),
                    trigger: Some(TriggerSpec::Interval(IntervalTriggerSpec {
                        start_at_utc: Utc::now() + Duration::minutes(5),
                        every_seconds: 300,
                        end_at_utc: None,
                    })),
                    ..UpdateScheduleRequest::default()
                },
            )
            .await?;

        let swept = store.list_receipts(&occurrence.occurrence_id).await?;
        assert_eq!(
            swept
                .iter()
                .filter(|r| r.stage == DeliveryReceiptStage::Superseded)
                .count(),
            1
        );
        let terminalized = driver
            .handle_claimed_occurrence(occurrence.clone(), claimed.store_now_utc, None)
            .await?;
        let current = service
            .list_occurrences(&schedule.schedule_id)
            .await?
            .into_iter()
            .find(|item| item.occurrence_id == occurrence.occurrence_id)
            .expect("occurrence should still exist");

        assert!(
            !terminalized,
            "the revision sweep already terminalized the claim"
        );
        assert_eq!(store.list_receipts(&occurrence.occurrence_id).await?, swept);
        assert_eq!(current.phase, OccurrencePhase::Superseded);
        assert_eq!(
            current.superseded_by_revision,
            Some(updated.revision),
            "stale claimed work should record the current schedule revision"
        );
        assert_eq!(
            *probe.calls.lock().await,
            0,
            "stale revision should block probes"
        );
        assert_eq!(
            *delivery.calls.lock().await,
            0,
            "stale revision should block delivery"
        );
        Ok(())
    }

    #[tokio::test]
    async fn awaiting_completion_occurrence_is_superseded_when_schedule_is_deleted()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let schedule = service
            .create(CreateScheduleRequest {
                name: Some("delete-awaiting".into()),
                description: None,
                trigger: TriggerSpec::Once {
                    due_at_utc: Utc::now() - Duration::seconds(1),
                },
                target: materialize_on_demand_target("scheduled prompt"),
                misfire_policy: MisfirePolicy::Skip,
                overlap_policy: OverlapPolicy::SkipIfRunning,
                missing_target_policy: MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await?;
        let delivery = Arc::new(ControlledCompletionDelivery::default());
        let driver = ScheduleDriver::new(
            service.clone(),
            store.clone(),
            Arc::new(ReadyProbe),
            delivery.clone(),
            "driver-owner",
            ScheduleDriverConfig {
                claim_limit: 8,
                lease_duration: Duration::seconds(30),
            },
        );

        driver.tick_once().await?;
        wait_for_sender_count(&delivery, 1).await;
        let awaiting = wait_for_occurrence_phase(
            &service,
            &schedule.schedule_id,
            OccurrencePhase::AwaitingCompletion,
        )
        .await?;

        let deleted = service.delete(&schedule.schedule_id).await?;
        let sender = delivery.senders.lock().await.remove(0);
        sender
            .send(DeliveryTerminal::completed(None))
            .expect("sender should stay open");

        let superseded = loop {
            let occurrence = service
                .list_occurrences(&schedule.schedule_id)
                .await?
                .into_iter()
                .find(|item| item.occurrence_id == awaiting.occurrence_id)
                .expect("occurrence should still exist");
            if occurrence.phase == OccurrencePhase::Superseded {
                break occurrence;
            }
            sleep(std::time::Duration::from_millis(10)).await;
        };

        assert_eq!(superseded.superseded_by_revision, Some(deleted.revision));
        Ok(())
    }

    #[tokio::test]
    async fn awaiting_completion_occurrence_is_superseded_when_schedule_revision_advances()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let schedule = service
            .create(CreateScheduleRequest {
                name: Some("update-awaiting".into()),
                description: None,
                trigger: TriggerSpec::Once {
                    due_at_utc: Utc::now() - Duration::seconds(1),
                },
                target: materialize_on_demand_target("scheduled prompt"),
                misfire_policy: MisfirePolicy::Skip,
                overlap_policy: OverlapPolicy::SkipIfRunning,
                missing_target_policy: MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await?;
        let delivery = Arc::new(ControlledCompletionDelivery::default());
        let driver = ScheduleDriver::new(
            service.clone(),
            store.clone(),
            Arc::new(ReadyProbe),
            delivery.clone(),
            "driver-owner",
            ScheduleDriverConfig {
                claim_limit: 8,
                lease_duration: Duration::seconds(30),
            },
        );

        driver.tick_once().await?;
        wait_for_sender_count(&delivery, 1).await;
        let awaiting = wait_for_occurrence_phase(
            &service,
            &schedule.schedule_id,
            OccurrencePhase::AwaitingCompletion,
        )
        .await?;

        let updated = service
            .update(
                &schedule.schedule_id,
                UpdateScheduleRequest {
                    expected_revision: Some(schedule.revision),
                    trigger: Some(TriggerSpec::Interval(IntervalTriggerSpec {
                        start_at_utc: Utc::now() + Duration::minutes(5),
                        every_seconds: 300,
                        end_at_utc: None,
                    })),
                    ..UpdateScheduleRequest::default()
                },
            )
            .await?;
        let sender = delivery.senders.lock().await.remove(0);
        sender
            .send(DeliveryTerminal::completed(None))
            .expect("sender should stay open");

        let superseded = loop {
            let occurrence = service
                .list_occurrences(&schedule.schedule_id)
                .await?
                .into_iter()
                .find(|item| item.occurrence_id == awaiting.occurrence_id)
                .expect("occurrence should still exist");
            if occurrence.phase == OccurrencePhase::Superseded {
                break occurrence;
            }
            sleep(std::time::Duration::from_millis(10)).await;
        };

        assert_eq!(superseded.superseded_by_revision, Some(updated.revision));
        Ok(())
    }

    // -----------------------------------------------------------------------
    // 0.7.2 disciplined shell inputs (D1/D2a) — shell interleaving tests.
    // Tests marked "STAGE B" assert the wired shell behavior and are expected
    // RED after Stage A codegen (the DSL totality is in; the shell sequencing
    // is not). The lead records them on the red list.
    // -----------------------------------------------------------------------

    /// STAGE B (RED until wired): `service.delete()` must revoke the
    /// driver-claimed in-flight occurrence AT COMMIT by superseding it through
    /// the occurrence authority's typed Supersede transition — not leave it
    /// AwaitingCompletion for the completion waiter to discover later. The
    /// waiter's late resolution then lands as the typed late-arrival record,
    /// never a guard rejection and never a silent drop.
    #[tokio::test]
    async fn delete_revokes_in_flight_claim_at_commit_and_late_completion_lands_typed()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let schedule = service
            .create(CreateScheduleRequest {
                name: Some("delete-revokes-in-flight".into()),
                description: None,
                trigger: TriggerSpec::Once {
                    due_at_utc: Utc::now() - Duration::seconds(1),
                },
                target: materialize_on_demand_target("scheduled prompt"),
                misfire_policy: MisfirePolicy::Skip,
                overlap_policy: OverlapPolicy::SkipIfRunning,
                missing_target_policy: MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await?;
        let delivery = Arc::new(ControlledCompletionDelivery::default());
        let driver = ScheduleDriver::new(
            service.clone(),
            store.clone(),
            Arc::new(ReadyProbe),
            delivery.clone(),
            "driver-owner",
            ScheduleDriverConfig {
                claim_limit: 8,
                lease_duration: Duration::seconds(30),
            },
        );

        driver.tick_once().await?;
        wait_for_sender_count(&delivery, 1).await;
        let awaiting = wait_for_occurrence_phase(
            &service,
            &schedule.schedule_id,
            OccurrencePhase::AwaitingCompletion,
        )
        .await?;

        // Teardown commits while the completion waiter is still in flight.
        let deleted = service.delete(&schedule.schedule_id).await?;

        // D1: the delete commit itself revokes the in-flight claim.
        let at_commit = service
            .list_occurrences(&schedule.schedule_id)
            .await?
            .into_iter()
            .find(|item| item.occurrence_id == awaiting.occurrence_id)
            .ok_or_else(|| {
                ScheduleDomainError::Internal("occurrence should still exist".to_string())
            })?;
        assert_eq!(
            at_commit.phase,
            OccurrencePhase::Superseded,
            "delete must supersede the driver-claimed in-flight occurrence at commit time"
        );
        assert_eq!(at_commit.superseded_by_revision, Some(deleted.revision));
        assert!(
            deleted.superseded_ack_ids.contains(&awaiting.occurrence_id),
            "the revoked in-flight claim must be accounted in the schedule authority's ack set"
        );

        // The waiter resolves AFTER the teardown committed: typed late-arrival
        // record, zero corruption of the recorded supersession.
        let sender = delivery.senders.lock().await.remove(0);
        sender
            .send(DeliveryTerminal::completed(None))
            .expect("completion receiver should be open");

        let late = wait_for_late_completion_record(&service, &schedule.schedule_id).await?;
        assert_eq!(late.phase, OccurrencePhase::Superseded);
        assert_eq!(late.superseded_by_revision, Some(deleted.revision));
        assert_eq!(
            late.machine_state.late_completion_resolution,
            Some(crate::machines::occurrence_lifecycle::LateCompletionResolutionClass::DeliveryCompleted)
        );
        Ok(())
    }

    /// The deleted-schedule late-completion path above keeps its answer when
    /// the delete also drops an earlier revise's acknowledgements: a revise
    /// revokes revision 1's in-flight delivery, the delete revokes revision
    /// 2's, the deleted schedule records only the delete's acknowledgement,
    /// and each waiter that resolves afterwards lands as the typed
    /// late-arrival record without touching the schedule's acknowledgements.
    #[tokio::test]
    async fn delete_after_a_revise_keeps_only_its_acks_and_late_completions_land_typed()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let schedule = service
            .create(CreateScheduleRequest {
                name: Some("delete-after-revise-acks".into()),
                description: None,
                trigger: TriggerSpec::Once {
                    due_at_utc: Utc::now() - Duration::seconds(1),
                },
                target: materialize_on_demand_target("scheduled prompt"),
                misfire_policy: MisfirePolicy::Skip,
                overlap_policy: OverlapPolicy::SkipIfRunning,
                missing_target_policy: MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await?;
        let delivery = Arc::new(ControlledCompletionDelivery::default());
        let driver = ScheduleDriver::new(
            service.clone(),
            store.clone(),
            Arc::new(ReadyProbe),
            delivery.clone(),
            "driver-owner",
            ScheduleDriverConfig {
                claim_limit: 8,
                lease_duration: Duration::seconds(30),
            },
        );

        // Revision 1's delivery is in flight when the revise commits.
        driver.tick_once().await?;
        wait_for_sender_count(&delivery, 1).await;
        let first = wait_for_occurrence_phase(
            &service,
            &schedule.schedule_id,
            OccurrencePhase::AwaitingCompletion,
        )
        .await?;
        let revised = service
            .update(
                &schedule.schedule_id,
                UpdateScheduleRequest {
                    expected_revision: Some(schedule.revision),
                    trigger: Some(TriggerSpec::Once {
                        due_at_utc: Utc::now() - Duration::seconds(1),
                    }),
                    ..UpdateScheduleRequest::default()
                },
            )
            .await?;
        assert_eq!(
            revised.superseded_ack_ids,
            BTreeSet::from([first.occurrence_id.clone()])
        );
        delivery
            .senders
            .lock()
            .await
            .remove(0)
            .send(DeliveryTerminal::completed(None))
            .expect("first completion receiver should be open");
        let first_late =
            wait_for_late_completion_of(&service, &schedule.schedule_id, &first.occurrence_id)
                .await?;
        assert_eq!(first_late.superseded_by_revision, Some(revised.revision));

        // Revision 2's delivery is in flight when the delete commits.
        driver.tick_once().await?;
        wait_for_sender_count(&delivery, 1).await;
        let second = wait_for_occurrence_phase(
            &service,
            &schedule.schedule_id,
            OccurrencePhase::AwaitingCompletion,
        )
        .await?;
        assert_eq!(second.schedule_revision, revised.revision);
        let deleted = service.delete(&schedule.schedule_id).await?;
        assert_eq!(
            deleted.superseded_ack_ids,
            BTreeSet::from([second.occurrence_id.clone()]),
            "the delete drops the revise's acknowledgement and records its own revocation"
        );

        // The waiter resolves after the delete: the typed late-arrival record,
        // as without the earlier revise.
        delivery
            .senders
            .lock()
            .await
            .remove(0)
            .send(DeliveryTerminal::completed(None))
            .expect("second completion receiver should be open");
        let late =
            wait_for_late_completion_of(&service, &schedule.schedule_id, &second.occurrence_id)
                .await?;
        assert_eq!(late.phase, OccurrencePhase::Superseded);
        assert_eq!(late.superseded_by_revision, Some(deleted.revision));
        assert_eq!(
            late.machine_state.late_completion_resolution,
            Some(crate::machines::occurrence_lifecycle::LateCompletionResolutionClass::DeliveryCompleted)
        );
        let stored = store
            .get_schedule(&schedule.schedule_id)
            .await?
            .ok_or_else(|| ScheduleDomainError::Internal("deleted schedule row".to_string()))?;
        assert_eq!(
            stored.superseded_ack_ids, deleted.superseded_ack_ids,
            "late completions never touch the schedule's acknowledgements"
        );
        Ok(())
    }

    /// STAGE B (RED until wired): delete supersedes a CLAIMED (pre-dispatch)
    /// occurrence at commit; the driver's subsequent reconcile of its held
    /// claim is a benign idempotent no-op — no probe, no delivery, no
    /// duplicate superseded receipt.
    #[tokio::test]
    async fn delete_supersedes_claimed_occurrence_at_commit_without_duplicate_receipt()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let schedule = service
            .create(CreateScheduleRequest {
                name: Some("delete-claimed-at-commit".into()),
                description: None,
                trigger: TriggerSpec::Once {
                    due_at_utc: Utc::now() - Duration::seconds(1),
                },
                target: materialize_on_demand_target("scheduled prompt"),
                misfire_policy: MisfirePolicy::Skip,
                overlap_policy: OverlapPolicy::SkipIfRunning,
                missing_target_policy: MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await?;
        let probe = Arc::new(CountingProbe::default());
        let delivery = Arc::new(CountingDelivery::default());
        let driver = ScheduleDriver::new(
            service.clone(),
            store.clone(),
            probe.clone(),
            delivery.clone(),
            "driver-owner",
            ScheduleDriverConfig {
                claim_limit: 8,
                lease_duration: Duration::seconds(30),
            },
        );
        let executor_lease = test_executor_lease(&store).await;
        let claimed = store
            .claim_due_occurrences(
                &executor_lease,
                ClaimDueRequest {
                    owner_id: "driver-owner".into(),
                    limit: 1,
                    lease_duration: Duration::seconds(30),
                },
            )
            .await?;
        store.release_executor_lease(executor_lease).await?;
        let occurrence = claimed
            .transitions
            .into_iter()
            .next()
            .expect("claimed occurrence")
            .successor()
            .clone();

        let deleted = service.delete(&schedule.schedule_id).await?;

        // D1: revoked at commit, not on the driver's next decision point.
        let at_commit = service
            .list_occurrences(&schedule.schedule_id)
            .await?
            .into_iter()
            .find(|item| item.occurrence_id == occurrence.occurrence_id)
            .expect("occurrence should still exist");
        assert_eq!(
            at_commit.phase,
            OccurrencePhase::Superseded,
            "delete must supersede the driver-claimed occurrence at commit time"
        );
        assert_eq!(at_commit.superseded_by_revision, Some(deleted.revision));

        // The driver still holds the pre-delete claim snapshot; handling it
        // must stay benign (typed idempotent no-op): no probe, no delivery,
        // no error, no duplicate superseded receipt.
        driver
            .handle_claimed_occurrence(occurrence.clone(), claimed.store_now_utc, None)
            .await?;
        assert_eq!(*probe.calls.lock().await, 0, "delete should block probes");
        assert_eq!(
            *delivery.calls.lock().await,
            0,
            "delete should block delivery"
        );
        let receipts = store.list_receipts(&occurrence.occurrence_id).await?;
        assert_eq!(
            receipts
                .iter()
                .filter(|receipt| receipt.stage == DeliveryReceiptStage::Superseded)
                .count(),
            1,
            "the commit-time sweep mints the canonical superseded receipt; the driver's \
             idempotent reconcile path must not duplicate it"
        );
        Ok(())
    }

    /// STAGE B (RED until wired): a completion arrival whose claim evidence is
    /// stale (lease expired and the occurrence was reclaimed for attempt 2)
    /// must be recorded as the occurrence authority's typed
    /// ClassifyStaleCompletionArrival fact — never silently dropped via
    /// `Ok(false)`.
    #[tokio::test]
    async fn stale_completion_arrival_is_recorded_as_typed_machine_fact()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let schedule = service
            .create(CreateScheduleRequest {
                name: Some("stale-arrival-typed".into()),
                description: None,
                trigger: TriggerSpec::Once {
                    due_at_utc: Utc::now() - Duration::seconds(1),
                },
                target: materialize_on_demand_target("scheduled prompt"),
                misfire_policy: MisfirePolicy::Skip,
                overlap_policy: OverlapPolicy::SkipIfRunning,
                missing_target_policy: MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await?;
        let delivery = Arc::new(ControlledCompletionDelivery::default());
        let driver = ScheduleDriver::new(
            service.clone(),
            store.clone(),
            Arc::new(ReadyProbe),
            delivery.clone(),
            "driver-owner",
            ScheduleDriverConfig {
                claim_limit: 8,
                lease_duration: Duration::milliseconds(25),
            },
        );

        // Attempt 1 belongs to a "crashed" deliverer (no live waiter, no
        // renewal in this process); the driver reclaims it for attempt 2.
        let stale_attempt =
            claim_and_dispatch_without_waiter(&store, Duration::milliseconds(25)).await?;
        sleep(std::time::Duration::from_millis(35)).await;
        driver.tick_once().await?;
        wait_for_sender_count(&delivery, 1).await;
        wait_for_occurrence_attempt(&service, &schedule.schedule_id, 2).await?;

        // The zombie deliverer's completion arrives bearing attempt 1's
        // claim evidence.
        complete_dispatched_occurrence(
            store.clone(),
            stale_attempt,
            Ok(DeliveryTerminal::completed(None)),
        )
        .await?;

        let recorded = loop_until_stale_arrival_recorded(&service, &schedule.schedule_id).await?;
        assert_eq!(
            recorded.phase,
            OccurrencePhase::AwaitingCompletion,
            "the stale arrival must not disturb the reclaimed attempt"
        );
        assert_eq!(recorded.attempt_count, 2);
        assert_eq!(
            recorded.machine_state.stale_completion_arrivals, 1,
            "the screened stale arrival must be recorded as a typed machine fact"
        );
        Ok(())
    }

    #[tokio::test]
    async fn stale_completion_after_reclaim_and_delete_preserves_the_winners_late_result()
    -> Result<(), ScheduleDomainError> {
        use crate::machines::occurrence_lifecycle::LateCompletionResolutionClass;

        let store: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::new());
        let service = ScheduleService::new(store.clone());
        let schedule = service
            .create(skip_once_request(
                "reclaim-then-delete",
                Duration::seconds(1),
            ))
            .await?;
        let stale = claim_and_dispatch_without_waiter(&store, Duration::milliseconds(25)).await?;
        sleep(std::time::Duration::from_millis(35)).await;

        let delivery = Arc::new(ControlledCompletionDelivery::default());
        let driver = restarted_driver(&service, &store, delivery.clone());
        assert_eq!(driver.tick_once().await?.fault_count(), 0);
        wait_for_sender_count(&delivery, 1).await;
        let current = the_occurrence(&service, &schedule.schedule_id).await?;
        assert_eq!(current.phase, OccurrencePhase::AwaitingCompletion);
        assert_eq!(current.occurrence_id, stale.occurrence_id);
        assert_eq!(current.attempt_count, 2);
        assert_ne!(current.claim_token(), stale.claim_token());

        let deleted = service.delete(&schedule.schedule_id).await?;
        let receipts = store.list_receipts(&current.occurrence_id).await?;
        assert_eq!(
            receipts
                .iter()
                .filter(|receipt| receipt.stage == DeliveryReceiptStage::Superseded)
                .count(),
            1
        );

        // The sweep preserves attempt 2's claim for its late completion.
        let sender = delivery.senders.lock().await.remove(0);
        sender
            .send(DeliveryTerminal::completed(None))
            .expect("attempt 2 is waiting");
        let late = wait_for_late_completion_record(&service, &schedule.schedule_id).await?;
        assert_eq!(
            late.machine_state.late_completion_resolution,
            Some(LateCompletionResolutionClass::DeliveryCompleted)
        );
        assert_eq!(late.machine_state.stale_completion_arrivals, 0);

        // Attempt 1 now reports a conflicting result under its original claim.
        complete_dispatched_occurrence(
            store.clone(),
            stale,
            Ok(DeliveryTerminal::delivery_failed(
                "attempt 1 rejected",
                DeliveryFailureReason::RuntimeRejected,
            )),
        )
        .await?;
        let after = the_occurrence(&service, &schedule.schedule_id).await?;
        assert_eq!(after.phase, OccurrencePhase::Superseded);
        assert_eq!(after.superseded_by_revision, Some(deleted.revision));
        assert_eq!(after.attempt_count, 2);
        assert_eq!(
            after.machine_state.late_completion_resolution,
            Some(LateCompletionResolutionClass::DeliveryCompleted)
        );
        assert_eq!(after.machine_state.stale_completion_arrivals, 1);
        assert_eq!(store.list_receipts(&current.occurrence_id).await?, receipts);
        Ok(())
    }

    /// GREEN pin (by-design semantics): pause does NOT supersede an in-flight
    /// dispatched delivery; its completion lands normally on the paused
    /// schedule's occurrence.
    #[tokio::test]
    async fn pause_does_not_supersede_in_flight_delivery_completion_lands_normally()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let schedule = service
            .create(CreateScheduleRequest {
                name: Some("pause-in-flight-completes".into()),
                description: None,
                trigger: TriggerSpec::Once {
                    due_at_utc: Utc::now() - Duration::seconds(1),
                },
                target: materialize_on_demand_target("scheduled prompt"),
                misfire_policy: MisfirePolicy::Skip,
                overlap_policy: OverlapPolicy::SkipIfRunning,
                missing_target_policy: MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await?;
        let delivery = Arc::new(ControlledCompletionDelivery::default());
        let driver = ScheduleDriver::new(
            service.clone(),
            store.clone(),
            Arc::new(ReadyProbe),
            delivery.clone(),
            "driver-owner",
            ScheduleDriverConfig {
                claim_limit: 8,
                lease_duration: Duration::seconds(30),
            },
        );

        driver.tick_once().await?;
        wait_for_sender_count(&delivery, 1).await;
        let awaiting = wait_for_occurrence_phase(
            &service,
            &schedule.schedule_id,
            OccurrencePhase::AwaitingCompletion,
        )
        .await?;

        service.pause(&schedule.schedule_id).await?;
        let sender = delivery.senders.lock().await.remove(0);
        sender
            .send(DeliveryTerminal::completed(None))
            .expect("completion receiver should be open");

        let completed =
            wait_for_occurrence_phase(&service, &schedule.schedule_id, OccurrencePhase::Completed)
                .await?;
        assert_eq!(completed.occurrence_id, awaiting.occurrence_id);
        let receipts = store.list_receipts(&completed.occurrence_id).await?;
        assert_eq!(
            receipts.last().map(|receipt| receipt.stage),
            Some(DeliveryReceiptStage::Completed),
            "in-flight delivery under a paused schedule completes and records normally"
        );
        Ok(())
    }

    async fn wait_for_late_completion_record(
        service: &ScheduleService,
        schedule_id: &crate::ScheduleId,
    ) -> Result<Occurrence, ScheduleDomainError> {
        for _ in 0..50 {
            let occurrences = service.list_occurrences(schedule_id).await?;
            if let Some(occurrence) = occurrences.into_iter().find(|occurrence| {
                occurrence
                    .machine_state
                    .late_completion_resolution
                    .is_some()
            }) {
                return Ok(occurrence);
            }
            sleep(std::time::Duration::from_millis(10)).await;
        }
        Err(ScheduleDomainError::Internal(
            "timed out waiting for typed late-completion record".to_string(),
        ))
    }

    async fn wait_for_late_completion_of(
        service: &ScheduleService,
        schedule_id: &crate::ScheduleId,
        occurrence_id: &crate::OccurrenceId,
    ) -> Result<Occurrence, ScheduleDomainError> {
        for _ in 0..50 {
            let occurrences = service.list_occurrences(schedule_id).await?;
            if let Some(occurrence) = occurrences.into_iter().find(|occurrence| {
                occurrence.occurrence_id == *occurrence_id
                    && occurrence
                        .machine_state
                        .late_completion_resolution
                        .is_some()
            }) {
                return Ok(occurrence);
            }
            sleep(std::time::Duration::from_millis(10)).await;
        }
        Err(ScheduleDomainError::Internal(format!(
            "timed out waiting for the typed late-completion record of {occurrence_id}"
        )))
    }

    async fn loop_until_stale_arrival_recorded(
        service: &ScheduleService,
        schedule_id: &crate::ScheduleId,
    ) -> Result<Occurrence, ScheduleDomainError> {
        for _ in 0..50 {
            let occurrences = service.list_occurrences(schedule_id).await?;
            if let Some(occurrence) = occurrences
                .into_iter()
                .find(|occurrence| occurrence.machine_state.stale_completion_arrivals > 0)
            {
                return Ok(occurrence);
            }
            sleep(std::time::Duration::from_millis(10)).await;
        }
        Err(ScheduleDomainError::Internal(
            "timed out waiting for typed stale-completion-arrival record".to_string(),
        ))
    }

    fn materialize_on_demand_target(prompt: &str) -> TargetBinding {
        TargetBinding::session(SessionTargetBinding::materialize_on_demand(
            SessionMaterializationSpec {
                model: "claude-sonnet-4-6".into(),
                system_prompt: None,
                max_tokens: None,
                provider: None,
                output_schema: None,
                structured_output_retries: None,
                provider_params: None,
                comms_name: Some("scheduled-materializer".into()),
                peer_meta: None,
                labels: BTreeMap::new(),
                preload_skills: Vec::new(),
                additional_instructions: Vec::new(),
                realm_id: None,
                instance_id: None,
                backend: None,
                config_generation: None,
                keep_alive: true,
                app_context: None,
            },
            ScheduledSessionAction::Prompt {
                prompt: ContentInput::from(prompt),
                system_prompt: None,
                render_metadata: None,
                skill_refs: Vec::new(),
                additional_instructions: Vec::new(),
            },
        ))
    }

    #[test]
    fn materialize_on_demand_target_uses_current_fixture_model() {
        let target = materialize_on_demand_target("scheduled prompt");
        let spec = if let TargetBinding::Session(binding) = target {
            if let SessionTargetBinding::MaterializeOnDemandSession { create, .. } = *binding {
                create
            } else {
                return;
            }
        } else {
            return;
        };

        assert_eq!(spec.model, "claude-sonnet-4-6");
    }

    /// How long a row waits for a fact the driver, a delivery or a store
    /// establishes on a task of its own. Generous: on a loaded host a row
    /// only takes longer; it does not read a slow host as a missing fact.
    const FACT_WAIT: std::time::Duration = std::time::Duration::from_secs(30);
    /// The pause between two reads of a fact a row waits for.
    const FACT_POLL: std::time::Duration = std::time::Duration::from_millis(10);

    async fn wait_for_sender_count(delivery: &ControlledCompletionDelivery, expected: usize) {
        let deadline = std::time::Instant::now() + FACT_WAIT;
        loop {
            if delivery.senders.lock().await.len() >= expected {
                return;
            }
            if std::time::Instant::now() >= deadline {
                break;
            }
            sleep(FACT_POLL).await;
        }
        panic!("timed out waiting for {expected} delivery senders");
    }

    async fn wait_for_admission_count(delivery: &IdempotentDelivery, expected: usize) {
        let deadline = std::time::Instant::now() + FACT_WAIT;
        loop {
            if delivery.admissions.lock().await.len() >= expected {
                return;
            }
            if std::time::Instant::now() >= deadline {
                break;
            }
            sleep(FACT_POLL).await;
        }
        panic!("timed out waiting for {expected} delivery admissions");
    }

    async fn wait_for_occurrence_attempt(
        service: &ScheduleService,
        schedule_id: &crate::ScheduleId,
        attempt_count: u32,
    ) -> Result<Occurrence, ScheduleDomainError> {
        let deadline = std::time::Instant::now() + FACT_WAIT;
        loop {
            let occurrences = service.list_occurrences(schedule_id).await?;
            if let Some(occurrence) = occurrences
                .into_iter()
                .find(|occurrence| occurrence.attempt_count == attempt_count)
            {
                return Ok(occurrence);
            }
            if std::time::Instant::now() >= deadline {
                break;
            }
            sleep(FACT_POLL).await;
        }
        Err(ScheduleDomainError::Internal(format!(
            "timed out waiting for occurrence attempt {attempt_count}"
        )))
    }

    /// The occurrence at attempt `attempt_count` once its stored lease
    /// expiry is later than `after`: a renewal the store committed, read
    /// from the store, not from the time that passed.
    async fn wait_for_lease_expiry_after(
        service: &ScheduleService,
        schedule_id: &crate::ScheduleId,
        attempt_count: u32,
        after: DateTime<Utc>,
    ) -> Result<Occurrence, ScheduleDomainError> {
        let deadline = std::time::Instant::now() + FACT_WAIT;
        loop {
            let occurrences = service.list_occurrences(schedule_id).await?;
            let found = occurrences
                .into_iter()
                .find(|occurrence| occurrence.attempt_count == attempt_count);
            if let Some(occurrence) = found
                && occurrence
                    .lease_expires_at_utc
                    .is_some_and(|expiry| expiry > after)
            {
                return Ok(occurrence);
            }
            if std::time::Instant::now() >= deadline {
                break;
            }
            sleep(FACT_POLL).await;
        }
        Err(ScheduleDomainError::Internal(format!(
            "timed out waiting for the lease of occurrence attempt {attempt_count} to be renewed \
             past {after}"
        )))
    }

    async fn wait_for_occurrence_phase(
        service: &ScheduleService,
        schedule_id: &crate::ScheduleId,
        expected_phase: OccurrencePhase,
    ) -> Result<Occurrence, ScheduleDomainError> {
        let deadline = std::time::Instant::now() + FACT_WAIT;
        loop {
            let occurrences = service.list_occurrences(schedule_id).await?;
            if let Some(occurrence) = occurrences
                .into_iter()
                .find(|occurrence| occurrence.phase == expected_phase)
            {
                return Ok(occurrence);
            }
            if std::time::Instant::now() >= deadline {
                break;
            }
            sleep(FACT_POLL).await;
        }
        Err(ScheduleDomainError::Internal(format!(
            "timed out waiting for occurrence phase {expected_phase:?}"
        )))
    }

    /// A schedule that catches up for the latest only, every second from
    /// one second ahead, with `horizon` planned occurrences. The first
    /// planned due times are in the future, as before an outage.
    async fn latest_only_schedule_every_second(
        service: &ScheduleService,
        horizon: u32,
    ) -> Result<crate::Schedule, ScheduleDomainError> {
        let start_at_utc = Utc::now() + Duration::seconds(1);
        service
            .create_with_options(
                CreateScheduleRequest {
                    name: Some("latest-only".into()),
                    description: None,
                    trigger: TriggerSpec::Interval(crate::IntervalTriggerSpec {
                        start_at_utc,
                        every_seconds: 1,
                        end_at_utc: None,
                    }),
                    target: materialize_on_demand_target("scheduled prompt"),
                    misfire_policy: MisfirePolicy::CatchUpWithin {
                        window_seconds: 3600,
                    },
                    overlap_policy: OverlapPolicy::AllowConcurrent,
                    missing_target_policy: MissingTargetPolicy::MarkMisfired,
                    labels: BTreeMap::new(),
                    planning_horizon_days: Some(1),
                    planning_horizon_occurrences: Some(horizon),
                },
                &crate::ScheduleDefinitionOptions::default()
                    .with_overdue(crate::OverdueCatchUp::LatestOnly),
            )
            .await
    }

    fn latest_only_driver(
        service: &ScheduleService,
        store: &Arc<dyn ScheduleStore>,
        claim_limit: usize,
    ) -> ScheduleDriver {
        ScheduleDriver::new(
            service.clone(),
            store.clone(),
            Arc::new(ReadyProbe),
            Arc::new(CompletingDelivery::default()),
            "driver-owner",
            ScheduleDriverConfig {
                claim_limit,
                lease_duration: Duration::seconds(30),
            },
        )
    }

    /// Every occurrence of the schedule, in due order.
    async fn all_occurrences(
        store: &Arc<dyn ScheduleStore>,
        schedule: &crate::Schedule,
    ) -> Result<Vec<Occurrence>, ScheduleDomainError> {
        let mut occurrences: Vec<Occurrence> = store
            .list_occurrences(crate::OccurrenceFilter {
                schedule_id: Some(schedule.schedule_id.clone()),
                include_terminal: true,
                ..crate::OccurrenceFilter::default()
            })
            .await?;
        occurrences.sort_by_key(|occurrence| occurrence.due_at_utc);
        Ok(occurrences)
    }

    /// The occurrences of `all` that fired: the ones with an attempt.
    fn fired(all: &[Occurrence]) -> Vec<&Occurrence> {
        all.iter()
            .filter(|occurrence| occurrence.attempt_count > 0)
            .collect()
    }

    /// What one wake after an outage looks like, read from what fired and
    /// not from a clock the row read itself: exactly one occurrence fired,
    /// its next due time had not passed when the tick began (`before_tick_utc`
    /// is a clock read taken before the tick), and every occurrence due
    /// before it ended superseded for it without firing. Answers the one that
    /// fired and the stale ones.
    fn one_wake_for_the_outage<'a>(
        schedule: &crate::Schedule,
        all: &'a [Occurrence],
        before_tick_utc: chrono::DateTime<Utc>,
    ) -> Result<(&'a Occurrence, Vec<&'a Occurrence>), ScheduleDomainError> {
        let fired = fired(all);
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
        let next_due_utc = crate::next_due_after(&schedule.trigger, Some(newest.due_at_utc))?;
        assert!(
            next_due_utc.is_none_or(|next| next > before_tick_utc),
            "the wake is for the newest due time that had passed, not for {} with {next_due_utc:?} passed too",
            newest.due_at_utc
        );
        let stale: Vec<&Occurrence> = all
            .iter()
            .filter(|occurrence| occurrence.due_at_utc < newest.due_at_utc)
            .collect();
        for older in &stale {
            assert_eq!(older.phase, OccurrencePhase::Superseded);
            assert_eq!(
                older.superseded_by_occurrence().as_ref(),
                Some(&newest.occurrence_id)
            );
            assert_eq!(older.superseded_by_revision, Some(older.schedule_revision));
            assert_eq!(older.attempt_count, 0);
            assert_eq!(older.missed_due_times(), None);
        }
        Ok((newest, stale))
    }

    /// Latest wins among overdue occurrences, through an outage and the
    /// driver's own ticks. Two occurrences are planned ahead (the horizon),
    /// then nothing ticks for more than three seconds, so both are overdue
    /// and a later due time has passed that was never planned. The first
    /// tick plans that newest passed due time, ends the two stale
    /// occurrences for it and delivers it: one wake for the outage, and it
    /// is the newest. A second tick adds no wake for a due time the outage
    /// covered. Without the planner's part of the change each planned batch
    /// fired its own newest: the first tick fired a stale one and the second
    /// another.
    #[tokio::test]
    async fn after_an_outage_the_ticks_fire_only_the_newest_passed_due_time_under_latest_only()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let schedule = latest_only_schedule_every_second(&service, 2).await?;
        let driver = latest_only_driver(&service, &store, 8);

        sleep(std::time::Duration::from_millis(3200)).await;
        let before_tick_utc = Utc::now();
        driver.tick_once().await?;

        let all = all_occurrences(&store, &schedule).await?;
        let (newest, stale) = one_wake_for_the_outage(&schedule, &all, before_tick_utc)?;
        assert_eq!(
            stale.len(),
            2,
            "the two occurrences planned before the outage, and no other, are older"
        );
        // The newest says how many due times its wake replaces: the two
        // stale occurrences that ended for it and the due times between the
        // last planned one and it, which were never planned.
        let skipped = crate::occurrences_for_horizon(
            &schedule.trigger,
            stale.last().map(|older| older.due_at_utc),
            newest.due_at_utc - Duration::milliseconds(1),
            1024,
        )?;
        assert_eq!(
            newest.missed_due_times(),
            u64::try_from(skipped.len() + stale.len()).ok(),
            "the newest stands for the stale ones and the due times between the last planned one and it: {skipped:?}"
        );

        // A second tick fires nothing more for the due times the outage covered.
        let newest_due_utc = newest.due_at_utc;
        driver.tick_once().await?;
        let fired_again = all_occurrences(&store, &schedule)
            .await?
            .into_iter()
            .filter(|occurrence| {
                occurrence.due_at_utc <= newest_due_utc && occurrence.attempt_count > 0
            })
            .count();
        assert_eq!(fired_again, 1, "a second tick adds no wake for the outage");
        Ok(())
    }

    /// The same outage with a horizon of one. The single planned occurrence
    /// is stale after the outage and holds no place in the horizon, so the
    /// tick plans the newest passed due time behind it, ends the stale one
    /// for it and delivers it. Without the planner's part of the change the
    /// horizon was full, nothing newer was ever pending, and the stale
    /// occurrence itself fired.
    #[tokio::test]
    async fn with_a_horizon_of_one_the_tick_still_fires_the_newest_passed_due_time_under_latest_only()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let schedule = latest_only_schedule_every_second(&service, 1).await?;
        let driver = latest_only_driver(&service, &store, 8);

        sleep(std::time::Duration::from_millis(3200)).await;
        let before_tick_utc = Utc::now();
        driver.tick_once().await?;

        let all = all_occurrences(&store, &schedule).await?;
        let (newest, stale) = one_wake_for_the_outage(&schedule, &all, before_tick_utc)?;
        assert_eq!(
            stale.len(),
            1,
            "the occurrence planned before the outage is the only older one: the due times between it and the newest are never planned"
        );
        let stale = stale[0];
        assert_eq!(newest.attempt_count, 1, "the newest passed due time fires");

        // The newest stands for every due time its wake replaces, and says
        // how many: the due times between the planner's cursor and it, which
        // were never planned, and the stale occurrence that ended for it. On
        // the occurrence, in the wake's facts and in the tool's answer.
        let skipped = crate::occurrences_for_horizon(
            &schedule.trigger,
            Some(stale.due_at_utc),
            newest.due_at_utc - Duration::milliseconds(1),
            1024,
        )?;
        assert!(!skipped.is_empty(), "the scene skips a due time");
        let stands_for = u64::try_from(skipped.len()).unwrap_or(u64::MAX) + 1;
        assert_eq!(
            newest.missed_due_times(),
            Some(stands_for),
            "the newest occurrence carries the count of the due times its wake replaces: the stale one and the never planned {skipped:?}"
        );
        assert_eq!(stale.missed_due_times(), None);
        let wake = crate::ScheduleWake::for_occurrence(newest);
        assert_eq!(wake.missed_due_times, Some(stands_for));
        let line = wake
            .turn_context_line()
            .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?;
        assert!(
            line.contains(&format!("\"missed_due_times\":{stands_for}")),
            "the wake's line says how many due times it stands for: {line}"
        );
        let stale_line = crate::ScheduleWake::for_occurrence(stale)
            .turn_context_line()
            .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?;
        assert!(
            !stale_line.contains("missed_due_times"),
            "a wake that stands for no other due time leaves the member out: {stale_line}"
        );
        let answer = crate::handle_schedule_tools_call(
            &service,
            "meerkat_schedule_occurrences",
            &serde_json::json!({ "schedule_id": schedule.schedule_id, "view": "full" }),
        )
        .await
        .map_err(|error| ScheduleDomainError::Internal(format!("{error:?}")))?;
        let rows = answer["occurrences"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let newest_id = serde_json::json!(newest.occurrence_id);
        let row = rows
            .iter()
            .find(|row| row["occurrence_id"] == newest_id)
            .ok_or_else(|| ScheduleDomainError::Internal("the tool lists the newest".into()))?;
        assert_eq!(row["missed_due_times"], serde_json::json!(stands_for));
        Ok(())
    }

    /// More schedules that catch up for the latest only than one tick's
    /// refill page holds, through one outage. A tick plans a page of the
    /// schedules whose planning is owed and then scans for due work, so the
    /// schedules beyond the page reach the scan with the newest passed due
    /// time not planned yet. The scan leaves their occurrences alone until
    /// their planning has run: each schedule fires once for the outage, for
    /// its newest passed due time, on the tick that plans it. Without that
    /// the scan fired the newest PLANNED occurrence of a schedule beyond the
    /// page, a stale one, and a later tick fired the newest passed one too.
    #[tokio::test]
    async fn more_schedules_than_a_refill_page_each_fire_once_after_an_outage_under_latest_only()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let mut schedules = Vec::new();
        for _ in 0..REFILL_CANDIDATE_LIMIT + 8 {
            schedules.push(latest_only_schedule_every_second(&service, 2).await?);
        }
        let driver = latest_only_driver(&service, &store, 64);

        sleep(std::time::Duration::from_millis(3200)).await;
        // Every due time at or before this clock read had passed when the
        // first tick began.
        let before_ticks_utc = Utc::now();
        for _ in 0..4 {
            driver.tick_once().await?;
        }

        for schedule in &schedules {
            let all = all_occurrences(&store, schedule).await?;
            let read = || {
                all.iter()
                    .map(|occurrence| {
                        (
                            occurrence.due_at_utc,
                            occurrence.phase,
                            occurrence.attempt_count,
                        )
                    })
                    .collect::<Vec<_>>()
            };
            let fired = fired(&all);
            assert!(
                !fired.is_empty(),
                "every schedule has its wake within the ticks, the occurrences read {:?}",
                read()
            );
            let covered: Vec<&&Occurrence> = fired
                .iter()
                .filter(|occurrence| occurrence.due_at_utc <= before_ticks_utc)
                .collect();
            assert!(
                covered.len() <= 1,
                "at most one wake for the due times the outage covered, the occurrences read {:?}",
                read()
            );
            // The first wake is for a due time with no later one passed
            // before the ticks began: never a stale one.
            let first = fired[0];
            let next_due_utc = crate::next_due_after(&schedule.trigger, Some(first.due_at_utc))?;
            assert!(
                next_due_utc.is_none_or(|next| next > before_ticks_utc),
                "the first wake is for {} though {next_due_utc:?} had passed too, the occurrences read {:?}",
                first.due_at_utc,
                read()
            );
        }
        Ok(())
    }

    /// The number a fired occurrence carries is every due time its wake
    /// replaces: the due times before it that were never planned, each
    /// occurrence that ended for it, and what each of those stood for in
    /// turn, also when an occurrence that ended for it had itself been the
    /// newest of an earlier tick.
    ///
    /// The scene, all inside the catch-up window: A is stale and stands for
    /// none; B is stale and stands for three due times that were never
    /// planned. A first tick whose one claim goes to another schedule ends A
    /// for B, the newest then, and leaves B pending. Then C is planned,
    /// newer, standing for two that were never planned. The next tick ends B
    /// for C and fires C. C's wake replaces B and what B stood for (1 + 3),
    /// A (1), and its own two: seven, on the occurrence and in the wake's
    /// facts. A and B keep what they stood for.
    #[tokio::test]
    async fn the_fired_occurrence_counts_what_ended_for_an_occurrence_that_ended_for_it()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let newest_passed_utc = Utc::now();
        let every_ten_seconds_from = |start_at_utc| CreateScheduleRequest {
            name: Some("chain".into()),
            description: None,
            trigger: TriggerSpec::Interval(crate::IntervalTriggerSpec {
                start_at_utc,
                every_seconds: 10,
                end_at_utc: None,
            }),
            target: materialize_on_demand_target("scheduled prompt"),
            misfire_policy: MisfirePolicy::CatchUpWithin {
                window_seconds: 3600,
            },
            overlap_policy: OverlapPolicy::AllowConcurrent,
            missing_target_policy: MissingTargetPolicy::MarkMisfired,
            labels: BTreeMap::new(),
            planning_horizon_days: Some(1),
            planning_horizon_occurrences: Some(4),
        };
        // Another schedule, which fires each: its oldest due occurrence is
        // older than the scene's and takes the first tick's one claim.
        service
            .create(every_ten_seconds_from(
                newest_passed_utc - Duration::seconds(45),
            ))
            .await?;
        // The schedule of the row. Its own first due time is an hour ahead,
        // so every passed occurrence of the scene is one the row commits.
        let schedule = service
            .create_with_options(
                every_ten_seconds_from(newest_passed_utc + Duration::seconds(3600)),
                &crate::ScheduleDefinitionOptions::default()
                    .with_overdue(crate::OverdueCatchUp::LatestOnly),
            )
            .await?;
        let commit = |ordinal: u64, seconds_ago: i64, stands_for: Option<u64>| {
            let write = Occurrence::planned_write_standing_for(
                &schedule,
                crate::OccurrenceOrdinal(ordinal),
                newest_passed_utc - Duration::seconds(seconds_ago),
                stands_for,
            );
            let store = store.clone();
            async move {
                let write =
                    write.map_err(|error| ScheduleDomainError::Internal(error.to_string()))?;
                let _commit = store.commit_occurrence_write(write).await?;
                Ok::<(), ScheduleDomainError>(())
            }
        };
        let passed = |all: Vec<Occurrence>| -> Vec<Occurrence> {
            all.into_iter()
                .filter(|occurrence| occurrence.due_at_utc <= newest_passed_utc)
                .collect()
        };
        commit(1000, 40, None).await?;
        commit(1001, 30, Some(3)).await?;

        let one_claim = latest_only_driver(&service, &store, 1);
        one_claim.tick_once().await?;
        let after_first = passed(all_occurrences(&store, &schedule).await?);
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
        assert_eq!(after_first[1].missed_due_times(), Some(3));
        one_claim.release_executor_lease().await?;

        commit(1002, 10, Some(2)).await?;
        latest_only_driver(&service, &store, 64).tick_once().await?;

        let all = passed(all_occurrences(&store, &schedule).await?);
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
        assert_eq!(
            crate::ScheduleWake::for_occurrence(c).missed_due_times,
            Some(7)
        );
        Ok(())
    }

    /// One schedule that catches up for the latest only, whose refill fails
    /// in the tick after an outage. The tick reports the refill's fault and
    /// its scan fires nothing of that schedule and ends nothing: the newest
    /// passed due time is not planned, so the newest planned occurrence is
    /// stale and must not fire in its place. On the tick whose refill goes
    /// through, the schedule fires once, for the newest passed due time.
    #[tokio::test]
    async fn a_refill_that_fails_in_the_tick_fires_nothing_stale_under_latest_only()
    -> Result<(), ScheduleDomainError> {
        let memory = Arc::new(MemoryScheduleStore::new());
        let inner = memory.clone() as Arc<dyn ScheduleStore>;
        let inner_service = ScheduleService::new(inner.clone());
        let schedule = latest_only_schedule_every_second(&inner_service, 2).await?;
        // The same store, refusing this schedule's refill commit.
        let refusing: Arc<dyn ScheduleStore> = Arc::new(RowFaultInjectingStore {
            inner: memory,
            refill_poisoned: schedule.schedule_id.clone(),
            transient_renewals_remaining: Arc::new(AtomicUsize::new(0)),
            renewal_attempts: Arc::new(AtomicUsize::new(0)),
        });
        let refusing_service = ScheduleService::new(refusing.clone());
        let refusing_driver = latest_only_driver(&refusing_service, &refusing, 8);

        sleep(std::time::Duration::from_millis(3200)).await;
        let report = refusing_driver.tick_once().await?;
        assert!(
            report
                .refill_faults
                .iter()
                .any(|fault| fault.schedule_id == schedule.schedule_id),
            "the schedule's refill failed in this tick: {report:?}"
        );
        let held = all_occurrences(&inner, &schedule).await?;
        assert_eq!(
            held.iter()
                .map(|occurrence| (occurrence.phase, occurrence.attempt_count))
                .collect::<Vec<_>>(),
            [(OccurrencePhase::Pending, 0), (OccurrencePhase::Pending, 0)],
            "while the schedule's planning is owed nothing of it fires and nothing ends"
        );

        // The refill goes through on a later tick: one wake, for the newest.
        refusing_driver.release_executor_lease().await?;
        let driver = latest_only_driver(&inner_service, &inner, 8);
        let before_tick_utc = Utc::now();
        driver.tick_once().await?;
        let all = all_occurrences(&inner, &schedule).await?;
        let (_newest, stale) = one_wake_for_the_outage(&schedule, &all, before_tick_utc)?;
        assert_eq!(stale.len(), 2);
        Ok(())
    }
}
