use crate::error::ScheduleStoreError;
use crate::lifecycle::{
    AdmissionEvidence, AuthorizedOccurrenceWrite, AuthorizedScheduleWrite, OccurrenceDueAction,
    OccurrenceLifecycleEffect, OccurrenceLifecycleError, OccurrenceLifecycleInput,
    OccurrenceLifecycleMutator, OccurrenceSupersessionAck, OccurrenceTransitionCommit,
    ScheduleLifecycleInput, ScheduleTransitionCommit,
};
use crate::types::{
    DeliveryReceipt, Occurrence, OccurrenceId, OccurrencePhase, RuntimeDeliveryOutcome, Schedule,
    ScheduleId, SchedulePhase, ScheduleRevision,
};
use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Bound::{Excluded, Unbounded};
use std::sync::Arc;
use uuid::Uuid;

#[cfg(target_arch = "wasm32")]
use crate::tokio::sync::RwLock;
#[cfg(not(target_arch = "wasm32"))]
use tokio::sync::RwLock;

/// An arrival for which the supersession sweep already owns the receipt.
/// Interpret only the authority's decision on the row held for the write.
pub(crate) enum SupersessionArrival {
    LateCompletion,
    IdempotentNoop,
}

impl Occurrence {
    pub(crate) fn supersession_arrival(
        &self,
        effects: &[OccurrenceLifecycleEffect],
    ) -> Option<SupersessionArrival> {
        if self.phase != OccurrencePhase::Superseded {
            return None;
        }
        match effects {
            [OccurrenceLifecycleEffect::LateCompletionResolutionRecorded { .. }] => {
                Some(SupersessionArrival::LateCompletion)
            }
            [] => Some(SupersessionArrival::IdempotentNoop),
            _ => None,
        }
    }

    /// For schedule stores, after screening the claim in the write transaction.
    /// Persist the authorized occurrence and any new receipt together. A late
    /// resolution changes the occurrence but retains the sweep's receipt.
    #[doc(hidden)]
    pub fn apply_for_receipt_write(
        self,
        transition: OccurrenceLifecycleInput,
        runtime_outcome: Option<RuntimeDeliveryOutcome>,
    ) -> Result<(AuthorizedOccurrenceWrite, Option<DeliveryReceipt>), OccurrenceLifecycleError>
    {
        let mut mutator = self.apply(transition)?;
        if mutator
            .occurrence()
            .supersession_arrival(mutator.effects())
            .is_some()
        {
            return Ok((mutator.into_authorized_write(), None));
        }

        let successor = mutator.occurrence().clone();
        let receipt = successor.delivery_receipt_from_authority(runtime_outcome)?;
        let recorded = successor.apply(OccurrenceLifecycleInput::RecordReceipt {
            runtime_outcome: receipt.runtime_outcome.clone(),
            receipt,
        })?;
        mutator.absorb_followup(recorded)?;
        let canonical = mutator
            .occurrence()
            .last_receipt
            .clone()
            .ok_or(OccurrenceLifecycleError::MissingReceiptAuthority)?;
        Ok((mutator.into_authorized_write(), Some(canonical)))
    }
}

/// The three claim-screened writes a schedule store can be asked to make.
/// Backends apply them to the occurrence and its owner under one write lock.
/// In-flight arrivals use only the occurrence, including late completions.
#[doc(hidden)]
pub enum OccurrenceStoreTransition {
    Apply(OccurrenceLifecycleInput),
    WithReceipt(OccurrenceLifecycleInput, Option<RuntimeDeliveryOutcome>),
    ConditionNotMet {
        detail: Option<String>,
        at_utc: DateTime<Utc>,
    },
}

impl OccurrenceStoreTransition {
    fn before_dispatch(&self) -> Option<DateTime<Utc>> {
        match self {
            Self::ConditionNotMet { at_utc, .. } => Some(*at_utc),
            Self::Apply(input) | Self::WithReceipt(input, _) => match input {
                OccurrenceLifecycleInput::ResolveTargetProbe { at_utc, .. }
                | OccurrenceLifecycleInput::DispatchStarted { at_utc, .. } => Some(*at_utc),
                _ => None,
            },
        }
    }

    /// Read the owner only for a pre-dispatch decision.
    pub fn needs_schedule(&self) -> bool {
        self.before_dispatch().is_some()
    }

    /// A probe or condition check can outlive the schedule the driver saw.
    /// Classify against the parent in the same transaction as this write.
    /// A supersession sweep retains the token for late completions, but has
    /// already consumed the claim and recorded the only terminal receipt.
    pub fn authorize(
        self,
        current: Occurrence,
        schedule: Option<&Schedule>,
    ) -> Result<
        Option<(AuthorizedOccurrenceWrite, Option<DeliveryReceipt>)>,
        OccurrenceLifecycleError,
    > {
        use crate::ClaimedDispatchDisposition;
        if let Some(at_utc) = self.before_dispatch() {
            if current.phase == OccurrencePhase::Superseded {
                return Ok(None);
            }
            let owner = schedule
                .filter(|owner| owner.schedule_id == current.schedule_id)
                .ok_or_else(|| OccurrenceLifecycleError::ProjectionMismatch {
                    reason: format!("missing owning schedule {}", current.schedule_id),
                })?;
            let verdict =
                current.classify_claimed_dispatch_disposition(owner.phase, owner.revision)?;
            match verdict.disposition {
                ClaimedDispatchDisposition::Ready => {}
                ClaimedDispatchDisposition::Frozen => {
                    return current
                        .apply_for_receipt_write(
                            OccurrenceLifecycleInput::ReleaseLeaseForPausedSchedule { at_utc },
                            None,
                        )
                        .map(Some);
                }
                // A delete or revise must already have swept this claim.
                ClaimedDispatchDisposition::Supersede
                | ClaimedDispatchDisposition::FutureRevision => {
                    return Err(OccurrenceLifecycleError::ProjectionMismatch {
                        reason: format!(
                            "claimed occurrence {} at revision {} disagrees with schedule {} at revision {} ({:?})",
                            current.occurrence_id,
                            current.schedule_revision.0,
                            owner.schedule_id,
                            owner.revision.0,
                            owner.phase
                        ),
                    });
                }
            }
        }
        let result = match self {
            Self::Apply(input) => {
                let write = current.apply(input)?.into_authorized_write();
                // One input can start or accept a dispatch, never both.
                let receipt = write.dispatch_receipts().first().cloned();
                (write, receipt)
            }
            Self::WithReceipt(input, outcome) => current.apply_for_receipt_write(input, outcome)?,
            Self::ConditionNotMet { detail, at_utc } => {
                let write = current
                    .skip_for_condition(detail, at_utc)?
                    .into_authorized_write();
                let receipt = write
                    .occurrence()
                    .last_receipt
                    .clone()
                    .ok_or(OccurrenceLifecycleError::MissingReceiptAuthority)?;
                (write, Some(receipt))
            }
        };
        Ok(Some(result))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimDueRequest {
    pub owner_id: String,
    pub limit: usize,
    pub lease_duration: Duration,
}

/// Store-issued authority for one schedule executor incarnation.
///
/// The opaque token fences process restarts while `fencing_token` gives
/// operators and remote stores a monotonic liveness epoch. A host may plan or
/// claim firing work only while this exact witness is current in the store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduleExecutorLease {
    owner_id: String,
    lease_token: Uuid,
    fencing_token: u64,
    acquired_at_utc: DateTime<Utc>,
    expires_at_utc: DateTime<Utc>,
}

impl ScheduleExecutorLease {
    pub fn owner_id(&self) -> &str {
        &self.owner_id
    }

    pub fn lease_token(&self) -> Uuid {
        self.lease_token
    }

    pub fn fencing_token(&self) -> u64 {
        self.fencing_token
    }

    pub fn acquired_at_utc(&self) -> DateTime<Utc> {
        self.acquired_at_utc
    }

    pub fn expires_at_utc(&self) -> DateTime<Utc> {
        self.expires_at_utc
    }

    #[doc(hidden)]
    pub fn from_store_commit(
        owner_id: String,
        lease_token: Uuid,
        fencing_token: u64,
        acquired_at_utc: DateTime<Utc>,
        expires_at_utc: DateTime<Utc>,
    ) -> Self {
        Self {
            owner_id,
            lease_token,
            fencing_token,
            acquired_at_utc,
            expires_at_utc,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcquireScheduleExecutorLeaseRequest {
    /// Unique executor-incarnation identity, not a stable host name. A
    /// restarted process mints a new value and waits for or takes over expiry.
    pub owner_id: String,
    pub lease_duration: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AcquireScheduleExecutorLeaseOutcome {
    Acquired(ScheduleExecutorLease),
    Busy {
        current_owner_id: String,
        expires_at_utc: DateTime<Utc>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenewScheduleExecutorLeaseRequest {
    pub lease: ScheduleExecutorLease,
    pub lease_duration: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenewScheduleExecutorLeaseOutcome {
    Renewed(ScheduleExecutorLease),
    Stale,
}

/// Non-authorizing view of the store's schedule firing lease.
///
/// The bearer token is deliberately absent. This is liveness evidence for
/// service/tool surfaces, not a capability to claim occurrences.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveScheduleExecutor {
    pub owner_id: String,
    pub fencing_token: u64,
    pub acquired_at_utc: DateTime<Utc>,
    pub expires_at_utc: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduleExecutorLeaseObservation {
    pub store_now_utc: DateTime<Utc>,
    pub active: Option<ActiveScheduleExecutor>,
}

#[derive(Debug)]
pub struct ClaimDueResult {
    pub store_now_utc: DateTime<Utc>,
    /// Every occurrence transition committed by this scan, including
    /// terminal misfire/expiry transitions and successful claims.
    pub transitions: Vec<OccurrenceTransitionCommit>,
    /// Durable rows the claim scan skipped instead of failing wholesale:
    /// each skip is a typed, attributable fault (per-row tolerance), never a
    /// silent drop. The rows stay in the store for inspection and repair.
    pub row_faults: Vec<ScheduleStoreRowFault>,
}

/// Trusted-store assertion for one atomic schedule mutation/refill transaction.
///
/// `schedule_commit` is the final committed schedule authority after
/// supersession feedback;
/// `occurrence_commits` contains every occurrence superseded by that same
/// transaction. Effectless planning inserts intentionally produce no
/// occurrence commit carriers.
#[must_use = "a schedule mutation commit carries supersession occurrence effects that must be observed"]
#[derive(Debug)]
pub struct ScheduleMutationCommit {
    schedule_commit: ScheduleTransitionCommit,
    occurrence_commits: Vec<OccurrenceTransitionCommit>,
}

impl ScheduleMutationCommit {
    #[doc(hidden)]
    /// Trusted-backend assertion for open `ScheduleStore` implementations.
    /// Constructing this before the encompassing transaction commits violates
    /// the backend contract.
    pub fn new(
        schedule_commit: ScheduleTransitionCommit,
        occurrence_commits: Vec<OccurrenceTransitionCommit>,
    ) -> Self {
        Self {
            schedule_commit,
            occurrence_commits,
        }
    }

    pub fn schedule(&self) -> &Schedule {
        self.schedule_commit.successor()
    }

    pub fn schedule_commit(&self) -> &ScheduleTransitionCommit {
        &self.schedule_commit
    }

    pub fn occurrence_commits(&self) -> &[OccurrenceTransitionCommit] {
        &self.occurrence_commits
    }

    pub fn into_parts(self) -> (ScheduleTransitionCommit, Vec<OccurrenceTransitionCommit>) {
        (self.schedule_commit, self.occurrence_commits)
    }
}

/// Store-clock witness for host pacing. `next_action_at_utc` is the earliest
/// instant at which durable schedule work can be required: a pending due
/// time, an in-flight lease expiry, or an active schedule's refill deadline.
/// It is a mechanical index projection only; the generated schedule and
/// occurrence machines remain the eligibility authorities when rows are
/// actually processed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScheduleStoreActionTime {
    pub store_now_utc: DateTime<Utc>,
    pub next_action_at_utc: Option<DateTime<Utc>>,
}

impl ScheduleStoreActionTime {
    /// Combine the earliest occurrence and refill in one store observation.
    /// An idle result requires both indexes to be empty.
    pub fn from_heads(
        store_now_utc: DateTime<Utc>,
        occurrence: Option<DateTime<Utc>>,
        refill: Option<DateTime<Utc>>,
    ) -> Self {
        Self {
            store_now_utc,
            next_action_at_utc: occurrence.into_iter().chain(refill).min(),
        }
    }
}

/// How a schedule host learns that durable work created outside this process
/// may be available.
///
/// This is a required store declaration rather than host-side backend
/// guessing. A remote/custom store must deliberately choose its cost and
/// consistency contract: either provide a cancellation-safe push wait or
/// accept a bounded polling cadence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScheduleStoreWakeMode {
    /// The store is process-local. [`crate::ScheduleService`]'s mutation
    /// signal and exact next-action timer are sufficient; no durability poll
    /// is needed.
    ProcessLocal,
    /// The store can be written by another process and has no push primitive.
    /// While otherwise idle, the host waits up to `max_interval` between
    /// polls; a known earlier action deadline shortens that wait.
    BoundedPoll { max_interval: std::time::Duration },
    /// The store provides [`ScheduleStore::wait_for_durable_wake`].
    Push,
}

/// One schedule whose durable refill projection says planning work is due.
///
/// `refill_at_utc` is a CAS token, not semantic authority. The schedule
/// machine and trigger engine still decide what, if anything, to plan.
#[derive(Debug, Clone)]
pub struct ScheduleRefillCandidate {
    pub schedule: Schedule,
    pub pending_occurrences: Vec<Occurrence>,
    pub refill_at_utc: DateTime<Utc>,
}

/// Bounded store-clock refill page. Durable stores advance a mechanical
/// keyset cursor across poisoned rows so one bad payload cannot become a
/// permanent head-of-queue wall.
#[derive(Debug, Clone)]
pub struct ScheduleRefillBatch {
    pub store_now_utc: DateTime<Utc>,
    pub candidates: Vec<ScheduleRefillCandidate>,
    pub row_faults: Vec<ScheduleStoreRowFault>,
}

/// Exact durable claim witness used by lease renewal. The store samples its
/// own clock in the same critical section/transaction that screens this
/// evidence and commits the machine-authorized extension.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenewOccurrenceLeaseRequest {
    pub occurrence_id: OccurrenceId,
    pub expected_attempt: u32,
    pub claim_token: Uuid,
    pub expected_owner_id: String,
    pub lease_duration: Duration,
}

#[derive(Debug)]
pub enum RenewOccurrenceLeaseOutcome {
    /// The store committed the renewal and returns the generated
    /// `LeaseRenewed` acknowledgement bound to its exact prior/successor CAS.
    Renewed(OccurrenceTransitionCommit),
    StaleClaim,
}

#[derive(Debug)]
pub struct RenewOccurrenceLeaseResult {
    pub store_now_utc: DateTime<Utc>,
    pub outcome: RenewOccurrenceLeaseOutcome,
}

/// A durable schedule/occurrence row a tolerant store scan could not surface
/// as a typed value. The scan skips the row so its neighbors stay
/// serviceable and reports the skip so it is never silent: one poisoned row
/// must not starve every schedule, and no skip may go unobserved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduleStoreRowFault {
    /// Owning schedule id as stored in the row's indexed column (readable
    /// even when the row payload itself cannot be deserialized).
    pub schedule_id: Option<String>,
    /// Occurrence id as stored in the row's indexed column, when the faulted
    /// row is an occurrence row.
    pub occurrence_id: Option<String>,
    pub kind: ScheduleStoreRowFaultKind,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScheduleStoreRowFaultKind {
    /// The persisted row failed typed deserialization or generated-machine
    /// recovery.
    Deserialization,
    /// The row deserialized but the machine-owned due classification (or the
    /// lifecycle transition realizing its verdict) refused.
    DueClassification,
}

impl std::fmt::Display for ScheduleStoreRowFault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{kind:?} fault (schedule={schedule}, occurrence={occurrence}): {detail}",
            kind = self.kind,
            schedule = self.schedule_id.as_deref().unwrap_or("?"),
            occurrence = self.occurrence_id.as_deref().unwrap_or("-"),
            detail = self.detail,
        )
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScheduleFilter {
    pub phase: Option<SchedulePhase>,
    pub include_deleted: bool,
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OccurrenceFilter {
    pub schedule_id: Option<ScheduleId>,
    pub phase: Option<OccurrencePhase>,
    pub include_terminal: bool,
    pub due_after_utc: Option<DateTime<Utc>>,
    pub due_before_utc: Option<DateTime<Utc>>,
    /// At most this many matching rows in store page order.
    pub limit: Option<usize>,
}

impl OccurrenceFilter {
    /// Exact membership for a validated occurrence. A store can prefilter
    /// using its index, then apply this same test before counting a match.
    pub fn matches(&self, occurrence: &Occurrence) -> bool {
        (self.include_terminal || !occurrence.is_terminal())
            && self
                .schedule_id
                .as_ref()
                .is_none_or(|id| &occurrence.schedule_id == id)
            && self.phase.is_none_or(|phase| occurrence.phase == phase)
            && self
                .due_after_utc
                .is_none_or(|after| occurrence.due_at_utc >= after)
            && self
                .due_before_utc
                .is_none_or(|before| occurrence.due_at_utc <= before)
    }

    /// Enforce the store contract before a page can drive a cursor or a
    /// planning decision. This checks the rows actually returned. Only the
    /// store can ensure completeness when it takes the prefix of a query.
    pub fn validate_page(&self, rows: &[Occurrence]) -> Result<(), ScheduleStoreError> {
        if self.limit.is_some_and(|limit| rows.len() > limit) {
            return Err(ScheduleStoreError::Internal(
                "occurrence store exceeded the requested page size".into(),
            ));
        }
        let mut previous = None;
        for row in rows {
            crate::types::validate_occurrence_index_projection(row)
                .map_err(ScheduleStoreError::Internal)?;
            if !self.matches(row) {
                return Err(ScheduleStoreError::Internal(
                    "occurrence store returned a row outside the requested filter".into(),
                ));
            }
            let key = OccurrencePageKey::of(row);
            // Different schedules can have a row at the same position.
            if previous
                .is_some_and(|last| key < last || (self.schedule_id.is_some() && key == last))
            {
                return Err(ScheduleStoreError::Internal(
                    "occurrence store returned an invalid page order".into(),
                ));
            }
            previous = Some(key);
        }
        Ok(())
    }
}

/// The order the store lists one schedule's occurrences in, and the position
/// a page cursor names. A revision bump re-plans with new ordinals and a
/// refill appends later rows, so `(due_at, revision, ordinal)` stays a strict
/// order across both: a row already returned never sorts after the cursor.
/// Callers see the cursor only as an opaque string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct OccurrencePageKey {
    pub(crate) due_at_ms: i64,
    pub(crate) schedule_revision: u64,
    pub(crate) occurrence_ordinal: u64,
}

impl OccurrencePageKey {
    /// The sortable, store-independent position of this row within its schedule.
    pub fn of(occurrence: &Occurrence) -> Self {
        Self {
            due_at_ms: occurrence.due_at_utc.timestamp_millis(),
            schedule_revision: occurrence.schedule_revision.0,
            occurrence_ordinal: occurrence.occurrence_ordinal.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingSupersession {
    at_utc: DateTime<Utc>,
    superseded_by_revision: ScheduleRevision,
}

impl PendingSupersession {
    pub(crate) fn from_schedule_effect(effect: &crate::ScheduleLifecycleEffect) -> Option<Self> {
        if let crate::ScheduleLifecycleEffect::SupersedePendingOccurrences {
            superseding_revision,
            at_utc,
        } = effect
        {
            Some(Self {
                at_utc: *at_utc,
                superseded_by_revision: *superseding_revision,
            })
        } else {
            None
        }
    }

    pub fn at_utc(&self) -> DateTime<Utc> {
        self.at_utc
    }

    pub fn superseded_by_revision(&self) -> ScheduleRevision {
        self.superseded_by_revision
    }
}

pub fn apply_supersession_feedback(
    mut schedule: Schedule,
    acks: Vec<OccurrenceSupersessionAck>,
) -> Result<Schedule, ScheduleStoreError> {
    for ack in acks {
        schedule = Schedule::apply(
            Some(schedule),
            ScheduleLifecycleInput::ConfirmOccurrencesSuperseded { ack },
        )
        .map_err(|error| ScheduleStoreError::Internal(error.to_string()))?
        .into_effectless_schedule()
        .map_err(|error| ScheduleStoreError::Internal(error.to_string()))?;
    }
    Ok(schedule)
}

#[derive(Debug, Clone)]
pub(crate) struct ExpiredOccurrenceLease {
    pub(crate) mutator: OccurrenceLifecycleMutator,
    pub(crate) receipt: DeliveryReceipt,
}

pub(crate) fn expire_occurrence_lease(
    occurrence: Occurrence,
    at_utc: DateTime<Utc>,
) -> Result<ExpiredOccurrenceLease, OccurrenceLifecycleError> {
    let mut mutator = occurrence.apply(OccurrenceLifecycleInput::LeaseExpired { at_utc })?;
    let expired = mutator.occurrence().clone();
    let receipt = expired.delivery_receipt_from_authority(None)?;
    let receipt_mutator = expired.apply(OccurrenceLifecycleInput::RecordReceipt {
        runtime_outcome: receipt.runtime_outcome.clone(),
        receipt: receipt.clone(),
    })?;
    mutator.absorb_followup(receipt_mutator)?;
    Ok(ExpiredOccurrenceLease { mutator, receipt })
}

pub(crate) fn claim_occurrence(
    occurrence: Occurrence,
    request: &ClaimDueRequest,
    at_utc: DateTime<Utc>,
    admission_evidence: AdmissionEvidence,
    replaced_due_times: Option<u64>,
) -> Result<OccurrenceLifecycleMutator, OccurrenceLifecycleError> {
    occurrence.claim_standing_for(
        request.owner_id.clone(),
        at_utc,
        at_utc + request.lease_duration,
        Uuid::now_v7(),
        admission_evidence,
        replaced_due_times,
    )
}

/// Latest wins among overdue occurrences: the occurrences the first claim
/// of `claimed` ends for it, oldest first. They are the occurrences of its
/// schedule revision that are due before it, still pending and never
/// claimed. A store's claim scan may meet the newest occurrence before an
/// older one (its order need not be the due order, and it reads in pages),
/// so the scan ends them in the claim's own write, before it counts what
/// the wake replaces: for each one the occurrence authority classifies
/// claim eligible it offers `claimed` as the later one
/// ([`Occurrence::supersede_for_later_due`]); one past its window is left
/// to misfire. Empty for an occurrence whose schedule fires each overdue
/// one and for one that was claimed before.
pub fn older_never_claimed<'a>(
    claimed: &Occurrence,
    occurrences: impl IntoIterator<Item = &'a Occurrence>,
) -> Vec<&'a Occurrence> {
    if !claimed.overdue().is_latest_only() || claimed.attempt_count != 0 {
        return Vec::new();
    }
    let mut older: Vec<&Occurrence> = occurrences
        .into_iter()
        .filter(|occurrence| {
            occurrence.schedule_id == claimed.schedule_id
                && occurrence.schedule_revision == claimed.schedule_revision
                && occurrence.phase == OccurrencePhase::Pending
                && occurrence.attempt_count == 0
                && occurrence.due_at_utc < claimed.due_at_utc
        })
        .collect();
    older.sort_by_key(|occurrence| occurrence.due_at_utc);
    older
}

impl LaterDueOccurrence {
    /// `occurrence` as the later due one an older occurrence is offered.
    #[must_use]
    pub fn of(occurrence: &Occurrence) -> Self {
        Self {
            occurrence_id: occurrence.occurrence_id.clone(),
            schedule_id: occurrence.schedule_id.clone(),
            schedule_revision: occurrence.schedule_revision,
            due_at_utc: occurrence.due_at_utc,
        }
    }
}

/// Latest wins among overdue occurrences: how many due times the wake of
/// `claimed` replaces, for the claim that fires it
/// ([`Occurrence::claim_standing_for`]). It is the number of due times
/// before it that were never planned (what it was planned with), plus one
/// for each occurrence that ended for it and what that occurrence stood
/// for, followed by name: an occurrence that ended for a later one names
/// it ([`Occurrence::superseded_by_occurrence`]), so an occurrence that
/// ended for one that itself ended for `claimed` is counted too, and each
/// is counted once.
///
/// A store's claim scan calls this inside the claim's own transaction, with
/// the occurrences of the claimed one's schedule that ended superseded
/// (others are passed over), so every end the scan wrote before the claim
/// is counted. `None` for an occurrence whose schedule fires each overdue
/// one, for one that was claimed before (the occurrence authority admits
/// the number with the first claim only), and when the wake replaces none.
pub fn replaced_due_times<'a>(
    claimed: &Occurrence,
    ended: impl IntoIterator<Item = &'a Occurrence>,
) -> Option<u64> {
    if !claimed.overdue().is_latest_only() || claimed.attempt_count != 0 {
        return None;
    }
    let mut ended_for: BTreeMap<OccurrenceId, Vec<&Occurrence>> = BTreeMap::new();
    for occurrence in ended {
        if occurrence.schedule_id != claimed.schedule_id
            || occurrence.schedule_revision != claimed.schedule_revision
        {
            continue;
        }
        if let Some(later) = occurrence.superseded_by_occurrence() {
            ended_for.entry(later).or_default().push(occurrence);
        }
    }
    let mut total = claimed.missed_due_times().unwrap_or(0);
    let mut open = vec![claimed.occurrence_id.clone()];
    while let Some(later) = open.pop() {
        // Taken out as it is read, so each occurrence is counted once.
        for older in ended_for.remove(&later).into_iter().flatten() {
            total = total
                .saturating_add(1)
                .saturating_add(older.missed_due_times().unwrap_or(0));
            open.push(older.occurrence_id.clone());
        }
    }
    (total > 0).then_some(total)
}

/// What a claim scan observes for latest wins among overdue occurrences: for
/// each schedule revision, the newest occurrence the scan classified claim
/// eligible. A store fills it from its own rows inside the scan and offers an
/// older occurrence the one this names; the occurrence authority decides
/// whether the older one ends for it
/// ([`Occurrence::supersede_for_later_due`]). Every store's scan
/// uses this one index, so the choice means the same on each.
///
/// It also holds which schedules' planning was owed when the scan began
/// ([`NewestDueIndex::observe_planning_owed`]). The newest due time that has
/// passed is planned by the schedule's refill, so while that refill is owed
/// the newest PLANNED occurrence can be a stale one: the scan leaves every
/// occurrence of such a schedule for the scan after its refill
/// ([`NewestDueIndex::holds_for_planning`]).
#[derive(Debug, Default)]
pub struct NewestDueIndex {
    newest: BTreeMap<(ScheduleId, ScheduleRevision), (DateTime<Utc>, OccurrenceId)>,
    planning_owed: BTreeSet<ScheduleId>,
}

/// The later due occurrence a claim scan offers an older one: the facts of
/// that occurrence's own row, which the occurrence authority compares with
/// the older occurrence's schedule, revision and due time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaterDueOccurrence {
    pub occurrence_id: OccurrenceId,
    pub schedule_id: ScheduleId,
    pub schedule_revision: ScheduleRevision,
    pub due_at_utc: DateTime<Utc>,
}

impl NewestDueIndex {
    /// Note a schedule whose planning was owed when the scan began: its
    /// refill time had come and no refill of it had completed since. A
    /// store reads this before the scan's own writes, because an occurrence
    /// the scan itself ends or claims makes its schedule's refill due again.
    pub fn observe_planning_owed(&mut self, schedule_id: &ScheduleId) {
        self.planning_owed.insert(schedule_id.clone());
    }

    /// Whether the scan leaves `occurrence` as it is, neither claimed nor
    /// ended for a later one: its schedule catches up for the latest only
    /// and its planning was owed when the scan began. The occurrence is
    /// looked at again by the scan that follows the schedule's refill. Never
    /// true for a schedule that fires each overdue occurrence.
    pub fn holds_for_planning(&self, occurrence: &Occurrence) -> bool {
        occurrence.overdue().is_latest_only()
            && self.planning_owed.contains(&occurrence.schedule_id)
    }

    /// Note an occurrence the scan classified claim eligible. Only a pending
    /// occurrence of a schedule that catches up for the latest only is kept.
    pub fn observe_claim_eligible(&mut self, occurrence: &Occurrence) {
        if occurrence.phase != OccurrencePhase::Pending || !occurrence.overdue().is_latest_only() {
            return;
        }
        let key = (occurrence.schedule_id.clone(), occurrence.schedule_revision);
        let newer = self
            .newest
            .get(&key)
            .is_none_or(|(due_at_utc, _)| *due_at_utc < occurrence.due_at_utc);
        if newer {
            self.newest.insert(
                key,
                (occurrence.due_at_utc, occurrence.occurrence_id.clone()),
            );
        }
    }

    /// The later due occurrence to offer `occurrence`, if the scan saw one.
    /// None for an occurrence that is itself the newest, was claimed before,
    /// is not pending, or whose schedule fires each overdue occurrence.
    pub fn later_due_for(&self, occurrence: &Occurrence) -> Option<LaterDueOccurrence> {
        if occurrence.phase != OccurrencePhase::Pending
            || occurrence.attempt_count != 0
            || !occurrence.overdue().is_latest_only()
        {
            return None;
        }
        let ((schedule_id, schedule_revision), (due_at_utc, occurrence_id)) = self
            .newest
            .get_key_value(&(occurrence.schedule_id.clone(), occurrence.schedule_revision))?;
        (*due_at_utc > occurrence.due_at_utc && *occurrence_id != occurrence.occurrence_id).then(
            || LaterDueOccurrence {
                occurrence_id: occurrence_id.clone(),
                schedule_id: schedule_id.clone(),
                schedule_revision: *schedule_revision,
                due_at_utc: *due_at_utc,
            },
        )
    }
}

fn memory_append_dispatch_receipts(
    state: &mut MemoryScheduleState,
    write: &AuthorizedOccurrenceWrite,
) {
    if !write.dispatch_receipts().is_empty() {
        state
            .receipts
            .entry(write.occurrence_id().clone())
            .or_default()
            .extend_from_slice(write.dispatch_receipts());
    }
}

/// What `occurrence`'s receipt history in the memory store proves about its
/// earlier attempts' admission. A never-claimed occurrence has no dispatch
/// receipt, so only a reclaimed one is read.
fn memory_admission_evidence(
    state: &MemoryScheduleState,
    occurrence: &Occurrence,
) -> AdmissionEvidence {
    if occurrence.attempt_count == 0 {
        return AdmissionEvidence::None;
    }
    AdmissionEvidence::from_receipt_stages(
        state
            .receipts
            .get(&occurrence.occurrence_id)
            .into_iter()
            .flatten()
            .map(|receipt| receipt.stage),
    )
}

pub(crate) fn renew_occurrence_lease(
    occurrence: Occurrence,
    request: &RenewOccurrenceLeaseRequest,
    at_utc: DateTime<Utc>,
) -> Result<AuthorizedOccurrenceWrite, OccurrenceLifecycleError> {
    occurrence
        .apply(OccurrenceLifecycleInput::RenewLease {
            claim_token: request.claim_token,
            lease_expires_at_utc: at_utc + request.lease_duration,
            at_utc,
        })
        .map(OccurrenceLifecycleMutator::into_authorized_write)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScheduleStoreKind {
    Disabled,
    Memory,
    Jsonl,
    Sqlite,
    Custom,
}

impl ScheduleStoreKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Disabled => "disabled",
            Self::Memory => "memory",
            Self::Jsonl => "jsonl",
            Self::Sqlite => "sqlite",
            Self::Custom => "custom",
        }
    }
}

impl std::fmt::Display for ScheduleStoreKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Durable schedule backend contract.
///
/// # Backend trust and carrier provenance
///
/// This trait is intentionally open to third-party stores, so Rust visibility
/// cannot make postcommit carrier constructors unforgeable. Every
/// implementation must verify the authorized write's exact prior CAS inside
/// the same transaction that persists its successor and generated receipts,
/// commit that transaction, and only then construct the returned transition
/// carrier. Callers must consume carriers only as direct results of the store
/// method they invoked, never as independently supplied proof objects.
///
/// # One occurrence per due time
///
/// A schedule revision holds one occurrence for one due time. Every call
/// that writes occurrences ([`Self::commit_occurrence_write`],
/// [`Self::commit_occurrence_writes`], [`Self::commit_schedule_mutation`],
/// [`Self::commit_schedule_refill`]) must refuse a NEW occurrence (one whose
/// id the store does not hold) when the store holds another occurrence of
/// the same schedule, schedule revision and due time, or the same call
/// brings one, with the due time compared in whole milliseconds. The
/// refusal is [`ScheduleStoreError::Concurrency`], decided in the write's
/// own transaction, and nothing of that call is written. The claim scan
/// takes each occurrence alone and a delivery is keyed by its occurrence,
/// so without this rule two such occurrences are two runs for one due time.
/// For earlier revisions the same check must refuse an insert if a
/// delivery already started for that due time, even if the occurrence
/// ended between planning and commit. Use
/// [`AuthorizedOccurrenceWrite::due_time_taken_by`] against the held rows
/// and their receipt evidence before superseding them. A claim alone
/// leaves the due time available to the new revision. A write that
/// changes an existing row is unaffected.
#[async_trait]
pub trait ScheduleStore: Send + Sync {
    fn kind(&self) -> ScheduleStoreKind;

    /// Declare how cross-process durable mutations wake a schedule host.
    ///
    /// There is intentionally no default: custom stores must explicitly
    /// choose push or bounded polling instead of silently inheriting a
    /// query-heavy host loop.
    fn wake_mode(&self) -> ScheduleStoreWakeMode;

    /// Wait until durable schedule work may have changed.
    ///
    /// Hosts call this only when [`Self::wake_mode`] is
    /// [`ScheduleStoreWakeMode::Push`]. The future must be cancellation-safe:
    /// host timers, local mutations, and shutdown can cancel and recreate it.
    /// A successful return consumes one notification; the future must not stay
    /// ready merely because previously known work still exists. Notifications
    /// may be coalesced and are advisory; store reads remain authoritative.
    async fn wait_for_durable_wake(&self) -> Result<(), ScheduleStoreError>;

    /// Acquire the realm store's singular schedule firing authority.
    ///
    /// Stores must sample their own clock and perform expiry takeover plus
    /// fencing-token advancement in one atomic boundary. Custom stores that do
    /// not implement this contract cannot host schedule firing.
    async fn acquire_executor_lease(
        &self,
        _request: AcquireScheduleExecutorLeaseRequest,
    ) -> Result<AcquireScheduleExecutorLeaseOutcome, ScheduleStoreError> {
        Err(unsupported(self.kind()))
    }

    /// Renew an exact store-issued executor witness. Stale and expired
    /// witnesses return `Stale`; they never recreate authority implicitly.
    async fn renew_executor_lease(
        &self,
        _request: RenewScheduleExecutorLeaseRequest,
    ) -> Result<RenewScheduleExecutorLeaseOutcome, ScheduleStoreError> {
        Err(unsupported(self.kind()))
    }

    /// Relinquish an exact executor witness. This is an optimization only:
    /// expiry remains the durable crash-recovery path.
    async fn release_executor_lease(
        &self,
        _lease: ScheduleExecutorLease,
    ) -> Result<(), ScheduleStoreError> {
        Err(unsupported(self.kind()))
    }

    /// Observe durable firing-host liveness without receiving claim authority.
    async fn observe_executor_lease(
        &self,
    ) -> Result<ScheduleExecutorLeaseObservation, ScheduleStoreError> {
        Err(unsupported(self.kind()))
    }

    async fn get_store_time_utc(&self) -> Result<DateTime<Utc>, ScheduleStoreError>;

    /// Sample the clock and both active index heads together. A move
    /// between the occurrence and refill indexes must never look idle.
    /// Use [`ScheduleStoreActionTime::from_heads`] on that observation.
    async fn next_action_time_utc(&self) -> Result<ScheduleStoreActionTime, ScheduleStoreError>;

    /// Read one bounded page from the durable refill-work projection.
    ///
    /// Every backend must implement this explicitly. A list-based default
    /// would silently recreate the O(all schedules) production defect for
    /// custom/remote stores. `store_now_utc`, each schedule row, its refill
    /// token, and the complete set of current-revision Pending occurrences
    /// must come from one coherent store snapshot. Poisoned payloads are
    /// reported as row faults and must not pin the page cursor forever.
    async fn read_due_refill_candidates(
        &self,
        limit: usize,
    ) -> Result<ScheduleRefillBatch, ScheduleStoreError>;

    async fn commit_schedule_write(
        &self,
        write: AuthorizedScheduleWrite,
    ) -> Result<ScheduleTransitionCommit, ScheduleStoreError>;

    async fn get_schedule(
        &self,
        schedule_id: &ScheduleId,
    ) -> Result<Option<Schedule>, ScheduleStoreError>;

    async fn list_schedules(
        &self,
        filter: ScheduleFilter,
    ) -> Result<Vec<Schedule>, ScheduleStoreError>;

    /// List schedules with per-row tolerance: rows that fail typed
    /// deserialization/recovery are skipped and surfaced as typed faults so
    /// one poisoned row cannot fail the listing wholesale. The default keeps
    /// the store's strict behavior (a wholesale error, zero faults); stores
    /// with row-granular durable storage override it.
    async fn list_schedules_with_row_faults(
        &self,
        filter: ScheduleFilter,
    ) -> Result<(Vec<Schedule>, Vec<ScheduleStoreRowFault>), ScheduleStoreError> {
        Ok((self.list_schedules(filter).await?, Vec::new()))
    }

    /// Verify both the occurrence CAS and
    /// [`crate::OccurrenceWritePrecondition::check_dispatch_schedule`] under
    /// the write lock, including every entry of a batch. Append
    /// [`AuthorizedOccurrenceWrite::dispatch_receipts`] in that same transaction
    /// so a later lease lapse cannot erase a committed dispatch.
    async fn commit_occurrence_write(
        &self,
        write: AuthorizedOccurrenceWrite,
    ) -> Result<OccurrenceTransitionCommit, ScheduleStoreError>;

    async fn commit_occurrence_writes(
        &self,
        writes: Vec<AuthorizedOccurrenceWrite>,
    ) -> Result<Vec<OccurrenceTransitionCommit>, ScheduleStoreError> {
        let mut commits = Vec::with_capacity(writes.len());
        for write in writes {
            commits.push(self.commit_occurrence_write(write).await?);
        }
        Ok(commits)
    }

    async fn commit_schedule_mutation(
        &self,
        schedule: AuthorizedScheduleWrite,
        occurrences: Vec<AuthorizedOccurrenceWrite>,
    ) -> Result<ScheduleMutationCommit, ScheduleStoreError>;

    /// Check the exact schedule precondition and call
    /// [`crate::WaitTimerEvidence::check_retirement`] over the prior schedule
    /// and all its occurrences inside the mutation transaction, before any
    /// write. Refuse a lost precondition as Concurrency. Backends without
    /// this guarantee must leave the timer in place.
    async fn commit_wait_timer_retirement(
        &self,
        _schedule: AuthorizedScheduleWrite,
        _evidence: crate::WaitTimerEvidence,
    ) -> Result<ScheduleMutationCommit, ScheduleStoreError> {
        Err(unsupported(self.kind()))
    }

    /// Atomically commit a machine-authorized planning mutation and its exact
    /// next mechanical refill deadline. Backends must also make active
    /// create/resume/revision changes due for planning and re-enqueue an
    /// active schedule when a current-revision Pending occurrence leaves
    /// Pending; otherwise a cleared deadline can lose work.
    async fn commit_schedule_refill(
        &self,
        schedule: AuthorizedScheduleWrite,
        occurrences: Vec<AuthorizedOccurrenceWrite>,
        next_refill_at_utc: Option<DateTime<Utc>>,
    ) -> Result<ScheduleMutationCommit, ScheduleStoreError>;

    /// CAS-acknowledge a refill candidate that produced no canonical schedule
    /// mutation. The expected durable deadline prevents a stale planner from
    /// overwriting another host's newer plan at the same schedule revision.
    async fn record_refill_deadline_if_current(
        &self,
        schedule_id: &ScheduleId,
        expected_revision: ScheduleRevision,
        expected_refill_at_utc: DateTime<Utc>,
        next_refill_at_utc: Option<DateTime<Utc>>,
    ) -> Result<(), ScheduleStoreError>;

    async fn get_occurrence(
        &self,
        occurrence_id: &OccurrenceId,
    ) -> Result<Option<Occurrence>, ScheduleStoreError>;

    /// The occurrences accepted by [`OccurrenceFilter::matches`], in
    /// [`OccurrencePageKey::of`] order. Apply
    /// `filter.limit` in that order. A zero limit returns no rows.
    /// Paged readers (`meerkat_schedule_occurrences` with a cursor) rely on
    /// both: a custom store must keep this order and cut by it.
    async fn list_occurrences(
        &self,
        filter: OccurrenceFilter,
    ) -> Result<Vec<Occurrence>, ScheduleStoreError>;

    /// Every receipt recorded for the occurrence. The driver derives
    /// admission evidence from this list before it gives a claim back
    /// (`ReleaseClaimBeforeDispatch`), so a custom store must answer the
    /// complete list, at least as fresh as its last committed occurrence
    /// write: a list that is cut, or read from a stale replica, would report
    /// nothing recorded for an occurrence whose dispatch was recorded.
    async fn list_receipts(
        &self,
        occurrence_id: &OccurrenceId,
    ) -> Result<Vec<DeliveryReceipt>, ScheduleStoreError>;

    /// The same receipt history the claim scan consults. Backends that
    /// can read just the stages need not decode unrelated receipt fields.
    async fn admission_evidence(
        &self,
        occurrence: &Occurrence,
    ) -> Result<AdmissionEvidence, ScheduleStoreError> {
        let receipts = self.list_receipts(&occurrence.occurrence_id).await?;
        Ok(AdmissionEvidence::from_receipt_stages(
            receipts.into_iter().map(|receipt| receipt.stage),
        ))
    }

    /// Claim due work under the exact executor lease in the same store
    /// transaction that screens and writes occurrence claims. There is no
    /// unfenced compatibility method: a caller without store-issued firing
    /// authority cannot dequeue schedule work.
    async fn claim_due_occurrences(
        &self,
        lease: &ScheduleExecutorLease,
        request: ClaimDueRequest,
    ) -> Result<ClaimDueResult, ScheduleStoreError>;

    async fn renew_occurrence_lease_if_current(
        &self,
        request: RenewOccurrenceLeaseRequest,
    ) -> Result<RenewOccurrenceLeaseResult, ScheduleStoreError>;

    /// Attempt to apply `transition` to the occurrence identified by
    /// `occurrence_id`, gated on the claim evidence matching the durable row.
    /// Returns `None` when the claim evidence is stale (attempt/token mismatch)
    /// so callers can feed a `ClassifyStaleCompletionArrival` input. Returns
    /// one postcommit carrier containing the exact prior CAS, committed
    /// successor, generated effects, and supersession acknowledgements.
    ///
    /// For a target probe or dispatch start, the current schedule must be
    /// read in the same transaction. Use [`OccurrenceStoreTransition::authorize`]
    /// to return the committed lease release (including its receipt) if a
    /// pause won, or `None` if a supersession sweep already won. This also
    /// applies to the receipt and condition-skip methods below. Persist
    /// any returned receipt, including those for dispatch starts and admissions.
    async fn transition_occurrence_if_current(
        &self,
        occurrence_id: &OccurrenceId,
        expected_attempt: u32,
        expected_claim_token: Option<Uuid>,
        transition: OccurrenceLifecycleInput,
    ) -> Result<Option<OccurrenceTransitionCommit>, ScheduleStoreError>;

    /// Apply against the claim-screened durable row and append its generated
    /// receipt atomically through [`OccurrenceStoreTransition::authorize`].
    /// A late completion or an effectless transition on a superseded row
    /// keeps the sweep's receipt.
    async fn transition_occurrence_with_receipt_if_current(
        &self,
        occurrence_id: &OccurrenceId,
        expected_attempt: u32,
        expected_claim_token: Option<Uuid>,
        transition: OccurrenceLifecycleInput,
        runtime_outcome: Option<RuntimeDeliveryOutcome>,
    ) -> Result<Option<OccurrenceTransitionCommit>, ScheduleStoreError>;

    /// End the claimed occurrence `occurrence_id` because the condition its
    /// schedule names was not met when the host checked it: the occurrence
    /// authority's skip ([`Occurrence::skip_for_condition`]) and its skip
    /// receipt in one write, gated on the claim evidence matching the
    /// durable row as [`Self::transition_occurrence_with_receipt_if_current`]
    /// is. A pause that won releases the claim with its receipt. Returns
    /// `None` when the claim evidence is stale or the claim was superseded.
    ///
    /// The default answers that the backend does not support it. A driver
    /// over such a store never fires an occurrence of a schedule that
    /// names a condition: it cannot record the skip, so it gives the claim
    /// back and reports the refusal.
    async fn skip_occurrence_for_condition_if_current(
        &self,
        occurrence_id: &OccurrenceId,
        expected_attempt: u32,
        expected_claim_token: Option<Uuid>,
        detail: Option<String>,
        at_utc: DateTime<Utc>,
    ) -> Result<Option<OccurrenceTransitionCommit>, ScheduleStoreError> {
        let _ = (
            occurrence_id,
            expected_attempt,
            expected_claim_token,
            detail,
            at_utc,
        );
        Err(unsupported(self.kind()))
    }
}

#[derive(Default)]
pub struct DisabledScheduleStore;

#[async_trait]
impl ScheduleStore for DisabledScheduleStore {
    fn kind(&self) -> ScheduleStoreKind {
        ScheduleStoreKind::Disabled
    }

    fn wake_mode(&self) -> ScheduleStoreWakeMode {
        ScheduleStoreWakeMode::ProcessLocal
    }

    async fn wait_for_durable_wake(&self) -> Result<(), ScheduleStoreError> {
        Err(ScheduleStoreError::DurableWakeUnsupported {
            backend: self.kind(),
        })
    }

    async fn get_store_time_utc(&self) -> Result<DateTime<Utc>, ScheduleStoreError> {
        Err(unsupported(self.kind()))
    }

    async fn next_action_time_utc(&self) -> Result<ScheduleStoreActionTime, ScheduleStoreError> {
        Err(unsupported(self.kind()))
    }

    async fn read_due_refill_candidates(
        &self,
        _limit: usize,
    ) -> Result<ScheduleRefillBatch, ScheduleStoreError> {
        Err(unsupported(self.kind()))
    }

    async fn commit_schedule_write(
        &self,
        _write: AuthorizedScheduleWrite,
    ) -> Result<ScheduleTransitionCommit, ScheduleStoreError> {
        Err(unsupported(self.kind()))
    }

    async fn get_schedule(
        &self,
        _schedule_id: &ScheduleId,
    ) -> Result<Option<Schedule>, ScheduleStoreError> {
        Err(unsupported(self.kind()))
    }

    async fn list_schedules(
        &self,
        _filter: ScheduleFilter,
    ) -> Result<Vec<Schedule>, ScheduleStoreError> {
        Err(unsupported(self.kind()))
    }

    async fn commit_occurrence_write(
        &self,
        _write: AuthorizedOccurrenceWrite,
    ) -> Result<OccurrenceTransitionCommit, ScheduleStoreError> {
        Err(unsupported(self.kind()))
    }

    async fn commit_schedule_mutation(
        &self,
        _schedule: AuthorizedScheduleWrite,
        _occurrences: Vec<AuthorizedOccurrenceWrite>,
    ) -> Result<ScheduleMutationCommit, ScheduleStoreError> {
        Err(unsupported(self.kind()))
    }

    async fn commit_schedule_refill(
        &self,
        _schedule: AuthorizedScheduleWrite,
        _occurrences: Vec<AuthorizedOccurrenceWrite>,
        _next_refill_at_utc: Option<DateTime<Utc>>,
    ) -> Result<ScheduleMutationCommit, ScheduleStoreError> {
        Err(unsupported(self.kind()))
    }

    async fn record_refill_deadline_if_current(
        &self,
        _schedule_id: &ScheduleId,
        _expected_revision: ScheduleRevision,
        _expected_refill_at_utc: DateTime<Utc>,
        _next_refill_at_utc: Option<DateTime<Utc>>,
    ) -> Result<(), ScheduleStoreError> {
        Err(unsupported(self.kind()))
    }

    async fn get_occurrence(
        &self,
        _occurrence_id: &OccurrenceId,
    ) -> Result<Option<Occurrence>, ScheduleStoreError> {
        Err(unsupported(self.kind()))
    }

    async fn list_occurrences(
        &self,
        _filter: OccurrenceFilter,
    ) -> Result<Vec<Occurrence>, ScheduleStoreError> {
        Err(unsupported(self.kind()))
    }

    async fn list_receipts(
        &self,
        _occurrence_id: &OccurrenceId,
    ) -> Result<Vec<DeliveryReceipt>, ScheduleStoreError> {
        Err(unsupported(self.kind()))
    }

    async fn claim_due_occurrences(
        &self,
        _lease: &ScheduleExecutorLease,
        _request: ClaimDueRequest,
    ) -> Result<ClaimDueResult, ScheduleStoreError> {
        Err(unsupported(self.kind()))
    }

    async fn renew_occurrence_lease_if_current(
        &self,
        _request: RenewOccurrenceLeaseRequest,
    ) -> Result<RenewOccurrenceLeaseResult, ScheduleStoreError> {
        Err(unsupported(self.kind()))
    }

    async fn transition_occurrence_if_current(
        &self,
        _occurrence_id: &OccurrenceId,
        _expected_attempt: u32,
        _expected_claim_token: Option<Uuid>,
        _transition: OccurrenceLifecycleInput,
    ) -> Result<Option<OccurrenceTransitionCommit>, ScheduleStoreError> {
        Err(unsupported(self.kind()))
    }

    async fn transition_occurrence_with_receipt_if_current(
        &self,
        _occurrence_id: &OccurrenceId,
        _expected_attempt: u32,
        _expected_claim_token: Option<Uuid>,
        _transition: OccurrenceLifecycleInput,
        _runtime_outcome: Option<RuntimeDeliveryOutcome>,
    ) -> Result<Option<OccurrenceTransitionCommit>, ScheduleStoreError> {
        Err(unsupported(self.kind()))
    }
}

#[derive(Default)]
pub struct MemoryScheduleStore {
    inner: Arc<RwLock<MemoryScheduleState>>,
    executor_gate: Arc<crate::tokio::sync::Mutex<()>>,
}

#[derive(Default)]
struct MemoryScheduleState {
    schedules: BTreeMap<ScheduleId, Schedule>,
    occurrences: BTreeMap<OccurrenceId, Occurrence>,
    receipts: BTreeMap<OccurrenceId, Vec<DeliveryReceipt>>,
    refill_deadlines: BTreeMap<ScheduleId, DateTime<Utc>>,
    refill_queue: BTreeSet<(DateTime<Utc>, ScheduleId)>,
    refill_scan_cursor: Option<(DateTime<Utc>, ScheduleId)>,
    executor_lease: Option<ScheduleExecutorLease>,
    executor_fencing_high_water: u64,
}

fn memory_set_schedule_refill_deadline(
    state: &mut MemoryScheduleState,
    schedule_id: &ScheduleId,
    deadline: Option<DateTime<Utc>>,
) {
    if let Some(previous) = state.refill_deadlines.remove(schedule_id) {
        state.refill_queue.remove(&(previous, schedule_id.clone()));
    }
    if let Some(deadline) = deadline {
        state.refill_deadlines.insert(schedule_id.clone(), deadline);
        state.refill_queue.insert((deadline, schedule_id.clone()));
    }
}

enum MemoryRefillDeadlineProjection {
    Derive,
    Exact(Option<DateTime<Utc>>),
}

fn memory_update_schedule_refill_projection(
    state: &mut MemoryScheduleState,
    previous: Option<&Schedule>,
    schedule: &Schedule,
    deadline_projection: MemoryRefillDeadlineProjection,
) {
    if schedule.phase != SchedulePhase::Active {
        memory_set_schedule_refill_deadline(state, &schedule.schedule_id, None);
        return;
    }
    if let MemoryRefillDeadlineProjection::Exact(deadline) = deadline_projection {
        memory_set_schedule_refill_deadline(state, &schedule.schedule_id, deadline);
        return;
    }
    let must_enqueue = previous.is_none_or(|previous| {
        previous.phase != SchedulePhase::Active || previous.revision != schedule.revision
    });
    if must_enqueue || !state.refill_deadlines.contains_key(&schedule.schedule_id) {
        memory_set_schedule_refill_deadline(state, &schedule.schedule_id, Some(Utc::now()));
    }
}

fn memory_note_pending_departure(
    state: &mut MemoryScheduleState,
    previous: &Occurrence,
    updated: Option<&Occurrence>,
    store_now_utc: DateTime<Utc>,
) {
    if previous.phase != OccurrencePhase::Pending
        || updated.is_some_and(|updated| {
            updated.phase == OccurrencePhase::Pending
                && updated.schedule_id == previous.schedule_id
                && updated.schedule_revision == previous.schedule_revision
        })
    {
        return;
    }
    let should_enqueue = state
        .schedules
        .get(&previous.schedule_id)
        .is_some_and(|schedule| {
            schedule.phase == SchedulePhase::Active
                && schedule.revision == previous.schedule_revision
        });
    if should_enqueue {
        let deadline = state
            .refill_deadlines
            .get(&previous.schedule_id)
            .copied()
            .unwrap_or(store_now_utc)
            .min(store_now_utc);
        memory_set_schedule_refill_deadline(state, &previous.schedule_id, Some(deadline));
    }
}

/// What the store's rule on new occurrences compares: an occurrence's
/// schedule, its schedule revision and its due time in whole milliseconds
/// (the grid the SQLite store keeps due times on).
type OccurrenceDueKey = (ScheduleId, ScheduleRevision, i64);

fn occurrence_due_key(occurrence: &Occurrence) -> OccurrenceDueKey {
    (
        occurrence.schedule_id.clone(),
        occurrence.schedule_revision,
        occurrence.due_at_utc.timestamp_millis(),
    )
}

/// The store's rule on new occurrences (see [`ScheduleStore`]): a schedule
/// revision holds one occurrence for one due time. `write` is refused when
/// it brings a new occurrence (no row has its id) and the store holds a
/// conflicting occurrence at the same due time, or an earlier new
/// occurrence of the same batch (`new_in_batch`) has the same key. A write that
/// changes an occurrence the store holds is never refused here, so the
/// occurrences a store already holds stay as they are.
fn memory_refuse_second_occurrence_for_due_time(
    state: &MemoryScheduleState,
    write: &AuthorizedOccurrenceWrite,
    new_in_batch: &mut BTreeSet<OccurrenceDueKey>,
) -> Result<(), ScheduleStoreError> {
    if state.occurrences.contains_key(write.occurrence_id()) {
        return Ok(());
    }
    let occurrence = write.occurrence();
    let key = occurrence_due_key(occurrence);
    let held = state
        .occurrences
        .values()
        .find(|held| {
            let evidence = if held.schedule_id == occurrence.schedule_id
                && held.due_at_utc.timestamp_millis() == occurrence.due_at_utc.timestamp_millis()
                && held.needs_dispatch_history(occurrence.schedule_revision)
            {
                memory_admission_evidence(state, held)
            } else {
                AdmissionEvidence::None
            };
            write.due_time_taken_by(held, evidence)
        })
        .map(|held| held.occurrence_id.to_string());
    let held = match held {
        Some(held) => Some(held),
        None if new_in_batch.contains(&key) => Some("another new occurrence of this write".into()),
        None => None,
    };
    if let Some(held) = held {
        return Err(ScheduleStoreError::Concurrency(format!(
            "schedule {} already has an occurrence due at {} ({held}), \
             refusing another ({}) under revision {}",
            occurrence.schedule_id,
            occurrence.due_at_utc.to_rfc3339(),
            occurrence.occurrence_id,
            occurrence.schedule_revision.0
        )));
    }
    new_in_batch.insert(key);
    Ok(())
}

/// A machine refusal on one row of the in-memory claim scan: that row's typed
/// `DueClassification` fault, as the SQLite backend reports it.
fn memory_due_classification_fault(
    occurrence: &Occurrence,
    stage: &str,
    error: &OccurrenceLifecycleError,
) -> ScheduleStoreRowFault {
    ScheduleStoreRowFault {
        schedule_id: Some(occurrence.schedule_id.to_string()),
        occurrence_id: Some(occurrence.occurrence_id.to_string()),
        kind: ScheduleStoreRowFaultKind::DueClassification,
        detail: format!("{stage}: {error}"),
    }
}

/// Resolve a row the claim scan classified as ended: a misfire
/// (`MisfireRequired`), or a recorded dispatch that used up its reclaims
/// (`ReclaimExhausted`). Both take the same terminal resolution and canonical
/// receipt. A machine refusal is the row's typed fault (`Ok(Err(fault))`) and
/// nothing is written for the row.
fn memory_resolve_due_terminal(
    state: &mut MemoryScheduleState,
    existing: &Occurrence,
    action: OccurrenceDueAction,
    admission_evidence: AdmissionEvidence,
    store_now_utc: DateTime<Utc>,
) -> Result<Result<OccurrenceTransitionCommit, ScheduleStoreRowFault>, ScheduleStoreError> {
    let (stage, resolution) = if action == OccurrenceDueAction::MisfireRequired {
        (
            "misfire",
            OccurrenceLifecycleInput::ResolveDueMisfire {
                detail: Some(existing.due_misfire_detail_at(store_now_utc)),
                at_utc: store_now_utc,
            },
        )
    } else {
        (
            "reclaim exhausted",
            OccurrenceLifecycleInput::ResolveReclaimExhausted {
                admission_evidence,
                detail: Some(existing.reclaim_exhausted_detail(admission_evidence)),
                at_utc: store_now_utc,
            },
        )
    };
    memory_commit_terminal_resolution(
        state,
        existing,
        stage,
        existing.clone().apply(resolution),
        store_now_utc,
    )
}

/// Apply a terminal resolution the claim scan decided on to a row and commit
/// it with its canonical receipt. A machine refusal is the row's typed fault
/// (`Ok(Err(fault))`) and nothing is written for the row.
fn memory_commit_terminal_resolution(
    state: &mut MemoryScheduleState,
    existing: &Occurrence,
    stage: &str,
    resolved: Result<OccurrenceLifecycleMutator, OccurrenceLifecycleError>,
    store_now_utc: DateTime<Utc>,
) -> Result<Result<OccurrenceTransitionCommit, ScheduleStoreRowFault>, ScheduleStoreError> {
    let mut mutator = match resolved {
        Ok(mutator) => mutator,
        Err(error) => {
            return Ok(Err(memory_due_classification_fault(
                existing,
                &format!("{stage} resolution"),
                &error,
            )));
        }
    };
    let receipt = match mutator.occurrence().delivery_receipt_from_authority(None) {
        Ok(receipt) => receipt,
        Err(error) => {
            return Ok(Err(memory_due_classification_fault(
                existing,
                &format!("{stage} receipt"),
                &error,
            )));
        }
    };
    let receipt_mutator =
        match mutator
            .occurrence()
            .clone()
            .apply(OccurrenceLifecycleInput::RecordReceipt {
                runtime_outcome: receipt.runtime_outcome.clone(),
                receipt,
            }) {
            Ok(mutator) => mutator,
            Err(error) => {
                return Ok(Err(memory_due_classification_fault(
                    existing,
                    &format!("{stage} receipt record"),
                    &error,
                )));
            }
        };
    if let Err(error) = mutator.absorb_followup(receipt_mutator) {
        return Ok(Err(memory_due_classification_fault(
            existing,
            &format!("{stage} receipt record"),
            &error,
        )));
    }
    let write = mutator.into_authorized_write();
    let updated = write.occurrence().clone();
    let canonical_receipt = updated.last_receipt.clone().ok_or_else(|| {
        ScheduleStoreError::Concurrency(
            "generated occurrence authority did not produce a receipt".to_string(),
        )
    })?;
    state
        .receipts
        .entry(updated.occurrence_id.clone())
        .or_default()
        .push(canonical_receipt);
    memory_note_pending_departure(state, existing, Some(&updated), store_now_utc);
    state
        .occurrences
        .insert(updated.occurrence_id.clone(), updated);
    Ok(Ok(write.into_transition_commit_after_store_commit()))
}

impl MemoryScheduleStore {
    pub fn new() -> Self {
        Self::default()
    }

    async fn commit_claimed_transition(
        &self,
        occurrence_id: &OccurrenceId,
        expected_attempt: u32,
        expected_claim_token: Option<Uuid>,
        transition: OccurrenceStoreTransition,
    ) -> Result<Option<OccurrenceTransitionCommit>, ScheduleStoreError> {
        let mut state = self.inner.write().await;
        let Some(current) = state.occurrences.get(occurrence_id).cloned() else {
            return Ok(None);
        };
        if current.attempt_count != expected_attempt
            || current.claim_token() != expected_claim_token
        {
            return Ok(None);
        }
        let Some((write, receipt)) = transition
            .authorize(current.clone(), state.schedules.get(&current.schedule_id))
            .map_err(|error| ScheduleStoreError::Concurrency(error.to_string()))?
        else {
            return Ok(None);
        };
        let updated = write.occurrence().clone();
        if let Some(receipt) = receipt {
            state
                .receipts
                .entry(updated.occurrence_id.clone())
                .or_default()
                .push(receipt);
        }
        memory_note_pending_departure(&mut state, &current, Some(&updated), Utc::now());
        state
            .occurrences
            .insert(updated.occurrence_id.clone(), updated);
        Ok(Some(write.into_transition_commit_after_store_commit()))
    }

    async fn commit_schedule_mutation_with_refill(
        &self,
        schedule: AuthorizedScheduleWrite,
        retirement: Option<crate::WaitTimerEvidence>,
        occurrences: Vec<AuthorizedOccurrenceWrite>,
        refill_deadline_projection: MemoryRefillDeadlineProjection,
    ) -> Result<ScheduleMutationCommit, ScheduleStoreError> {
        let mut state = self.inner.write().await;
        let previous_schedule = state.schedules.get(schedule.schedule_id()).cloned();
        schedule
            .precondition()
            .check_current(state.schedules.get(schedule.schedule_id()))
            .map_err(ScheduleStoreError::Concurrency)?;
        if let Some(evidence) = retirement {
            let prior = previous_schedule
                .as_ref()
                .ok_or_else(|| ScheduleStoreError::Concurrency("wait timer missing".into()))?;
            evidence
                .check_retirement(
                    prior,
                    state
                        .occurrences
                        .values()
                        .filter(|occurrence| &occurrence.schedule_id == schedule.schedule_id()),
                )
                .map_err(ScheduleStoreError::Concurrency)?;
        }
        let mut new_in_batch = BTreeSet::new();
        for occurrence in &occurrences {
            if occurrence.has_generated_outputs() {
                return Err(ScheduleStoreError::Internal(
                    "atomic schedule planning mutation cannot consume an occurrence transition with generated postcommit outputs"
                        .to_string(),
                ));
            }
            occurrence
                .precondition()
                .check_current(state.occurrences.get(occurrence.occurrence_id()))
                .map_err(ScheduleStoreError::Concurrency)?;
            memory_refuse_second_occurrence_for_due_time(&state, occurrence, &mut new_in_batch)?;
        }
        let supersession = schedule.pending_supersession().cloned();
        let mut committed_schedule = schedule.schedule().clone();
        committed_schedule
            .validate_machine_projection()
            .map_err(ScheduleStoreError::Internal)?;
        state.schedules.insert(
            committed_schedule.schedule_id.clone(),
            committed_schedule.clone(),
        );
        for occurrence in occurrences {
            let previous = state.occurrences.get(occurrence.occurrence_id()).cloned();
            let occurrence = occurrence.occurrence().clone();
            occurrence
                .validate_machine_projection()
                .map_err(ScheduleStoreError::Internal)?;
            if let Some(previous) = previous.as_ref() {
                memory_note_pending_departure(&mut state, previous, Some(&occurrence), Utc::now());
            }
            state
                .occurrences
                .insert(occurrence.occurrence_id.clone(), occurrence);
        }
        let mut occurrence_acks = Vec::new();
        let mut supersession_writes = Vec::new();
        if let Some(supersession) = supersession {
            let occurrence_ids: Vec<OccurrenceId> = state
                .occurrences
                .values()
                .filter(|occurrence| {
                    occurrence.schedule_id == committed_schedule.schedule_id
                        && !occurrence.is_terminal()
                        && occurrence.schedule_revision < supersession.superseded_by_revision()
                })
                .map(|occurrence| occurrence.occurrence_id.clone())
                .collect();
            for occurrence_id in occurrence_ids {
                let current = state
                    .occurrences
                    .get(&occurrence_id)
                    .cloned()
                    .ok_or_else(|| {
                        ScheduleStoreError::Internal(format!(
                            "occurrence {occurrence_id} disappeared during supersession sweep"
                        ))
                    })?;
                let write = current
                    .clone()
                    .apply(OccurrenceLifecycleInput::Supersede {
                        superseded_by_revision: supersession.superseded_by_revision(),
                        at_utc: supersession.at_utc(),
                    })
                    .map_err(|error| ScheduleStoreError::Internal(error.to_string()))?
                    .into_authorized_write();
                let updated = write.occurrence().clone();
                // The commit-time sweep is the sole receipt minter for
                // supersession (0.7.2 D1). Mint exactly one superseded receipt
                // per swept row; later driver paths that encounter an already-
                // Superseded occurrence must not mint a second one.
                let receipt = updated
                    .delivery_receipt_from_authority(None)
                    .map_err(|error| ScheduleStoreError::Internal(error.to_string()))?;
                state
                    .receipts
                    .entry(updated.occurrence_id.clone())
                    .or_default()
                    .push(receipt);
                occurrence_acks.extend(write.supersession_acks().iter().cloned());
                memory_note_pending_departure(
                    &mut state,
                    &current,
                    Some(&updated),
                    supersession.at_utc(),
                );
                state
                    .occurrences
                    .insert(updated.occurrence_id.clone(), updated);
                supersession_writes.push(write);
            }
        }
        committed_schedule = apply_supersession_feedback(committed_schedule, occurrence_acks)?;
        state.schedules.insert(
            committed_schedule.schedule_id.clone(),
            committed_schedule.clone(),
        );
        memory_update_schedule_refill_projection(
            &mut state,
            previous_schedule.as_ref(),
            &committed_schedule,
            refill_deadline_projection,
        );
        Ok(ScheduleMutationCommit::new(
            schedule.into_transition_commit_after_store_commit(committed_schedule),
            supersession_writes
                .into_iter()
                .map(AuthorizedOccurrenceWrite::into_transition_commit_after_store_commit)
                .collect(),
        ))
    }
}

#[async_trait]
impl ScheduleStore for MemoryScheduleStore {
    fn kind(&self) -> ScheduleStoreKind {
        ScheduleStoreKind::Memory
    }

    fn wake_mode(&self) -> ScheduleStoreWakeMode {
        ScheduleStoreWakeMode::ProcessLocal
    }

    async fn wait_for_durable_wake(&self) -> Result<(), ScheduleStoreError> {
        Err(ScheduleStoreError::DurableWakeUnsupported {
            backend: self.kind(),
        })
    }

    async fn acquire_executor_lease(
        &self,
        request: AcquireScheduleExecutorLeaseRequest,
    ) -> Result<AcquireScheduleExecutorLeaseOutcome, ScheduleStoreError> {
        if request.owner_id.trim().is_empty() || request.lease_duration.num_milliseconds() <= 0 {
            return Err(ScheduleStoreError::InvalidExecutorLease(
                "executor owner must be non-empty and lease duration must be at least 1ms".into(),
            ));
        }
        let _gate = self.executor_gate.lock().await;
        let mut state = self.inner.write().await;
        let store_now_utc = Utc::now();
        if let Some(current) = state.executor_lease.as_ref()
            && current.expires_at_utc > store_now_utc
        {
            return Ok(AcquireScheduleExecutorLeaseOutcome::Busy {
                current_owner_id: current.owner_id.clone(),
                expires_at_utc: current.expires_at_utc,
            });
        }
        let expires_at_utc = store_now_utc
            .checked_add_signed(request.lease_duration)
            .ok_or_else(|| {
                ScheduleStoreError::InvalidExecutorLease(
                    "executor lease expiry is outside the supported UTC range".into(),
                )
            })?;
        state.executor_fencing_high_water = state
            .executor_fencing_high_water
            .checked_add(1)
            .ok_or_else(|| {
                ScheduleStoreError::Internal("executor fencing token exhausted".into())
            })?;
        let lease = ScheduleExecutorLease::from_store_commit(
            request.owner_id,
            Uuid::now_v7(),
            state.executor_fencing_high_water,
            store_now_utc,
            expires_at_utc,
        );
        state.executor_lease = Some(lease.clone());
        Ok(AcquireScheduleExecutorLeaseOutcome::Acquired(lease))
    }

    async fn renew_executor_lease(
        &self,
        request: RenewScheduleExecutorLeaseRequest,
    ) -> Result<RenewScheduleExecutorLeaseOutcome, ScheduleStoreError> {
        if request.lease_duration.num_milliseconds() <= 0 {
            return Err(ScheduleStoreError::InvalidExecutorLease(
                "executor lease duration must be at least 1ms".into(),
            ));
        }
        let _gate = self.executor_gate.lock().await;
        let mut state = self.inner.write().await;
        let store_now_utc = Utc::now();
        let Some(current) = state.executor_lease.as_ref() else {
            return Ok(RenewScheduleExecutorLeaseOutcome::Stale);
        };
        if current.owner_id != request.lease.owner_id
            || current.lease_token != request.lease.lease_token
            || current.fencing_token != request.lease.fencing_token
            || current.acquired_at_utc != request.lease.acquired_at_utc
            || current.expires_at_utc != request.lease.expires_at_utc
            || current.expires_at_utc <= store_now_utc
        {
            return Ok(RenewScheduleExecutorLeaseOutcome::Stale);
        }
        let expires_at_utc = store_now_utc
            .checked_add_signed(request.lease_duration)
            .ok_or_else(|| {
                ScheduleStoreError::InvalidExecutorLease(
                    "executor lease expiry is outside the supported UTC range".into(),
                )
            })?;
        let renewed = ScheduleExecutorLease::from_store_commit(
            current.owner_id.clone(),
            current.lease_token,
            current.fencing_token,
            current.acquired_at_utc,
            expires_at_utc,
        );
        state.executor_lease = Some(renewed.clone());
        Ok(RenewScheduleExecutorLeaseOutcome::Renewed(renewed))
    }

    async fn release_executor_lease(
        &self,
        lease: ScheduleExecutorLease,
    ) -> Result<(), ScheduleStoreError> {
        let _gate = self.executor_gate.lock().await;
        let mut state = self.inner.write().await;
        if state.executor_lease.as_ref().is_some_and(|current| {
            current.owner_id == lease.owner_id
                && current.lease_token == lease.lease_token
                && current.fencing_token == lease.fencing_token
                && current.acquired_at_utc == lease.acquired_at_utc
                && current.expires_at_utc == lease.expires_at_utc
        }) {
            state.executor_lease = None;
        }
        Ok(())
    }

    async fn observe_executor_lease(
        &self,
    ) -> Result<ScheduleExecutorLeaseObservation, ScheduleStoreError> {
        let _gate = self.executor_gate.lock().await;
        let store_now_utc = Utc::now();
        let state = self.inner.read().await;
        let active = state.executor_lease.as_ref().and_then(|lease| {
            (lease.expires_at_utc > store_now_utc).then(|| ActiveScheduleExecutor {
                owner_id: lease.owner_id.clone(),
                fencing_token: lease.fencing_token,
                acquired_at_utc: lease.acquired_at_utc,
                expires_at_utc: lease.expires_at_utc,
            })
        });
        Ok(ScheduleExecutorLeaseObservation {
            store_now_utc,
            active,
        })
    }

    async fn get_store_time_utc(&self) -> Result<DateTime<Utc>, ScheduleStoreError> {
        Ok(Utc::now())
    }

    async fn next_action_time_utc(&self) -> Result<ScheduleStoreActionTime, ScheduleStoreError> {
        let state = self.inner.read().await;
        let store_now_utc = Utc::now();
        let next_occurrence_action_at_utc = state
            .occurrences
            .values()
            .filter(|occurrence| {
                state
                    .schedules
                    .get(&occurrence.schedule_id)
                    .is_some_and(|schedule| schedule.phase == SchedulePhase::Active)
            })
            .filter_map(Occurrence::next_action_at_utc)
            .min();
        let next_refill_at_utc = state.refill_queue.first().map(|(deadline, _)| *deadline);
        Ok(ScheduleStoreActionTime::from_heads(
            store_now_utc,
            next_occurrence_action_at_utc,
            next_refill_at_utc,
        ))
    }

    async fn read_due_refill_candidates(
        &self,
        limit: usize,
    ) -> Result<ScheduleRefillBatch, ScheduleStoreError> {
        let store_now_utc = Utc::now();
        if limit == 0 {
            return Ok(ScheduleRefillBatch {
                store_now_utc,
                candidates: Vec::new(),
                row_faults: Vec::new(),
            });
        }
        let mut state = self.inner.write().await;
        let mut due = if let Some(cursor) = state.refill_scan_cursor.as_ref() {
            state
                .refill_queue
                .range((Excluded(cursor.clone()), Unbounded))
                .take_while(|(deadline, _)| *deadline <= store_now_utc)
                .take(limit)
                .cloned()
                .collect::<Vec<_>>()
        } else {
            state
                .refill_queue
                .iter()
                .take_while(|(deadline, _)| *deadline <= store_now_utc)
                .take(limit)
                .cloned()
                .collect::<Vec<_>>()
        };
        if due.len() < limit
            && let Some(cursor) = state.refill_scan_cursor.as_ref()
        {
            let remaining = limit - due.len();
            due.extend(
                state
                    .refill_queue
                    .range(..=cursor.clone())
                    .take_while(|(deadline, _)| *deadline <= store_now_utc)
                    .take(remaining)
                    .cloned(),
            );
        }
        state.refill_scan_cursor = due.last().cloned();

        let candidates = due
            .into_iter()
            .filter_map(|(refill_at_utc, schedule_id)| {
                let schedule = state.schedules.get(&schedule_id)?.clone();
                if schedule.phase != SchedulePhase::Active {
                    return None;
                }
                let pending_occurrences = state
                    .occurrences
                    .values()
                    .filter(|occurrence| {
                        occurrence.schedule_id == schedule_id
                            && occurrence.schedule_revision == schedule.revision
                            && occurrence.phase == OccurrencePhase::Pending
                    })
                    .cloned()
                    .collect();
                Some(ScheduleRefillCandidate {
                    schedule,
                    pending_occurrences,
                    refill_at_utc,
                })
            })
            .collect();
        Ok(ScheduleRefillBatch {
            store_now_utc,
            candidates,
            row_faults: Vec::new(),
        })
    }

    async fn commit_schedule_write(
        &self,
        write: AuthorizedScheduleWrite,
    ) -> Result<ScheduleTransitionCommit, ScheduleStoreError> {
        reject_standalone_supersession_write(&write)?;
        let mut state = self.inner.write().await;
        write
            .precondition()
            .check_current(state.schedules.get(write.schedule_id()))
            .map_err(ScheduleStoreError::Concurrency)?;
        let previous = state.schedules.get(write.schedule_id()).cloned();
        let schedule = write.schedule().clone();
        schedule
            .validate_machine_projection()
            .map_err(ScheduleStoreError::Internal)?;
        memory_update_schedule_refill_projection(
            &mut state,
            previous.as_ref(),
            &schedule,
            MemoryRefillDeadlineProjection::Derive,
        );
        state
            .schedules
            .insert(schedule.schedule_id.clone(), schedule.clone());
        Ok(write.into_transition_commit_after_store_commit(schedule))
    }

    async fn get_schedule(
        &self,
        schedule_id: &ScheduleId,
    ) -> Result<Option<Schedule>, ScheduleStoreError> {
        Ok(self.inner.read().await.schedules.get(schedule_id).cloned())
    }

    async fn list_schedules(
        &self,
        filter: ScheduleFilter,
    ) -> Result<Vec<Schedule>, ScheduleStoreError> {
        let mut schedules: Vec<Schedule> = self
            .inner
            .read()
            .await
            .schedules
            .values()
            .filter(|schedule| {
                (filter.include_deleted || schedule.phase != SchedulePhase::Deleted)
                    && filter.phase.is_none_or(|phase| schedule.phase == phase)
            })
            .cloned()
            .collect();
        schedules
            .sort_by_key(|schedule| (schedule.config.created_at_utc, schedule.schedule_id.clone()));
        if let Some(limit) = filter.limit {
            schedules.truncate(limit);
        }
        Ok(schedules)
    }

    async fn commit_occurrence_write(
        &self,
        write: AuthorizedOccurrenceWrite,
    ) -> Result<OccurrenceTransitionCommit, ScheduleStoreError> {
        let mut state = self.inner.write().await;
        write
            .precondition()
            .check_current(state.occurrences.get(write.occurrence_id()))
            .and_then(|()| {
                write
                    .precondition()
                    .check_dispatch_schedule(state.schedules.get(&write.occurrence().schedule_id))
            })
            .map_err(ScheduleStoreError::Concurrency)?;
        memory_refuse_second_occurrence_for_due_time(&state, &write, &mut BTreeSet::new())?;
        let previous = state.occurrences.get(write.occurrence_id()).cloned();
        let occurrence = write.occurrence().clone();
        occurrence
            .validate_machine_projection()
            .map_err(ScheduleStoreError::Internal)?;
        if let Some(previous) = previous.as_ref() {
            memory_note_pending_departure(&mut state, previous, Some(&occurrence), Utc::now());
        }
        state
            .occurrences
            .insert(occurrence.occurrence_id.clone(), occurrence);
        memory_append_dispatch_receipts(&mut state, &write);
        Ok(write.into_transition_commit_after_store_commit())
    }

    /// Every write of the batch is checked before the first is applied, so
    /// a refused batch writes nothing, as in the SQLite store's transaction.
    async fn commit_occurrence_writes(
        &self,
        writes: Vec<AuthorizedOccurrenceWrite>,
    ) -> Result<Vec<OccurrenceTransitionCommit>, ScheduleStoreError> {
        let mut state = self.inner.write().await;
        let mut new_in_batch = BTreeSet::new();
        for write in &writes {
            write
                .precondition()
                .check_current(state.occurrences.get(write.occurrence_id()))
                .and_then(|()| {
                    write.precondition().check_dispatch_schedule(
                        state.schedules.get(&write.occurrence().schedule_id),
                    )
                })
                .map_err(ScheduleStoreError::Concurrency)?;
            write
                .occurrence()
                .validate_machine_projection()
                .map_err(ScheduleStoreError::Internal)?;
            memory_refuse_second_occurrence_for_due_time(&state, write, &mut new_in_batch)?;
        }
        let mut commits = Vec::with_capacity(writes.len());
        for write in writes {
            let previous = state.occurrences.get(write.occurrence_id()).cloned();
            let occurrence = write.occurrence().clone();
            if let Some(previous) = previous.as_ref() {
                memory_note_pending_departure(&mut state, previous, Some(&occurrence), Utc::now());
            }
            state
                .occurrences
                .insert(occurrence.occurrence_id.clone(), occurrence);
            memory_append_dispatch_receipts(&mut state, &write);
            commits.push(write.into_transition_commit_after_store_commit());
        }
        Ok(commits)
    }

    async fn commit_schedule_mutation(
        &self,
        schedule: AuthorizedScheduleWrite,
        occurrences: Vec<AuthorizedOccurrenceWrite>,
    ) -> Result<ScheduleMutationCommit, ScheduleStoreError> {
        self.commit_schedule_mutation_with_refill(
            schedule,
            None,
            occurrences,
            MemoryRefillDeadlineProjection::Derive,
        )
        .await
    }

    async fn commit_wait_timer_retirement(
        &self,
        schedule: AuthorizedScheduleWrite,
        evidence: crate::WaitTimerEvidence,
    ) -> Result<ScheduleMutationCommit, ScheduleStoreError> {
        self.commit_schedule_mutation_with_refill(
            schedule,
            Some(evidence),
            Vec::new(),
            MemoryRefillDeadlineProjection::Derive,
        )
        .await
    }

    async fn commit_schedule_refill(
        &self,
        schedule: AuthorizedScheduleWrite,
        occurrences: Vec<AuthorizedOccurrenceWrite>,
        next_refill_at_utc: Option<DateTime<Utc>>,
    ) -> Result<ScheduleMutationCommit, ScheduleStoreError> {
        self.commit_schedule_mutation_with_refill(
            schedule,
            None,
            occurrences,
            MemoryRefillDeadlineProjection::Exact(next_refill_at_utc),
        )
        .await
    }

    async fn record_refill_deadline_if_current(
        &self,
        schedule_id: &ScheduleId,
        expected_revision: ScheduleRevision,
        expected_refill_at_utc: DateTime<Utc>,
        next_refill_at_utc: Option<DateTime<Utc>>,
    ) -> Result<(), ScheduleStoreError> {
        let mut state = self.inner.write().await;
        let schedule = state.schedules.get(schedule_id).cloned().ok_or_else(|| {
            ScheduleStoreError::ScheduleNotFound {
                schedule_id: schedule_id.clone(),
            }
        })?;
        if schedule.phase != SchedulePhase::Active
            || schedule.revision != expected_revision
            || state.refill_deadlines.get(schedule_id) != Some(&expected_refill_at_utc)
        {
            return Err(ScheduleStoreError::Concurrency(format!(
                "schedule {schedule_id} refill token changed"
            )));
        }
        memory_update_schedule_refill_projection(
            &mut state,
            Some(&schedule),
            &schedule,
            MemoryRefillDeadlineProjection::Exact(next_refill_at_utc),
        );
        Ok(())
    }

    async fn get_occurrence(
        &self,
        occurrence_id: &OccurrenceId,
    ) -> Result<Option<Occurrence>, ScheduleStoreError> {
        Ok(self
            .inner
            .read()
            .await
            .occurrences
            .get(occurrence_id)
            .cloned())
    }

    async fn list_occurrences(
        &self,
        filter: OccurrenceFilter,
    ) -> Result<Vec<Occurrence>, ScheduleStoreError> {
        if filter.limit == Some(0) {
            return Ok(Vec::new());
        }
        // Preserve the map's ID order for ties between different schedules.
        let order = |a: &Occurrence, b: &Occurrence| {
            OccurrencePageKey::of(a)
                .cmp(&OccurrencePageKey::of(b))
                .then_with(|| a.occurrence_id.cmp(&b.occurrence_id))
        };
        let mut occurrences: Vec<Occurrence> = {
            let state = self.inner.read().await;
            let matching = state.occurrences.values().filter(|row| filter.matches(row));
            if let Some(limit) = filter
                .limit
                .filter(|limit| *limit < state.occurrences.len())
            {
                // Pick the prefix among borrowed rows. A small page should not
                // clone every occurrence in the matching set.
                let mut rows: Vec<_> = matching.collect();
                if limit < rows.len() {
                    rows.select_nth_unstable_by(limit, |a, b| order(a, b));
                    rows.truncate(limit);
                }
                rows.into_iter().cloned().collect()
            } else {
                matching.cloned().collect()
            }
        };
        occurrences.sort_unstable_by(order);
        Ok(occurrences)
    }

    async fn list_receipts(
        &self,
        occurrence_id: &OccurrenceId,
    ) -> Result<Vec<DeliveryReceipt>, ScheduleStoreError> {
        Ok(self
            .inner
            .read()
            .await
            .receipts
            .get(occurrence_id)
            .cloned()
            .unwrap_or_default())
    }

    async fn claim_due_occurrences(
        &self,
        lease: &ScheduleExecutorLease,
        request: ClaimDueRequest,
    ) -> Result<ClaimDueResult, ScheduleStoreError> {
        let _gate = self.executor_gate.lock().await;
        let store_now_utc = Utc::now();
        let mut state = self.inner.write().await;
        let authorized = state.executor_lease.as_ref().is_some_and(|current| {
            current.owner_id == lease.owner_id
                && current.lease_token == lease.lease_token
                && current.fencing_token == lease.fencing_token
                && current.acquired_at_utc == lease.acquired_at_utc
                && current.expires_at_utc == lease.expires_at_utc
                && current.expires_at_utc > store_now_utc
        });
        if !authorized {
            return Err(ScheduleStoreError::ExecutorLeaseStale);
        }
        if request.limit == 0 {
            return Ok(ClaimDueResult {
                store_now_utc,
                transitions: Vec::new(),
                row_faults: Vec::new(),
            });
        }
        let active_schedules: BTreeMap<ScheduleId, SchedulePhase> = state
            .schedules
            .iter()
            .map(|(schedule_id, schedule)| (schedule_id.clone(), schedule.phase))
            .collect();

        let mut occurrence_order: Vec<_> = state
            .occurrences
            .values()
            .filter(|occurrence| {
                active_schedules
                    .get(&occurrence.schedule_id)
                    .is_some_and(|phase| *phase == SchedulePhase::Active)
            })
            .filter_map(|occurrence| {
                let action_at = occurrence
                    .next_action_at_utc()
                    .filter(|when| *when <= store_now_utc)?;
                Some((
                    (
                        action_at,
                        occurrence.due_at_utc,
                        occurrence.schedule_revision,
                        occurrence.occurrence_ordinal,
                    ),
                    occurrence.occurrence_id.clone(),
                ))
            })
            .collect();
        occurrence_order.sort_by_key(|(key, _)| *key);

        // Latest wins among overdue occurrences: what this scan observes as
        // the newest claim-eligible occurrence of each schedule revision.
        let mut newest_due = NewestDueIndex::default();
        // Plan before claim, per schedule: the schedules whose refill time
        // had come when this scan began. Read here, before any write of the
        // scan, since a departure from Pending makes a refill due again.
        for (refill_at_utc, schedule_id) in &state.refill_queue {
            if *refill_at_utc > store_now_utc {
                break;
            }
            newest_due.observe_planning_owed(schedule_id);
        }
        for (_, occurrence_id) in &occurrence_order {
            let Some(candidate) = state.occurrences.get(occurrence_id) else {
                continue;
            };
            if !candidate.overdue().is_latest_only() || newest_due.holds_for_planning(candidate) {
                continue;
            }
            let admission_evidence = memory_admission_evidence(&state, candidate);
            if matches!(
                candidate.classify_due_action(store_now_utc, admission_evidence),
                Ok(Some(OccurrenceDueAction::ClaimEligible))
            ) {
                newest_due.observe_claim_eligible(candidate);
            }
        }

        let mut transitions = Vec::new();
        let mut claimed_count = 0usize;
        let mut row_faults = Vec::new();
        // Machine refusals are tolerated per row with the SAME typed-fault
        // semantics as the sqlite backend (Rule 8: one semantic condition,
        // one terminal shape across backends): a refusal skips only that
        // occurrence and its neighbors still claim. In-memory rows are typed
        // values already, so there is no durable-format parse boundary to
        // fault on — only `DueClassification` faults can occur here.
        for (_, occurrence_id) in occurrence_order {
            let Some(existing) = state.occurrences.get(&occurrence_id).cloned() else {
                continue;
            };
            let admission_evidence = memory_admission_evidence(&state, &existing);
            let action = match existing.classify_due_action(store_now_utc, admission_evidence) {
                Ok(action) => action,
                Err(error) => {
                    row_faults.push(memory_due_classification_fault(
                        &existing,
                        "due classification",
                        &error,
                    ));
                    continue;
                }
            };
            match action {
                Some(
                    action @ (OccurrenceDueAction::MisfireRequired
                    | OccurrenceDueAction::ReclaimExhausted),
                ) => {
                    // A misfire, or a recorded dispatch that used up its
                    // reclaims: the same terminal resolution and receipt.
                    match memory_resolve_due_terminal(
                        &mut state,
                        &existing,
                        action,
                        admission_evidence,
                        store_now_utc,
                    )? {
                        Ok(commit) => transitions.push(commit),
                        Err(fault) => row_faults.push(fault),
                    }
                }
                Some(OccurrenceDueAction::ClaimEligible) => {
                    // Latest only, and the schedule's planning is owed: the
                    // newest passed due time may not be planned yet, so
                    // nothing of the schedule is claimed or ended by this
                    // scan. The scan after its refill takes it up.
                    if newest_due.holds_for_planning(&existing) {
                        continue;
                    }
                    // A later occurrence of the same schedule revision is due
                    // too: the occurrence authority ends this one for it
                    // where the schedule catches up for the latest only. It
                    // is not a claim, so the scan's limit does not count it.
                    if let Some(later) = newest_due.later_due_for(&existing) {
                        match memory_commit_terminal_resolution(
                            &mut state,
                            &existing,
                            "latest wins",
                            existing
                                .clone()
                                .supersede_for_later_due(&later, store_now_utc),
                            store_now_utc,
                        )? {
                            Ok(commit) => transitions.push(commit),
                            Err(fault) => row_faults.push(fault),
                        }
                        continue;
                    }
                    if claimed_count >= request.limit {
                        continue;
                    }
                    // The first claim of an occurrence under latest only
                    // ends every older never-claimed occurrence of its
                    // revision that is still claim eligible, whatever the
                    // scan's order, and then states every due time its
                    // wake replaces. An older one that cannot be judged
                    // or ended leaves the number unknown: the newest is
                    // not claimed by this scan.
                    let older: Vec<Occurrence> =
                        older_never_claimed(&existing, state.occurrences.values())
                            .into_iter()
                            .cloned()
                            .collect();
                    let later = LaterDueOccurrence::of(&existing);
                    let mut every_older_ended = true;
                    for stale in older {
                        match stale.classify_due_action(store_now_utc, AdmissionEvidence::None) {
                            Ok(Some(OccurrenceDueAction::ClaimEligible)) => {}
                            // Past its window, or not due: the scan's own
                            // visit of the row resolves it.
                            Ok(_) => continue,
                            Err(error) => {
                                row_faults.push(memory_due_classification_fault(
                                    &stale,
                                    "due classification",
                                    &error,
                                ));
                                every_older_ended = false;
                                continue;
                            }
                        }
                        match memory_commit_terminal_resolution(
                            &mut state,
                            &stale,
                            "latest wins",
                            stale.clone().supersede_for_later_due(&later, store_now_utc),
                            store_now_utc,
                        )? {
                            Ok(commit) => transitions.push(commit),
                            Err(fault) => {
                                row_faults.push(fault);
                                every_older_ended = false;
                            }
                        }
                    }
                    if !every_older_ended {
                        continue;
                    }
                    let replaced = replaced_due_times(&existing, state.occurrences.values());
                    let write = claim_occurrence(
                        existing.clone(),
                        &request,
                        store_now_utc,
                        admission_evidence,
                        replaced,
                    )
                    .map_err(|error| ScheduleStoreError::Concurrency(error.to_string()))?
                    .into_authorized_write();
                    let updated = write.occurrence().clone();
                    memory_note_pending_departure(
                        &mut state,
                        &existing,
                        Some(&updated),
                        store_now_utc,
                    );
                    state
                        .occurrences
                        .insert(updated.occurrence_id.clone(), updated.clone());
                    transitions.push(write.into_transition_commit_after_store_commit());
                    claimed_count += 1;
                }
                Some(OccurrenceDueAction::LeaseExpired) => {
                    if claimed_count >= request.limit {
                        continue;
                    }
                    let lease_expired =
                        match expire_occurrence_lease(existing.clone(), store_now_utc) {
                            Ok(lease_expired) => lease_expired,
                            Err(error) => {
                                row_faults.push(memory_due_classification_fault(
                                    &existing,
                                    "lease expiry",
                                    &error,
                                ));
                                continue;
                            }
                        };
                    state
                        .receipts
                        .entry(lease_expired.receipt.occurrence_id.clone())
                        .or_default()
                        .push(lease_expired.receipt.clone());
                    let mut mutator = lease_expired.mutator;
                    let expired = mutator.occurrence().clone();
                    // The machine refuses the follow-up claim at the reclaim
                    // cap past the misfire deadline by design: the expired
                    // row then classifies as exhausted, and this scan
                    // resolves it with no fault. The evidence read above
                    // still holds, since the expiry's receipt is no dispatch
                    // evidence. Any other refusal is this row's typed fault,
                    // never a silent skip: the expiry stays applied and the
                    // row re-enters the scan on the next tick.
                    let claim_mutator = match claim_occurrence(
                        expired,
                        &request,
                        store_now_utc,
                        admission_evidence,
                        // A reclaim is no first claim: the count stays.
                        None,
                    ) {
                        Ok(updated) => updated,
                        Err(error) => {
                            let write = mutator.into_authorized_write();
                            let updated = write.occurrence().clone();
                            state
                                .occurrences
                                .insert(updated.occurrence_id.clone(), updated.clone());
                            transitions.push(write.into_transition_commit_after_store_commit());
                            match updated.classify_due_action(store_now_utc, admission_evidence) {
                                Ok(Some(OccurrenceDueAction::ReclaimExhausted)) => {
                                    match memory_resolve_due_terminal(
                                        &mut state,
                                        &updated,
                                        OccurrenceDueAction::ReclaimExhausted,
                                        admission_evidence,
                                        store_now_utc,
                                    )? {
                                        Ok(commit) => transitions.push(commit),
                                        Err(fault) => row_faults.push(fault),
                                    }
                                }
                                _ => row_faults.push(memory_due_classification_fault(
                                    &existing,
                                    "lease-expiry reclaim",
                                    &error,
                                )),
                            }
                            continue;
                        }
                    };
                    mutator
                        .absorb_followup(claim_mutator)
                        .map_err(|error| ScheduleStoreError::Concurrency(error.to_string()))?;
                    let write = mutator.into_authorized_write();
                    let updated = write.occurrence().clone();
                    state
                        .occurrences
                        .insert(updated.occurrence_id.clone(), updated.clone());
                    transitions.push(write.into_transition_commit_after_store_commit());
                    claimed_count += 1;
                }
                None => {}
            }
        }

        Ok(ClaimDueResult {
            store_now_utc,
            transitions,
            row_faults,
        })
    }

    async fn renew_occurrence_lease_if_current(
        &self,
        request: RenewOccurrenceLeaseRequest,
    ) -> Result<RenewOccurrenceLeaseResult, ScheduleStoreError> {
        let mut state = self.inner.write().await;
        let store_now_utc = Utc::now();
        let Some(current) = state.occurrences.get(&request.occurrence_id).cloned() else {
            return Ok(RenewOccurrenceLeaseResult {
                store_now_utc,
                outcome: RenewOccurrenceLeaseOutcome::StaleClaim,
            });
        };
        if current.attempt_count != request.expected_attempt
            || current.claim_token() != Some(request.claim_token)
            || current.claimed_by.as_deref() != Some(request.expected_owner_id.as_str())
        {
            return Ok(RenewOccurrenceLeaseResult {
                store_now_utc,
                outcome: RenewOccurrenceLeaseOutcome::StaleClaim,
            });
        }
        let renewed_write = renew_occurrence_lease(current, &request, store_now_utc)
            .map_err(|error| ScheduleStoreError::Concurrency(error.to_string()))?;
        let renewed = renewed_write.occurrence().clone();
        state
            .occurrences
            .insert(renewed.occurrence_id.clone(), renewed);
        Ok(RenewOccurrenceLeaseResult {
            store_now_utc,
            outcome: RenewOccurrenceLeaseOutcome::Renewed(
                renewed_write.into_transition_commit_after_store_commit(),
            ),
        })
    }

    async fn transition_occurrence_if_current(
        &self,
        occurrence_id: &OccurrenceId,
        expected_attempt: u32,
        expected_claim_token: Option<Uuid>,
        transition: OccurrenceLifecycleInput,
    ) -> Result<Option<OccurrenceTransitionCommit>, ScheduleStoreError> {
        self.commit_claimed_transition(
            occurrence_id,
            expected_attempt,
            expected_claim_token,
            OccurrenceStoreTransition::Apply(transition),
        )
        .await
    }

    async fn transition_occurrence_with_receipt_if_current(
        &self,
        occurrence_id: &OccurrenceId,
        expected_attempt: u32,
        expected_claim_token: Option<Uuid>,
        transition: OccurrenceLifecycleInput,
        runtime_outcome: Option<RuntimeDeliveryOutcome>,
    ) -> Result<Option<OccurrenceTransitionCommit>, ScheduleStoreError> {
        self.commit_claimed_transition(
            occurrence_id,
            expected_attempt,
            expected_claim_token,
            OccurrenceStoreTransition::WithReceipt(transition, runtime_outcome),
        )
        .await
    }

    async fn skip_occurrence_for_condition_if_current(
        &self,
        occurrence_id: &OccurrenceId,
        expected_attempt: u32,
        expected_claim_token: Option<Uuid>,
        detail: Option<String>,
        at_utc: DateTime<Utc>,
    ) -> Result<Option<OccurrenceTransitionCommit>, ScheduleStoreError> {
        self.commit_claimed_transition(
            occurrence_id,
            expected_attempt,
            expected_claim_token,
            OccurrenceStoreTransition::ConditionNotMet { detail, at_utc },
        )
        .await
    }
}

fn unsupported(kind: ScheduleStoreKind) -> ScheduleStoreError {
    ScheduleStoreError::UnsupportedBackend { backend: kind }
}

fn reject_standalone_supersession_write(
    write: &AuthorizedScheduleWrite,
) -> Result<(), ScheduleStoreError> {
    if write.has_pending_supersession() {
        return Err(ScheduleStoreError::Internal(
            "generated schedule supersession requires atomic schedule mutation".into(),
        ));
    }
    Ok(())
}

#[test]
fn the_clock_observation_needs_both_heads_before_it_can_report_idle() {
    let now = DateTime::UNIX_EPOCH;
    let past = now - Duration::seconds(1);
    let future = now + Duration::seconds(1);
    for (occurrence, refill, next) in [
        (None, None, None),
        (Some(past), None, Some(past)),
        (None, Some(future), Some(future)),
        (Some(future), Some(past), Some(past)),
        (Some(past), Some(future), Some(past)),
        (Some(now), Some(now), Some(now)),
    ] {
        let read = ScheduleStoreActionTime::from_heads(now, occurrence, refill);
        assert_eq!(read.store_now_utc, now);
        assert_eq!(read.next_action_at_utc, next);
    }
}

#[cfg(test)]
mod executor_lease_tests {
    use super::*;

    #[tokio::test]
    async fn memory_executor_lease_is_singular_fenced_and_releasable()
    -> Result<(), ScheduleStoreError> {
        let store = MemoryScheduleStore::new();
        let first_acquire = store
            .acquire_executor_lease(AcquireScheduleExecutorLeaseRequest {
                owner_id: "host-a".into(),
                lease_duration: Duration::seconds(30),
            })
            .await?;
        let AcquireScheduleExecutorLeaseOutcome::Acquired(first) = first_acquire else {
            return Err(ScheduleStoreError::Internal(format!(
                "first executor lease acquisition unexpectedly returned {first_acquire:?}"
            )));
        };
        let observed = store
            .observe_executor_lease()
            .await?
            .active
            .ok_or_else(|| {
                ScheduleStoreError::Internal(
                    "active executor lease was absent immediately after acquisition".into(),
                )
            })?;
        assert_eq!(observed.owner_id, first.owner_id());
        assert_eq!(observed.fencing_token, first.fencing_token());
        let competing_acquire = store
            .acquire_executor_lease(AcquireScheduleExecutorLeaseRequest {
                owner_id: "host-b".into(),
                lease_duration: Duration::seconds(30),
            })
            .await?;
        assert!(matches!(
            competing_acquire,
            AcquireScheduleExecutorLeaseOutcome::Busy { .. }
        ));

        store.release_executor_lease(first.clone()).await?;
        assert!(store.observe_executor_lease().await?.active.is_none());
        let takeover = store
            .acquire_executor_lease(AcquireScheduleExecutorLeaseRequest {
                owner_id: "host-b".into(),
                lease_duration: Duration::seconds(30),
            })
            .await?;
        let AcquireScheduleExecutorLeaseOutcome::Acquired(second) = takeover else {
            return Err(ScheduleStoreError::Internal(format!(
                "released executor lease unexpectedly remained busy: {takeover:?}"
            )));
        };
        assert!(second.fencing_token() > first.fencing_token());
        assert_eq!(
            store
                .renew_executor_lease(RenewScheduleExecutorLeaseRequest {
                    lease: first,
                    lease_duration: Duration::seconds(30),
                })
                .await?,
            RenewScheduleExecutorLeaseOutcome::Stale
        );
        let current_renewal = store
            .renew_executor_lease(RenewScheduleExecutorLeaseRequest {
                lease: second.clone(),
                lease_duration: Duration::seconds(60),
            })
            .await?;
        let RenewScheduleExecutorLeaseOutcome::Renewed(renewed) = current_renewal else {
            return Err(ScheduleStoreError::Internal(
                "current executor lease unexpectedly became stale during renewal".into(),
            ));
        };
        store.release_executor_lease(second).await?;
        assert!(store.observe_executor_lease().await?.active.is_some());
        store.release_executor_lease(renewed).await?;
        Ok(())
    }
}

/// The store's own rule on new occurrences: one schedule revision holds one
/// occurrence for one due time. The rows run on the in-memory store; the
/// SQLite store has the same rows in its own crate.
#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod one_occurrence_per_due_time_tests {
    use super::*;
    use crate::{
        CreateScheduleRequest, IntervalTriggerSpec, MisfirePolicy, MissingTargetPolicy,
        OccurrenceOrdinal, OverlapPolicy, ScheduleService, ScheduledSessionAction,
        SessionTargetBinding, TargetBinding, TriggerSpec, UpdateScheduleRequest,
    };

    fn prompt_target(prompt: &str) -> TargetBinding {
        TargetBinding::session(SessionTargetBinding::ExactSession {
            session_id: meerkat_core::SessionId::new(),
            action: ScheduledSessionAction::Prompt {
                prompt: meerkat_core::ContentInput::from(prompt),
                system_prompt: None,
                render_metadata: None,
                skill_refs: Vec::new(),
                additional_instructions: Vec::new(),
            },
        })
    }

    /// Every hour from `start_at_utc`, with a horizon of one occurrence.
    fn hourly(start_at_utc: DateTime<Utc>) -> CreateScheduleRequest {
        CreateScheduleRequest {
            name: Some("hourly".to_string()),
            description: None,
            trigger: TriggerSpec::Interval(IntervalTriggerSpec {
                start_at_utc,
                every_seconds: 3600,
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

    fn whole_milliseconds(value: DateTime<Utc>) -> DateTime<Utc> {
        DateTime::<Utc>::from_timestamp_millis(value.timestamp_millis()).expect("a timestamp")
    }

    /// Everything the store holds of the schedule: the schedule and all its
    /// occurrences, ended ones included.
    async fn held(
        store: &Arc<dyn ScheduleStore>,
        schedule_id: &ScheduleId,
    ) -> (Schedule, Vec<Occurrence>) {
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

    fn assert_refused<T: std::fmt::Debug>(call: &str, result: Result<T, ScheduleStoreError>) {
        assert!(
            matches!(
                &result,
                Err(ScheduleStoreError::Concurrency(detail))
                    if detail.contains("already has an occurrence due at")
            ),
            "{call}: a second occurrence for one due time is refused as a failed write \
             precondition: {result:?}"
        );
    }

    #[tokio::test]
    async fn a_bounded_memory_read_is_the_ordered_prefix_even_when_schedules_tie() {
        let store = MemoryScheduleStore::new();
        let now = whole_milliseconds(Utc::now());
        for _ in 0..2 {
            let created =
                Schedule::apply(None, crate::ScheduleLifecycleInput::Create(hourly(now))).unwrap();
            let inserted = store
                .commit_schedule_write(created.into_authorized_write())
                .await
                .unwrap();
            let schedule = inserted.successor();
            for (i, hours) in (0..9).zip((1..=9).rev()) {
                let due = now + Duration::hours(hours);
                let plan =
                    Occurrence::planned_write_from_schedule(schedule, OccurrenceOrdinal(i), due)
                        .unwrap();
                let committed = store.commit_occurrence_write(plan).await.unwrap();
                assert_eq!(committed.successor().schedule_id, schedule.schedule_id);
                assert_eq!(
                    committed.successor().occurrence_ordinal,
                    OccurrenceOrdinal(i)
                );
                assert_eq!(committed.successor().due_at_utc, due);
            }
        }
        let all = store
            .list_occurrences(OccurrenceFilter::default())
            .await
            .unwrap();
        assert_eq!(all.len(), 18);
        for pair in all.chunks_exact(2) {
            assert_eq!(
                OccurrencePageKey::of(&pair[0]),
                OccurrencePageKey::of(&pair[1])
            );
            assert!(pair[0].occurrence_id < pair[1].occurrence_id);
        }
        for limit in 0..=19 {
            let filter = OccurrenceFilter {
                limit: Some(limit),
                ..Default::default()
            };
            let rows = store.list_occurrences(filter.clone()).await.unwrap();
            filter.validate_page(&rows).unwrap();
            assert_eq!(rows, &all[..limit.min(all.len())]);
        }

        let one = OccurrenceFilter {
            schedule_id: Some(all[0].schedule_id.clone()),
            limit: Some(3),
            ..Default::default()
        };
        let mut page = store.list_occurrences(one.clone()).await.unwrap();
        assert_eq!(page.len(), 3);
        one.validate_page(&page).unwrap();
        page.swap(0, 1);
        assert!(one.validate_page(&page).is_err());
        assert!(
            one.validate_page(&[all[0].clone(), all[0].clone()])
                .is_err()
        );
        assert!(one.validate_page(&all[1..2]).is_err());
        assert!(
            OccurrenceFilter {
                limit: Some(0),
                ..Default::default()
            }
            .validate_page(&all[..1])
            .is_err()
        );
    }

    /// A schedule revision already holds an occurrence for a due time. Each
    /// of the four calls that write occurrences refuses a second new one for
    /// that revision and due time, and writes nothing of its batch: not the
    /// other occurrence beside it, and not the schedule write it came with.
    /// Two new occurrences of one due time in one batch are refused the same.
    #[tokio::test]
    async fn a_second_occurrence_for_one_due_time_is_refused_and_nothing_of_its_batch_is_written() {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(Arc::clone(&store));
        let start_at_utc = whole_milliseconds(Utc::now() + Duration::hours(1));
        let created = service
            .create(hourly(start_at_utc))
            .await
            .expect("create the schedule");
        let schedule_id = created.schedule_id.clone();
        let (schedule, occurrences) = held(&store, &schedule_id).await;
        assert_eq!(
            occurrences
                .iter()
                .map(|occurrence| occurrence.due_at_utc)
                .collect::<Vec<_>>(),
            [start_at_utc],
            "the create planned the first due time"
        );
        let before = (schedule.clone(), occurrences);
        let later_due_utc = start_at_utc + Duration::hours(1);
        let ordinal = schedule.next_occurrence_ordinal;
        let planned = |ordinal: OccurrenceOrdinal, due_at_utc: DateTime<Utc>| {
            Occurrence::planned_write_from_schedule(&schedule, ordinal, due_at_utc)
                .expect("a planned occurrence")
        };

        assert_refused(
            "commit_occurrence_write",
            store
                .commit_occurrence_write(planned(ordinal, start_at_utc))
                .await,
        );
        assert_eq!(held(&store, &schedule_id).await, before);

        assert_refused(
            "commit_occurrence_writes",
            store
                .commit_occurrence_writes(vec![
                    planned(ordinal, later_due_utc),
                    planned(ordinal.next(), start_at_utc),
                ])
                .await,
        );
        assert_eq!(
            held(&store, &schedule_id).await,
            before,
            "commit_occurrence_writes wrote nothing of the refused batch"
        );

        let pause = Schedule::apply(
            Some(schedule.clone()),
            ScheduleLifecycleInput::Pause { at_utc: Utc::now() },
        )
        .expect("a pause");
        assert_refused(
            "commit_schedule_mutation",
            store
                .commit_schedule_mutation(
                    pause.into_authorized_write(),
                    vec![planned(ordinal, start_at_utc)],
                )
                .await,
        );
        assert_eq!(
            held(&store, &schedule_id).await,
            before,
            "commit_schedule_mutation wrote neither the schedule nor the occurrence"
        );

        let window = Schedule::apply(
            Some(schedule.clone()),
            ScheduleLifecycleInput::RecordPlanningWindow {
                planning_cursor_utc: later_due_utc,
                next_occurrence_ordinal: ordinal.next().next(),
            },
        )
        .expect("a planning window");
        assert_refused(
            "commit_schedule_refill",
            store
                .commit_schedule_refill(
                    window.into_authorized_write(),
                    vec![
                        planned(ordinal, later_due_utc),
                        planned(ordinal.next(), start_at_utc),
                    ],
                    None,
                )
                .await,
        );
        assert_eq!(
            held(&store, &schedule_id).await,
            before,
            "commit_schedule_refill wrote nothing of the refused batch"
        );

        // Two new occurrences of one due time that the store does not hold
        // yet, in one batch.
        assert_refused(
            "commit_occurrence_writes, both new",
            store
                .commit_occurrence_writes(vec![
                    planned(ordinal, later_due_utc),
                    planned(ordinal.next(), later_due_utc),
                ])
                .await,
        );
        assert_eq!(held(&store, &schedule_id).await, before);

        // One new occurrence for a due time the revision does not hold is
        // written as before.
        let _written = store
            .commit_occurrence_write(planned(ordinal, later_due_utc))
            .await
            .expect("a first occurrence for a due time is written");
        assert_eq!(held(&store, &schedule_id).await.1.len(), 2);
    }

    /// The rule is the revision's own. A revise plans the new revision's
    /// occurrences while the old revision's still stand, so a due time has an
    /// occurrence of each revision: the new one is written, and the old one is
    /// superseded in the same commit.
    #[tokio::test]
    async fn a_new_revisions_occurrence_for_one_due_time_is_written() {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(Arc::clone(&store));
        let start_at_utc = whole_milliseconds(Utc::now() + Duration::hours(1));
        let created = service
            .create(hourly(start_at_utc))
            .await
            .expect("create the schedule");

        let revised = service
            .update(
                &created.schedule_id,
                UpdateScheduleRequest {
                    target: Some(prompt_target("another prompt")),
                    ..UpdateScheduleRequest::default()
                },
            )
            .await
            .expect("a revise plans the same due time under its new revision");
        assert!(revised.revision > created.revision);

        let (_, occurrences) = held(&store, &created.schedule_id).await;
        let of_the_due_time: Vec<_> = occurrences
            .iter()
            .filter(|occurrence| occurrence.due_at_utc == start_at_utc)
            .map(|occurrence| (occurrence.schedule_revision, occurrence.phase))
            .collect();
        assert_eq!(
            of_the_due_time,
            [
                (created.revision, OccurrencePhase::Superseded),
                (revised.revision, OccurrencePhase::Pending),
            ],
            "one occurrence of each revision for the due time"
        );
    }
}
