use crate::driver::{IdentityTargetDeliverability, ScheduleIdentityTargetProbe};
use crate::error::{ScheduleDomainError, ScheduleStoreError};
use crate::lifecycle::{
    AuthorizedOccurrenceWrite, OccurrenceLifecycleEffect, ScheduleLifecycleEffect,
    ScheduleLifecycleInput, ScheduleLifecycleMutator, ScheduleTransitionCommit,
};
use crate::store::{
    OccurrenceFilter, ScheduleExecutorLeaseObservation, ScheduleFilter, ScheduleMutationCommit,
    ScheduleRefillCandidate, ScheduleStore,
};
use crate::trigger::{next_due_after, occurrences_for_horizon};
use crate::types::{
    CreateScheduleRequest, DeliveryReceipt, Occurrence, OccurrenceId, OccurrencePhase, Schedule,
    ScheduleId, SchedulePhase, ScheduleRevision, TargetBinding, UpdateScheduleRequest,
};
use chrono::{Duration, Utc};
use meerkat_core::SessionId;
use std::collections::BTreeSet;
use std::sync::{Arc, Weak};

#[cfg(target_arch = "wasm32")]
use crate::tokio::sync::{Mutex, watch};
#[cfg(not(target_arch = "wasm32"))]
use tokio::sync::{Mutex, watch};

/// The host runnable the deadline of a WorkGraph wait is armed on. Every
/// [`ScheduleService`] keeps it as the host's own from its construction
/// ([`ScheduleService::reserve_host_owned_runnable`]): a wait's timer is not
/// a caller's to list, read or write at the door of any service over the
/// store, in every process that opens the store, whether or not that
/// process serves waits, and a caller's door refuses a schedule on the
/// name.
pub const WORKGRAPH_WAIT_RUNNABLE: &str = "meerkat.workgraph.wait.v1";

/// The host runnable the carrier of a WorkGraph wait is armed on. Every
/// [`ScheduleService`] keeps it as the host's own from its construction
/// ([`ScheduleService::reserve_host_owned_runnable`]), as it keeps
/// [`WORKGRAPH_WAIT_RUNNABLE`]: a carrier is not a caller's to list, read or
/// write at the door of any service over the store.
pub const WORKGRAPH_WAIT_CARRIER_RUNNABLE: &str = "meerkat.workgraph.wait.carrier.v1";

#[derive(Clone)]
pub struct ScheduleService {
    /// The agent whose mandate commissions the schedules this service
    /// creates or redefines: a governed realm's opened agent, supplied by the
    /// trusted composition ([`Self::new_commissioned`]), never by a request.
    /// `None` in an ungoverned realm.
    commissioning_agent: Option<meerkat_core::PrincipalRef>,
    store: Arc<dyn ScheduleStore>,
    planning_lock: Arc<Mutex<()>>,
    mutation_generation: watch::Sender<u64>,
    /// Surface-attached create-time identity-target probes, in attach order,
    /// shared across all clones of this service (the tool dispatcher and the
    /// delivery host hold clones of the same instance). Held weakly: each
    /// probe's attaching surface owns it, so no clone of this service keeps
    /// a stopped surface's hosts alive.
    identity_target_probes: Arc<std::sync::Mutex<Vec<Weak<dyn ScheduleIdentityTargetProbe>>>>,
    /// The host's judge of the schedule writes its agents' own turns make
    /// ([`crate::ScheduleWriteJudge`]), shared across all clones of this
    /// service, so the agent-facing tools of every session ask the one the
    /// host attached. `None` on a host that judges none.
    write_judge: Arc<std::sync::Mutex<Option<Arc<dyn crate::ScheduleWriteJudge>>>>,
    /// The hosts' conditions ([`crate::ScheduleConditionHost`]), in attach
    /// order, shared across all clones of this service. Held weakly, as
    /// the identity-target probes are: the attaching host owns its
    /// conditions.
    condition_hosts: Arc<std::sync::Mutex<Vec<Weak<dyn crate::ScheduleConditionHost>>>>,
    /// The hosts that are told of an expiry
    /// ([`crate::ScheduleExpiryHost`]), in attach order, shared across all
    /// clones of this service and held weakly, as the conditions are.
    expiry_hosts: Arc<std::sync::Mutex<Vec<Weak<dyn crate::ScheduleExpiryHost>>>>,
    /// The default hosts for the telling of an expiry
    /// ([`Self::attach_default_expiry_host`]), in attach order, shared and
    /// held weakly as `expiry_hosts` are. One of them is asked only while
    /// no host's own expiry host is attached and alive.
    default_expiry_hosts: Arc<std::sync::Mutex<Vec<Weak<dyn crate::ScheduleExpiryHost>>>>,
    /// Whether the host allows its agents' schedules to create sessions
    /// ([`Self::allow_agent_session_creation`]). Shared by every clone.
    agent_session_creation: Arc<std::sync::atomic::AtomicBool>,
    /// The host runnable names a host keeps for itself
    /// ([`Self::reserve_host_runnable`]). Shared by every clone, so the
    /// schedule tools and the typed create and update of every surface over
    /// this service read the list the host handed in.
    reserved_host_runnables: Arc<std::sync::Mutex<BTreeSet<crate::HostRunnableName>>>,
    /// The host runnable names whose schedules are the host's own objects
    /// ([`Self::reserve_host_owned_runnable`]). Shared by every clone.
    host_owned_runnables: Arc<std::sync::Mutex<BTreeSet<crate::HostRunnableName>>>,
    /// The realm this service's schedules stand in
    /// ([`Self::stand_in_realm`]). Shared by every clone.
    realm: Arc<std::sync::Mutex<Option<meerkat_core::RealmId>>>,
    /// The session label keys the host keeps for itself
    /// ([`Self::reserve_session_label`]), in lower case. Shared by every
    /// clone.
    reserved_session_labels: Arc<std::sync::Mutex<BTreeSet<String>>>,
}

/// The refusal of a caller's schedule on a host runnable the host keeps for
/// itself ([`ScheduleService::reserve_host_runnable`]).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "host runnable '{runnable}' is reserved by the host: a caller cannot create a schedule on it or retarget one to it"
)]
#[non_exhaustive]
pub struct ReservedHostRunnable {
    /// The reserved name the caller's target named.
    pub runnable: crate::HostRunnableName,
}

struct ExpectedScheduleTransition {
    effects: Vec<ScheduleLifecycleEffect>,
    revision_bumped: bool,
    /// The acknowledgement set after the generated transition and before the
    /// store feeds the supersession's acknowledgements back. A revise or
    /// delete has already dropped the earlier supersessions' ids here, so the
    /// commit may only add to this set.
    pre_feedback_ack_ids: BTreeSet<crate::OccurrenceId>,
    /// How many of the leading effects were judged before the commit,
    /// against the schedule their own transition left. Zero for a write of
    /// one lifecycle transition (with or without its planning window): every
    /// effect is then judged against the committed schedule. A write that
    /// composes two lifecycle transitions (an update and a resume) commits
    /// the schedule the second one leaves, which the first one's notice does
    /// not describe: its effects are judged where it was applied, and the
    /// committed schedule against the effects after them.
    judged_at_composition: usize,
}

impl ExpectedScheduleTransition {
    fn from_mutator(mutator: &ScheduleLifecycleMutator) -> Self {
        Self {
            effects: mutator.effects().to_vec(),
            revision_bumped: mutator.revision_bumped(),
            pre_feedback_ack_ids: mutator.schedule().superseded_ack_ids.clone(),
            judged_at_composition: 0,
        }
    }
}

/// Whether `effect` describes `schedule`, the schedule its transition left.
fn effect_agrees_with(schedule: &Schedule, effect: &ScheduleLifecycleEffect) -> bool {
    match effect {
        ScheduleLifecycleEffect::EmitScheduleNotice {
            new_state,
            revision,
        } => schedule.phase == *new_state && schedule.revision == *revision,
        ScheduleLifecycleEffect::SupersedePendingOccurrences {
            superseding_revision,
            ..
        } => schedule.revision == *superseding_revision,
        ScheduleLifecycleEffect::PlanningWindowRecorded {
            planning_cursor_utc,
            next_occurrence_ordinal,
        } => {
            schedule.planning_cursor_utc == Some(*planning_cursor_utc)
                && schedule.next_occurrence_ordinal == *next_occurrence_ordinal
        }
    }
}

/// What planning reads for a schedule that catches up for the latest only:
/// the newest due time of its trigger that has passed, and whether the
/// planner has yet to plan it. Empty for every other schedule.
#[derive(Debug, Default, Clone, Copy)]
struct LatestOnlyPlanning {
    /// Whether the schedule catches up for the latest only.
    active: bool,
    /// The newest due time that has passed, planned or not.
    newest_passed_utc: Option<chrono::DateTime<Utc>>,
    /// That due time when no occurrence holds it yet.
    unplanned_newest_utc: Option<chrono::DateTime<Utc>>,
    /// How many due times lie between the planner's recorded cursor and
    /// `unplanned_newest_utc`: the ones the resume skips, which no
    /// occurrence will ever hold. None when there is none, and when the
    /// schedule revision has no recorded cursor yet (its first plan skips
    /// nothing: the revision did not exist before).
    skipped_before_newest: Option<u64>,
}

/// What a write is told when the schedule authority refuses the newest only
/// beside a misfire policy that does not catch up.
const LATEST_ONLY_NEEDS_A_CATCH_UP_POLICY: &str =
    "overdue latest_only applies only beside the catch_up_within misfire policy";

/// Judge the effects of the first transition of a composed write against
/// the schedule that transition left, which `mutator` still holds, and
/// answer how many they are
/// ([`ExpectedScheduleTransition::judged_at_composition`]). An effect that
/// does not describe that schedule is refused here, before anything is
/// committed: it is not judged again, and the committed schedule, which a
/// later transition leaves, is no measure for it.
fn effects_judged_at_composition(
    mutator: &ScheduleLifecycleMutator,
) -> Result<usize, ScheduleDomainError> {
    if mutator
        .effects()
        .iter()
        .all(|effect| effect_agrees_with(mutator.schedule(), effect))
    {
        Ok(mutator.effects().len())
    } else {
        Err(ScheduleDomainError::Internal(
            "schedule transition effect contradicted the schedule its transition left".to_string(),
        ))
    }
}

/// The newest due time of the schedule's revision that was planned: the
/// later of the newest occurrence in `existing` and the schedule's recorded
/// planning cursor. The occurrences a planner reads are the pending ones,
/// so when every pending one is older than the cursor (an occurrence was
/// claimed and went back to pending while later ones fired) the cursor is
/// the newest planned due time. `None` for a revision that has planned
/// nothing. The cursor is the schedule revision's own: a revise clears it.
fn newest_planned_due_utc(
    schedule: &Schedule,
    existing: &[Occurrence],
) -> Option<chrono::DateTime<Utc>> {
    let newest_pending_utc = existing
        .iter()
        .filter(|occurrence| occurrence.schedule_revision == schedule.revision)
        .map(|occurrence| occurrence.due_at_utc)
        .max();
    match (newest_pending_utc, schedule.planning_cursor_utc) {
        (Some(pending), Some(recorded)) => Some(pending.max(recorded)),
        (pending, recorded) => pending.or(recorded),
    }
}

/// Look ahead from this revision's planning cursor using the same exclusions
/// as the horizon walk. A due time fired under an older revision consumes no
/// new ordinal and cannot keep the trigger alive. Stop at the first gap even
/// when a later due time also fired.
fn next_due_to_plan(
    schedule: &Schedule,
    mut cursor: chrono::DateTime<Utc>,
    fired_earlier: &BTreeSet<chrono::DateTime<Utc>>,
) -> Result<Option<chrono::DateTime<Utc>>, ScheduleDomainError> {
    while let Some(due) = next_due_after(&schedule.trigger, Some(cursor))? {
        if !fired_earlier.contains(&due) {
            return Ok(Some(due));
        }
        cursor = due;
    }
    Ok(None)
}

/// Whether a write names the newest only beside a misfire policy that does
/// not catch up. The schedule authority refuses that definition; this is
/// read only to word its refusal.
fn names_latest_only_without_catch_up(
    options: &crate::ScheduleDefinitionOptions,
    misfire_policy: &crate::types::MisfirePolicy,
) -> bool {
    options
        .overdue
        .is_some_and(crate::OverdueCatchUp::is_latest_only)
        && !matches!(
            misfire_policy,
            crate::types::MisfirePolicy::CatchUpWithin { .. }
        )
}

/// The schedule authority's refusal of a create or an update, as the
/// service answers it: an invalid schedule, with the reason in words where
/// the refused definition named the newest only beside a policy that
/// cannot carry it.
fn refused_definition(
    error: &crate::lifecycle::ScheduleLifecycleError,
    latest_only_cannot_apply: bool,
) -> ScheduleDomainError {
    let refused_by_the_authority = matches!(
        error,
        crate::lifecycle::ScheduleLifecycleError::TransitionRejected { .. }
    );
    if refused_by_the_authority && latest_only_cannot_apply {
        return ScheduleDomainError::InvalidSchedule(format!(
            "{LATEST_ONLY_NEEDS_A_CATCH_UP_POLICY}: {error}"
        ));
    }
    ScheduleDomainError::InvalidSchedule(error.to_string())
}

/// How long a telling of an expiry its host did not take waits for the
/// next visit that asks again.
const EXPIRY_TELLING_RETRY: chrono::Duration = chrono::Duration::seconds(30);

/// What a refill visit did about the telling of a schedule's expiry.
enum ExpiryTelling {
    /// The schedule owes none, no live host is attached to tell, or the
    /// host that was asked stated that there is nobody to tell or that it
    /// cannot tell.
    NotOwed,
    /// The host took the telling and the schedule authority recorded it.
    Told,
    /// The host did not take it: asked again at a later visit.
    StillOwed,
}

/// A write that names references a schedule cannot hold (more than its
/// bound, an empty or over-long id or path, a kind this build does not
/// write) is refused as an invalid schedule, before anything is asked of
/// the schedule authority or written.
fn refuse_unwritable_references(
    options: &crate::ScheduleDefinitionOptions,
) -> Result<(), ScheduleDomainError> {
    match options
        .read_at_wake
        .as_deref()
        .and_then(crate::ScheduleWakeReference::refused_on_a_write)
    {
        Some(reason) => Err(ScheduleDomainError::InvalidSchedule(reason)),
        None => Ok(()),
    }
}

impl LatestOnlyPlanning {
    /// How many due times one walk step asks the trigger for.
    const WALK_STEP: usize = 1024;

    fn read(
        schedule: &Schedule,
        existing: &[Occurrence],
        cursor: chrono::DateTime<Utc>,
        store_now_utc: chrono::DateTime<Utc>,
    ) -> Result<Self, ScheduleDomainError> {
        if !schedule.overdue().is_latest_only() {
            return Ok(Self::default());
        }
        let planned_newest_utc = existing
            .iter()
            .filter(|occurrence| {
                occurrence.schedule_revision == schedule.revision
                    && occurrence.due_at_utc <= store_now_utc
            })
            .map(|occurrence| occurrence.due_at_utc)
            .max();
        // `cursor` is the newest due time that was planned (the later of
        // the newest pending occurrence and the recorded planning cursor).
        // A due time older than the catch-up window can only misfire, so
        // the walk for one that has not been planned starts inside it.
        let window_start_utc = schedule
            .misfire_policy
            .catch_up_window()
            .and_then(|window| store_now_utc.checked_sub_signed(window));
        let walk_start_utc = window_start_utc.map_or(cursor, |start| start.max(cursor));
        let (passed_in_window, unplanned_newest_utc) =
            Self::walk(&schedule.trigger, walk_start_utc, store_now_utc)?;
        // The count the newest stands for: every due time after the
        // recorded cursor and before the newest, those older than the
        // window included, since the resume skips them too. Counted only
        // when a resume happens, so once per outage.
        let has_recorded_cursor = schedule.planning_cursor_utc.is_some()
            || existing
                .iter()
                .any(|occurrence| occurrence.schedule_revision == schedule.revision);
        let skipped_before_newest = if unplanned_newest_utc.is_some() && has_recorded_cursor {
            let before_window = if walk_start_utc > cursor {
                Self::walk(&schedule.trigger, cursor, walk_start_utc)?.0
            } else {
                0
            };
            Some(
                before_window
                    .saturating_add(passed_in_window)
                    .saturating_sub(1),
            )
            .filter(|skipped| *skipped > 0)
        } else {
            None
        };
        Ok(Self {
            active: true,
            newest_passed_utc: unplanned_newest_utc.or(planned_newest_utc),
            unplanned_newest_utc,
            skipped_before_newest,
        })
    }

    /// The trigger's due times after `after_utc` up to and including
    /// `until_utc`: how many there are, and the last of them.
    fn walk(
        trigger: &crate::types::TriggerSpec,
        after_utc: chrono::DateTime<Utc>,
        until_utc: chrono::DateTime<Utc>,
    ) -> Result<(u64, Option<chrono::DateTime<Utc>>), ScheduleDomainError> {
        let mut walked_utc = after_utc;
        let mut count = 0u64;
        let mut last_utc = None;
        loop {
            let step =
                occurrences_for_horizon(trigger, Some(walked_utc), until_utc, Self::WALK_STEP)?;
            let Some(last) = step.last().copied() else {
                break;
            };
            count = count.saturating_add(u64::try_from(step.len()).unwrap_or(u64::MAX));
            last_utc = Some(last);
            walked_utc = last;
            if step.len() < Self::WALK_STEP {
                break;
            }
        }
        Ok((count, last_utc))
    }

    /// The count the occurrence planned for `due_at_utc` stands for: the
    /// skipped due times, on the newest passed due time the resume plans
    /// and on no other occurrence.
    fn stands_for(&self, due_at_utc: chrono::DateTime<Utc>) -> Option<u64> {
        if self.unplanned_newest_utc == Some(due_at_utc) {
            self.skipped_before_newest
        } else {
            None
        }
    }

    /// Where planning resumes: just before the newest passed due time that
    /// is not planned yet, so that it is the first one planned and the due
    /// times between the cursor and it are never planned.
    fn resume_cursor(&self, cursor: chrono::DateTime<Utc>) -> chrono::DateTime<Utc> {
        match self.unplanned_newest_utc {
            Some(newest) => (newest - Duration::milliseconds(1)).max(cursor),
            None => cursor,
        }
    }

    /// When a full horizon is planned again: at the first unfired due time
    /// after the newest planned one. A full horizon otherwise waits for one of
    /// its occurrences to leave. If nothing ticks for longer than the
    /// horizon, that due time passes unplanned and every planned occurrence
    /// is stale; the store then offers the schedule for planning at the
    /// next tick, before the claim scan runs, so the scan finds the newest
    /// passed due time planned and never fires a stale one in its place.
    /// None for a schedule that fires each overdue occurrence.
    fn refill_when_full(
        &self,
        schedule: &Schedule,
        newest_planned_utc: chrono::DateTime<Utc>,
        fired_earlier: &BTreeSet<chrono::DateTime<Utc>>,
    ) -> Result<Option<chrono::DateTime<Utc>>, ScheduleDomainError> {
        if !self.active {
            return Ok(None);
        }
        next_due_to_plan(schedule, newest_planned_utc, fired_earlier)
    }

    /// Whether an occurrence due at `due_at_utc` already has a later due
    /// time that has passed.
    fn is_stale(&self, due_at_utc: chrono::DateTime<Utc>) -> bool {
        self.newest_passed_utc
            .is_some_and(|newest| due_at_utc < newest)
    }
}

/// The revision a schedule is created with: the schedule lifecycle
/// machine's initial revision, which a create leaves as it is and every
/// revise raises by one. A schedule above it has earlier revisions, whose
/// occurrences may have fired.
const FIRST_SCHEDULE_REVISION: ScheduleRevision = ScheduleRevision(1);

/// A named operation follows the id through concurrent edits. A change
/// that follows an agent instead depends on the target and the routing
/// labels observed when the schedule was selected. A decision made on
/// the whole row must still match it, even for an edit that leaves the
/// schedule revision unchanged.
#[derive(Clone, Copy)]
enum ScheduleSelection<'a> {
    ById(&'a ScheduleId),
    ForTarget(&'a Schedule),
    AsRead(&'a Schedule),
}

impl<'a> ScheduleSelection<'a> {
    fn id(self) -> &'a ScheduleId {
        match self {
            Self::ById(id) => id,
            Self::ForTarget(observed) | Self::AsRead(observed) => &observed.schedule_id,
        }
    }

    fn check(self, current: &Schedule) -> Result<(), ScheduleStoreError> {
        let matches = match self {
            Self::ById(_) => true,
            Self::ForTarget(observed) => {
                observed.target == current.target && observed.config.labels == current.config.labels
            }
            Self::AsRead(observed) => observed == current,
        };
        if !matches {
            return Err(ScheduleStoreError::Concurrency(format!(
                "schedule {} no longer matches the selection",
                current.schedule_id
            )));
        }
        Ok(())
    }
}

/// A schedule operation with a precondition on the row read by the
/// caller. Every attempt rechecks it, including after a lost commit race.
/// On [`ScheduleStoreError::Concurrency`] the caller can select again.
#[derive(Clone, Copy)]
pub struct SelectedSchedule<'a> {
    service: &'a ScheduleService,
    selection: ScheduleSelection<'a>,
}

impl SelectedSchedule<'_> {
    /// [`ScheduleService::pause_for_target`] with the selection precondition.
    pub async fn pause_for_target(self) -> Result<(Schedule, bool), ScheduleDomainError> {
        self.service.pause_for_target_selected(self.selection).await
    }

    /// [`ScheduleService::resume_for_target`] with the selection precondition.
    pub async fn resume_for_target(self) -> Result<(Schedule, bool), ScheduleDomainError> {
        self.service
            .resume_for_target_selected(self.selection)
            .await
    }

    /// [`ScheduleService::delete`] with the selection precondition.
    pub async fn delete(self) -> Result<Schedule, ScheduleDomainError> {
        self.service.delete_selected(self.selection).await
    }

    /// [`ScheduleService::resume`] with the selection precondition.
    pub async fn resume(self) -> Result<Schedule, ScheduleDomainError> {
        self.service.resume_selected(self.selection).await
    }

    /// [`ScheduleService::update`] with the selection precondition.
    pub async fn update(
        self,
        request: UpdateScheduleRequest,
    ) -> Result<Schedule, ScheduleDomainError> {
        self.service
            .update_through(
                self.selection,
                request,
                &crate::ScheduleDefinitionOptions::default(),
                false,
            )
            .await
    }

    /// [`ScheduleService::update_and_resume`] with the selection precondition.
    pub async fn update_and_resume(
        self,
        request: UpdateScheduleRequest,
    ) -> Result<Schedule, ScheduleDomainError> {
        self.service
            .update_and_resume_selected(self.selection, request)
            .await
    }
}

/// What an attempt of [`ScheduleService::act_on_the_schedule_as_it_is`]
/// reads from the store before it applies its operation.
#[derive(Clone, Copy)]
enum AttemptReads {
    /// The schedule: a pause, a delete, a pause for the target. They plan
    /// nothing.
    TheSchedule,
    /// A resume plans from the schedule and its pending occurrences.
    TheScheduleAndItsPendingOccurrences,
    /// A revise can also plan a due time held by an earlier claim.
    ForUpdate,
}

/// What one attempt read, and what is read again after a refused commit to
/// tell whether another writer changed any of it.
#[derive(Clone, PartialEq)]
struct ReadForAnAttempt {
    schedule: Schedule,
    /// The schedule's pending occurrences, in the store's order, for an
    /// attempt that plans; empty, and not read, for one that does not.
    pending: Vec<Occurrence>,
    /// Detect a dispatch overtaking an update even when a claim was
    /// already out of Pending. Lease renewals alone do not change this.
    in_flight: Vec<(OccurrenceId, u32, bool)>,
}

/// How many more times an operation that acts on the schedule as it is (a
/// pause, a resume or a delete), or an update, is applied after the store
/// refused its commit as overtaken by another writer. Each further time
/// needs another writer's commit between this operation's read and its
/// commit, and the service's own operations wait for one another, so a few
/// cover the writers of another process; a refusal of the last one is the
/// answer.
const AS_IT_IS_FURTHER_ATTEMPTS: usize = 3;

#[derive(Clone, Copy, PartialEq, Eq)]
enum SessionBindingSource {
    BeforeAdmission,
    DeliveryReply,
}

impl ScheduleService {
    fn observe_effectless_occurrence_commit(
        commit: crate::OccurrenceTransitionCommit,
    ) -> Result<Occurrence, ScheduleDomainError> {
        if !commit.effects().is_empty() || !commit.supersession_acks().is_empty() {
            return Err(ScheduleDomainError::Internal(format!(
                "effectless occurrence transition committed {} lifecycle effects and {} supersession acknowledgements",
                commit.effects().len(),
                commit.supersession_acks().len()
            )));
        }
        Ok(commit.successor().clone())
    }

    fn observe_schedule_transition(
        commit: ScheduleTransitionCommit,
        expected: ExpectedScheduleTransition,
    ) -> Result<Schedule, ScheduleDomainError> {
        let revision_bumped = commit.revision_bumped();
        let (_prior, schedule, effects, _) = commit.into_parts();
        if effects != expected.effects || revision_bumped != expected.revision_bumped {
            return Err(ScheduleDomainError::Internal(format!(
                "schedule transition commit did not preserve its generated authority: expected {} effects and revision_bumped={}, committed {} effects and revision_bumped={}",
                expected.effects.len(),
                expected.revision_bumped,
                effects.len(),
                revision_bumped
            )));
        }
        for effect in effects.iter().skip(expected.judged_at_composition) {
            if !effect_agrees_with(&schedule, effect) {
                return Err(ScheduleDomainError::Internal(
                    "schedule transition commit effect contradicted its committed successor"
                        .to_string(),
                ));
            }
        }
        tracing::debug!(
            schedule_id = %schedule.schedule_id,
            revision = schedule.revision.0,
            revision_bumped,
            lifecycle_effects = effects.len(),
            "observed committed schedule lifecycle authority"
        );
        Ok(schedule)
    }

    fn observe_schedule_commit(
        commit: ScheduleMutationCommit,
        expected: ExpectedScheduleTransition,
    ) -> Result<Schedule, ScheduleDomainError> {
        let (schedule_commit, occurrence_commits) = commit.into_parts();
        let schedule = schedule_commit.successor();
        if !expected
            .pre_feedback_ack_ids
            .is_subset(&schedule.superseded_ack_ids)
        {
            return Err(ScheduleDomainError::Internal(
                "schedule mutation removed a previously committed supersession acknowledgement"
                    .to_string(),
            ));
        }
        let newly_added_ack_ids: BTreeSet<_> = schedule
            .superseded_ack_ids
            .difference(&expected.pre_feedback_ack_ids)
            .cloned()
            .collect();
        let mut returned_ack_ids = BTreeSet::new();
        let mut returned_ack_count = 0usize;
        for occurrence in occurrence_commits {
            let superseded_effects = occurrence
                .effects()
                .iter()
                .filter(|effect| matches!(effect, OccurrenceLifecycleEffect::Superseded))
                .count();
            let routed_effects = occurrence
                .effects()
                .iter()
                .filter(|effect| {
                    matches!(
                        effect,
                        OccurrenceLifecycleEffect::OccurrencesSuperseded { .. }
                    )
                })
                .count();
            let routed_effect_matches_successor = occurrence.effects().iter().any(|effect| {
                matches!(
                    effect,
                    OccurrenceLifecycleEffect::OccurrencesSuperseded {
                        occurrence_id,
                        superseding_revision,
                    } if occurrence_id == &occurrence.successor().occurrence_id
                        && *superseding_revision == schedule.revision
                )
            });
            if occurrence.successor().phase != OccurrencePhase::Superseded
                || occurrence.successor().schedule_id != schedule.schedule_id
                || occurrence.successor().superseded_by_revision != Some(schedule.revision)
                || occurrence.effects().len() != 2
                || superseded_effects != 1
                || routed_effects != 1
                || !routed_effect_matches_successor
                || occurrence.supersession_acks().len() != 1
            {
                return Err(ScheduleDomainError::Internal(
                    "schedule mutation committed an incomplete supersession occurrence carrier"
                        .to_string(),
                ));
            }
            for ack in occurrence.supersession_acks() {
                if ack.schedule_id() != &schedule.schedule_id
                    || ack.superseding_revision() != schedule.revision
                    || !schedule.superseded_ack_ids.contains(ack.occurrence_id())
                {
                    return Err(ScheduleDomainError::Internal(
                        "schedule mutation committed supersession acknowledgement outside the committed schedule authority"
                            .to_string(),
                    ));
                }
                returned_ack_count += 1;
                returned_ack_ids.insert(ack.occurrence_id().clone());
            }
        }
        if returned_ack_count != returned_ack_ids.len() || returned_ack_ids != newly_added_ack_ids {
            return Err(ScheduleDomainError::Internal(
                "schedule mutation supersession acknowledgement delta did not exactly match its occurrence commits"
                    .to_string(),
            ));
        }
        Self::observe_schedule_transition(schedule_commit, expected)
    }

    /// A service whose creates and updates record `commissioning_agent` as
    /// the agent whose mandate commissions the schedule (see
    /// [`crate::ScheduleConfig::commissioning_agent`]). Only a trusted
    /// composition supplies it: a governed realm's opened agent.
    pub fn new_commissioned(
        store: Arc<dyn ScheduleStore>,
        commissioning_agent: meerkat_core::PrincipalRef,
    ) -> Self {
        Self {
            commissioning_agent: Some(commissioning_agent),
            ..Self::new(store)
        }
    }

    /// The agent this service commissions schedules for, when its composition
    /// supplied one.
    pub fn commissioning_agent(&self) -> Option<&meerkat_core::PrincipalRef> {
        self.commissioning_agent.as_ref()
    }

    pub fn new(store: Arc<dyn ScheduleStore>) -> Self {
        let (mutation_generation, _) = watch::channel(0);
        // The two names of the WorkGraph wait host are kept by every
        // service from its construction, so every composition and every
        // process over one store gives a caller the same answers about them.
        let kept = |name: &str| -> BTreeSet<crate::HostRunnableName> {
            crate::HostRunnableName::parse(name).into_iter().collect()
        };
        Self {
            commissioning_agent: None,
            store,
            planning_lock: Arc::new(Mutex::new(())),
            mutation_generation,
            identity_target_probes: Arc::new(std::sync::Mutex::new(Vec::new())),
            write_judge: Arc::new(std::sync::Mutex::new(None)),
            condition_hosts: Arc::new(std::sync::Mutex::new(Vec::new())),
            expiry_hosts: Arc::new(std::sync::Mutex::new(Vec::new())),
            default_expiry_hosts: Arc::new(std::sync::Mutex::new(Vec::new())),
            agent_session_creation: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            reserved_host_runnables: Arc::new(std::sync::Mutex::new(BTreeSet::new())),
            host_owned_runnables: Arc::new(std::sync::Mutex::new(
                kept(WORKGRAPH_WAIT_RUNNABLE)
                    .into_iter()
                    .chain(kept(WORKGRAPH_WAIT_CARRIER_RUNNABLE))
                    .collect(),
            )),
            realm: Arc::new(std::sync::Mutex::new(None)),
            reserved_session_labels: Arc::new(std::sync::Mutex::new(BTreeSet::new())),
        }
    }

    /// Say which realm this service's schedules stand in: the realm of the
    /// host that fires them. A host states it from its own persistence,
    /// never from a request. A create spec that names another realm is
    /// refused when it is written through this service or through the
    /// schedule tools over it
    /// ([`crate::SessionMaterializationSpec::realm_refusal`]), and one
    /// stored before is not built at the fire
    /// ([`crate::SessionMaterializationSpec::fire_refusal`]); where a host
    /// states none, a spec that names any realm is refused and not built.
    /// A spec that names no realm is not judged by it: the fire hands the
    /// spec to the host's session host as it is stored, and that host
    /// places the session.
    pub fn stand_in_realm(&self, realm: Option<meerkat_core::RealmId>) {
        *self
            .realm
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = realm;
    }

    /// The realm this service's schedules stand in
    /// ([`Self::stand_in_realm`]), when its host stated one.
    pub fn realm(&self) -> Option<meerkat_core::RealmId> {
        self.realm
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Keep the session label `key` for the host: a label the host itself
    /// writes on a session and reads as a fact about it. From now on no
    /// schedule of this service carries it in the create spec of a session
    /// created on demand, as a label or as a label of the session's peer
    /// metadata, in any letter case. A create and an update through this
    /// service refuse such a target as an invalid schedule, the schedule
    /// tools over it refuse it from a session's turn, and the fire of a
    /// schedule that holds one builds no session
    /// ([`Self::reserved_session_label_in`]). Every clone of this service
    /// shares the list. It holds exactly the keys handed in, beside the
    /// keys every host reserves
    /// ([`crate::SessionMaterializationSpec::reserved_member`]).
    pub fn reserve_session_label(&self, key: impl Into<String>) {
        self.reserved_session_labels
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(key.into().to_ascii_lowercase());
    }

    /// The keys a host kept ([`Self::reserve_session_label`]), in lower
    /// case and in order.
    pub fn reserved_session_labels(&self) -> Vec<String> {
        self.reserved_session_labels
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .cloned()
            .collect()
    }

    /// The refusal of `create` when it carries a label the host keeps for
    /// itself ([`Self::reserve_session_label`]), among its labels or among
    /// the labels of its peer metadata, in any letter case. It names the
    /// key as the spec writes it.
    pub fn reserved_session_label_in(
        &self,
        create: &crate::SessionMaterializationSpec,
    ) -> Option<crate::SessionSpecRefusal> {
        let kept = self
            .reserved_session_labels
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if kept.is_empty() {
            return None;
        }
        let kept_key = |labels: &std::collections::BTreeMap<String, String>| {
            labels
                .keys()
                .find(|key| kept.contains(&key.to_ascii_lowercase()))
                .cloned()
        };
        if let Some(key) = kept_key(&create.labels) {
            return Some(crate::SessionSpecRefusal::ReservedLabel { key });
        }
        create
            .peer_meta
            .as_ref()
            .and_then(|peer_meta| kept_key(&peer_meta.labels))
            .map(|key| crate::SessionSpecRefusal::ReservedPeerMetaLabel { key })
    }

    /// Refuse a target whose create spec this host builds no session from
    /// for a reason of its own: a realm that is not the realm this service
    /// stands in ([`crate::SessionMaterializationSpec::realm_refusal`]), so
    /// that no schedule is stored whose fire could never build its session,
    /// or a label the host keeps for itself
    /// ([`Self::reserved_session_label_in`]). What every host refuses is
    /// the request's own validation
    /// ([`crate::TargetBinding::validate_public_api`]). A target that
    /// creates no session, and an update that writes no target, pass.
    fn refuse_create_spec_the_host_does_not_build(
        &self,
        target: Option<&TargetBinding>,
    ) -> Result<(), ScheduleDomainError> {
        let Some(create) = target.and_then(TargetBinding::session_creation_spec) else {
            return Ok(());
        };
        match create
            .realm_refusal(self.realm().as_ref())
            .or_else(|| self.reserved_session_label_in(create))
        {
            Some(refusal) => Err(ScheduleDomainError::InvalidSchedule(refusal.to_string())),
            None => Ok(()),
        }
    }

    /// Keep the host runnable `runnable` for the host: from now on a
    /// caller's door (the schedule tools, a surface's typed create and
    /// update) refuses a schedule on it and an update that retargets one to
    /// it ([`Self::refuse_reserved_host_runnable`]). Every clone of this
    /// service shares the list. It holds exactly the names handed in: no
    /// name is reserved by its spelling, and none from the service's
    /// construction (the two names of the WorkGraph wait host are the
    /// host's own, [`Self::reserve_host_owned_runnable`]). The service's own
    /// `create` and `update`, a host's writes, are never refused, so the
    /// host itself still schedules on its reserved names.
    pub fn reserve_host_runnable(&self, runnable: crate::HostRunnableName) {
        self.reserved_host_runnables
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(runnable);
    }

    /// The names a host reserved ([`Self::reserve_host_runnable`]), in order.
    pub fn reserved_host_runnables(&self) -> Vec<crate::HostRunnableName> {
        self.reserved_host_runnables
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .cloned()
            .collect()
    }

    /// Refuse `target` when it names a host runnable the host reserved
    /// ([`Self::reserve_host_runnable`]) or keeps as its own
    /// ([`Self::reserve_host_owned_runnable`]). A caller's door asks this
    /// about the target a create writes and the target an update writes; a
    /// target of any other kind, and a host runnable the host keeps in
    /// neither way, pass.
    ///
    /// # Errors
    /// [`ReservedHostRunnable`], naming the runnable.
    pub fn refuse_reserved_host_runnable(
        &self,
        target: &crate::TargetBinding,
    ) -> Result<(), ReservedHostRunnable> {
        let crate::TargetBinding::HostRunnable(binding) = target else {
            return Ok(());
        };
        let reserved = self
            .reserved_host_runnables
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(&binding.runnable);
        if reserved || self.names_host_owned_runnable(target) {
            return Err(ReservedHostRunnable {
                runnable: binding.runnable.clone(),
            });
        }
        Ok(())
    }

    /// Keep the schedules on the host runnable `runnable` as the host's own
    /// objects. It is a second class beside the reserved names
    /// ([`Self::reserve_host_runnable`]): a schedule on a reserved name is
    /// an ordinary schedule a caller still reads, lists, pauses and deletes,
    /// while a schedule on a host-owned name is, at a caller's door, a
    /// schedule that does not exist. It is not listed, a read of it or of
    /// its occurrences answers as for an id that names nothing, and an
    /// update, a pause, a resume and a delete of it are refused in the same
    /// way. A create on a host-owned name and an update that retargets a
    /// schedule to one are refused as on a reserved name
    /// ([`Self::refuse_reserved_host_runnable`]).
    ///
    /// Every clone of this service shares the list. It holds
    /// [`WORKGRAPH_WAIT_RUNNABLE`] and [`WORKGRAPH_WAIT_CARRIER_RUNNABLE`]
    /// from the service's construction and, beyond that, exactly the names
    /// handed in. The service's own
    /// `create`, `get`, `list`, `update`, `update_and_resume`, `pause`,
    /// `resume` and `delete`, a host's calls, are never refused and hide
    /// nothing: the host arms, revises and deletes its own schedules through
    /// them.
    pub fn reserve_host_owned_runnable(&self, runnable: crate::HostRunnableName) {
        self.host_owned_runnables
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(runnable);
    }

    /// The names a host keeps as its own
    /// ([`Self::reserve_host_owned_runnable`]), in order.
    pub fn host_owned_runnables(&self) -> Vec<crate::HostRunnableName> {
        self.host_owned_runnables
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .cloned()
            .collect()
    }

    /// Whether `schedule` is the host's own object: its target is a host
    /// runnable the host keeps as its own
    /// ([`Self::reserve_host_owned_runnable`]), whatever its phase. A
    /// caller's door asks this about every schedule it would show or change.
    pub fn is_host_owned(&self, schedule: &Schedule) -> bool {
        self.names_host_owned_runnable(&schedule.target)
    }

    /// Whether `target` is a host runnable the host keeps as its own.
    fn names_host_owned_runnable(&self, target: &TargetBinding) -> bool {
        let TargetBinding::HostRunnable(binding) = target else {
            return false;
        };
        self.host_owned_runnables
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(&binding.runnable)
    }

    /// Whether the host keeps any runnable as its own. Every service keeps
    /// the two names of the WorkGraph wait host from its construction
    /// ([`Self::new`]) and no kept name is ever given up, so this answers
    /// `true` on every service: a door that hides the host's schedules
    /// always has a name to look for.
    pub(crate) fn keeps_host_owned_runnables(&self) -> bool {
        !self
            .host_owned_runnables
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty()
    }

    /// [`Self::get`] as a caller's door asks it: a schedule the host keeps
    /// as its own ([`Self::is_host_owned`]) answers exactly as an id that
    /// names nothing does.
    ///
    /// # Errors
    /// [`ScheduleStoreError::ScheduleNotFound`] for an id that names
    /// nothing and for the host's own schedule alike.
    pub async fn get_at_callers_door(
        &self,
        schedule_id: &ScheduleId,
    ) -> Result<Schedule, ScheduleDomainError> {
        let schedule = self.get(schedule_id).await?;
        if self.is_host_owned(&schedule) {
            return Err(ScheduleStoreError::ScheduleNotFound {
                schedule_id: schedule_id.clone(),
            }
            .into());
        }
        Ok(schedule)
    }

    /// Attach the host's judge of the schedule writes its agents' own turns
    /// make ([`crate::ScheduleWriteJudge`]). Every clone of this service
    /// shares it, so the agent-facing schedule tools built over any clone
    /// ask it for each create and update a session's turn makes. A later
    /// attach replaces an earlier one. The service's own `create` and
    /// `update`, a host's writes, are never judged.
    ///
    /// The service keeps the judge for as long as any clone lives: a judge
    /// holds what it reads weakly.
    pub fn attach_write_judge(&self, judge: Arc<dyn crate::ScheduleWriteJudge>) {
        *self
            .write_judge
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(judge);
    }

    /// The judge a host attached ([`Self::attach_write_judge`]), if any.
    pub fn write_judge(&self) -> Option<Arc<dyn crate::ScheduleWriteJudge>> {
        self.write_judge
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Say whether this host's agents may write a schedule that creates a
    /// session or a helper when it fires (a target that is a session
    /// created on demand; a target that spawns or forks a helper), or that
    /// sends into a session other than the writer's own. Off until a host
    /// says otherwise, from its own configuration
    /// (`[tools] agent_schedules_may_create_sessions`): the session a fire
    /// creates is built as the host builds a session by default and not as
    /// the writer's was built, so the agent-facing schedule tools over any
    /// clone of this service refuse such a write from a session's turn
    /// unless the dispatch carries the host's own statements about the
    /// writer (for a helper: that its build mounts the mob tools). The
    /// service's own `create` and `update`, a host's writes, are never
    /// asked.
    pub fn allow_agent_session_creation(&self, allowed: bool) {
        self.agent_session_creation
            .store(allowed, std::sync::atomic::Ordering::SeqCst);
    }

    /// Whether the host allowed its agents' schedules to create sessions
    /// ([`Self::allow_agent_session_creation`]).
    pub fn agent_session_creation_allowed(&self) -> bool {
        self.agent_session_creation
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Attach a host's conditions ([`crate::ScheduleConditionHost`]): the
    /// names a schedule of this service may name as its condition, and the
    /// check the driver asks for before an occurrence of such a schedule
    /// fires.
    ///
    /// The service holds the host weakly: the caller owns it and it answers
    /// for as long as the caller keeps it. The earliest attached host that
    /// is still alive answers. Without a live host no condition can be
    /// named or checked: a write that names one is refused, and an
    /// occurrence of a schedule that names one is not fired.
    pub fn attach_condition_host(&self, host: &Arc<dyn crate::ScheduleConditionHost>) {
        let mut hosts = self
            .condition_hosts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        hosts.retain(|attached| attached.strong_count() > 0);
        hosts.push(Arc::downgrade(host));
    }

    /// The host that answers for conditions now: the earliest attached one
    /// that is still alive, or none.
    pub fn condition_host(&self) -> Option<Arc<dyn crate::ScheduleConditionHost>> {
        self.condition_hosts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .find_map(Weak::upgrade)
    }

    /// Attach the host that is told when a schedule of this service
    /// expires naming no successor ([`crate::ScheduleExpiryHost`]).
    ///
    /// The service holds the host weakly: the caller owns it. The earliest
    /// attached host that is still alive is told. Without a live host of
    /// this kind the default host is asked
    /// ([`Self::attach_default_expiry_host`]); with neither, nobody is
    /// told: a schedule that expires then keeps no visit for a telling,
    /// and [`Schedule::expiry_told`] stays false.
    pub fn attach_expiry_host(&self, host: &Arc<dyn crate::ScheduleExpiryHost>) {
        let mut hosts = self
            .expiry_hosts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        hosts.retain(|attached| attached.strong_count() > 0);
        hosts.push(Arc::downgrade(host));
    }

    /// The host that is told of an expiry now: the earliest attached one
    /// that is still alive, or none.
    pub fn expiry_host(&self) -> Option<Arc<dyn crate::ScheduleExpiryHost>> {
        self.expiry_hosts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .find_map(Weak::upgrade)
    }

    /// Attach the default host for the telling of an expiry: the one that
    /// is asked while no host attached an expiry host of its own
    /// ([`Self::attach_expiry_host`]). A composition attaches it for a host
    /// that configured nothing; a host's own expiry host, attached before
    /// or after, is asked in its place for as long as it is alive.
    ///
    /// Held weakly, as an expiry host is: the caller owns it. The earliest
    /// attached default that is still alive is the one asked.
    pub fn attach_default_expiry_host(&self, host: &Arc<dyn crate::ScheduleExpiryHost>) {
        let mut hosts = self
            .default_expiry_hosts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        hosts.retain(|attached| attached.strong_count() > 0);
        hosts.push(Arc::downgrade(host));
    }

    /// The host asked for the telling of an expiry now: a host's own
    /// expiry host ([`Self::expiry_host`]) where one is attached and
    /// alive, the default otherwise, or none.
    fn telling_host(&self) -> Option<Arc<dyn crate::ScheduleExpiryHost>> {
        self.expiry_host().or_else(|| {
            self.default_expiry_hosts
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .iter()
                .find_map(Weak::upgrade)
        })
    }

    /// A write names only a stored schedule as its successor: a schedule
    /// this service's store holds, that is not deleted and is not the
    /// schedule being written (`own`). Anything else is refused as an
    /// invalid schedule before the schedule authority is asked. The name
    /// is read; nothing of the named schedule is changed.
    async fn refuse_unknown_successor(
        &self,
        options: &crate::ScheduleDefinitionOptions,
        own: Option<&ScheduleId>,
    ) -> Result<(), ScheduleDomainError> {
        let crate::ScheduleSuccessorChange::Set(successor) = &options.successor else {
            return Ok(());
        };
        if own == Some(successor) {
            return Err(ScheduleDomainError::InvalidSchedule(format!(
                "successor {successor} is the schedule itself"
            )));
        }
        let stored = self.store.get_schedule(successor).await?;
        if stored.is_some_and(|schedule| schedule.phase != SchedulePhase::Deleted) {
            return Ok(());
        }
        Err(ScheduleDomainError::InvalidSchedule(format!(
            "successor {successor} names no schedule of this store"
        )))
    }

    /// Whether `schedule` owes its host the telling of its expiry: it
    /// ended as expired, names no successor and the telling is not
    /// recorded.
    fn owes_expiry_telling(schedule: &Schedule) -> bool {
        schedule
            .ended()
            .is_some_and(|end| end.reason == crate::ScheduleEndReason::Expired)
            && schedule.successor().is_none()
            && !schedule.expiry_told()
    }

    /// Tell the host of `schedule`'s expiry where that is owed, and record
    /// the telling with the schedule authority once the host took it. The
    /// record is committed with no next refill, so nothing visits the
    /// schedule again. A schedule that owes none, one for which no live
    /// host is attached, and one whose host states that there is nobody to
    /// tell or that it cannot tell are left as they are.
    async fn tell_owed_expiry(
        &self,
        schedule: &Schedule,
        store_now_utc: chrono::DateTime<Utc>,
    ) -> Result<ExpiryTelling, ScheduleDomainError> {
        if !Self::owes_expiry_telling(schedule) {
            return Ok(ExpiryTelling::NotOwed);
        }
        let Some(host) = self.telling_host() else {
            return Ok(ExpiryTelling::NotOwed);
        };
        if let Err(not_told) = host.schedule_expired(schedule).await {
            if not_told.is_nobody_to_tell() {
                // The expiry stays recorded with nobody told: no later
                // visit is kept for a telling nobody can take.
                tracing::debug!(
                    schedule_id = %schedule.schedule_id,
                    reason = %not_told,
                    "a schedule's expiry has nobody to tell; it stays recorded and untold"
                );
                return Ok(ExpiryTelling::NotOwed);
            }
            if not_told.is_host_cannot_tell() {
                // The host states that it does not deliver this telling.
                // That is a statement, not a failed delivery: it is said
                // here once, and no later visit is kept to hear it again.
                tracing::warn!(
                    schedule_id = %schedule.schedule_id,
                    reason = %not_told,
                    "the host cannot tell a schedule's expiry; it stays recorded and untold, \
                     and the telling is not asked for again"
                );
                return Ok(ExpiryTelling::NotOwed);
            }
            tracing::warn!(
                schedule_id = %schedule.schedule_id,
                reason = %not_told,
                "the host did not take the telling of a schedule's expiry; it stays owed"
            );
            return Ok(ExpiryTelling::StillOwed);
        }
        // Never before the end's own time, whatever the store's clock read.
        let told_at_utc = schedule
            .ended()
            .map_or(store_now_utc, |end| end.at_utc.max(store_now_utc));
        let mutator = Schedule::record_expiry_told(schedule.clone(), told_at_utc)
            .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?;
        let expected = ExpectedScheduleTransition::from_mutator(&mutator);
        let committed = self
            .store
            .commit_schedule_refill(mutator.into_authorized_write(), Vec::new(), None)
            .await?;
        let _schedule = Self::observe_schedule_commit(committed, expected)?;
        Ok(ExpiryTelling::Told)
    }

    /// A write names only a condition a live host registered. A name that
    /// is not well formed, a name the host did not register and a name
    /// where no host answers for conditions are refused as an invalid
    /// schedule, before anything is asked of the schedule authority or
    /// written. The name selects among the host's own conditions and
    /// grants nothing by itself.
    fn refuse_unregistered_condition(
        &self,
        options: &crate::ScheduleDefinitionOptions,
    ) -> Result<(), ScheduleDomainError> {
        let crate::ScheduleConditionChange::Set(name) = &options.condition else {
            return Ok(());
        };
        if let Some(reason) = name.refused_on_a_write() {
            return Err(ScheduleDomainError::InvalidSchedule(reason));
        }
        match self.condition_host() {
            Some(host) if host.is_registered(name) => Ok(()),
            Some(_) => Err(ScheduleDomainError::InvalidSchedule(format!(
                "condition '{name}' is not registered by this host"
            ))),
            None => Err(ScheduleDomainError::InvalidSchedule(format!(
                "condition '{name}' cannot be named: no host of this surface registers \
                 conditions"
            ))),
        }
    }

    /// Attach a surface's create-time identity-target deliverability probe.
    ///
    /// The service holds the probe weakly: the caller owns it, and it judges
    /// for as long as the caller keeps it (a surface keeps it for the life of
    /// its schedule host), so no clone of this service, such as the one
    /// inside agent schedule tools installed on a session builder, keeps the
    /// surface's session and mob hosts alive after teardown.
    ///
    /// The earliest attached probe that is still alive judges, so a later
    /// attach cannot swap a live deliverability authority mid-flight; once
    /// its owner drops it, the next live one (such as a host started after
    /// teardown) judges. Without any attached probe the service cannot judge
    /// identity deliverability and keeps accepting identity targets (the
    /// fire-time probe and `missing_target_policy` remain the delivery-time
    /// authority). Once every attached probe is gone, the surface that
    /// declared the authority has stopped, and identity targets are refused
    /// with [`ScheduleDomainError::DriverStopped`] until a new probe attaches.
    pub fn attach_identity_target_probe(&self, probe: &Arc<dyn ScheduleIdentityTargetProbe>) {
        let mut probes = self
            .identity_target_probes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        probes.retain(|attached| attached.strong_count() > 0);
        probes.push(Arc::downgrade(probe));
    }

    /// The probe that judges identity deliverability now: `None` when no
    /// probe was ever attached, the earliest live one otherwise, and
    /// [`ScheduleDomainError::DriverStopped`] when every attached probe is
    /// gone.
    fn identity_target_probe(
        &self,
    ) -> Result<Option<Arc<dyn ScheduleIdentityTargetProbe>>, ScheduleDomainError> {
        let probes = self
            .identity_target_probes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if probes.is_empty() {
            return Ok(None);
        }
        probes
            .iter()
            .find_map(Weak::upgrade)
            .map(Some)
            .ok_or(ScheduleDomainError::DriverStopped)
    }

    /// Fail closed at create/update when the composed surface hosts declare
    /// an identity target permanently undeliverable, or when the surface
    /// that judged identity targets has stopped.
    async fn refuse_undeliverable_identity_target(
        &self,
        target: &TargetBinding,
    ) -> Result<(), ScheduleDomainError> {
        let TargetBinding::Identity(binding) = target else {
            return Ok(());
        };
        let Some(probe) = self.identity_target_probe()? else {
            return Ok(());
        };
        match probe.probe_identity_target(binding).await? {
            IdentityTargetDeliverability::Deliverable => Ok(()),
            IdentityTargetDeliverability::NeverDeliverable { detail } => {
                let detail = detail
                    .map(|detail| format!(": {detail}"))
                    .unwrap_or_default();
                Err(ScheduleDomainError::InvalidSchedule(format!(
                    "identity target '{}' is not deliverable by any schedule host on this \
                     surface{detail}; every occurrence would misfire as target_missing",
                    binding.identity(),
                )))
            }
        }
    }

    pub fn store(&self) -> Arc<dyn ScheduleStore> {
        self.store.clone()
    }

    /// Observe the durable, store-clock schedule firing-host lease.
    ///
    /// This replaces process-local "host started" gates. The result carries
    /// no bearer token and therefore cannot authorize occurrence claims.
    pub async fn firing_host_status(
        &self,
    ) -> Result<ScheduleExecutorLeaseObservation, ScheduleDomainError> {
        self.store
            .observe_executor_lease()
            .await
            .map_err(ScheduleDomainError::from)
    }

    /// Subscribe to successful schedule mutations made through this service.
    ///
    /// The signal is deliberately advisory and process-local. It lets the
    /// local schedule host wake immediately after a create/update/resume
    /// instead of waiting for its declared durable push/poll wake. Durable
    /// store time and the store's next-action query remain the scheduling
    /// authority; this channel never carries schedule state.
    pub fn subscribe_mutations(&self) -> watch::Receiver<u64> {
        self.mutation_generation.subscribe()
    }

    fn notify_mutation(&self) {
        self.mutation_generation
            .send_modify(|generation| *generation = generation.wrapping_add(1));
    }

    pub async fn create(
        &self,
        request: CreateScheduleRequest,
    ) -> Result<Schedule, ScheduleDomainError> {
        self.create_with_options(request, &crate::ScheduleDefinitionOptions::default())
            .await
    }

    /// Create a schedule from the released create request and the members
    /// of its definition that request does not hold
    /// ([`crate::ScheduleDefinitionOptions`]): an expiry
    /// ([`Schedule::expires_at_utc`]: no due time after it is planned, and
    /// once it has passed the schedule ends as expired) and which overdue
    /// occurrences fire ([`Schedule::overdue`]). [`Self::create`] is this
    /// entry with the default options and writes the same schedule.
    pub async fn create_with_options(
        &self,
        request: CreateScheduleRequest,
        options: &crate::ScheduleDefinitionOptions,
    ) -> Result<Schedule, ScheduleDomainError> {
        request
            .validate_public_api()
            .map_err(ScheduleDomainError::InvalidSchedule)?;
        self.refuse_create_spec_the_host_does_not_build(Some(&request.target))?;
        refuse_unwritable_references(options)?;
        self.refuse_unregistered_condition(options)?;
        self.refuse_unknown_successor(options, None).await?;
        self.refuse_undeliverable_identity_target(&request.target)
            .await?;
        let _planning_guard = self.planning_lock.lock().await;
        let latest_only_cannot_apply =
            names_latest_only_without_catch_up(options, &request.misfire_policy);
        let mut mutator = Schedule::create_with_options(request, options)
            .map_err(|error| refused_definition(&error, latest_only_cannot_apply))?;
        mutator.record_commissioning_agent(self.commissioning_agent.clone());
        let store_now = self.store.get_store_time_utc().await?;
        let planned = self
            .plan_schedule_occurrences(mutator.schedule(), store_now)
            .await?;
        if let Some(planning_mutator) = planned.schedule_mutator {
            mutator
                .absorb_followup(planning_mutator)
                .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?;
        }
        let expected = ExpectedScheduleTransition::from_mutator(&mutator);
        let committed = self
            .store
            .commit_schedule_refill(
                mutator.into_authorized_write(),
                planned.occurrences,
                planned.next_refill_at_utc,
            )
            .await?;
        self.notify_mutation();
        Self::observe_schedule_commit(committed, expected)
    }

    pub async fn get(&self, schedule_id: &ScheduleId) -> Result<Schedule, ScheduleDomainError> {
        let schedule = self.store.get_schedule(schedule_id).await?.ok_or_else(|| {
            ScheduleStoreError::ScheduleNotFound {
                schedule_id: schedule_id.clone(),
            }
        })?;
        if &schedule.schedule_id != schedule_id {
            return Err(ScheduleStoreError::Internal(
                "schedule store returned a different schedule".into(),
            )
            .into());
        }
        Ok(schedule)
    }

    pub async fn list(&self) -> Result<Vec<Schedule>, ScheduleDomainError> {
        self.store
            .list_schedules(ScheduleFilter {
                include_deleted: false,
                ..ScheduleFilter::default()
            })
            .await
            .map_err(Into::into)
    }

    /// Explicitly list non-deleted schedules with per-row tolerance. Ordinary
    /// driver ticks use the bounded refill-candidate store seam instead.
    pub async fn list_with_row_faults(
        &self,
    ) -> Result<(Vec<Schedule>, Vec<crate::ScheduleStoreRowFault>), ScheduleDomainError> {
        self.store
            .list_schedules_with_row_faults(ScheduleFilter {
                include_deleted: false,
                ..ScheduleFilter::default()
            })
            .await
            .map_err(Into::into)
    }

    pub async fn list_filtered(
        &self,
        filter: ScheduleFilter,
    ) -> Result<Vec<Schedule>, ScheduleDomainError> {
        self.store.list_schedules(filter).await.map_err(Into::into)
    }

    /// Follow the target and labels the caller selected. A rename or
    /// planning progress alone does not invalidate this selection.
    pub fn selected_by_target<'a>(&'a self, observed: &'a Schedule) -> SelectedSchedule<'a> {
        SelectedSchedule {
            service: self,
            selection: ScheduleSelection::ForTarget(observed),
        }
    }

    /// Select only the exact row observed by the caller. Use this when
    /// fields beyond target and labels (e.g. cadence or phase) matter.
    pub fn as_observed<'a>(&'a self, observed: &'a Schedule) -> SelectedSchedule<'a> {
        SelectedSchedule {
            service: self,
            selection: ScheduleSelection::AsRead(observed),
        }
    }

    /// Update the schedule. An update whose commit another writer overtook
    /// (the store refuses it as a concurrent write) is applied again from a
    /// new read of the schedule, a small bounded number of times, and the
    /// caller's precondition is judged again on each read: an update that
    /// names a revision (`expected_revision`) goes on only while the
    /// schedule still holds that revision, and answers the revision
    /// mismatch once another writer moved it (a revise does; a rename, a
    /// pause or a planning commit does not). An update that names no
    /// revision is applied to the schedule the other writer left. Only a
    /// refusal of the last time is the answer.
    pub async fn update(
        &self,
        schedule_id: &ScheduleId,
        request: UpdateScheduleRequest,
    ) -> Result<Schedule, ScheduleDomainError> {
        self.update_through(
            ScheduleSelection::ById(schedule_id),
            request,
            &crate::ScheduleDefinitionOptions::default(),
            false,
        )
        .await
    }

    /// Update a schedule from the released update request and, in the same
    /// write, the members of its definition that request does not hold
    /// ([`crate::ScheduleDefinitionOptions`]). A change of the expiry or of
    /// the overdue choice is a redefinition: the revision is bumped,
    /// pending occurrences are superseded and the schedule is planned
    /// again under the new definition. [`Self::update`] is this entry with
    /// the default options and writes the same schedule.
    pub async fn update_with_options(
        &self,
        schedule_id: &ScheduleId,
        request: UpdateScheduleRequest,
        options: &crate::ScheduleDefinitionOptions,
    ) -> Result<Schedule, ScheduleDomainError> {
        self.update_through(
            ScheduleSelection::ById(schedule_id),
            request,
            options,
            false,
        )
        .await
    }

    /// [`Self::update`] as a caller's door asks it: a schedule the host
    /// keeps as its own ([`Self::is_host_owned`]) is refused exactly as an
    /// id that names nothing is, on each read of the schedule an attempt of
    /// the update is applied to, so whatever the update refuses before that
    /// read is refused alike for both.
    ///
    /// # Errors
    /// Those of [`Self::update`];
    /// [`ScheduleStoreError::ScheduleNotFound`] also for the host's own
    /// schedule.
    pub async fn update_at_callers_door(
        &self,
        schedule_id: &ScheduleId,
        request: UpdateScheduleRequest,
    ) -> Result<Schedule, ScheduleDomainError> {
        self.update_through(
            ScheduleSelection::ById(schedule_id),
            request,
            &crate::ScheduleDefinitionOptions::default(),
            true,
        )
        .await
    }

    /// [`Self::update_with_options`] as a caller's door asks it: the host's
    /// own schedule is refused as [`Self::update_at_callers_door`] refuses
    /// it.
    ///
    /// # Errors
    /// Those of [`Self::update_with_options`];
    /// [`ScheduleStoreError::ScheduleNotFound`] also for the host's own
    /// schedule.
    pub async fn update_with_options_at_callers_door(
        &self,
        schedule_id: &ScheduleId,
        request: UpdateScheduleRequest,
        options: &crate::ScheduleDefinitionOptions,
    ) -> Result<Schedule, ScheduleDomainError> {
        self.update_through(ScheduleSelection::ById(schedule_id), request, options, true)
            .await
    }

    async fn update_through(
        &self,
        selected: ScheduleSelection<'_>,
        request: UpdateScheduleRequest,
        options: &crate::ScheduleDefinitionOptions,
        callers_door: bool,
    ) -> Result<Schedule, ScheduleDomainError> {
        let schedule_id = selected.id();
        request
            .validate_public_api()
            .map_err(ScheduleDomainError::InvalidSchedule)?;
        self.refuse_create_spec_the_host_does_not_build(request.target.as_ref())?;
        refuse_unwritable_references(options)?;
        self.refuse_unregistered_condition(options)?;
        self.refuse_unknown_successor(options, Some(schedule_id))
            .await?;
        if let Some(target) = &request.target {
            self.refuse_undeliverable_identity_target(target).await?;
        }
        let _planning_guard = self.planning_lock.lock().await;
        self.act_on_the_schedule_as_it_is(selected, "update", AttemptReads::ForUpdate, |read| {
            // At a caller's door the host's own schedule answers as an
            // id that names nothing does, on every read an attempt is
            // applied to.
            let hidden = callers_door && self.is_host_owned(&read.schedule);
            let request = request.clone();
            async move {
                if hidden {
                    return Err(ScheduleStoreError::ScheduleNotFound {
                        schedule_id: schedule_id.clone(),
                    }
                    .into());
                }
                self.update_once(read.schedule, read.pending, request, options)
                    .await
            }
        })
        .await
    }

    async fn update_once(
        &self,
        current: Schedule,
        pending: Vec<Occurrence>,
        request: UpdateScheduleRequest,
        options: &crate::ScheduleDefinitionOptions,
    ) -> Result<Schedule, ScheduleDomainError> {
        let store_now = self.store.get_store_time_utc().await?;
        let latest_only_cannot_apply = names_latest_only_without_catch_up(
            options,
            request
                .misfire_policy
                .as_ref()
                .unwrap_or(&current.misfire_policy),
        );
        let mut mutator = Schedule::update_with_options(current, request, store_now, options)
            .map_err(|error| refused_definition(&error, latest_only_cannot_apply))?;
        // A redefinition is commissioned by the mandate that made it: a
        // schedule never fires another agent's redefinition under the
        // mandate it was first created with.
        mutator.record_commissioning_agent(self.commissioning_agent.clone());

        let planned = self
            .plan_schedule_occurrences_over(mutator.schedule(), store_now, &pending)
            .await?;
        if let Some(planning_mutator) = planned.schedule_mutator {
            mutator
                .absorb_followup(planning_mutator)
                .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?;
        }
        let expected = ExpectedScheduleTransition::from_mutator(&mutator);
        let committed = self
            .store
            .commit_schedule_refill(
                mutator.into_authorized_write(),
                planned.occurrences,
                planned.next_refill_at_utc,
            )
            .await?;
        self.notify_mutation();
        Self::observe_schedule_commit(committed, expected)
    }

    /// Update the schedule and resume it in one write. The update is applied
    /// to the schedule as it is read, the resume to the schedule the update
    /// leaves, the occurrences are planned for the schedule both leave, and
    /// the store commits all of it once: the update and the resume are both
    /// written or neither is, so a caller that reads a refusal reads a
    /// schedule this call did not change.
    ///
    /// The request is judged as [`Self::update`] judges it, and the call
    /// runs as that one does: a commit another writer overtook is applied
    /// again from a new read of the schedule, a small bounded number of
    /// times, with `expected_revision` judged again on each read. A schedule
    /// the resume cannot be applied to answers as [`Self::resume`] does for
    /// it, and nothing of the update is written then.
    pub async fn update_and_resume(
        &self,
        schedule_id: &ScheduleId,
        request: UpdateScheduleRequest,
    ) -> Result<Schedule, ScheduleDomainError> {
        self.update_and_resume_selected(ScheduleSelection::ById(schedule_id), request)
            .await
    }

    async fn update_and_resume_selected(
        &self,
        selected: ScheduleSelection<'_>,
        request: UpdateScheduleRequest,
    ) -> Result<Schedule, ScheduleDomainError> {
        request
            .validate_public_api()
            .map_err(ScheduleDomainError::InvalidSchedule)?;
        self.refuse_create_spec_the_host_does_not_build(request.target.as_ref())?;
        if let Some(target) = &request.target {
            self.refuse_undeliverable_identity_target(target).await?;
        }
        let _planning_guard = self.planning_lock.lock().await;
        self.act_on_the_schedule_as_it_is(
            selected,
            "update and resume",
            AttemptReads::ForUpdate,
            |read| self.update_and_resume_once(read.schedule, read.pending, request.clone()),
        )
        .await
    }

    async fn update_and_resume_once(
        &self,
        current: Schedule,
        pending: Vec<Occurrence>,
        request: UpdateScheduleRequest,
    ) -> Result<Schedule, ScheduleDomainError> {
        let store_now = self.store.get_store_time_utc().await?;
        let mut mutator = Schedule::apply(
            Some(current),
            ScheduleLifecycleInput::Update {
                request,
                at_utc: store_now,
            },
        )
        .map_err(|error| ScheduleDomainError::InvalidSchedule(error.to_string()))?;
        // As in an update: the redefinition is commissioned by the mandate
        // that made it.
        mutator.record_commissioning_agent(self.commissioning_agent.clone());
        // The update's effects describe the schedule the update leaves,
        // still paused; the committed schedule is the one the resume leaves.
        // They are judged here, where they hold.
        let judged_at_composition = effects_judged_at_composition(&mutator)?;
        // The resume is a transition of the schedule the update leaves, and
        // is written with it.
        let resumed = Schedule::apply(
            Some(mutator.schedule().clone()),
            ScheduleLifecycleInput::Resume { at_utc: store_now },
        )
        .map_err(|error| ScheduleDomainError::InvalidSchedule(error.to_string()))?;
        mutator
            .absorb_followup(resumed)
            .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?;

        let planned = self
            .plan_schedule_occurrences_over(mutator.schedule(), store_now, &pending)
            .await?;
        if let Some(planning_mutator) = planned.schedule_mutator {
            mutator
                .absorb_followup(planning_mutator)
                .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?;
        }
        let expected = ExpectedScheduleTransition {
            judged_at_composition,
            ..ExpectedScheduleTransition::from_mutator(&mutator)
        };
        let committed = self
            .store
            .commit_schedule_refill(
                mutator.into_authorized_write(),
                planned.occurrences,
                planned.next_refill_at_utc,
            )
            .await?;
        self.notify_mutation();
        Self::observe_schedule_commit(committed, expected)
    }

    /// Run an operation that acts on the schedule as it is: a pause, a
    /// resume or a delete, by name or for the schedule's target. Such an
    /// operation by id follows edits. A selection made from a prior read
    /// must still hold on each attempt, before the lifecycle runs. A
    /// failed selection returns directly to the caller for reselection.
    /// The commit carries the state the schedule had when the
    /// operation read it, and a store that finds another writer's commit in
    /// between refuses the write ([`ScheduleStoreError::Concurrency`]). The
    /// refusal is then not the caller's answer: `attempt` runs again, from
    /// its read of the schedule, and so answers for the schedule the other
    /// writer left. An operation the other writer already made (it paused
    /// the schedule, or deleted it) answers what the operation answers for
    /// that state.
    ///
    /// An update runs this way too. One that names no revision acts on the
    /// schedule as it is, like the others. One that names a revision keeps
    /// that precondition, because each attempt applies the update to the
    /// schedule it reads and the lifecycle refuses an update whose named
    /// revision the schedule no longer holds: applied again after a writer
    /// that moved no revision it goes on, and after a revise it answers the
    /// revision mismatch, as it does without a race.
    ///
    /// The operation runs once and at most [`AS_IT_IS_FURTHER_ATTEMPTS`]
    /// more times; a refusal of the last one is its answer. The caller
    /// holds the planning lock across all of them.
    ///
    /// Whether another writer overtook a refused commit is read from the
    /// store, not from the refusal, whose two causes arrive as one class
    /// and differ only in their text. What an attempt applies its operation
    /// to is read before it and read again after a refusal
    /// ([`ReadForAnAttempt`]): the schedule, and for an operation that plans
    /// (a resume, an update) the schedule's pending occurrences, which the
    /// planner plans from. An update also observes in-flight attempts.
    /// Where these differ, the operation is applied again to what the
    /// other writer left. Where they are unchanged, the store
    /// refused the write for a reason of its own (its rule of one
    /// occurrence for one due time is one: a revision that already holds an
    /// occurrence, no longer pending, for a due time the planner plans),
    /// the same attempt would be refused again, and repeating the call
    /// cannot help either. That refusal is answered at once as this
    /// service's internal error, with the store's reason, and not as the
    /// store's concurrency class, which tells a caller that another writer
    /// was faster and that the call can be made again.
    ///
    /// A planner that takes a due time first writes the schedule with
    /// its planning cursor. A driver can take the due time without writing
    /// the schedule. A claim already out of Pending at the read can start
    /// dispatch before a revise commits, and may even have ended when the
    /// service reads again. Both changes are visible in the in-flight set.
    /// A claim alone does not prevent replanning under a new revision.
    ///
    /// As before, an intervening change that leaves an identical read
    /// cannot be detected this way. For example, a pause and resume within
    /// one millisecond could restore the same update time. A refusal then
    /// returns the internal error even if another attempt could succeed.
    async fn act_on_the_schedule_as_it_is<T, Attempt, Running>(
        &self,
        selected: ScheduleSelection<'_>,
        operation: &'static str,
        reads: AttemptReads,
        mut attempt: Attempt,
    ) -> Result<T, ScheduleDomainError>
    where
        Attempt: FnMut(ReadForAnAttempt) -> Running,
        Running: std::future::Future<Output = Result<T, ScheduleDomainError>>,
    {
        let mut read = self.read_for_an_attempt(selected, reads).await?;
        let mut overtaken = 0usize;
        loop {
            let refusal = match attempt(read.clone()).await {
                Err(ScheduleDomainError::Store(refusal @ ScheduleStoreError::Concurrency(_))) => {
                    refusal
                }
                answer => return answer,
            };
            let left_by_others = self.read_for_an_attempt(selected, reads).await?;
            if left_by_others == read {
                return Err(ScheduleDomainError::Internal(format!(
                    "the schedule store refused the write of this {operation} although no other writer changed the schedule or the observed occurrences after they were read, so applying it again cannot succeed: {refusal}"
                )));
            }
            if overtaken == AS_IT_IS_FURTHER_ATTEMPTS {
                return Err(ScheduleDomainError::Store(refusal));
            }
            overtaken += 1;
            tracing::debug!(
                schedule_id = %selected.id(),
                operation,
                overtaken,
                refusal = %refusal,
                "another writer overtook the schedule write; the operation is applied again to the schedule as it is now"
            );
            read = left_by_others;
        }
    }

    /// Read what an attempt applies its operation to.
    async fn read_for_an_attempt(
        &self,
        selected: ScheduleSelection<'_>,
        reads: AttemptReads,
    ) -> Result<ReadForAnAttempt, ScheduleDomainError> {
        let schedule_id = selected.id();
        let schedule = self.get(schedule_id).await?;
        // A changed row can invalidate the selection itself. Return the
        // precondition failure directly, outside the commit retry loop.
        selected.check(&schedule)?;
        let mut in_flight = Vec::new();
        let pending = match reads {
            AttemptReads::TheSchedule => Vec::new(),
            AttemptReads::TheScheduleAndItsPendingOccurrences => {
                self.pending_occurrences(schedule_id).await?
            }
            AttemptReads::ForUpdate => {
                let mut live = self
                    .list_occurrences_matching(schedule_id, OccurrenceFilter::default())
                    .await?;
                live.retain(|row| {
                    if row.phase == OccurrencePhase::Pending {
                        return true;
                    }
                    in_flight.push((
                        row.occurrence_id.clone(),
                        row.attempt_count,
                        row.dispatched_at_utc.is_some(),
                    ));
                    false
                });
                live
            }
        };
        Ok(ReadForAnAttempt {
            schedule,
            pending,
            in_flight,
        })
    }

    /// Pause the schedule as it is. A pause whose commit another writer
    /// overtook (the store refuses it as a concurrent write) is applied
    /// again, a small bounded number of times, to the schedule that writer
    /// left; a schedule that writer paused answers as a pause of a paused
    /// schedule does. Only a refusal of the last time is the answer.
    pub async fn pause(&self, schedule_id: &ScheduleId) -> Result<Schedule, ScheduleDomainError> {
        let _planning_guard = self.planning_lock.lock().await;
        self.act_on_the_schedule_as_it_is(
            ScheduleSelection::ById(schedule_id),
            "pause",
            AttemptReads::TheSchedule,
            |read| self.pause_once(read.schedule),
        )
        .await
    }

    async fn pause_once(&self, current: Schedule) -> Result<Schedule, ScheduleDomainError> {
        let mutator = Schedule::apply(
            Some(current),
            ScheduleLifecycleInput::Pause {
                at_utc: self.store.get_store_time_utc().await?,
            },
        )
        .map_err(|error| ScheduleDomainError::InvalidSchedule(error.to_string()))?;
        let expected = ExpectedScheduleTransition::from_mutator(&mutator);
        let committed = self
            .store
            .commit_schedule_write(mutator.into_authorized_write())
            .await?;
        self.notify_mutation();
        Self::observe_schedule_transition(committed, expected)
    }

    /// Resume the schedule as it is and plan its occurrences. A resume
    /// whose commit another writer overtook (the store refuses it as a
    /// concurrent write) is applied again, and plans again from the store,
    /// a small bounded number of times, for the schedule that writer left.
    /// Only a refusal of the last time is the answer.
    pub async fn resume(&self, schedule_id: &ScheduleId) -> Result<Schedule, ScheduleDomainError> {
        self.resume_selected(ScheduleSelection::ById(schedule_id))
            .await
    }

    async fn resume_selected(
        &self,
        selected: ScheduleSelection<'_>,
    ) -> Result<Schedule, ScheduleDomainError> {
        let _planning_guard = self.planning_lock.lock().await;
        self.act_on_the_schedule_as_it_is(
            selected,
            "resume",
            AttemptReads::TheScheduleAndItsPendingOccurrences,
            |read| self.resume_once(read.schedule, read.pending),
        )
        .await
    }

    async fn resume_once(
        &self,
        current: Schedule,
        pending: Vec<Occurrence>,
    ) -> Result<Schedule, ScheduleDomainError> {
        let mut mutator = Schedule::apply(
            Some(current),
            ScheduleLifecycleInput::Resume {
                at_utc: self.store.get_store_time_utc().await?,
            },
        )
        .map_err(|error| ScheduleDomainError::InvalidSchedule(error.to_string()))?;
        let store_now = self.store.get_store_time_utc().await?;
        let planned = self
            .plan_schedule_occurrences_over(mutator.schedule(), store_now, &pending)
            .await?;
        if let Some(planning_mutator) = planned.schedule_mutator {
            mutator
                .absorb_followup(planning_mutator)
                .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?;
        }
        let expected = ExpectedScheduleTransition::from_mutator(&mutator);
        let committed = self
            .store
            .commit_schedule_refill(
                mutator.into_authorized_write(),
                planned.occurrences,
                planned.next_refill_at_utc,
            )
            .await?;
        self.notify_mutation();
        Self::observe_schedule_commit(committed, expected)
    }

    /// Pause `schedule_id` for its target, which stopped taking deliveries
    /// for now: an Active schedule is paused and remembers that the pause
    /// is its target's ([`Schedule::paused_for_target`]). A schedule that
    /// is already Paused keeps the pause it has, and a Deleted one is left
    /// as it is: both answer the schedule unchanged and write nothing, so
    /// the call can be made again. The answer is the schedule as it is
    /// after the call and whether this call changed it.
    ///
    /// A schedule holds one mark for its target, so one owner of the
    /// target's lifecycle sends this and [`Self::resume_for_target`] for a
    /// target: a second sender's resume would end the first one's pause
    /// while its reason still holds.
    ///
    /// An update that changes the target of a schedule paused for its
    /// target (whom it names, or what it sends: its prompt, for one) makes
    /// the pause a pause by name: [`Self::resume_for_target`] then leaves
    /// the schedule paused, and somebody resumes it by name.
    ///
    /// A commit another writer overtook is applied again to the schedule
    /// that writer left, as for [`Self::pause`].
    pub async fn pause_for_target(
        &self,
        schedule_id: &ScheduleId,
    ) -> Result<(Schedule, bool), ScheduleDomainError> {
        self.pause_for_target_selected(ScheduleSelection::ById(schedule_id))
            .await
    }

    async fn pause_for_target_selected(
        &self,
        selected: ScheduleSelection<'_>,
    ) -> Result<(Schedule, bool), ScheduleDomainError> {
        let _planning_guard = self.planning_lock.lock().await;
        self.act_on_the_schedule_as_it_is(
            selected,
            "pause for target",
            AttemptReads::TheSchedule,
            |read| self.pause_for_target_once(read.schedule),
        )
        .await
    }

    async fn pause_for_target_once(
        &self,
        current: Schedule,
    ) -> Result<(Schedule, bool), ScheduleDomainError> {
        let mutator = Schedule::apply(
            Some(current.clone()),
            ScheduleLifecycleInput::PauseForTarget {
                at_utc: self.store.get_store_time_utc().await?,
            },
        )
        .map_err(|error| ScheduleDomainError::InvalidSchedule(error.to_string()))?;
        // The machine left the schedule as it was: nothing is written.
        if mutator.schedule() == &current {
            return Ok((current, false));
        }
        let expected = ExpectedScheduleTransition::from_mutator(&mutator);
        let committed = self
            .store
            .commit_schedule_write(mutator.into_authorized_write())
            .await?;
        self.notify_mutation();
        Self::observe_schedule_transition(committed, expected).map(|schedule| (schedule, true))
    }

    /// Resume `schedule_id` for its target, which takes deliveries again:
    /// a schedule paused for its target becomes Active and its occurrences
    /// are planned, as for [`Self::resume`]. Any other schedule (one
    /// somebody paused by name, an Active one, a Deleted one) answers
    /// unchanged and nothing is written, so the call can be made again.
    /// The answer is the schedule as it is after the call and whether this
    /// call changed it.
    ///
    /// A commit another writer overtook is applied again, and plans again
    /// from the store, for the schedule that writer left, as for
    /// [`Self::resume`].
    pub async fn resume_for_target(
        &self,
        schedule_id: &ScheduleId,
    ) -> Result<(Schedule, bool), ScheduleDomainError> {
        self.resume_for_target_selected(ScheduleSelection::ById(schedule_id))
            .await
    }

    async fn resume_for_target_selected(
        &self,
        selected: ScheduleSelection<'_>,
    ) -> Result<(Schedule, bool), ScheduleDomainError> {
        let _planning_guard = self.planning_lock.lock().await;
        self.act_on_the_schedule_as_it_is(
            selected,
            "resume for target",
            AttemptReads::TheScheduleAndItsPendingOccurrences,
            |read| self.resume_for_target_once(read.schedule, read.pending),
        )
        .await
    }

    async fn resume_for_target_once(
        &self,
        current: Schedule,
        pending: Vec<Occurrence>,
    ) -> Result<(Schedule, bool), ScheduleDomainError> {
        let mut mutator = Schedule::apply(
            Some(current.clone()),
            ScheduleLifecycleInput::ResumeForTarget {
                at_utc: self.store.get_store_time_utc().await?,
            },
        )
        .map_err(|error| ScheduleDomainError::InvalidSchedule(error.to_string()))?;
        // The machine left the schedule as it was: nothing is written.
        if mutator.schedule() == &current {
            return Ok((current, false));
        }
        let store_now = self.store.get_store_time_utc().await?;
        let planned = self
            .plan_schedule_occurrences_over(mutator.schedule(), store_now, &pending)
            .await?;
        if let Some(planning_mutator) = planned.schedule_mutator {
            mutator
                .absorb_followup(planning_mutator)
                .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?;
        }
        let expected = ExpectedScheduleTransition::from_mutator(&mutator);
        let committed = self
            .store
            .commit_schedule_refill(
                mutator.into_authorized_write(),
                planned.occurrences,
                planned.next_refill_at_utc,
            )
            .await?;
        self.notify_mutation();
        Self::observe_schedule_commit(committed, expected).map(|schedule| (schedule, true))
    }

    /// Delete the schedule as it is. A delete whose commit another writer
    /// overtook (the store refuses it as a concurrent write) is applied
    /// again, a small bounded number of times, to the schedule that writer
    /// left; a schedule that writer deleted answers as a delete of a
    /// deleted schedule does. Only a refusal of the last time is the answer.
    pub async fn delete(&self, schedule_id: &ScheduleId) -> Result<Schedule, ScheduleDomainError> {
        self.delete_selected(ScheduleSelection::ById(schedule_id))
            .await
    }

    async fn delete_selected(
        &self,
        selected: ScheduleSelection<'_>,
    ) -> Result<Schedule, ScheduleDomainError> {
        let _planning_guard = self.planning_lock.lock().await;
        self.act_on_the_schedule_as_it_is(selected, "delete", AttemptReads::TheSchedule, |read| {
            self.delete_once(read.schedule)
        })
        .await
    }

    /// Retire only the wait timer or wake carrier inspected by the host. Never rebase
    /// the wait owner's evidence onto a newer schedule. The store checks
    /// occurrence standing in the same commit as the supersession sweep.
    pub async fn retire_wait_timer(
        &self,
        inspected: Schedule,
        evidence: crate::WaitTimerEvidence,
    ) -> Result<Schedule, ScheduleDomainError> {
        if !evidence.matches_target(&inspected) {
            return Err(ScheduleDomainError::InvalidSchedule(
                "retirement requires a readable binding on the expected wait runnable".into(),
            ));
        }
        let _planning_guard = self.planning_lock.lock().await;
        let store_now = self.store.get_store_time_utc().await?;
        let mutator = Schedule::apply(
            Some(inspected),
            ScheduleLifecycleInput::Delete { at_utc: store_now },
        )
        .map_err(|error| ScheduleDomainError::InvalidSchedule(error.to_string()))?;
        let expected = ExpectedScheduleTransition::from_mutator(&mutator);
        let committed = self
            .store
            .commit_wait_timer_retirement(mutator.into_authorized_write(), evidence)
            .await?;
        self.notify_mutation();
        Self::observe_schedule_commit(committed, expected)
    }

    async fn delete_once(&self, current: Schedule) -> Result<Schedule, ScheduleDomainError> {
        let store_now = self.store.get_store_time_utc().await?;
        let mutator = Schedule::apply(
            Some(current),
            ScheduleLifecycleInput::Delete { at_utc: store_now },
        )
        .map_err(|error| ScheduleDomainError::InvalidSchedule(error.to_string()))?;
        let expected = ExpectedScheduleTransition::from_mutator(&mutator);
        let committed = self
            .store
            .commit_schedule_mutation(mutator.into_authorized_write(), Vec::new())
            .await?;
        self.notify_mutation();
        Self::observe_schedule_commit(committed, expected)
    }

    pub async fn list_occurrences(
        &self,
        schedule_id: &ScheduleId,
    ) -> Result<Vec<Occurrence>, ScheduleDomainError> {
        self.list_occurrences_filtered(schedule_id, true).await
    }

    pub async fn list_occurrences_filtered(
        &self,
        schedule_id: &ScheduleId,
        include_terminal: bool,
    ) -> Result<Vec<Occurrence>, ScheduleDomainError> {
        self.list_occurrences_matching(
            schedule_id,
            OccurrenceFilter {
                include_terminal,
                ..Default::default()
            },
        )
        .await
    }

    /// List one schedule's occurrences under an explicit store filter (phase,
    /// inclusive due bounds, limit). The filter's `schedule_id` is always
    /// replaced by `schedule_id`, so a caller cannot widen the read to other
    /// schedules.
    pub async fn list_occurrences_matching(
        &self,
        schedule_id: &ScheduleId,
        mut filter: OccurrenceFilter,
    ) -> Result<Vec<Occurrence>, ScheduleDomainError> {
        filter.schedule_id = Some(schedule_id.clone());
        let rows = self.store.list_occurrences(filter.clone()).await?;
        filter.validate_page(&rows)?;
        Ok(rows)
    }

    /// Read one occurrence of `schedule_id`. An occurrence that belongs to a
    /// different schedule reads as absent, exactly like an unknown id.
    pub async fn get_schedule_occurrence(
        &self,
        schedule_id: &ScheduleId,
        occurrence_id: &OccurrenceId,
    ) -> Result<Option<Occurrence>, ScheduleDomainError> {
        let occurrence = self.store.get_occurrence(occurrence_id).await?;
        if let Some(row) = &occurrence {
            crate::types::validate_occurrence_index_projection(row)
                .map_err(ScheduleStoreError::Internal)?;
            if &row.occurrence_id != occurrence_id {
                return Err(ScheduleStoreError::Internal(
                    "occurrence store returned a different occurrence".into(),
                )
                .into());
            }
        }
        Ok(occurrence.filter(|occurrence| &occurrence.schedule_id == schedule_id))
    }

    /// The delivery receipts recorded for one occurrence, oldest first.
    pub async fn list_occurrence_receipts(
        &self,
        occurrence_id: &OccurrenceId,
    ) -> Result<Vec<DeliveryReceipt>, ScheduleDomainError> {
        self.store
            .list_receipts(occurrence_id)
            .await
            .map_err(Into::into)
    }

    /// Plan and write the schedule's next occurrences. A first batch the
    /// store refuses with [`ScheduleStoreError::Concurrency`] is planned
    /// once more from what the store holds: the schedule, its pending
    /// occurrences, and the revision's occurrences of every phase that are
    /// due from the walk's start on. A refusal of that second batch is the
    /// call's error.
    ///
    /// Which refusals arrive as `Concurrency` is the store's. Both stores of
    /// this repository answer two that way: their rule of one occurrence
    /// per due time, and a write precondition that no longer holds because
    /// another writer changed the schedule first.
    ///
    /// A plan that holds no planning window may end the schedule instead:
    /// as expired when its expiry has passed, as spent when its trigger is
    /// used up and no occurrence of the revision is still on its way. That
    /// is judged on the schedule the plan was made from: the one read
    /// first, or, after a refused batch, the one the store holds then.
    pub async fn refill_horizon(
        &self,
        schedule_id: &ScheduleId,
    ) -> Result<Vec<Occurrence>, ScheduleDomainError> {
        let _planning_guard = self.planning_lock.lock().await;
        let schedule = self.get(schedule_id).await?;
        let store_now = self.store.get_store_time_utc().await?;
        let planned = self.plan_schedule_occurrences(&schedule, store_now).await?;
        if planned.schedule_mutator.is_none() {
            // This call is offered under no refill deadline and records
            // none: while an occurrence is in flight, the driver's own
            // refill of the schedule (due since that occurrence left
            // Pending) records the recheck time.
            if self
                .settle_refill_with_nothing_planned(&schedule, store_now, None, &planned)
                .await?
            {
                self.notify_mutation();
            }
            return self.commit_planned_refill(planned).await;
        }
        let refill = self.commit_planned_refill(planned).await;
        if !Self::refused_by_the_store(&refill) {
            let occurrences = refill?;
            self.notify_mutation();
            return Ok(occurrences);
        }
        let (schedule, store_now, planned) = self.plan_refill_from_store(schedule_id).await?;
        let writes = if planned.schedule_mutator.is_none() {
            self.settle_refill_with_nothing_planned(&schedule, store_now, None, &planned)
                .await?
        } else {
            true
        };
        let occurrences = self.commit_planned_refill(planned).await?;
        if writes {
            self.notify_mutation();
        }
        Ok(occurrences)
    }

    /// Refill one store-selected durable candidate without re-reading its
    /// schedule, store clock, or Pending set through separate connections.
    ///
    /// That holds for the first plan, with one more read in the two
    /// situations [`Self::due_times_fired_by_earlier_revisions`] names: a
    /// revision that has planned nothing (its walk starts one minute before
    /// now), and a revised schedule whose walk starts in the past, at its
    /// newest planned due time. Such a walk can reach a due time an earlier
    /// revision fired, and the first plan then reads those due times from
    /// the walk's start on, so that none of them is planned again. When the
    /// store refuses its batch with
    /// [`ScheduleStoreError::Concurrency`], the candidate no longer
    /// describes the store (the revision holds a due time the candidate's
    /// pending occurrences do not show, or another writer changed the
    /// schedule), and the refill reads the store once and plans once more
    /// ([`Self::plan_refill_from_store`]). A refusal of that second batch is
    /// the call's error: the driver reports it as the schedule's refill
    /// fault and the next tick starts from a fresh candidate.
    pub(crate) async fn refill_candidate(
        &self,
        candidate: ScheduleRefillCandidate,
        store_now_utc: chrono::DateTime<Utc>,
    ) -> Result<Vec<Occurrence>, ScheduleDomainError> {
        let _planning_guard = self.planning_lock.lock().await;
        let fired_earlier = self
            .due_times_fired_by_earlier_revisions(
                &candidate.schedule,
                store_now_utc,
                &candidate.pending_occurrences,
            )
            .await?;
        let planned = self.plan_schedule_occurrences_from_snapshot_skipping(
            &candidate.schedule,
            store_now_utc,
            &candidate.pending_occurrences,
            &fired_earlier,
        )?;
        if planned.schedule_mutator.is_none() {
            self.settle_refill_with_nothing_planned(
                &candidate.schedule,
                store_now_utc,
                Some(candidate.refill_at_utc),
                &planned,
            )
            .await?;
            return self.commit_planned_refill(planned).await;
        }
        let refill = self.commit_planned_refill(planned).await;
        if !Self::refused_by_the_store(&refill) {
            return refill;
        }
        let (schedule, store_now_utc, planned) = self
            .plan_refill_from_store(&candidate.schedule.schedule_id)
            .await?;
        if planned.schedule_mutator.is_none() {
            // The candidate's deadline is the schedule's only where nobody
            // wrote the schedule since the candidate was read. Where
            // another writer did, a deadline that writer's commit set
            // stands, and if it set none the candidate's due deadline
            // stands: the next tick offers the schedule again and records
            // it then, one tick later. An end (expired or spent) is judged
            // on the schedule and the store time this second plan read.
            let offered_deadline_utc =
                (schedule == candidate.schedule).then_some(candidate.refill_at_utc);
            self.settle_refill_with_nothing_planned(
                &schedule,
                store_now_utc,
                offered_deadline_utc,
                &planned,
            )
            .await?;
        }
        self.commit_planned_refill(planned).await
    }

    /// What a refill does for a schedule when its plan holds no planning
    /// window, so no occurrence. First it ends the schedule where the plan
    /// says so: as expired when the plan found the expiry passed with no
    /// due time at or before it left to plan, and as spent when the plan
    /// found the trigger used up with nothing pending and no occurrence of
    /// the revision is still in flight. Such a commit clears the schedule's
    /// refill time, so nothing visits it again; the answer is whether the
    /// schedule was written. Otherwise it records the plan's next refill
    /// time against `offered_deadline_utc`, the refill deadline the
    /// schedule was offered under, where the caller has one that is still
    /// the schedule's (for a used-up trigger that time is the recheck time:
    /// an occurrence is still pending or in flight). A refusal of the
    /// record (the deadline is no longer current) is the refill's error.
    ///
    /// `schedule` and `store_now_utc` are the ones the plan was made from:
    /// both passes of a candidate's refill and both of `refill_horizon` end
    /// here when they plan nothing, the second pass with what it read from
    /// the store. `refill_horizon` is offered under no deadline and records
    /// none.
    async fn settle_refill_with_nothing_planned(
        &self,
        schedule: &Schedule,
        store_now_utc: chrono::DateTime<Utc>,
        offered_deadline_utc: Option<chrono::DateTime<Utc>>,
        planned: &PlannedScheduleOccurrences,
    ) -> Result<bool, ScheduleDomainError> {
        let ended = if planned.expiry_passed {
            self.record_expired(schedule, store_now_utc).await?
        } else {
            planned.trigger_exhausted_nothing_pending
                && self
                    .record_spent_unless_in_flight(schedule, store_now_utc)
                    .await?
        };
        if ended {
            return Ok(true);
        }
        // An expired schedule that names no successor owes its host one
        // telling. The expiry's own write kept this visit for it; a host
        // that does not take it keeps a later one.
        let next_refill_at_utc = match self.tell_owed_expiry(schedule, store_now_utc).await? {
            ExpiryTelling::Told => return Ok(true),
            ExpiryTelling::StillOwed => Some(store_now_utc + EXPIRY_TELLING_RETRY),
            ExpiryTelling::NotOwed => planned.next_refill_at_utc,
        };
        if let Some(offered_deadline_utc) = offered_deadline_utc {
            self.store
                .record_refill_deadline_if_current(
                    &schedule.schedule_id,
                    schedule.revision,
                    offered_deadline_utc,
                    next_refill_at_utc,
                )
                .await?;
        }
        Ok(false)
    }

    /// Write a planned batch with its planning window in one store commit,
    /// and answer the occurrences of the batch. A plan without a planning
    /// window holds no occurrence and writes nothing.
    async fn commit_planned_refill(
        &self,
        planned: PlannedScheduleOccurrences,
    ) -> Result<Vec<Occurrence>, ScheduleDomainError> {
        let occurrences = planned
            .occurrences
            .iter()
            .map(|write| write.occurrence().clone())
            .collect();
        if let Some(planning_mutator) = planned.schedule_mutator {
            let expected = ExpectedScheduleTransition::from_mutator(&planning_mutator);
            let committed = self
                .store
                .commit_schedule_refill(
                    planning_mutator.into_authorized_write(),
                    planned.occurrences,
                    planned.next_refill_at_utc,
                )
                .await?;
            let _schedule = Self::observe_schedule_commit(committed, expected)?;
        }
        Ok(occurrences)
    }

    /// End `schedule` as spent when no occurrence of its current revision is
    /// still on its way: the planner found its trigger exhausted with
    /// nothing Pending, and this reads whether a claimed or dispatched one
    /// is left. With none, [`Schedule::record_spent`] is applied at
    /// `store_now_utc` and committed with no occurrences and no next refill,
    /// so nothing visits
    /// the schedule again; the answer is whether that was written. An
    /// occurrence in flight can still fail back to Pending, so the schedule
    /// is left as it is and the caller looks again later.
    async fn record_spent_unless_in_flight(
        &self,
        schedule: &Schedule,
        store_now_utc: chrono::DateTime<Utc>,
    ) -> Result<bool, ScheduleDomainError> {
        let unfinished = self
            .list_occurrences_filtered(&schedule.schedule_id, false)
            .await?;
        if unfinished
            .iter()
            .any(|occurrence| occurrence.schedule_revision == schedule.revision)
        {
            return Ok(false);
        }
        let mutator = Schedule::record_spent(schedule.clone(), store_now_utc)
            .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?;
        // The machine left the schedule as it was: nothing is written.
        if mutator.schedule() == schedule {
            return Ok(false);
        }
        let expected = ExpectedScheduleTransition::from_mutator(&mutator);
        let committed = self
            .store
            .commit_schedule_refill(mutator.into_authorized_write(), Vec::new(), None)
            .await?;
        let _schedule = Self::observe_schedule_commit(committed, expected)?;
        Ok(true)
    }

    /// End `schedule` as expired: the planner found the store's time at
    /// or past the expiry the schedule carries. `Expire` is applied at
    /// `store_now_utc`, where the schedule authority makes the comparison
    /// itself, and committed with no occurrences and no next refill, so
    /// nothing visits the schedule again; the answer is whether that was
    /// written. Occurrences due at or before the expiry are left as they
    /// are: they still fire as the misfire policy allows.
    async fn record_expired(
        &self,
        schedule: &Schedule,
        store_now_utc: chrono::DateTime<Utc>,
    ) -> Result<bool, ScheduleDomainError> {
        let mutator = Schedule::expire(schedule.clone(), store_now_utc)
            .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?;
        // The machine left the schedule as it was: nothing is written.
        if mutator.schedule() == schedule {
            return Ok(false);
        }
        // An expired schedule that names no successor owes its host one
        // telling. The telling is not made in this write: the write keeps
        // one more visit, due at once, and that visit tells. So an expiry
        // whose telling a crash prevented is told after the restart, by
        // the visit the store still holds. With a successor, or with no
        // host to tell, nothing visits the schedule again.
        let visit_for_the_telling = (Self::owes_expiry_telling(mutator.schedule())
            && self.telling_host().is_some())
        .then_some(store_now_utc);
        let expected = ExpectedScheduleTransition::from_mutator(&mutator);
        let committed = self
            .store
            .commit_schedule_refill(
                mutator.into_authorized_write(),
                Vec::new(),
                visit_for_the_telling,
            )
            .await?;
        let _schedule = Self::observe_schedule_commit(committed, expected)?;
        Ok(true)
    }

    /// Whether the store answered a refill's commit with
    /// [`ScheduleStoreError::Concurrency`]: the store's rule of one
    /// occurrence per due time, or a write precondition that no longer
    /// holds. Any other error is not a refusal to plan again from.
    fn refused_by_the_store(refill: &Result<Vec<Occurrence>, ScheduleDomainError>) -> bool {
        matches!(
            refill,
            Err(ScheduleDomainError::Store(ScheduleStoreError::Concurrency(
                _
            )))
        )
    }

    /// What a refill plans after the store refused its first batch: the
    /// schedule as the store holds it now, planned from its pending
    /// occurrences and from every occurrence of any phase that is due at or
    /// after the newest due time the first plan could see
    /// ([`newest_planned_due_utc`] of the pending ones). A plan reads the
    /// pending occurrences only, so an occurrence of the revision that is
    /// beyond the planning cursor and no longer pending is outside it; this
    /// read brings those in, and the walk then starts after the newest of
    /// them. The read is bounded by its due time: a schedule's history
    /// before the walk's start is not read. The answer holds the schedule
    /// and the store time the plan was made from, so that a plan which ends
    /// the schedule is judged on them.
    async fn plan_refill_from_store(
        &self,
        schedule_id: &ScheduleId,
    ) -> Result<(Schedule, chrono::DateTime<Utc>, PlannedScheduleOccurrences), ScheduleDomainError>
    {
        let schedule = self.get(schedule_id).await?;
        let store_now_utc = self.store.get_store_time_utc().await?;
        let mut held = self.pending_occurrences(&schedule.schedule_id).await?;
        let walk_start_utc = newest_planned_due_utc(&schedule, &held)
            .unwrap_or_else(|| store_now_utc - Duration::minutes(1));
        let from_the_walk_start = self
            .list_occurrences_matching(
                &schedule.schedule_id,
                OccurrenceFilter {
                    include_terminal: true,
                    due_after_utc: Some(walk_start_utc),
                    ..OccurrenceFilter::default()
                },
            )
            .await?;
        held.extend(
            from_the_walk_start
                .into_iter()
                .filter(|occurrence| occurrence.phase != OccurrencePhase::Pending),
        );
        let fired_earlier = self
            .due_times_fired_by_earlier_revisions(&schedule, store_now_utc, &held)
            .await?;
        let planned = self.plan_schedule_occurrences_from_snapshot_skipping(
            &schedule,
            store_now_utc,
            &held,
            &fired_earlier,
        )?;
        Ok((schedule, store_now_utc, planned))
    }

    pub async fn sync_occurrence_target_with_schedule(
        &self,
        mut occurrence: Occurrence,
    ) -> Result<Occurrence, ScheduleDomainError> {
        let current = match self.store.get_schedule(&occurrence.schedule_id).await? {
            Some(schedule) => schedule,
            None => return Ok(occurrence),
        };
        if current.revision != occurrence.schedule_revision {
            return Ok(occurrence);
        }
        // A reclaimed delivery follows its own recorded session. The
        // schedule supplies a default only for an unbound occurrence.
        if occurrence.target_snapshot == current.target
            || crate::types::target_materialized_session_id(&occurrence.target_snapshot).is_some()
        {
            return Ok(occurrence);
        }
        let mutator = occurrence
            .apply(crate::OccurrenceLifecycleInput::SyncTargetSnapshot {
                target_snapshot: current.target.clone(),
            })
            .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?;
        let commit = self
            .store
            .commit_occurrence_write(mutator.into_authorized_write())
            .await?;
        occurrence = Self::observe_effectless_occurrence_commit(commit)?;
        self.notify_mutation();
        Ok(occurrence)
    }

    /// Publish a materialization before submitting work to the new session.
    /// A lost claim must not submit. An already admitted reply uses
    /// `bind_returned_session` and the claim-checked receipt path instead.
    pub async fn bind_materialized_session_for_occurrence(
        &self,
        occurrence: &Occurrence,
        session_id: &SessionId,
    ) -> Result<(), ScheduleDomainError> {
        if !self
            .publish_materialization(
                occurrence,
                session_id,
                SessionBindingSource::BeforeAdmission,
            )
            .await?
        {
            return Err(ScheduleDomainError::DeliveryRepairDeferred {
                detail: "materialization no longer holds the original dispatch".into(),
            });
        }
        Ok(())
    }

    /// A reply can already have an admitted input. A lost claim prevents
    /// publication, but the driver must still present the original claim
    /// to the receipt authority for a possible late result.
    pub(crate) async fn bind_returned_session(
        &self,
        occurrence: &Occurrence,
        session_id: &SessionId,
    ) -> Result<(), ScheduleDomainError> {
        self.publish_materialization(occurrence, session_id, SessionBindingSource::DeliveryReply)
            .await
            .map(|_| ())
    }

    /// The schedule and every occurrence write share one transaction. A
    /// renewal can change the fingerprint. Rebuild from the current rows
    /// only under the same revision, attempt and token.
    async fn publish_materialization(
        &self,
        occurrence: &Occurrence,
        session_id: &SessionId,
        source: SessionBindingSource,
    ) -> Result<bool, ScheduleDomainError> {
        if occurrence.claim_token().is_none() || occurrence.phase != OccurrencePhase::Dispatching {
            return Ok(false);
        }
        let mut retries = AS_IT_IS_FURTHER_ATTEMPTS;
        loop {
            let Some(schedule) = self.store.get_schedule(&occurrence.schedule_id).await? else {
                return Ok(false);
            };
            let Some(current) = self.store.get_occurrence(&occurrence.occurrence_id).await? else {
                return Ok(false);
            };
            if schedule.revision != occurrence.schedule_revision
                || current.schedule_id != schedule.schedule_id
                || current.schedule_revision != schedule.revision
                || current.attempt_count != occurrence.attempt_count
                || current.claim_token() != occurrence.claim_token()
                || current.phase != occurrence.phase
            {
                return Ok(false);
            }

            let mut target = schedule.target.clone();
            let changed = target.bind_materialized_session(session_id);
            let Some(winner) = crate::types::target_materialized_session_id(&target) else {
                return Err(ScheduleDomainError::Internal(
                    "schedule cannot materialize a session".into(),
                ));
            };
            // An earlier fire can own the schedule default. Never submit
            // to a losing session. If an adapter already admitted there,
            // record that exact session only on its own dispatch.
            if source == SessionBindingSource::BeforeAdmission && winner != *session_id {
                return Ok(false);
            }

            let mut writes = Vec::new();
            let mut snapshot = current.target_snapshot.clone();
            let newly_bound = snapshot.bind_materialized_session(session_id);
            if !newly_bound
                && crate::types::target_materialized_session_id(&snapshot).as_ref()
                    != Some(session_id)
            {
                return Err(ScheduleDomainError::Internal(
                    "materialized session conflicts with the occurrence binding".into(),
                ));
            }
            let sync = current
                .apply(crate::OccurrenceLifecycleInput::SyncTargetSnapshot {
                    target_snapshot: snapshot,
                })
                .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?;
            // Include even an exact replay as a precondition when updating
            // other rows. Reclaim must fence publication to future fires too.
            writes.push(sync.into_authorized_write());
            for pending in self.pending_occurrences(&occurrence.schedule_id).await? {
                if pending.schedule_revision != schedule.revision
                    || pending.occurrence_id == occurrence.occurrence_id
                {
                    continue;
                }
                let mut snapshot = pending.target_snapshot.clone();
                if snapshot.bind_materialized_session(&winner) {
                    let sync = pending
                        .apply(crate::OccurrenceLifecycleInput::SyncTargetSnapshot {
                            target_snapshot: snapshot,
                        })
                        .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?;
                    writes.push(sync.into_authorized_write());
                }
            }
            if !changed && !newly_bound && writes.len() == 1 {
                return Ok(true);
            }
            let sync = Schedule::apply(
                Some(schedule),
                ScheduleLifecycleInput::SyncTargetSnapshot { target },
            )
            .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?;
            let expected = ExpectedScheduleTransition::from_mutator(&sync);
            match self
                .store
                .commit_schedule_mutation(sync.into_authorized_write(), writes)
                .await
            {
                Err(ScheduleStoreError::Concurrency(_)) if retries > 0 => retries -= 1,
                result => {
                    Self::observe_schedule_commit(result?, expected)?;
                    self.notify_mutation();
                    return Ok(true);
                }
            }
        }
    }

    /// Record the session a dispatching occurrence materialized: its own
    /// target snapshot with exactly `materialized_session_id` bound. Generated
    /// occurrence authority accepts this once, while the occurrence is still
    /// unbound (a replay of the same binding is a no-op here), and refuses a
    /// rebinding; building the snapshot from the occurrence's own target means
    /// a dispatch never retargets.
    pub async fn record_dispatch_materialization(
        &self,
        occurrence: Occurrence,
        materialized_session_id: &SessionId,
    ) -> Result<Occurrence, ScheduleDomainError> {
        occurrence
            .validate_machine_projection()
            .map_err(ScheduleDomainError::Internal)?;
        if occurrence.phase != OccurrencePhase::Dispatching || occurrence.claim_token().is_none() {
            return Err(ScheduleDomainError::DeliveryRepairDeferred {
                detail: "recording a materialization requires a claimed dispatch".into(),
            });
        }
        if crate::types::target_materialized_session_id(&occurrence.target_snapshot).as_ref()
            == Some(materialized_session_id)
        {
            return Ok(occurrence);
        }
        let mut target_snapshot = occurrence.target_snapshot.clone();
        if !target_snapshot.bind_materialized_session(materialized_session_id) {
            return Err(ScheduleDomainError::Internal(format!(
                "occurrence {} cannot record materialized session {materialized_session_id}: \
                 its target is not an unbound materialize-on-demand session",
                occurrence.occurrence_id
            )));
        }
        let mutator = occurrence
            .apply(crate::OccurrenceLifecycleInput::SyncTargetSnapshot { target_snapshot })
            .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?;
        let commit = self
            .store
            .commit_occurrence_write(mutator.into_authorized_write())
            .await?;
        let occurrence = Self::observe_effectless_occurrence_commit(commit)?;
        self.notify_mutation();
        Ok(occurrence)
    }

    async fn plan_schedule_occurrences(
        &self,
        schedule: &Schedule,
        store_now_utc: chrono::DateTime<Utc>,
    ) -> Result<PlannedScheduleOccurrences, ScheduleDomainError> {
        let existing = self.pending_occurrences(&schedule.schedule_id).await?;
        self.plan_schedule_occurrences_over(schedule, store_now_utc, &existing)
            .await
    }

    /// The schedule's pending occurrences, which the planner plans from.
    async fn pending_occurrences(
        &self,
        schedule_id: &ScheduleId,
    ) -> Result<Vec<Occurrence>, ScheduleDomainError> {
        self.list_occurrences_matching(
            schedule_id,
            OccurrenceFilter {
                phase: Some(OccurrencePhase::Pending),
                ..Default::default()
            },
        )
        .await
    }

    /// The plan for `schedule` over pending occurrences its caller already
    /// read (`existing`): [`Self::plan_schedule_occurrences`] without that
    /// read.
    async fn plan_schedule_occurrences_over(
        &self,
        schedule: &Schedule,
        store_now_utc: chrono::DateTime<Utc>,
        existing: &[Occurrence],
    ) -> Result<PlannedScheduleOccurrences, ScheduleDomainError> {
        let fired_earlier = self
            .due_times_fired_by_earlier_revisions(schedule, store_now_utc, existing)
            .await?;
        self.plan_schedule_occurrences_from_snapshot_skipping(
            schedule,
            store_now_utc,
            existing,
            &fired_earlier,
        )
    }

    /// The due times a plan of `schedule` must leave out because an earlier
    /// revision already fired them: the due times, from the start of the
    /// plan's walk on, at which an occurrence of an earlier revision of the
    /// schedule had a delivery started. A lease lapse can clear the
    /// occurrence's dispatch timestamp, so consult the receipt history
    /// for earlier attempts too, including those on superseded rows.
    ///
    /// A revise clears the planning cursor, so the new revision's walks start
    /// behind due times the old revision held. Any recorded dispatch start
    /// excludes a due time, even if admission was never confirmed. A claim
    /// with no dispatch on any attempt still permits a replacement.
    ///
    /// The store is read in two situations, for an active schedule:
    ///
    /// 1. The revision has planned nothing ([`newest_planned_due_utc`] of
    ///    `existing` is `None`): the walk starts at its fallback, one minute
    ///    before `store_now_utc`, and the read starts there.
    /// 2. The revision has planned, its walk's start (the newest planned due
    ///    time) is before `store_now_utc`, and the schedule was revised (its
    ///    revision is above [`FIRST_SCHEDULE_REVISION`]): the read starts at
    ///    the walk's start. The new revision's first plan stops where its
    ///    horizon is full, which can be short of a due time the old revision
    ///    fired; the walks that follow reach it from here.
    ///
    /// Any other plan answers the empty set without a read: a schedule that
    /// was never revised has no earlier revision, and once the walk's start
    /// is at or ahead of `store_now_utc` no fired due time lies ahead of it.
    /// That last holds while the store's clock does not go back: a delivery
    /// starts only for an occurrence that is due by that clock.
    ///
    /// So, once a revision has planned, the read's cost falls only on the
    /// refills of revised schedules whose walk starts in the past. That is
    /// not only the stretch after a revise. A revised schedule that plans
    /// one occurrence at a time is refilled when its one planned occurrence
    /// has come due, so every such refill's walk starts in the past: one
    /// more list read per refill, for the life of the schedule. Each read is
    /// bounded from below by its due time: a schedule's history before the
    /// walk's start is not read.
    async fn due_times_fired_by_earlier_revisions(
        &self,
        schedule: &Schedule,
        store_now_utc: chrono::DateTime<Utc>,
        existing: &[Occurrence],
    ) -> Result<BTreeSet<chrono::DateTime<Utc>>, ScheduleDomainError> {
        if schedule.phase != SchedulePhase::Active {
            return Ok(BTreeSet::new());
        }
        let read_from_utc = match newest_planned_due_utc(schedule, existing) {
            None => store_now_utc - Duration::minutes(1),
            Some(walk_start_utc)
                if walk_start_utc < store_now_utc
                    && schedule.revision > FIRST_SCHEDULE_REVISION =>
            {
                walk_start_utc
            }
            Some(_) => return Ok(BTreeSet::new()),
        };
        let from_the_walk_start = self
            .list_occurrences_matching(
                &schedule.schedule_id,
                OccurrenceFilter {
                    include_terminal: true,
                    due_after_utc: Some(read_from_utc),
                    ..OccurrenceFilter::default()
                },
            )
            .await?;
        let mut fired = BTreeSet::new();
        for occurrence in from_the_walk_start {
            let evidence = if occurrence.needs_dispatch_history(schedule.revision) {
                self.store.admission_evidence(&occurrence).await?
            } else {
                crate::AdmissionEvidence::None
            };
            if occurrence.fired_before_revision(schedule.revision, evidence) {
                fired.insert(occurrence.due_at_utc);
            }
        }
        Ok(fired)
    }

    /// The plan from a snapshot alone, with no due time of an earlier
    /// revision to leave out. The planners pass that set
    /// ([`Self::plan_schedule_occurrences_from_snapshot_skipping`]); this
    /// form is what this module's rows of the walk call.
    #[cfg(test)]
    fn plan_schedule_occurrences_from_snapshot(
        &self,
        schedule: &Schedule,
        store_now_utc: chrono::DateTime<Utc>,
        existing: &[Occurrence],
    ) -> Result<PlannedScheduleOccurrences, ScheduleDomainError> {
        self.plan_schedule_occurrences_from_snapshot_skipping(
            schedule,
            store_now_utc,
            existing,
            &BTreeSet::new(),
        )
    }

    /// The walk: the occurrences to plan for `schedule` from a snapshot of
    /// what its revision holds (`existing`). It leaves out the due times
    /// `existing` holds and the due times in `fired_earlier`, which an
    /// earlier revision of the schedule already fired
    /// ([`Self::due_times_fired_by_earlier_revisions`]).
    fn plan_schedule_occurrences_from_snapshot_skipping(
        &self,
        schedule: &Schedule,
        store_now_utc: chrono::DateTime<Utc>,
        existing: &[Occurrence],
        fired_earlier: &BTreeSet<chrono::DateTime<Utc>>,
    ) -> Result<PlannedScheduleOccurrences, ScheduleDomainError> {
        // An ended schedule plans nothing and has no next refill: nothing
        // more is coming under the definition it has.
        if schedule.phase != SchedulePhase::Active || schedule.ended().is_some() {
            return Ok(PlannedScheduleOccurrences::default());
        }
        let Some(expires_at_utc) = schedule.expires_at_utc() else {
            return self.plan_within(schedule, store_now_utc, existing, fired_earlier, None);
        };
        // The expiry bounds DUE TIMES: no due time after it is ever
        // planned, and one at or before it is planned as any other, also
        // after the expiry has passed (it then fires or misfires as the
        // misfire policy says).
        let mut planned = self.plan_within(
            schedule,
            store_now_utc,
            existing,
            fired_earlier,
            Some(expires_at_utc),
        )?;
        if expires_at_utc > store_now_utc {
            // The expiry is ahead: the schedule is looked at again no later
            // than the expiry, so that its end is recorded then even if no
            // occurrence leaves before.
            planned.next_refill_at_utc = Some(
                planned
                    .next_refill_at_utc
                    .map_or(expires_at_utc, |next| next.min(expires_at_utc)),
            );
            return Ok(planned);
        }
        // The expiry has passed. The schedule ends once no due time at or
        // before the expiry is left to plan: nothing was planned now and
        // the next unfired due time after the newest planned one lies
        // past the expiry, or there is none. The newest planned one is the
        // later of the newest pending occurrence and the planning cursor,
        // as for the walk: counted from an older pending occurrence, the
        // next due time would be one that already has an occurrence.
        if planned.occurrences.is_empty() {
            let more_to_plan = match newest_planned_due_utc(schedule, existing) {
                Some(planned_through_utc) => {
                    next_due_to_plan(schedule, planned_through_utc, fired_earlier)?
                        .is_some_and(|next_due| next_due <= expires_at_utc)
                }
                None => false,
            };
            if !more_to_plan {
                // The refill that reads this records the end. A write that
                // finds it (a create or an update whose expiry is already
                // past and leaves nothing to plan) asks for that refill at
                // once.
                planned.expiry_passed = true;
                planned.trigger_exhausted_nothing_pending = false;
                planned.next_refill_at_utc = Some(store_now_utc);
            }
        }
        Ok(planned)
    }

    /// Plan the schedule's horizon. `expires_at_utc` is the schedule's
    /// expiry where it is still ahead: no due time after it is planned.
    /// A due time in `fired_earlier`, which an earlier revision of the
    /// schedule already fired, is left out as one `existing` holds is.
    fn plan_within(
        &self,
        schedule: &Schedule,
        store_now_utc: chrono::DateTime<Utc>,
        existing: &[Occurrence],
        fired_earlier: &BTreeSet<chrono::DateTime<Utc>>,
        expires_at_utc: Option<chrono::DateTime<Utc>>,
    ) -> Result<PlannedScheduleOccurrences, ScheduleDomainError> {
        let horizon_duration = Duration::days(i64::from(schedule.config.planning_horizon_days));
        let horizon_end_utc = store_now_utc + horizon_duration;
        let horizon_end_utc =
            expires_at_utc.map_or(horizon_end_utc, |expiry| expiry.min(horizon_end_utc));
        let existing_due: BTreeSet<_> = existing
            .iter()
            .filter(|occurrence| occurrence.schedule_revision == schedule.revision)
            .map(|occurrence| occurrence.due_at_utc)
            .collect();

        // The walk starts after the newest due time that was planned
        // (`newest_planned_due_utc`): a walk from an older pending
        // occurrence would plan due times that already have an occurrence.
        let cursor = newest_planned_due_utc(schedule, existing)
            .unwrap_or_else(|| store_now_utc - Duration::minutes(1));

        // Latest wins among overdue occurrences (a choice of the catch-up
        // policy). Planning walks forward from its cursor and stops at the
        // horizon, so after a long outage it would plan the missed due times
        // batch by batch and each batch would fire its own newest. Under the
        // choice it resumes at the newest due time that has passed, inside
        // the catch-up window, and a pending occurrence that already has a
        // later passed due time holds no place in the horizon: the planner is
        // never blocked behind occurrences the claim scan is about to end.
        // With an expiry, a due time counts as passed only up to it.
        let passed_until_utc =
            expires_at_utc.map_or(store_now_utc, |expiry| expiry.min(store_now_utc));
        let latest_only = LatestOnlyPlanning::read(schedule, existing, cursor, passed_until_utc)?;
        // What a full horizon counts its next planning time from: the newest
        // due time that was planned. That is the walk's own start, the later
        // of the newest pending occurrence and the recorded planning cursor,
        // before the newest-only choice moves the walk: counting from an
        // older pending occurrence would name a time already passed.
        let planned_through_utc = cursor;
        let cursor = latest_only.resume_cursor(cursor);

        let future_pending_count = existing
            .iter()
            .filter(|occurrence| {
                occurrence.schedule_revision == schedule.revision
                    && occurrence.due_at_utc <= horizon_end_utc
                    && occurrence.phase == OccurrencePhase::Pending
                    && !latest_only.is_stale(occurrence.due_at_utc)
            })
            .count();

        let desired_count =
            usize::try_from(schedule.config.planning_horizon_occurrences).unwrap_or(usize::MAX);
        if desired_count == 0 {
            return Ok(PlannedScheduleOccurrences::default());
        }
        if future_pending_count >= desired_count {
            return Ok(PlannedScheduleOccurrences {
                next_refill_at_utc: latest_only.refill_when_full(
                    schedule,
                    planned_through_utc,
                    fired_earlier,
                )?,
                ..PlannedScheduleOccurrences::default()
            });
        }

        let remaining = desired_count.saturating_sub(future_pending_count);

        let due_times = occurrences_for_horizon(
            &schedule.trigger,
            Some(cursor),
            horizon_end_utc,
            remaining
                .saturating_add(existing_due.len())
                .saturating_add(fired_earlier.len()),
        )?;

        let mut planned = Vec::new();
        let mut next_occurrence_ordinal = schedule.next_occurrence_ordinal;
        for due_at_utc in due_times {
            if existing_due.contains(&due_at_utc) {
                continue;
            }
            if fired_earlier.contains(&due_at_utc) {
                continue;
            }
            let occurrence = Occurrence::planned_write_standing_for(
                schedule,
                next_occurrence_ordinal,
                due_at_utc,
                latest_only.stands_for(due_at_utc),
            )
            .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?;
            next_occurrence_ordinal = next_occurrence_ordinal.next();
            planned.push(occurrence);
            if planned.len() >= remaining {
                break;
            }
        }

        let pending_after_plan = future_pending_count.saturating_add(planned.len());
        let mut trigger_exhausted_nothing_pending = false;
        let next_refill_at_utc = if pending_after_plan >= desired_count {
            let newest_planned_utc = planned
                .last()
                .map(|write| write.occurrence().due_at_utc)
                .unwrap_or(planned_through_utc);
            latest_only.refill_when_full(schedule, newest_planned_utc, fired_earlier)?
        } else {
            let next_cursor = planned
                .last()
                .map(|write| write.occurrence().due_at_utc)
                .unwrap_or(cursor);
            match next_due_to_plan(schedule, next_cursor, fired_earlier)? {
                // The next due time lies past the expiry: it is never
                // planned, so nothing asks to come back for it. The caller
                // comes back at the expiry.
                Some(next_due) if expires_at_utc.is_some_and(|expiry| next_due > expiry) => None,
                Some(next_due) => Some((next_due - horizon_duration).max(store_now_utc)),
                // The trigger yields no due time after the last one planned
                // or already there: it is used up. The schedule is not
                // spent while an occurrence is still on its way, so the
                // planner asks to be called again: not before that last due
                // time, and a recheck delay from now when it has passed.
                None => {
                    trigger_exhausted_nothing_pending = planned.is_empty()
                        && !existing.iter().any(|occurrence| {
                            occurrence.schedule_revision == schedule.revision
                                && occurrence.phase == OccurrencePhase::Pending
                        });
                    Some(
                        next_cursor
                            .max(store_now_utc + Duration::seconds(SPENT_RECHECK_DELAY_SECONDS)),
                    )
                }
            }
        };

        if !planned.is_empty() {
            let Some(planning_cursor_utc) =
                planned.last().map(|write| write.occurrence().due_at_utc)
            else {
                return Ok(PlannedScheduleOccurrences {
                    occurrences: planned,
                    schedule_mutator: None,
                    next_refill_at_utc,
                    trigger_exhausted_nothing_pending,
                    expiry_passed: false,
                });
            };
            let mutator = Schedule::apply(
                Some(schedule.clone()),
                ScheduleLifecycleInput::RecordPlanningWindow {
                    planning_cursor_utc,
                    next_occurrence_ordinal,
                },
            )
            .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?;
            return Ok(PlannedScheduleOccurrences {
                occurrences: planned,
                schedule_mutator: Some(mutator),
                next_refill_at_utc,
                trigger_exhausted_nothing_pending,
                expiry_passed: false,
            });
        }

        Ok(PlannedScheduleOccurrences {
            occurrences: planned,
            schedule_mutator: None,
            next_refill_at_utc,
            trigger_exhausted_nothing_pending,
            expiry_passed: false,
        })
    }
}

/// How long the planner waits before it looks again at a schedule whose
/// trigger is used up while an occurrence of it is still Pending past its
/// due time or in flight. The schedule ends as spent on the first look that
/// finds every occurrence terminal, so this bounds how long after its last
/// occurrence ended a schedule can still read as not ended.
const SPENT_RECHECK_DELAY_SECONDS: i64 = 30;

#[derive(Default)]
struct PlannedScheduleOccurrences {
    occurrences: Vec<AuthorizedOccurrenceWrite>,
    schedule_mutator: Option<ScheduleLifecycleMutator>,
    next_refill_at_utc: Option<chrono::DateTime<Utc>>,
    /// The schedule's trigger yields no further due time, nothing was
    /// planned, and no occurrence of its revision is Pending. Whether one
    /// is still in flight is the caller's read: with none, the schedule is
    /// spent.
    trigger_exhausted_nothing_pending: bool,
    /// The schedule's expiry is at or before the store's time: nothing was
    /// planned, and the refill that reads this ends the schedule as
    /// expired.
    expiry_passed: bool,
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;
    use crate::OccurrenceLifecycleInput;
    use crate::types::{
        DeliveryReceipt, HelperOptionsSpec, IntervalTriggerSpec, MisfirePolicy, MobTargetBinding,
        OccurrenceId, ResolvedSpawnSnapshot, ScheduleSpawnTooling, ScheduledSessionAction,
        SessionMaterializationSpec, SessionTargetBinding, TargetBinding, TriggerSpec,
    };
    use crate::{MemoryScheduleStore, OverlapPolicy};
    use chrono::{Duration, TimeZone};
    use meerkat_core::{ContentInput, ToolNameSet};
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use uuid::Uuid;

    struct AtomicMutationProbeStore {
        inner: Arc<dyn ScheduleStore>,
        rewrite_read: Option<fn(&mut [Occurrence])>,
        substitute_schedule_id: Option<ScheduleId>,
        schedule_reads: AtomicUsize,
        atomic_calls: AtomicUsize,
        standalone_schedule_commits: AtomicUsize,
        /// Every schedule a write handed this store, in order.
        written_schedules: std::sync::Mutex<Vec<Schedule>>,
    }

    impl AtomicMutationProbeStore {
        fn new() -> Self {
            Self {
                inner: Arc::new(MemoryScheduleStore::new()),
                rewrite_read: None,
                substitute_schedule_id: None,
                schedule_reads: AtomicUsize::new(0),
                atomic_calls: AtomicUsize::new(0),
                standalone_schedule_commits: AtomicUsize::new(0),
                written_schedules: std::sync::Mutex::new(Vec::new()),
            }
        }

        fn note_written(&self, write: &crate::AuthorizedScheduleWrite) {
            self.written_schedules
                .lock()
                .expect("the probe's list is not poisoned")
                .push(write.schedule().clone());
        }

        /// The schedules of every write of `schedule_id`, in order.
        fn written(&self, schedule_id: &ScheduleId) -> Vec<Schedule> {
            self.written_schedules
                .lock()
                .expect("the probe's list is not poisoned")
                .iter()
                .filter(|schedule| &schedule.schedule_id == schedule_id)
                .cloned()
                .collect()
        }
    }

    #[async_trait::async_trait]
    impl ScheduleStore for AtomicMutationProbeStore {
        fn kind(&self) -> crate::ScheduleStoreKind {
            self.inner.kind()
        }

        fn wake_mode(&self) -> crate::ScheduleStoreWakeMode {
            self.inner.wake_mode()
        }

        async fn wait_for_durable_wake(&self) -> Result<(), ScheduleStoreError> {
            self.inner.wait_for_durable_wake().await
        }

        async fn get_store_time_utc(&self) -> Result<chrono::DateTime<Utc>, ScheduleStoreError> {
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
            self.standalone_schedule_commits
                .fetch_add(1, Ordering::SeqCst);
            self.note_written(&write);
            self.inner.commit_schedule_write(write).await
        }

        async fn get_schedule(
            &self,
            schedule_id: &ScheduleId,
        ) -> Result<Option<Schedule>, ScheduleStoreError> {
            self.schedule_reads.fetch_add(1, Ordering::SeqCst);
            let schedule_id = self.substitute_schedule_id.as_ref().unwrap_or(schedule_id);
            self.inner.get_schedule(schedule_id).await
        }

        async fn list_schedules(
            &self,
            filter: ScheduleFilter,
        ) -> Result<Vec<Schedule>, ScheduleStoreError> {
            self.inner.list_schedules(filter).await
        }

        async fn commit_occurrence_write(
            &self,
            write: AuthorizedOccurrenceWrite,
        ) -> Result<crate::OccurrenceTransitionCommit, ScheduleStoreError> {
            self.inner.commit_occurrence_write(write).await
        }

        async fn commit_occurrence_writes(
            &self,
            writes: Vec<AuthorizedOccurrenceWrite>,
        ) -> Result<Vec<crate::OccurrenceTransitionCommit>, ScheduleStoreError> {
            self.inner.commit_occurrence_writes(writes).await
        }

        async fn commit_schedule_mutation(
            &self,
            schedule: crate::AuthorizedScheduleWrite,
            occurrences: Vec<AuthorizedOccurrenceWrite>,
        ) -> Result<crate::ScheduleMutationCommit, ScheduleStoreError> {
            self.atomic_calls.fetch_add(1, Ordering::SeqCst);
            self.note_written(&schedule);
            self.inner
                .commit_schedule_mutation(schedule, occurrences)
                .await
        }

        async fn commit_schedule_refill(
            &self,
            schedule: crate::AuthorizedScheduleWrite,
            occurrences: Vec<AuthorizedOccurrenceWrite>,
            next_refill_at_utc: Option<chrono::DateTime<Utc>>,
        ) -> Result<crate::ScheduleMutationCommit, ScheduleStoreError> {
            self.atomic_calls.fetch_add(1, Ordering::SeqCst);
            self.note_written(&schedule);
            self.inner
                .commit_schedule_refill(schedule, occurrences, next_refill_at_utc)
                .await
        }

        async fn record_refill_deadline_if_current(
            &self,
            schedule_id: &ScheduleId,
            expected_revision: crate::ScheduleRevision,
            expected_refill_at_utc: chrono::DateTime<Utc>,
            next_refill_at_utc: Option<chrono::DateTime<Utc>>,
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
            occurrence_id: &OccurrenceId,
        ) -> Result<Option<Occurrence>, ScheduleStoreError> {
            let mut row = self.inner.get_occurrence(occurrence_id).await?;
            if let Some(rewrite) = self.rewrite_read {
                rewrite(row.as_mut_slice());
            }
            Ok(row)
        }

        async fn list_occurrences(
            &self,
            filter: OccurrenceFilter,
        ) -> Result<Vec<Occurrence>, ScheduleStoreError> {
            let mut rows = self.inner.list_occurrences(filter).await?;
            if let Some(rewrite) = self.rewrite_read {
                rewrite(&mut rows);
            }
            Ok(rows)
        }

        async fn list_receipts(
            &self,
            occurrence_id: &OccurrenceId,
        ) -> Result<Vec<DeliveryReceipt>, ScheduleStoreError> {
            self.inner.list_receipts(occurrence_id).await
        }

        async fn claim_due_occurrences(
            &self,
            lease: &crate::ScheduleExecutorLease,
            request: crate::ClaimDueRequest,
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
            occurrence_id: &OccurrenceId,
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
            occurrence_id: &OccurrenceId,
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

    /// A mob-member schedule identity in the exact wire form minted by the
    /// meerkat facade's `mob_member_schedule_identity`.
    const MOB_MEMBER_FIXTURE_IDENTITY: &str = r#"mob_member:{"schema":"meerkat.schedule.mob_member_identity.v2","mob_id":"ops","member":"watcher"}"#;

    fn identity_create_request(
        identity: &str,
        action: ScheduledSessionAction,
    ) -> CreateScheduleRequest {
        CreateScheduleRequest {
            name: Some("identity-target".into()),
            description: None,
            trigger: TriggerSpec::Once {
                due_at_utc: Utc::now() + Duration::days(1),
            },
            target: TargetBinding::identity(crate::IdentityTargetBinding::resumable(
                identity, action,
            )),
            misfire_policy: MisfirePolicy::Skip,
            overlap_policy: OverlapPolicy::SkipIfRunning,
            missing_target_policy: crate::MissingTargetPolicy::MarkMisfired,
            labels: BTreeMap::new(),
            planning_horizon_days: Some(1),
            planning_horizon_occurrences: Some(1),
        }
    }

    fn plain_prompt_action() -> ScheduledSessionAction {
        ScheduledSessionAction::Prompt {
            prompt: ContentInput::Text("member check-in".into()),
            system_prompt: None,
            render_metadata: None,
            skill_refs: Vec::new(),
            additional_instructions: Vec::new(),
        }
    }

    /// A schedule follows its target through the service. `pause_for_target`
    /// pauses an Active schedule and marks the pause as its target's, and
    /// leaves a schedule somebody paused by name as it is; `resume_for_target`
    /// resumes exactly the first kind. Each call says whether it changed
    /// the schedule; one that has nothing to do writes nothing. The mark
    /// is in the stored machine state only while it is true, and survives
    /// a reload.
    #[tokio::test]
    async fn a_schedule_follows_its_target_and_keeps_a_pause_asked_by_name() {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::new()));
        let mut ids = Vec::new();
        for _ in 0..2 {
            let created = service
                .create(identity_create_request(
                    MOB_MEMBER_FIXTURE_IDENTITY,
                    plain_prompt_action(),
                ))
                .await
                .expect("a schedule is created");
            ids.push(created.schedule_id);
        }
        let (follows, by_name) = (&ids[0], &ids[1]);
        service.pause(by_name).await.expect("a pause by name");
        // Every write of the service is counted: a call that changes
        // nothing must not move the count.
        let writes = service.subscribe_mutations();
        let written = || *writes.borrow();

        let before = written();
        let (paused, changed) = service.pause_for_target(follows).await.expect("paused");
        assert!(changed);
        assert_eq!(paused.phase, SchedulePhase::Paused);
        assert!(paused.paused_for_target());
        assert_eq!(written(), before + 1);
        let (left, changed) = service.pause_for_target(by_name).await.expect("left");
        assert!(!changed);
        assert_eq!(left.phase, SchedulePhase::Paused);
        assert!(!left.paused_for_target());
        assert_eq!(
            written(),
            before + 1,
            "a pause by name is left: nothing written"
        );

        // The mark is the stored machine state's: a stored schedule that
        // is read back says the same, and one without it is written as
        // before this field.
        let stored = serde_json::to_value(service.get(follows).await.expect("read")).expect("json");
        assert_eq!(stored["machine_state"]["paused_for_target"], true);
        let reloaded: Schedule = serde_json::from_value(stored).expect("a stored schedule loads");
        assert!(reloaded.paused_for_target());
        let plain = serde_json::to_value(service.get(by_name).await.expect("read")).expect("json");
        assert!(plain["machine_state"].get("paused_for_target").is_none());

        // Sent again, the call changes nothing and writes nothing.
        let kept = service.get(follows).await.expect("read");
        let (again, changed) = service.pause_for_target(follows).await.expect("again");
        assert!(!changed);
        assert_eq!(again, kept);
        assert_eq!(written(), before + 1);

        let (resumed, changed) = service.resume_for_target(follows).await.expect("resumed");
        assert!(changed);
        assert_eq!(resumed.phase, SchedulePhase::Active);
        assert!(!resumed.paused_for_target());
        assert_eq!(written(), before + 2);
        let (kept, changed) = service.resume_for_target(by_name).await.expect("kept");
        assert!(!changed);
        assert_eq!(kept.phase, SchedulePhase::Paused, "a pause by name stays");
        let (active, changed) = service.resume_for_target(follows).await.expect("active");
        assert!(!changed);
        assert_eq!(active.phase, SchedulePhase::Active);
        assert_eq!(written(), before + 2, "nothing to resume: nothing written");

        // A resume by name of a schedule paused for its target takes it
        // over: it is Active, and no longer the target's.
        service.pause_for_target(follows).await.expect("paused");
        let taken = service.resume(follows).await.expect("resumed by name");
        assert_eq!(taken.phase, SchedulePhase::Active);
        assert!(!taken.paused_for_target());

        // A deleted schedule follows no target.
        service.delete(follows).await.expect("deleted");
        let before = written();
        let (deleted, changed) = service.pause_for_target(follows).await.expect("left");
        assert!(!changed);
        assert_eq!(deleted.phase, SchedulePhase::Deleted);
        let (deleted, changed) = service.resume_for_target(follows).await.expect("left");
        assert!(!changed);
        assert_eq!(deleted.phase, SchedulePhase::Deleted);
        assert_eq!(written(), before);
    }

    fn changed_member_target() -> TargetBinding {
        identity_create_request(
            &MOB_MEMBER_FIXTURE_IDENTITY.replace("watcher", "planner"),
            plain_prompt_action(),
        )
        .target
    }

    #[tokio::test]
    async fn a_different_schedule_with_the_same_target_is_refused_without_writes_or_retries()
    -> Result<(), ScheduleDomainError> {
        let mut probe = AtomicMutationProbeStore::new();
        let base = ScheduleService::new(Arc::clone(&probe.inner));
        let request =
            || identity_create_request(MOB_MEMBER_FIXTURE_IDENTITY, plain_prompt_action());
        let selected = base.create(request()).await?;
        let other = base.create(request()).await?;
        assert_ne!(selected.schedule_id, other.schedule_id);
        assert_eq!(selected.target, other.target);
        assert_eq!(selected.config.labels, other.config.labels);

        probe.substitute_schedule_id = Some(other.schedule_id.clone());
        let probe = Arc::new(probe);
        let service = ScheduleService::new(probe.clone());
        for result in [
            service.get(&selected.schedule_id).await,
            service
                .selected_by_target(&selected)
                .pause_for_target()
                .await
                .map(|(schedule, _)| schedule),
        ] {
            assert!(matches!(
                result,
                Err(ScheduleDomainError::Store(ScheduleStoreError::Internal(_)))
            ));
        }
        assert_eq!(probe.schedule_reads.load(Ordering::SeqCst), 2);
        assert!(probe.written(&selected.schedule_id).is_empty());
        assert!(probe.written(&other.schedule_id).is_empty());
        assert_eq!(base.get(&selected.schedule_id).await?, selected);
        assert_eq!(base.get(&other.schedule_id).await?, other);
        Ok(())
    }

    #[tokio::test]
    async fn a_target_follow_rechecks_selection_but_tolerates_a_rename() {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::new()));
        let observed = service
            .create(identity_create_request(
                MOB_MEMBER_FIXTURE_IDENTITY,
                plain_prompt_action(),
            ))
            .await
            .expect("schedule");
        let id = &observed.schedule_id;
        service
            .update(
                id,
                UpdateScheduleRequest {
                    name: Some("new name".into()),
                    ..UpdateScheduleRequest::default()
                },
            )
            .await
            .expect("rename");
        let (paused, changed) = service
            .selected_by_target(&observed)
            .pause_for_target()
            .await
            .expect("pause");
        assert!(changed);
        assert!(paused.paused_for_target());
        assert_eq!(paused.config.name.as_deref(), Some("new name"));
        let moved = service
            .update(
                id,
                UpdateScheduleRequest {
                    target: Some(changed_member_target()),
                    ..UpdateScheduleRequest::default()
                },
            )
            .await
            .expect("move to another member");
        for attempt in [
            service
                .selected_by_target(&observed)
                .pause_for_target()
                .await
                .map(|p| p.0),
            service
                .selected_by_target(&paused)
                .resume_for_target()
                .await
                .map(|p| p.0),
            service.selected_by_target(&paused).delete().await,
        ] {
            assert!(matches!(
                attempt,
                Err(ScheduleDomainError::Store(ScheduleStoreError::Concurrency(
                    _
                )))
            ));
        }
        assert_eq!(service.get(id).await.expect("unchanged"), moved);
        let ended = service
            .selected_by_target(&moved)
            .delete()
            .await
            .expect("fresh selection");
        assert_eq!(ended.phase, SchedulePhase::Deleted);
    }

    #[tokio::test]
    async fn selections_check_the_observed_labels_and_state_before_runner_writes() {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::new()));
        let created = service
            .create(identity_create_request(
                MOB_MEMBER_FIXTURE_IDENTITY,
                plain_prompt_action(),
            ))
            .await
            .expect("schedule");
        let id = &created.schedule_id;
        let paused = service.pause(id).await.expect("pause");
        let by_target = service.selected_by_target(&paused);
        let as_read = service.as_observed(&paused);
        let changed = service
            .update(
                id,
                UpdateScheduleRequest {
                    labels: Some(std::collections::BTreeMap::from([(
                        "kind".into(),
                        "other".into(),
                    )])),
                    ..UpdateScheduleRequest::default()
                },
            )
            .await
            .expect("change labels");
        let request = UpdateScheduleRequest {
            name: Some("retimed".into()),
            ..UpdateScheduleRequest::default()
        };
        for result in [
            by_target.delete().await,
            by_target.resume_for_target().await.map(|p| p.0),
            as_read.resume().await,
            as_read.update(request.clone()).await,
            as_read.update_and_resume(request.clone()).await,
            as_read.delete().await,
        ] {
            assert!(matches!(
                result,
                Err(ScheduleDomainError::Store(ScheduleStoreError::Concurrency(
                    _
                )))
            ));
        }
        assert_eq!(service.get(id).await.expect("unchanged"), changed);
        let resumed = service
            .as_observed(&changed)
            .update_and_resume(request)
            .await
            .expect("fresh selection");
        assert_eq!(resumed.phase, SchedulePhase::Active);
        assert_eq!(resumed.config.name.as_deref(), Some("retimed"));
    }

    #[tokio::test]
    async fn a_target_move_during_commit_stops_the_automatic_retry() {
        let store = Arc::new(MemoryScheduleStore::new());
        let service = &ScheduleService::new(store.clone());
        let other = &ScheduleService::new(store);
        let observed = service
            .create(identity_create_request(
                MOB_MEMBER_FIXTURE_IDENTITY,
                plain_prompt_action(),
            ))
            .await
            .expect("schedule");
        let attempts = AtomicUsize::new(0);
        // Interleave a second service between the first read and a real
        // store commit. A retry must check the new target before writing.
        let result = service
            .act_on_the_schedule_as_it_is(
                ScheduleSelection::ForTarget(&observed),
                "pause for target",
                AttemptReads::TheSchedule,
                |read| {
                    let first = attempts.fetch_add(1, Ordering::SeqCst) == 0;
                    async move {
                        if first {
                            other
                                .update(
                                    &read.schedule.schedule_id,
                                    UpdateScheduleRequest {
                                        target: Some(changed_member_target()),
                                        ..UpdateScheduleRequest::default()
                                    },
                                )
                                .await?;
                        }
                        service.pause_for_target_once(read.schedule).await
                    }
                },
            )
            .await;
        assert!(matches!(
            result,
            Err(ScheduleDomainError::Store(ScheduleStoreError::Concurrency(
                _
            )))
        ));
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
        let current = service.get(&observed.schedule_id).await.expect("schedule");
        assert_eq!(current.target, changed_member_target());
        assert_eq!(current.phase, SchedulePhase::Active);
    }

    /// A resume for the target plans the schedule's occurrences, as a
    /// resume by name does. A schedule revised while it is paused has no
    /// planned occurrence (a paused schedule plans none), so the resume is
    /// what plans them: the two resumes leave the same planning state.
    #[tokio::test]
    async fn a_resume_for_the_target_plans_occurrences_as_a_resume_by_name_does() {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::new()));
        let later = TriggerSpec::Once {
            due_at_utc: Utc::now() + Duration::hours(12),
        };
        let mut planned = Vec::new();
        for for_target in [true, false] {
            let id = service
                .create(identity_create_request(
                    MOB_MEMBER_FIXTURE_IDENTITY,
                    plain_prompt_action(),
                ))
                .await
                .expect("a schedule is created")
                .schedule_id;
            if for_target {
                service.pause_for_target(&id).await.expect("paused");
            } else {
                service.pause(&id).await.expect("paused");
            }
            let revised = service
                .update(
                    &id,
                    UpdateScheduleRequest {
                        trigger: Some(later.clone()),
                        ..UpdateScheduleRequest::default()
                    },
                )
                .await
                .expect("revised while paused");
            assert_eq!(revised.phase, SchedulePhase::Paused);
            assert_eq!(
                revised.paused_for_target(),
                for_target,
                "the target is the same"
            );
            assert_eq!(
                revised.planning_cursor_utc, None,
                "a paused schedule plans none"
            );
            let resumed = if for_target {
                service.resume_for_target(&id).await.expect("resumed").0
            } else {
                service.resume(&id).await.expect("resumed")
            };
            assert_eq!(resumed.phase, SchedulePhase::Active);
            let pending = service
                .list_occurrences(&id)
                .await
                .expect("occurrences")
                .into_iter()
                .filter(|occurrence| occurrence.phase == crate::OccurrencePhase::Pending)
                .count();
            planned.push((resumed.planning_cursor_utc.is_some(), pending));
        }
        assert_eq!(planned[0], planned[1], "for the target, then by name");
        assert!(planned[0].0, "the resume planned the schedule: {planned:?}");
        assert!(planned[0].1 > 0, "an occurrence is pending: {planned:?}");
    }

    #[tokio::test]
    async fn create_refuses_mob_member_identity_target_with_session_only_overrides() {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::new()));
        let action = ScheduledSessionAction::Prompt {
            prompt: ContentInput::Text("member check-in".into()),
            system_prompt: Some("session-only override".into()),
            render_metadata: None,
            skill_refs: Vec::new(),
            additional_instructions: Vec::new(),
        };
        let error = service
            .create(identity_create_request(MOB_MEMBER_FIXTURE_IDENTITY, action))
            .await
            .expect_err(
                "session-only overrides on a mob-member identity target must fail at create",
            );
        assert!(
            matches!(
                &error,
                ScheduleDomainError::InvalidSchedule(reason)
                    if reason.contains("scheduled mob-member identity targets do not support session-only prompt overrides")
            ),
            "expected the fire-time refusal text at create, found {error:?}"
        );
    }

    #[tokio::test]
    async fn create_refuses_mob_member_identity_target_with_event_action() {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::new()));
        let action = ScheduledSessionAction::Event {
            event_type: "tick".into(),
            payload: serde_json::json!({}),
            render_metadata: None,
        };
        let error = service
            .create(identity_create_request(MOB_MEMBER_FIXTURE_IDENTITY, action))
            .await
            .expect_err("event actions on a mob-member identity target must fail at create");
        assert!(
            matches!(
                &error,
                ScheduleDomainError::InvalidSchedule(reason)
                    if reason.contains("scheduled mob-member identity targets only support prompt actions")
            ),
            "expected the fire-time refusal text at create, found {error:?}"
        );
    }

    #[tokio::test]
    async fn create_accepts_mob_member_identity_target_without_overrides() {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::new()));
        service
            .create(identity_create_request(
                MOB_MEMBER_FIXTURE_IDENTITY,
                plain_prompt_action(),
            ))
            .await
            .expect("a plain prompt on a mob-member identity target must keep creating");
    }

    #[tokio::test]
    async fn update_refuses_mob_member_identity_target_with_session_only_overrides() {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::new()));
        let schedule = service
            .create(identity_create_request(
                MOB_MEMBER_FIXTURE_IDENTITY,
                plain_prompt_action(),
            ))
            .await
            .expect("baseline schedule");
        let error = service
            .update(
                &schedule.schedule_id,
                UpdateScheduleRequest {
                    target: Some(TargetBinding::identity(
                        crate::IdentityTargetBinding::resumable(
                            MOB_MEMBER_FIXTURE_IDENTITY,
                            ScheduledSessionAction::Prompt {
                                prompt: ContentInput::Text("member check-in".into()),
                                system_prompt: None,
                                render_metadata: None,
                                skill_refs: vec![],
                                additional_instructions: vec!["late override".into()],
                            },
                        ),
                    )),
                    ..UpdateScheduleRequest::default()
                },
            )
            .await
            .expect_err("session-only overrides must also fail closed at update");
        assert!(
            matches!(
                &error,
                ScheduleDomainError::InvalidSchedule(reason)
                    if reason.contains("scheduled mob-member identity targets do not support session-only prompt overrides")
            ),
            "expected the fire-time refusal text at update, found {error:?}"
        );
    }

    #[tokio::test]
    async fn create_without_identity_probe_accepts_bare_identity_targets() {
        // Conservative boundary: a service with no attached surface probe
        // cannot judge deliverability and keeps accepting; surfaces that
        // construct a delivery adapter get create-time refusal instead
        // (covered by the facade schedule-host tests).
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::new()));
        service
            .create(identity_create_request(
                "domain:security",
                plain_prompt_action(),
            ))
            .await
            .expect("a probe-less service must keep accepting identity targets");
    }

    #[tokio::test]
    async fn far_future_trigger_sleeps_until_exact_horizon_entry() {
        let memory = Arc::new(MemoryScheduleStore::new());
        let store = memory.clone() as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let now = Utc::now();
        let start_at_utc = Utc
            .timestamp_millis_opt((now + Duration::days(3)).timestamp_millis())
            .single()
            .expect("millisecond timestamp");

        let schedule = service
            .create(CreateScheduleRequest {
                name: Some("far-future".into()),
                description: None,
                trigger: TriggerSpec::Interval(IntervalTriggerSpec {
                    start_at_utc,
                    every_seconds: 60,
                    end_at_utc: None,
                }),
                target: TargetBinding::session(SessionTargetBinding::ExactSession {
                    session_id: SessionId::new(),
                    action: ScheduledSessionAction::Prompt {
                        prompt: ContentInput::Text("wake later".into()),
                        system_prompt: None,
                        render_metadata: None,
                        skill_refs: Vec::new(),
                        additional_instructions: Vec::new(),
                    },
                }),
                misfire_policy: MisfirePolicy::Skip,
                overlap_policy: OverlapPolicy::SkipIfRunning,
                missing_target_policy: crate::MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await
            .expect("create far-future schedule");

        assert!(
            service
                .list_occurrences(&schedule.schedule_id)
                .await
                .expect("list occurrences")
                .is_empty(),
            "a trigger outside the horizon must not create an occurrence"
        );
        let action = store.next_action_time_utc().await.expect("next action");
        assert_eq!(
            action.next_action_at_utc,
            Some(start_at_utc - Duration::days(1)),
            "the durable wake is exactly when the trigger enters the horizon"
        );
        assert!(
            store
                .read_due_refill_candidates(32)
                .await
                .expect("read refill candidates")
                .candidates
                .is_empty(),
            "far-future schedules must not be swept on ordinary ticks"
        );
    }

    /// Latest only, after an outage longer than the catch-up window. The
    /// planner resumes at the newest due time that has passed, and the
    /// occurrence it plans for that due time says how many due times it
    /// stands for: every one between the planner's recorded cursor and it,
    /// those older than the window included, since none of them is ever
    /// planned. The planner is given the time the outage ends, so the row
    /// waits for no real outage.
    #[tokio::test]
    async fn the_newest_planned_after_an_outage_counts_every_due_time_it_stands_for()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let start_at_utc = Utc
            .timestamp_millis_opt((Utc::now() + Duration::seconds(5)).timestamp_millis())
            .single()
            .expect("millisecond timestamp");
        let created = service
            .create_with_options(
                CreateScheduleRequest {
                    name: Some("latest-only".into()),
                    description: None,
                    trigger: TriggerSpec::Interval(IntervalTriggerSpec {
                        start_at_utc,
                        every_seconds: 10,
                        end_at_utc: None,
                    }),
                    target: TargetBinding::session(SessionTargetBinding::ExactSession {
                        session_id: SessionId::new(),
                        action: plain_prompt_action(),
                    }),
                    misfire_policy: MisfirePolicy::CatchUpWithin { window_seconds: 60 },
                    overlap_policy: OverlapPolicy::AllowConcurrent,
                    missing_target_policy: crate::MissingTargetPolicy::MarkMisfired,
                    labels: BTreeMap::new(),
                    planning_horizon_days: Some(1),
                    planning_horizon_occurrences: Some(2),
                },
                &crate::ScheduleDefinitionOptions::default()
                    .with_overdue(crate::OverdueCatchUp::LatestOnly),
            )
            .await?;
        // Planned before the outage: the first two due times. The schedule
        // records the second as its planning cursor.
        let schedule = service.get(&created.schedule_id).await?;
        let before = service.list_occurrences(&schedule.schedule_id).await?;
        assert_eq!(
            before
                .iter()
                .map(|occurrence| occurrence.due_at_utc)
                .collect::<Vec<_>>(),
            [start_at_utc, start_at_utc + Duration::seconds(10)]
        );
        assert_eq!(
            schedule.planning_cursor_utc,
            Some(start_at_utc + Duration::seconds(10))
        );
        assert!(
            before
                .iter()
                .all(|occurrence| occurrence.missed_due_times().is_none()),
            "a schedule's first plan stands for no missed due time"
        );

        // The outage ends 155 seconds after the first due time: the due
        // times at 20 to 140 seconds were never planned (thirteen of them,
        // eight older than the window of one minute), and the newest that
        // has passed is at 150 seconds.
        let outage_end_utc = start_at_utc + Duration::seconds(155);
        let planned =
            service.plan_schedule_occurrences_from_snapshot(&schedule, outage_end_utc, &before)?;
        let planned: Vec<(chrono::DateTime<Utc>, Option<u64>)> = planned
            .occurrences
            .iter()
            .map(|write| {
                let occurrence = write.occurrence();
                (occurrence.due_at_utc, occurrence.missed_due_times())
            })
            .collect();
        assert_eq!(
            planned,
            [
                (start_at_utc + Duration::seconds(150), Some(13)),
                (start_at_utc + Duration::seconds(160), None),
            ],
            "the newest passed due time is planned first and stands for the thirteen skipped ones; the next one stands for none"
        );
        Ok(())
    }

    /// A full horizon is planned again at the first due time after the
    /// newest one that was PLANNED, also when the only pending occurrence
    /// is older than that one: it was claimed and went back to pending
    /// while a later one fired. Counted from the older occurrence, the next
    /// planning time would be a due time that has already passed, and the
    /// schedule would be offered for planning at every tick with nothing to
    /// plan. The planner is given its times, so the row waits for none.
    #[tokio::test]
    async fn a_full_horizon_behind_a_fired_occurrence_is_planned_again_at_a_due_time_ahead()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let start_at_utc = Utc
            .timestamp_millis_opt((Utc::now() + Duration::seconds(5)).timestamp_millis())
            .single()
            .expect("millisecond timestamp");
        let created = service
            .create_with_options(
                CreateScheduleRequest {
                    name: Some("latest-only".into()),
                    description: None,
                    trigger: TriggerSpec::Interval(IntervalTriggerSpec {
                        start_at_utc,
                        every_seconds: 10,
                        end_at_utc: None,
                    }),
                    target: TargetBinding::session(SessionTargetBinding::ExactSession {
                        session_id: SessionId::new(),
                        action: plain_prompt_action(),
                    }),
                    misfire_policy: MisfirePolicy::CatchUpWithin { window_seconds: 60 },
                    overlap_policy: OverlapPolicy::AllowConcurrent,
                    missing_target_policy: crate::MissingTargetPolicy::MarkMisfired,
                    labels: BTreeMap::new(),
                    planning_horizon_days: Some(1),
                    planning_horizon_occurrences: Some(1),
                },
                &crate::ScheduleDefinitionOptions::default()
                    .with_overdue(crate::OverdueCatchUp::LatestOnly),
            )
            .await?;
        // A horizon of one: the first due time is planned and is the cursor.
        let schedule = service.get(&created.schedule_id).await?;
        let first = service.list_occurrences(&schedule.schedule_id).await?;
        assert_eq!(
            first
                .iter()
                .map(|occurrence| occurrence.due_at_utc)
                .collect::<Vec<_>>(),
            [start_at_utc]
        );

        // The first occurrence is claimed and leaves the pending set, so the
        // planner plans the second due time and records it as its cursor.
        let second_due_utc = start_at_utc + Duration::seconds(10);
        let planned = service.plan_schedule_occurrences_from_snapshot(
            &schedule,
            start_at_utc + Duration::seconds(1),
            &[],
        )?;
        assert_eq!(
            planned
                .occurrences
                .iter()
                .map(|write| write.occurrence().due_at_utc)
                .collect::<Vec<_>>(),
            [second_due_utc]
        );
        let schedule = planned
            .schedule_mutator
            .as_ref()
            .expect("planning an occurrence records the planning window")
            .schedule()
            .clone();
        assert_eq!(schedule.planning_cursor_utc, Some(second_due_utc));

        // Fifteen seconds in: the second occurrence fired and is in flight,
        // and the first is pending again. The pending set is the first
        // alone, older than the cursor, and the horizon of one is full.
        let now_utc = start_at_utc + Duration::seconds(15);
        let planned =
            service.plan_schedule_occurrences_from_snapshot(&schedule, now_utc, &first)?;
        assert!(
            planned.occurrences.is_empty(),
            "the horizon is full: nothing is planned"
        );
        assert_eq!(
            planned.next_refill_at_utc,
            Some(start_at_utc + Duration::seconds(20)),
            "the next planning time is the first due time after the newest planned one, which is ahead of {now_utc}"
        );
        Ok(())
    }

    fn interval_request(
        name: &str,
        start_at_utc: chrono::DateTime<Utc>,
        every_seconds: u64,
        planning_horizon_occurrences: u32,
    ) -> CreateScheduleRequest {
        CreateScheduleRequest {
            name: Some(name.into()),
            description: None,
            trigger: TriggerSpec::Interval(IntervalTriggerSpec {
                start_at_utc,
                every_seconds,
                end_at_utc: None,
            }),
            target: TargetBinding::session(SessionTargetBinding::ExactSession {
                session_id: SessionId::new(),
                action: plain_prompt_action(),
            }),
            misfire_policy: MisfirePolicy::CatchUpWithin { window_seconds: 60 },
            overlap_policy: OverlapPolicy::AllowConcurrent,
            missing_target_policy: crate::MissingTargetPolicy::MarkMisfired,
            labels: BTreeMap::new(),
            planning_horizon_days: Some(1),
            planning_horizon_occurrences: Some(planning_horizon_occurrences),
        }
    }

    #[tokio::test]
    async fn a_store_cannot_choose_a_different_page_order_for_listing_or_refill()
    -> Result<(), ScheduleDomainError> {
        let probe = AtomicMutationProbeStore {
            rewrite_read: Some(<[Occurrence]>::reverse),
            ..AtomicMutationProbeStore::new()
        };
        let base = ScheduleService::new(Arc::clone(&probe.inner));
        let id = base
            .create(interval_request(
                "ordered",
                Utc::now() + Duration::hours(1),
                60,
                3,
            ))
            .await?
            .schedule_id;
        assert_eq!(base.list_occurrences(&id).await?.len(), 3);
        let service = ScheduleService::new(Arc::new(probe));
        for result in [
            service.list_occurrences(&id).await.map(|_| ()),
            service.plan_refill_from_store(&id).await.map(|_| ()),
        ] {
            assert!(
                matches!(result, Err(ScheduleDomainError::Store(
                ScheduleStoreError::Internal(ref reason)
            )) if reason.contains("invalid page order")),
                "{result:?}"
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn a_matching_store_row_cannot_rewrite_the_occurrence_index()
    -> Result<(), ScheduleDomainError> {
        let probe = AtomicMutationProbeStore::new();
        let base = ScheduleService::new(Arc::clone(&probe.inner));
        let id = base
            .create(interval_request(
                "projection",
                Utc::now() + Duration::hours(1),
                60,
                3,
            ))
            .await?
            .schedule_id;
        let key = base.list_occurrences(&id).await?[0].occurrence_id.clone();
        let changes: [fn(&mut [Occurrence]); 7] = [
            |rows| rows[0].phase = OccurrencePhase::Completed,
            |rows| rows[0].due_at_utc += Duration::milliseconds(1),
            |rows| rows[0].lease_expires_at_utc = Some(rows[0].due_at_utc),
            |rows| rows[0].occurrence_ordinal.0 += 1,
            |rows| rows[0].schedule_revision.0 += 1,
            |rows| rows[0].occurrence_id = OccurrenceId::new(),
            |rows| rows[0].schedule_id = ScheduleId::new(),
        ];
        for change in changes {
            let service = ScheduleService::new(Arc::new(AtomicMutationProbeStore {
                inner: Arc::clone(&probe.inner),
                rewrite_read: Some(change),
                ..AtomicMutationProbeStore::new()
            }));
            for result in [
                service.list_occurrences(&id).await.map(|_| ()),
                service.get_schedule_occurrence(&id, &key).await.map(|_| ()),
            ] {
                assert!(
                    matches!(result, Err(ScheduleDomainError::Store(
                        ScheduleStoreError::Internal(ref reason)
                    )) if reason.contains("projection does not match machine_state")),
                    "{result:?}"
                );
            }
        }
        Ok(())
    }

    fn planned_due_times(planned: &PlannedScheduleOccurrences) -> Vec<chrono::DateTime<Utc>> {
        planned
            .occurrences
            .iter()
            .map(|write| write.occurrence().due_at_utc)
            .collect()
    }

    /// A write names at most a bounded list of references, each within its
    /// own bound and of a kind this build writes. A list over a bound, an
    /// empty id or path, and a reference of an unknown kind are refused as
    /// an invalid schedule, on a create and on an update, and a refused
    /// update leaves the schedule's list as it was. A list at the bounds is
    /// taken.
    #[tokio::test]
    async fn a_write_refuses_references_over_their_bounds_or_of_an_unknown_kind()
    -> Result<(), ScheduleDomainError> {
        use crate::ScheduleWakeReference as Reference;

        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store);
        let start_at_utc = Utc::now() + Duration::seconds(3600);
        let options = |list: Vec<Reference>| {
            crate::ScheduleDefinitionOptions::default().with_read_at_wake(list)
        };

        // At the bounds: as many references as a schedule holds, a path and
        // an id of exactly their greatest length.
        let mut at_the_bounds: Vec<Reference> = (2..crate::SCHEDULE_READ_AT_WAKE_MAX_REFERENCES)
            .map(|index| Reference::work_item(format!("item-{index}")))
            .collect();
        at_the_bounds.push(Reference::file(
            "p".repeat(crate::SCHEDULE_WAKE_FILE_PATH_MAX_BYTES),
        ));
        at_the_bounds.push(Reference::work_item(
            "i".repeat(crate::SCHEDULE_WAKE_WORK_ITEM_ID_MAX_BYTES),
        ));
        assert_eq!(
            at_the_bounds.len(),
            crate::SCHEDULE_READ_AT_WAKE_MAX_REFERENCES
        );
        let created = service
            .create_with_options(
                interval_request("references-at-the-bounds", start_at_utc, 60, 1),
                &options(at_the_bounds.clone()),
            )
            .await?;
        assert_eq!(created.read_at_wake(), at_the_bounds);

        let unknown_kind: Reference =
            serde_json::from_value(serde_json::json!({"kind": "memory", "id": "mem-7"}))
                .expect("a stored reference of an unknown kind reads");
        let mut one_too_many = at_the_bounds.clone();
        one_too_many.push(Reference::work_item("one-more"));
        let refused: Vec<(&str, Vec<Reference>)> = vec![
            ("more references than a schedule holds", one_too_many),
            (
                "a path over its bound",
                vec![Reference::file(
                    "p".repeat(crate::SCHEDULE_WAKE_FILE_PATH_MAX_BYTES + 1),
                )],
            ),
            ("an empty path", vec![Reference::file("")]),
            (
                "an id over its bound",
                vec![Reference::work_item(
                    "i".repeat(crate::SCHEDULE_WAKE_WORK_ITEM_ID_MAX_BYTES + 1),
                )],
            ),
            ("an empty id", vec![Reference::work_item("")]),
            ("a kind this build does not write", vec![unknown_kind]),
        ];
        for (what, list) in refused {
            let on_create = service
                .create_with_options(
                    interval_request("references-refused", start_at_utc, 60, 1),
                    &options(list.clone()),
                )
                .await;
            assert!(
                matches!(
                    &on_create,
                    Err(ScheduleDomainError::InvalidSchedule(reason)) if reason.contains("read_at_wake")
                ),
                "a create with {what} is refused as an invalid schedule that names the member: \
                 {on_create:?}"
            );
            let on_update = service
                .update_with_options(
                    &created.schedule_id,
                    UpdateScheduleRequest::default(),
                    &options(list),
                )
                .await;
            assert!(
                matches!(
                    &on_update,
                    Err(ScheduleDomainError::InvalidSchedule(reason)) if reason.contains("read_at_wake")
                ),
                "an update with {what} is refused as an invalid schedule that names the member: \
                 {on_update:?}"
            );
        }
        assert_eq!(
            service.get(&created.schedule_id).await?.read_at_wake(),
            at_the_bounds,
            "a refused update leaves the schedule's references as they were"
        );
        assert_eq!(
            service.list().await?.len(),
            1,
            "a refused create stores no schedule"
        );
        Ok(())
    }

    /// A refill after an outage sees two consecutive due times already
    /// delivered under an older revision. Both refill deadlines must look
    /// past them, but an unfired gap before either is still real work.
    #[tokio::test]
    async fn revised_fired_tail_deadlines_follow_the_first_unfired_due_time()
    -> Result<(), ScheduleDomainError> {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::new()));
        let first = Utc
            .timestamp_millis_opt((Utc::now() + Duration::minutes(1)).timestamp_millis())
            .single()
            .expect("millisecond timestamp");
        let second = first + Duration::days(2);
        let third = first + Duration::days(4);
        let fourth = first + Duration::days(6);
        let now = third + Duration::minutes(2);
        let fired = BTreeSet::from([second, third]);
        let schedule = service
            .create(interval_request("refill", first, 2 * 86_400, 1))
            .await?;
        let plan = service.plan_schedule_occurrences_from_snapshot_skipping(
            &schedule,
            now,
            &[],
            &fired,
        )?;
        assert!(plan.occurrences.is_empty());
        assert_eq!(plan.next_refill_at_utc, Some(fourth - Duration::days(1)));
        let gap = service.plan_schedule_occurrences_from_snapshot_skipping(
            &schedule,
            now,
            &[],
            &BTreeSet::from([third]),
        )?;
        assert_eq!(gap.occurrences[0].occurrence().due_at_utc, second);

        // A full latest-only horizon wakes at the next due time itself.
        let latest = service
            .create_with_options(
                interval_request("latest-refill", first, 2 * 86_400, 1),
                &crate::ScheduleDefinitionOptions::default()
                    .with_overdue(crate::OverdueCatchUp::LatestOnly),
            )
            .await?;
        let pending = service.list_occurrences(&latest.schedule_id).await?;
        let full = service
            .plan_schedule_occurrences_from_snapshot_skipping(&latest, now, &pending, &fired)?;
        assert!(full.occurrences.is_empty());
        assert_eq!(full.next_refill_at_utc, Some(fourth));
        Ok(())
    }

    /// A schedule whose expiry has passed ends once no due time at or before
    /// the expiry is left to plan, also when its only pending occurrence is
    /// older than the planning cursor: it was claimed and went back to
    /// pending while a later one fired. Counted from the older occurrence,
    /// the next due time would be the one that already fired, which lies
    /// before the expiry, so the planner would answer that more is left to
    /// plan, and the end would not be recorded until the older occurrence
    /// left. The planner is given its times, so the row waits for none.
    #[tokio::test]
    async fn an_expired_schedule_behind_a_fired_occurrence_ends_as_expired()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store);
        let start_at_utc = Utc
            .timestamp_millis_opt((Utc::now() + Duration::seconds(5)).timestamp_millis())
            .single()
            .expect("millisecond timestamp");
        // The expiry lies between the second due time and the third.
        let expires_at_utc = start_at_utc + Duration::seconds(15);
        let created = service
            .create_with_options(
                interval_request("expires-after-two", start_at_utc, 10, 2),
                &crate::ScheduleDefinitionOptions::default()
                    .with_expiry(crate::ScheduleExpiryChange::Set(expires_at_utc)),
            )
            .await?;
        // A horizon of two: both due times before the expiry are planned,
        // and the second is the planning cursor.
        let schedule = service.get(&created.schedule_id).await?;
        let planned = service.list_occurrences(&schedule.schedule_id).await?;
        assert_eq!(
            planned
                .iter()
                .map(|occurrence| occurrence.due_at_utc)
                .collect::<Vec<_>>(),
            [start_at_utc, start_at_utc + Duration::seconds(10)]
        );
        assert_eq!(
            schedule.planning_cursor_utc,
            Some(start_at_utc + Duration::seconds(10))
        );

        // Twenty seconds in the expiry has passed. The second occurrence
        // fired and is no longer pending; the first is pending again. The
        // pending set is the first alone, older than the cursor.
        let refilled = service.plan_schedule_occurrences_from_snapshot(
            &schedule,
            start_at_utc + Duration::seconds(20),
            &planned[..1],
        )?;
        assert!(
            refilled.occurrences.is_empty(),
            "the third due time lies past the expiry: nothing is planned"
        );
        assert!(
            refilled.expiry_passed,
            "no due time at or before the expiry is left to plan: the end as expired is owed"
        );
        Ok(())
    }

    /// A created schedule holds [`FIRST_SCHEDULE_REVISION`] and a revise
    /// raises it. The planner takes a schedule at that revision for one with
    /// no earlier revision, whose refills read no fired due time: a created
    /// schedule above it would be planned as revised, and one below it would
    /// make a revised schedule pass for a new one.
    #[tokio::test]
    async fn before_a_revise_a_schedule_holds_the_first_revision() -> Result<(), ScheduleDomainError>
    {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store);
        let start_at_utc = Utc
            .timestamp_millis_opt((Utc::now() + Duration::seconds(5)).timestamp_millis())
            .single()
            .expect("millisecond timestamp");
        let created = service
            .create(interval_request("every-ten-seconds", start_at_utc, 10, 1))
            .await?;
        assert_eq!(created.revision, FIRST_SCHEDULE_REVISION);

        let revised = service
            .update(
                &created.schedule_id,
                UpdateScheduleRequest {
                    trigger: Some(TriggerSpec::Interval(IntervalTriggerSpec {
                        start_at_utc,
                        every_seconds: 20,
                        end_at_utc: None,
                    })),
                    ..UpdateScheduleRequest::default()
                },
            )
            .await?;
        assert!(revised.revision > FIRST_SCHEDULE_REVISION);
        Ok(())
    }

    /// A refill reads the schedule's pending occurrences. When the only
    /// pending one is older than the schedule's planning cursor (it was
    /// claimed and went back to pending while a later one fired) and the
    /// horizon has room, the refill plans the next due time after the
    /// cursor. Walked from the older occurrence instead, it would plan the
    /// already-fired due time again; the schedule authority refuses a
    /// planning window that does not advance, so every refill of the
    /// schedule would fail and nothing new would be planned until the older
    /// occurrence left. The planner is given its time, so the row waits for
    /// none.
    #[tokio::test]
    async fn a_refill_behind_a_fired_occurrence_plans_the_next_due_time()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store);
        let start_at_utc = Utc
            .timestamp_millis_opt((Utc::now() + Duration::seconds(5)).timestamp_millis())
            .single()
            .expect("millisecond timestamp");
        let created = service
            .create(interval_request("every-ten-seconds", start_at_utc, 10, 2))
            .await?;
        // A horizon of two: the first two due times are planned, and the
        // second is the planning cursor.
        let schedule = service.get(&created.schedule_id).await?;
        let planned = service.list_occurrences(&schedule.schedule_id).await?;
        assert_eq!(
            planned
                .iter()
                .map(|occurrence| occurrence.due_at_utc)
                .collect::<Vec<_>>(),
            [start_at_utc, start_at_utc + Duration::seconds(10)]
        );
        assert_eq!(
            schedule.planning_cursor_utc,
            Some(start_at_utc + Duration::seconds(10))
        );

        // Fifteen seconds in: the second occurrence fired and is no longer
        // pending; the first is pending again. The pending set is the first
        // alone, older than the cursor, and the horizon has room for one.
        let refilled = service.plan_schedule_occurrences_from_snapshot(
            &schedule,
            start_at_utc + Duration::seconds(15),
            &planned[..1],
        )?;
        assert_eq!(
            planned_due_times(&refilled),
            [start_at_utc + Duration::seconds(20)],
            "the refill plans the next due time after the planning cursor"
        );
        let recorded = refilled
            .schedule_mutator
            .as_ref()
            .expect("planning an occurrence records the planning window")
            .schedule()
            .planning_cursor_utc;
        assert_eq!(recorded, Some(start_at_utc + Duration::seconds(20)));
        Ok(())
    }

    /// The same scene through the service and the store, reached by a resume.
    /// A resume plans the schedule in the same call and answers what the
    /// planner answers. Two due times have passed; the newer occurrence
    /// fired (it is claimed, no longer pending) and the older is still
    /// pending, so the pending set is older than the planning cursor and the
    /// horizon has room. The resume succeeds, the next due time is planned,
    /// and the fired due time has its one occurrence.
    #[tokio::test]
    async fn a_resume_behind_a_fired_occurrence_plans_the_next_due_time()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        // Started a hundred seconds ago, every ten seconds, a horizon of
        // two: the create plans the two due times after its start cursor,
        // both already passed and inside the catch-up window.
        let start_at_utc = Utc
            .timestamp_millis_opt((Utc::now() - Duration::seconds(100)).timestamp_millis())
            .single()
            .expect("millisecond timestamp");
        let created = service
            .create(interval_request("resumed", start_at_utc, 10, 2))
            .await?;
        let mut planned = service.list_occurrences(&created.schedule_id).await?;
        planned.sort_by_key(|occurrence| occurrence.due_at_utc);
        assert_eq!(planned.len(), 2);
        let (older, newer) = (planned[0].clone(), planned[1].clone());
        assert_eq!(newer.due_at_utc, older.due_at_utc + Duration::seconds(10));
        assert_eq!(
            service.get(&created.schedule_id).await?.planning_cursor_utc,
            Some(newer.due_at_utc)
        );

        // The newer occurrence fires: it is claimed. The older stays pending.
        let now_utc = Utc::now();
        let claim = newer
            .clone()
            .apply(OccurrenceLifecycleInput::Claim {
                owner_id: "resume-row".into(),
                at_utc: now_utc,
                lease_expires_at_utc: now_utc + Duration::seconds(30),
                claim_token: Uuid::now_v7(),
                admission_evidence: crate::AdmissionEvidence::None,
            })
            .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?;
        let _claimed = store
            .commit_occurrence_write(claim.into_authorized_write())
            .await?;

        // A pause, then the resume: it plans and answers.
        service.pause(&created.schedule_id).await?;
        let resumed = service.resume(&created.schedule_id).await?;
        assert_eq!(resumed.phase, SchedulePhase::Active);

        let after = service.list_occurrences(&created.schedule_id).await?;
        let due_times: Vec<_> = after
            .iter()
            .map(|occurrence| occurrence.due_at_utc)
            .collect();
        assert!(
            due_times.contains(&(newer.due_at_utc + Duration::seconds(10))),
            "the resume planned the next due time after the cursor: {due_times:?}"
        );
        assert_eq!(
            due_times
                .iter()
                .filter(|due_at_utc| **due_at_utc == newer.due_at_utc)
                .count(),
            1,
            "the fired due time has its one occurrence: {due_times:?}"
        );
        Ok(())
    }

    /// A refill never plans a due time at or before the schedule's planning
    /// cursor: that due time already has an occurrence, pending or not. The
    /// scene is the one in which the schedule authority's check of the
    /// planning window would not stop a second occurrence for a fired due
    /// time: a horizon bounded by its days, an occurrence that is pending
    /// again for longer than the trigger's interval, and a batch that ends
    /// beyond the cursor.
    #[tokio::test]
    async fn a_refill_plans_no_due_time_at_or_before_its_planning_cursor()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store);
        let start_at_utc = Utc
            .timestamp_millis_opt((Utc::now() + Duration::seconds(5)).timestamp_millis())
            .single()
            .expect("millisecond timestamp");
        let two_days = Duration::days(2);
        let two_days_seconds = u64::try_from(two_days.num_seconds()).expect("a positive interval");
        // Every two days with a horizon of one day: only the first due time
        // lies inside the horizon at the create.
        let created = service
            .create(interval_request(
                "every-two-days",
                start_at_utc,
                two_days_seconds,
                64,
            ))
            .await?;
        let schedule = service.get(&created.schedule_id).await?;
        let first = service.list_occurrences(&schedule.schedule_id).await?;
        assert_eq!(
            first
                .iter()
                .map(|occurrence| occurrence.due_at_utc)
                .collect::<Vec<_>>(),
            [start_at_utc]
        );

        // A day later the first occurrence is claimed and not pending, and
        // the second due time enters the horizon: it is planned and becomes
        // the cursor.
        let second_due_utc = start_at_utc + two_days;
        let refilled = service.plan_schedule_occurrences_from_snapshot(
            &schedule,
            start_at_utc + Duration::days(1) + Duration::seconds(1),
            &[],
        )?;
        assert_eq!(planned_due_times(&refilled), [second_due_utc]);
        let schedule = refilled
            .schedule_mutator
            .as_ref()
            .expect("planning an occurrence records the planning window")
            .schedule()
            .clone();
        assert_eq!(schedule.planning_cursor_utc, Some(second_due_utc));

        // Three days in: the second occurrence fired, the first is pending
        // again, and the third due time enters the horizon. The batch ends
        // beyond the cursor, so the window advances; the batch must still
        // hold no due time at or before the cursor.
        let refilled = service.plan_schedule_occurrences_from_snapshot(
            &schedule,
            start_at_utc + Duration::days(3) + Duration::seconds(1),
            &first,
        )?;
        assert_eq!(
            planned_due_times(&refilled),
            [start_at_utc + two_days + two_days],
            "the fired due time is not planned a second time"
        );
        Ok(())
    }

    #[tokio::test]
    async fn successful_local_mutation_advances_host_wake_generation() {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store);
        let mut mutations = service.subscribe_mutations();

        service
            .create(CreateScheduleRequest {
                name: Some("wake-host".into()),
                description: None,
                trigger: TriggerSpec::Interval(IntervalTriggerSpec {
                    start_at_utc: Utc::now() + Duration::minutes(1),
                    every_seconds: 60,
                    end_at_utc: None,
                }),
                target: TargetBinding::session(SessionTargetBinding::ExactSession {
                    session_id: SessionId::new(),
                    action: ScheduledSessionAction::Prompt {
                        prompt: ContentInput::Text("wake".into()),
                        system_prompt: None,
                        render_metadata: None,
                        skill_refs: Vec::new(),
                        additional_instructions: Vec::new(),
                    },
                }),
                misfire_policy: MisfirePolicy::Skip,
                overlap_policy: OverlapPolicy::SkipIfRunning,
                missing_target_policy: crate::MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await
            .expect("schedule creation should commit");

        mutations
            .changed()
            .await
            .expect("service-owned mutation sender must remain live");
    }

    #[tokio::test]
    async fn create_rejects_parent_context_mob_helper_tooling() {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store);

        let error = service
            .create(CreateScheduleRequest {
                name: Some("bad-helper".into()),
                description: None,
                trigger: TriggerSpec::Interval(IntervalTriggerSpec {
                    start_at_utc: Utc::now() + Duration::minutes(1),
                    every_seconds: 60,
                    end_at_utc: None,
                }),
                target: TargetBinding::Mob(Box::new(MobTargetBinding::SpawnHelper {
                    mob_id: "ops".to_string(),
                    member_id: "helper".to_string(),
                    prompt: "check state".to_string(),
                    options: HelperOptionsSpec {
                        tooling: Some(ScheduleSpawnTooling::InheritParent {
                            allow_overlay: None,
                            deny_overlay: None,
                        }),
                        ..HelperOptionsSpec::default()
                    },
                })),
                misfire_policy: MisfirePolicy::Skip,
                overlap_policy: OverlapPolicy::SkipIfRunning,
                missing_target_policy: crate::MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await
            .expect_err("parent-context helper tooling should be rejected");

        assert!(matches!(
            error,
            ScheduleDomainError::InvalidSchedule(message)
                if message.contains("requires parent agent context")
        ));
    }

    #[tokio::test]
    async fn create_rejects_untrusted_mob_helper_resolved_snapshot() {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store);

        let error = service
            .create(CreateScheduleRequest {
                name: Some("bad-helper-snapshot".into()),
                description: None,
                trigger: TriggerSpec::Interval(IntervalTriggerSpec {
                    start_at_utc: Utc::now() + Duration::minutes(1),
                    every_seconds: 60,
                    end_at_utc: None,
                }),
                target: mob_helper_target(HelperOptionsSpec {
                    resolved_spawn_snapshot: Some(resolved_spawn_snapshot_fixture()),
                    ..HelperOptionsSpec::default()
                }),
                misfire_policy: MisfirePolicy::Skip,
                overlap_policy: OverlapPolicy::SkipIfRunning,
                missing_target_policy: crate::MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await
            .expect_err("untrusted helper snapshot should be rejected");

        assert!(matches!(
            error,
            ScheduleDomainError::InvalidSchedule(message)
                if message.contains("trusted internal schedule state")
        ));
    }

    #[tokio::test]
    async fn update_rejects_untrusted_mob_helper_resolved_snapshot()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store);

        let created = service
            .create(CreateScheduleRequest {
                name: Some("snapshot-update".into()),
                description: None,
                trigger: TriggerSpec::Interval(IntervalTriggerSpec {
                    start_at_utc: Utc::now() + Duration::minutes(1),
                    every_seconds: 60,
                    end_at_utc: None,
                }),
                target: materialize_on_demand_target("initial prompt"),
                misfire_policy: MisfirePolicy::Skip,
                overlap_policy: OverlapPolicy::SkipIfRunning,
                missing_target_policy: crate::MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await?;

        let error = service
            .update(
                &created.schedule_id,
                UpdateScheduleRequest {
                    expected_revision: Some(created.revision),
                    target: Some(mob_helper_target(HelperOptionsSpec {
                        resolved_spawn_snapshot: Some(resolved_spawn_snapshot_fixture()),
                        ..HelperOptionsSpec::default()
                    })),
                    ..UpdateScheduleRequest::default()
                },
            )
            .await
            .expect_err("untrusted helper snapshot update should be rejected");

        assert!(matches!(
            error,
            ScheduleDomainError::InvalidSchedule(message)
                if message.contains("trusted internal schedule state")
        ));
        Ok(())
    }

    fn autonomous_mob_helper_targets() -> [TargetBinding; 2] {
        let options = HelperOptionsSpec {
            runtime_mode: Some(crate::ScheduledMobRuntimeMode::AutonomousHost),
            ..HelperOptionsSpec::default()
        };
        [
            mob_helper_target(options.clone()),
            TargetBinding::Mob(Box::new(MobTargetBinding::ForkHelper {
                mob_id: "ops".to_string(),
                source_member_id: "lead".to_string(),
                member_id: "helper".to_string(),
                prompt: "check state".to_string(),
                fork_context: crate::ForkContextSpec::default(),
                options,
            })),
        ]
    }

    /// A scheduled mob helper runs one tracked turn, which autonomous host
    /// inbox delivery cannot complete, so a schedule refuses to store a
    /// helper target with that runtime mode.
    #[tokio::test]
    async fn create_rejects_an_autonomous_mob_helper() {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store);

        for target in autonomous_mob_helper_targets() {
            let error = service
                .create(CreateScheduleRequest {
                    name: Some("autonomous-helper".into()),
                    description: None,
                    trigger: TriggerSpec::Interval(IntervalTriggerSpec {
                        start_at_utc: Utc::now() + Duration::minutes(1),
                        every_seconds: 60,
                        end_at_utc: None,
                    }),
                    target,
                    misfire_policy: MisfirePolicy::Skip,
                    overlap_policy: OverlapPolicy::SkipIfRunning,
                    missing_target_policy: crate::MissingTargetPolicy::MarkMisfired,
                    labels: BTreeMap::new(),
                    planning_horizon_days: Some(1),
                    planning_horizon_occurrences: Some(1),
                })
                .await
                .expect_err("an autonomous helper target should be rejected");

            assert!(
                matches!(
                    &error,
                    ScheduleDomainError::InvalidSchedule(message)
                        if message.contains("autonomous_host")
                ),
                "unexpected refusal: {error:?}"
            );
        }
    }

    #[tokio::test]
    async fn update_rejects_an_autonomous_mob_helper() -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store);

        let created = service
            .create(CreateScheduleRequest {
                name: Some("autonomous-helper-update".into()),
                description: None,
                trigger: TriggerSpec::Interval(IntervalTriggerSpec {
                    start_at_utc: Utc::now() + Duration::minutes(1),
                    every_seconds: 60,
                    end_at_utc: None,
                }),
                target: materialize_on_demand_target("initial prompt"),
                misfire_policy: MisfirePolicy::Skip,
                overlap_policy: OverlapPolicy::SkipIfRunning,
                missing_target_policy: crate::MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await?;

        for target in autonomous_mob_helper_targets() {
            let error = service
                .update(
                    &created.schedule_id,
                    UpdateScheduleRequest {
                        expected_revision: Some(created.revision),
                        target: Some(target),
                        ..UpdateScheduleRequest::default()
                    },
                )
                .await
                .expect_err("an autonomous helper target update should be rejected");

            assert!(
                matches!(
                    &error,
                    ScheduleDomainError::InvalidSchedule(message)
                        if message.contains("autonomous_host")
                ),
                "unexpected refusal: {error:?}"
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn update_bumps_revision_and_supersedes_pending_future_occurrences()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store);

        let created = service
            .create(CreateScheduleRequest {
                name: Some("nightly".into()),
                description: None,
                trigger: TriggerSpec::Interval(IntervalTriggerSpec {
                    start_at_utc: Utc::now() + Duration::minutes(1),
                    every_seconds: 60,
                    end_at_utc: None,
                }),
                target: materialize_on_demand_target("initial prompt"),
                misfire_policy: MisfirePolicy::Skip,
                overlap_policy: OverlapPolicy::SkipIfRunning,
                missing_target_policy: crate::MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(4),
            })
            .await?;

        let updated = service
            .update(
                &created.schedule_id,
                UpdateScheduleRequest {
                    expected_revision: Some(created.revision),
                    trigger: Some(TriggerSpec::Interval(IntervalTriggerSpec {
                        start_at_utc: Utc::now() + Duration::minutes(2),
                        every_seconds: 120,
                        end_at_utc: None,
                    })),
                    ..UpdateScheduleRequest::default()
                },
            )
            .await?;

        let occurrences = service.list_occurrences(&created.schedule_id).await?;

        let superseded = occurrences
            .iter()
            .filter(|occurrence| {
                occurrence.phase == OccurrencePhase::Superseded
                    && occurrence.schedule_revision == created.revision
            })
            .count();
        let replanned = occurrences
            .iter()
            .filter(|occurrence| {
                occurrence.phase == OccurrencePhase::Pending
                    && occurrence.schedule_revision == updated.revision
            })
            .count();

        assert_eq!(updated.revision, created.revision.next());
        assert!(
            superseded > 0,
            "revision bump should supersede prior pending future occurrences"
        );
        assert!(
            occurrences
                .iter()
                .filter(|occurrence| {
                    occurrence.phase == OccurrencePhase::Superseded
                        && occurrence.schedule_revision == created.revision
                })
                .all(|occurrence| updated
                    .superseded_ack_ids
                    .contains(&occurrence.occurrence_id)),
            "supersession acks should be routed back through schedule authority"
        );
        assert!(
            replanned > 0,
            "revision bump should plan replacement pending occurrences"
        );
        Ok(())
    }

    #[tokio::test]
    async fn update_supersedes_overdue_pending_occurrences_from_prior_revision()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store);

        let created = service
            .create(CreateScheduleRequest {
                name: Some("catch-up".into()),
                description: None,
                trigger: TriggerSpec::Interval(IntervalTriggerSpec {
                    start_at_utc: Utc::now() - Duration::minutes(2),
                    every_seconds: 60,
                    end_at_utc: None,
                }),
                target: materialize_on_demand_target("initial prompt"),
                misfire_policy: MisfirePolicy::Skip,
                overlap_policy: OverlapPolicy::SkipIfRunning,
                missing_target_policy: crate::MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(4),
            })
            .await?;

        let created_occurrences = service.list_occurrences(&created.schedule_id).await?;
        assert!(
            created_occurrences.iter().any(|occurrence| {
                occurrence.schedule_revision == created.revision
                    && occurrence.phase == OccurrencePhase::Pending
                    && occurrence.due_at_utc < Utc::now()
            }),
            "fixture should include an overdue pending occurrence"
        );

        let updated = service
            .update(
                &created.schedule_id,
                UpdateScheduleRequest {
                    expected_revision: Some(created.revision),
                    trigger: Some(TriggerSpec::Interval(IntervalTriggerSpec {
                        start_at_utc: Utc::now() + Duration::minutes(5),
                        every_seconds: 300,
                        end_at_utc: None,
                    })),
                    ..UpdateScheduleRequest::default()
                },
            )
            .await?;

        let occurrences = service.list_occurrences(&created.schedule_id).await?;
        assert_eq!(
            occurrences
                .iter()
                .filter(|occurrence| {
                    occurrence.schedule_revision == created.revision
                        && occurrence.phase == OccurrencePhase::Pending
                })
                .count(),
            0,
            "older revisions must not retain overdue pending occurrences after update"
        );
        assert!(
            occurrences.iter().any(|occurrence| {
                occurrence.schedule_revision == created.revision
                    && occurrence.phase == OccurrencePhase::Superseded
                    && occurrence.due_at_utc < Utc::now()
            }),
            "revision bump should supersede overdue pending occurrences from the prior revision"
        );
        assert!(
            occurrences.iter().any(|occurrence| {
                occurrence.schedule_revision == updated.revision
                    && occurrence.phase == OccurrencePhase::Pending
            }),
            "updated revision should still have replacement pending occurrences"
        );
        Ok(())
    }

    #[tokio::test]
    async fn delete_bumps_revision_and_supersedes_pending_occurrences_against_deleted_revision()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store);

        let created = service
            .create(CreateScheduleRequest {
                name: Some("delete-me".into()),
                description: None,
                trigger: TriggerSpec::Interval(IntervalTriggerSpec {
                    start_at_utc: Utc::now() + Duration::minutes(1),
                    every_seconds: 60,
                    end_at_utc: None,
                }),
                target: materialize_on_demand_target("initial prompt"),
                misfire_policy: MisfirePolicy::Skip,
                overlap_policy: OverlapPolicy::SkipIfRunning,
                missing_target_policy: crate::MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(4),
            })
            .await?;

        let deleted = service.delete(&created.schedule_id).await?;
        let occurrences = service.list_occurrences(&created.schedule_id).await?;

        assert_eq!(
            deleted.revision,
            created.revision.next(),
            "delete should advance the schedule revision"
        );
        assert!(
            occurrences.iter().any(|occurrence| {
                occurrence.phase == OccurrencePhase::Superseded
                    && occurrence.schedule_revision == created.revision
                    && occurrence.superseded_by_revision == Some(deleted.revision)
            }),
            "delete should supersede pending occurrences against the new deleted revision"
        );
        assert!(
            occurrences
                .iter()
                .filter(|occurrence| {
                    occurrence.phase == OccurrencePhase::Superseded
                        && occurrence.schedule_revision == created.revision
                })
                .all(|occurrence| deleted
                    .superseded_ack_ids
                    .contains(&occurrence.occurrence_id)),
            "delete supersession acks should be routed back through schedule authority"
        );
        Ok(())
    }

    /// STAGE B (0.7.2 D1 — RED until wired): delete must revoke driver-claimed
    /// in-flight occurrences at commit time, not only Pending ones. The
    /// revocation flows through the occurrence authority's typed Supersede
    /// transition, and each revoked claim is accounted in the schedule
    /// authority's `superseded_ack_ids` (machine-owned accounting of the
    /// claims the delete revoked).
    #[tokio::test]
    async fn delete_revokes_and_accounts_driver_claimed_in_flight_occurrences()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());

        let created = service
            .create(CreateScheduleRequest {
                name: Some("delete-in-flight-accounting".into()),
                description: None,
                trigger: TriggerSpec::Once {
                    due_at_utc: Utc::now() - Duration::seconds(1),
                },
                target: materialize_on_demand_target("initial prompt"),
                misfire_policy: MisfirePolicy::Skip,
                overlap_policy: OverlapPolicy::SkipIfRunning,
                missing_target_policy: crate::MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await?;

        let executor_lease = match store
            .acquire_executor_lease(crate::AcquireScheduleExecutorLeaseRequest {
                owner_id: "test-executor".into(),
                lease_duration: Duration::minutes(5),
            })
            .await?
        {
            crate::AcquireScheduleExecutorLeaseOutcome::Acquired(lease) => lease,
            crate::AcquireScheduleExecutorLeaseOutcome::Busy { .. } => {
                return Err(ScheduleDomainError::Internal("test executor busy".into()));
            }
        };
        let claimed = store
            .claim_due_occurrences(
                &executor_lease,
                crate::ClaimDueRequest {
                    owner_id: "driver-owner".into(),
                    limit: 1,
                    lease_duration: Duration::seconds(30),
                },
            )
            .await?;
        store.release_executor_lease(executor_lease).await?;
        let in_flight = claimed
            .transitions
            .into_iter()
            .next()
            .expect("due occurrence should be claimed")
            .successor()
            .clone();
        assert_eq!(in_flight.phase, OccurrencePhase::Claimed);

        let deleted = service.delete(&created.schedule_id).await?;

        let occurrences = service.list_occurrences(&created.schedule_id).await?;
        let revoked = occurrences
            .iter()
            .find(|occurrence| occurrence.occurrence_id == in_flight.occurrence_id)
            .expect("claimed occurrence should still exist");
        assert_eq!(
            revoked.phase,
            OccurrencePhase::Superseded,
            "delete must supersede the driver-claimed in-flight occurrence at commit time"
        );
        assert_eq!(revoked.superseded_by_revision, Some(deleted.revision));
        assert!(
            deleted
                .superseded_ack_ids
                .contains(&in_flight.occurrence_id),
            "the revoked in-flight claim must be accounted in superseded_ack_ids"
        );
        assert!(
            occurrences
                .iter()
                .all(|occurrence| occurrence.phase == OccurrencePhase::Superseded),
            "no live occurrence may outlive the deleted schedule"
        );
        Ok(())
    }

    /// Claim the one due occurrence under a fresh executor lease, the way a
    /// driver does before it dispatches.
    async fn claim_one_due_occurrence(
        store: &Arc<dyn ScheduleStore>,
    ) -> Result<Occurrence, ScheduleDomainError> {
        let executor_lease = match store
            .acquire_executor_lease(crate::AcquireScheduleExecutorLeaseRequest {
                owner_id: "test-executor".into(),
                lease_duration: Duration::minutes(5),
            })
            .await?
        {
            crate::AcquireScheduleExecutorLeaseOutcome::Acquired(lease) => lease,
            crate::AcquireScheduleExecutorLeaseOutcome::Busy { .. } => {
                return Err(ScheduleDomainError::Internal("test executor busy".into()));
            }
        };
        let claimed = store
            .claim_due_occurrences(
                &executor_lease,
                crate::ClaimDueRequest {
                    owner_id: "driver-owner".into(),
                    limit: 1,
                    lease_duration: Duration::seconds(30),
                },
            )
            .await?;
        store.release_executor_lease(executor_lease).await?;
        let in_flight = claimed
            .transitions
            .into_iter()
            .next()
            .ok_or_else(|| {
                ScheduleDomainError::Internal("a due occurrence should be claimed".into())
            })?
            .successor()
            .clone();
        assert_eq!(in_flight.phase, OccurrencePhase::Claimed);
        Ok(in_flight)
    }

    /// Bounded retention of `superseded_ack_ids`: every revise below revokes
    /// an in-flight claim, whose acknowledgement it records, and drops the
    /// acknowledgements of every earlier revise. After any number of revises,
    /// and after the delete that ends them, the schedule (as returned and as
    /// stored) holds exactly the latest supersession's acknowledgements.
    #[tokio::test]
    async fn repeated_revises_with_in_flight_claims_keep_only_the_latest_acks()
    -> Result<(), ScheduleDomainError> {
        const REVISES: i64 = 4;
        let store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        // Due a second before the round's own clock reading: claimable at
        // once, inside the Skip policy's grace. Adding the round's
        // millisecond keeps each round's due time apart from the previous
        // one whatever the clock resolution, so every update below is a
        // revision-affecting change.
        let due_this_round =
            |round: i64| Utc::now() - Duration::seconds(1) + Duration::milliseconds(round);
        let mut schedule = service
            .create(CreateScheduleRequest {
                name: Some("ack-retention".into()),
                description: None,
                trigger: TriggerSpec::Once {
                    due_at_utc: due_this_round(0),
                },
                target: materialize_on_demand_target("initial prompt"),
                misfire_policy: MisfirePolicy::Skip,
                overlap_policy: OverlapPolicy::SkipIfRunning,
                missing_target_policy: crate::MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await?;

        let latest_supersession =
            |occurrences: Vec<Occurrence>, revision: crate::ScheduleRevision| {
                occurrences
                    .into_iter()
                    .filter(|occurrence| occurrence.superseded_by_revision == Some(revision))
                    .map(|occurrence| occurrence.occurrence_id)
                    .collect::<BTreeSet<_>>()
            };

        for round in 1..=REVISES {
            let in_flight = claim_one_due_occurrence(&store).await?;
            assert_eq!(in_flight.schedule_revision, schedule.revision);
            schedule = service
                .update(
                    &schedule.schedule_id,
                    UpdateScheduleRequest {
                        expected_revision: Some(schedule.revision),
                        // A new due time each round: a revision-affecting
                        // change that plans the next claimable occurrence.
                        trigger: Some(TriggerSpec::Once {
                            due_at_utc: due_this_round(round),
                        }),
                        ..UpdateScheduleRequest::default()
                    },
                )
                .await?;
            let latest = latest_supersession(
                service.list_occurrences(&schedule.schedule_id).await?,
                schedule.revision,
            );
            assert_eq!(
                latest,
                BTreeSet::from([in_flight.occurrence_id]),
                "revise {round} supersedes exactly the claim in flight"
            );
            assert_eq!(
                schedule.superseded_ack_ids, latest,
                "after revise {round} the set holds the latest supersession's acknowledgements only"
            );
        }
        assert_eq!(
            service.get(&schedule.schedule_id).await?.superseded_ack_ids,
            schedule.superseded_ack_ids,
            "the stored schedule holds the same bounded set"
        );

        let in_flight = claim_one_due_occurrence(&store).await?;
        let deleted = service.delete(&schedule.schedule_id).await?;
        assert_eq!(
            deleted.superseded_ack_ids,
            BTreeSet::from([in_flight.occurrence_id]),
            "the delete drops every revise's acknowledgements and records its own"
        );
        let stored = store
            .get_schedule(&schedule.schedule_id)
            .await?
            .ok_or_else(|| ScheduleDomainError::Internal("deleted schedule row".into()))?;
        assert_eq!(stored.superseded_ack_ids, deleted.superseded_ack_ids);
        Ok(())
    }

    #[tokio::test]
    async fn update_uses_atomic_store_mutation_for_replanning() -> Result<(), ScheduleDomainError> {
        let store = Arc::new(AtomicMutationProbeStore::new());
        let service = ScheduleService::new(store.clone() as Arc<dyn ScheduleStore>);

        let created = service
            .create(CreateScheduleRequest {
                name: Some("atomic-update".into()),
                description: None,
                trigger: TriggerSpec::Interval(IntervalTriggerSpec {
                    start_at_utc: Utc::now() + Duration::minutes(1),
                    every_seconds: 60,
                    end_at_utc: None,
                }),
                target: materialize_on_demand_target("initial prompt"),
                misfire_policy: MisfirePolicy::Skip,
                overlap_policy: OverlapPolicy::SkipIfRunning,
                missing_target_policy: crate::MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(4),
            })
            .await?;
        let atomic_after_create = store.atomic_calls.load(Ordering::SeqCst);

        service
            .update(
                &created.schedule_id,
                UpdateScheduleRequest {
                    expected_revision: Some(created.revision),
                    trigger: Some(TriggerSpec::Interval(IntervalTriggerSpec {
                        start_at_utc: Utc::now() + Duration::minutes(2),
                        every_seconds: 120,
                        end_at_utc: None,
                    })),
                    ..UpdateScheduleRequest::default()
                },
            )
            .await?;

        assert!(
            store.atomic_calls.load(Ordering::SeqCst) > atomic_after_create,
            "update should route through the atomic schedule mutation seam"
        );
        assert_eq!(
            store.standalone_schedule_commits.load(Ordering::SeqCst),
            0,
            "update should not fall back to standalone schedule commits"
        );
        Ok(())
    }

    /// A create or an update that states an expiry and an overdue choice
    /// reaches the store as writes of a schedule that already holds both.
    /// The released machine input and its companions are applied under one
    /// hold of the schedule authority before anything is written, so no
    /// write the store ever sees shows the schedule without what the act
    /// stated, and a crash between them cannot be observed.
    #[tokio::test]
    async fn no_schedule_write_lacks_the_expiry_or_the_choice_its_act_stated()
    -> Result<(), ScheduleDomainError> {
        let store = Arc::new(AtomicMutationProbeStore::new());
        let service = ScheduleService::new(store.clone() as Arc<dyn ScheduleStore>);
        let expires_at_utc = Utc
            .timestamp_millis_opt((Utc::now() + Duration::days(2)).timestamp_millis())
            .single()
            .expect("millisecond timestamp");

        let created = service
            .create_with_options(
                CreateScheduleRequest {
                    name: Some("one-write".into()),
                    description: None,
                    trigger: TriggerSpec::Interval(IntervalTriggerSpec {
                        start_at_utc: Utc::now() + Duration::minutes(1),
                        every_seconds: 60,
                        end_at_utc: None,
                    }),
                    target: TargetBinding::session(SessionTargetBinding::ExactSession {
                        session_id: SessionId::new(),
                        action: plain_prompt_action(),
                    }),
                    misfire_policy: MisfirePolicy::CatchUpWithin { window_seconds: 60 },
                    overlap_policy: OverlapPolicy::SkipIfRunning,
                    missing_target_policy: crate::MissingTargetPolicy::MarkMisfired,
                    labels: BTreeMap::new(),
                    planning_horizon_days: Some(1),
                    planning_horizon_occurrences: Some(4),
                },
                &crate::ScheduleDefinitionOptions::default()
                    .with_expiry(crate::ScheduleExpiryChange::Set(expires_at_utc))
                    .with_overdue(crate::OverdueCatchUp::LatestOnly),
            )
            .await?;
        let written = store.written(&created.schedule_id);
        assert!(!written.is_empty(), "the create wrote the schedule");
        for schedule in &written {
            assert_eq!(
                schedule.expires_at_utc(),
                Some(expires_at_utc),
                "revision {:?}: no write of the created schedule lacks its expiry",
                schedule.revision
            );
            assert_eq!(schedule.overdue(), crate::OverdueCatchUp::LatestOnly);
        }

        // An update that moves the expiry and names the other choice.
        let moved_utc = expires_at_utc + Duration::days(1);
        let writes_before = written.len();
        service
            .update_with_options(
                &created.schedule_id,
                UpdateScheduleRequest::default(),
                &crate::ScheduleDefinitionOptions::default()
                    .with_expiry(crate::ScheduleExpiryChange::Set(moved_utc))
                    .with_overdue(crate::OverdueCatchUp::Each),
            )
            .await?;
        let written = store.written(&created.schedule_id);
        let after_update = &written[writes_before..];
        assert!(!after_update.is_empty(), "the update wrote the schedule");
        for schedule in after_update {
            assert!(
                schedule.revision > created.revision,
                "the update's writes are of the new revision"
            );
            assert_eq!(
                schedule.expires_at_utc(),
                Some(moved_utc),
                "no write of the revised schedule holds the old expiry"
            );
            assert_eq!(schedule.overdue(), crate::OverdueCatchUp::Each);
        }
        assert_eq!(
            store.standalone_schedule_commits.load(Ordering::SeqCst),
            0,
            "neither act wrote the schedule apart from its occurrences"
        );
        Ok(())
    }

    async fn a_paused_schedule(service: &ScheduleService) -> Result<Schedule, ScheduleDomainError> {
        let created = service
            .create(CreateScheduleRequest {
                name: Some("paused".into()),
                description: None,
                trigger: TriggerSpec::Interval(IntervalTriggerSpec {
                    start_at_utc: Utc::now() + Duration::minutes(1),
                    every_seconds: 60,
                    end_at_utc: None,
                }),
                target: materialize_on_demand_target("initial prompt"),
                misfire_policy: MisfirePolicy::Skip,
                overlap_policy: OverlapPolicy::SkipIfRunning,
                missing_target_policy: crate::MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(4),
            })
            .await?;
        service.pause(&created.schedule_id).await
    }

    /// An update and a resume through `update_and_resume` are one write: a
    /// paused schedule whose target the update changes is answered active at
    /// the next revision with that revision's occurrences planned, and the
    /// store took one commit for it.
    #[tokio::test]
    async fn an_update_and_a_resume_are_written_in_one_commit() -> Result<(), ScheduleDomainError> {
        let store = Arc::new(AtomicMutationProbeStore::new());
        let service = ScheduleService::new(store.clone() as Arc<dyn ScheduleStore>);
        let paused = a_paused_schedule(&service).await?;
        assert_eq!(paused.phase, crate::SchedulePhase::Paused);
        let atomic_before = store.atomic_calls.load(Ordering::SeqCst);
        let standalone_before = store.standalone_schedule_commits.load(Ordering::SeqCst);

        let resumed = service
            .update_and_resume(
                &paused.schedule_id,
                UpdateScheduleRequest {
                    expected_revision: Some(paused.revision),
                    target: Some(materialize_on_demand_target("changed prompt")),
                    ..UpdateScheduleRequest::default()
                },
            )
            .await?;

        assert_eq!(resumed.phase, crate::SchedulePhase::Active);
        assert_eq!(resumed.revision, paused.revision.next());
        assert_eq!(
            resumed.target,
            materialize_on_demand_target("changed prompt")
        );
        assert_eq!(
            store.atomic_calls.load(Ordering::SeqCst) - atomic_before,
            1,
            "the update and the resume are one commit"
        );
        assert_eq!(
            store.standalone_schedule_commits.load(Ordering::SeqCst),
            standalone_before,
            "and no commit beside it"
        );
        assert_eq!(service.get(&paused.schedule_id).await?, resumed);
        let planned = service
            .list_occurrences(&paused.schedule_id)
            .await?
            .into_iter()
            .filter(|occurrence| {
                occurrence.phase == OccurrencePhase::Pending
                    && occurrence.schedule_revision == resumed.revision
            })
            .count();
        assert!(
            planned > 0,
            "the resumed revision's occurrences are planned"
        );
        Ok(())
    }

    /// An update and a resume whose update is refused write nothing: the
    /// schedule stays paused as it was, at the revision it had.
    #[tokio::test]
    async fn a_refused_update_and_resume_writes_nothing() -> Result<(), ScheduleDomainError> {
        let store = Arc::new(AtomicMutationProbeStore::new());
        let service = ScheduleService::new(store.clone() as Arc<dyn ScheduleStore>);
        let paused = a_paused_schedule(&service).await?;
        let atomic_before = store.atomic_calls.load(Ordering::SeqCst);
        let standalone_before = store.standalone_schedule_commits.load(Ordering::SeqCst);

        let refused = service
            .update_and_resume(
                &paused.schedule_id,
                UpdateScheduleRequest {
                    expected_revision: Some(paused.revision.next()),
                    target: Some(materialize_on_demand_target("changed prompt")),
                    ..UpdateScheduleRequest::default()
                },
            )
            .await;

        assert!(
            matches!(refused, Err(ScheduleDomainError::InvalidSchedule(_))),
            "{refused:?}"
        );
        assert_eq!(store.atomic_calls.load(Ordering::SeqCst), atomic_before);
        assert_eq!(
            store.standalone_schedule_commits.load(Ordering::SeqCst),
            standalone_before
        );
        assert_eq!(service.get(&paused.schedule_id).await?, paused);
        Ok(())
    }

    /// The effects of a composed write's first transition are judged
    /// against the schedule that transition left and by nothing else. A
    /// notice that names the phase the composed write will commit, or a
    /// revision the transition did not leave, describes neither and is
    /// refused before the commit.
    #[tokio::test]
    async fn a_first_transitions_notice_must_describe_the_schedule_it_left()
    -> Result<(), ScheduleDomainError> {
        let service =
            ScheduleService::new(Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>);
        let paused = a_paused_schedule(&service).await?;
        let revised = || {
            Schedule::apply(
                Some(paused.clone()),
                ScheduleLifecycleInput::Update {
                    request: UpdateScheduleRequest {
                        target: Some(materialize_on_demand_target("changed prompt")),
                        ..UpdateScheduleRequest::default()
                    },
                    at_utc: Utc::now(),
                },
            )
            .map_err(|error| ScheduleDomainError::InvalidSchedule(error.to_string()))
        };

        let as_generated = revised()?;
        assert_eq!(as_generated.schedule().phase, crate::SchedulePhase::Paused);
        assert_eq!(as_generated.schedule().revision, paused.revision.next());
        let notices = as_generated
            .effects()
            .iter()
            .filter(|effect| matches!(effect, ScheduleLifecycleEffect::EmitScheduleNotice { .. }))
            .count();
        assert_eq!(notices, 1, "a revise of a paused schedule emits one notice");
        assert_eq!(
            effects_judged_at_composition(&as_generated)?,
            as_generated.effects().len(),
            "the generated effects describe the schedule the revise left"
        );

        let mut of_the_committed_phase = revised()?;
        for effect in &mut of_the_committed_phase.effects {
            if let ScheduleLifecycleEffect::EmitScheduleNotice { new_state, .. } = effect {
                *new_state = crate::SchedulePhase::Active;
            }
        }
        assert!(
            matches!(
                effects_judged_at_composition(&of_the_committed_phase),
                Err(ScheduleDomainError::Internal(_))
            ),
            "a notice of the phase the composed write commits does not describe the paused \
             schedule the revise left"
        );

        let mut of_another_revision = revised()?;
        for effect in &mut of_another_revision.effects {
            if let ScheduleLifecycleEffect::EmitScheduleNotice { revision, .. } = effect {
                *revision = paused.revision;
            }
        }
        assert!(
            matches!(
                effects_judged_at_composition(&of_another_revision),
                Err(ScheduleDomainError::Internal(_))
            ),
            "a notice of the revision before the revise does not describe the schedule the \
             revise left"
        );
        Ok(())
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
                comms_name: Some("scheduled-worker".into()),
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

    fn mob_helper_target(options: HelperOptionsSpec) -> TargetBinding {
        TargetBinding::Mob(Box::new(MobTargetBinding::SpawnHelper {
            mob_id: "ops".to_string(),
            member_id: "helper".to_string(),
            prompt: "check state".to_string(),
            options,
        }))
    }

    fn resolved_spawn_snapshot_fixture() -> ResolvedSpawnSnapshot {
        ResolvedSpawnSnapshot {
            tool_filter: meerkat_core::tool_scope::ToolFilter::Allow(ToolNameSet::from_iter([
                "shell".to_string(),
            ])),
            tool_filter_witnesses: Default::default(),
        }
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

    /// A target that creates a session from `write`'s create spec.
    fn session_created_from(write: impl FnOnce(&mut SessionMaterializationSpec)) -> TargetBinding {
        let mut target = materialize_on_demand_target("scheduled prompt");
        if let TargetBinding::Session(binding) = &mut target
            && let SessionTargetBinding::MaterializeOnDemandSession { create, .. } =
                binding.as_mut()
        {
            write(create);
        }
        target
    }

    /// A LABEL THE HOST KEEPS IS NO MEMBER OF A CREATE SPEC. A service whose
    /// host kept a session label takes no create and no update whose create
    /// spec carries it, as a label or as a label of the peer metadata, in
    /// any letter case: the write is refused as an invalid schedule that
    /// names the key as the spec writes it, and nothing is stored or
    /// changed. Another label is taken, and a service whose host kept none
    /// takes the same spec.
    #[tokio::test]
    async fn a_service_takes_no_create_spec_with_a_label_its_host_keeps() {
        let with_target = |name: &str, target: TargetBinding| {
            let mut request = interval_request(name, Utc::now(), 3600, 1);
            request.target = target;
            request
        };
        let specs: [(&str, fn(&mut SessionMaterializationSpec)); 3] = [
            ("desk.owner", |spec| {
                spec.labels.insert("desk.owner".into(), "someone".into());
            }),
            ("Desk.Owner", |spec| {
                spec.labels.insert("Desk.Owner".into(), "someone".into());
            }),
            ("desk.owner", |spec| {
                spec.peer_meta =
                    Some(meerkat_core::PeerMeta::default().with_label("desk.owner", "someone"));
            }),
        ];

        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::new()));
        service.reserve_session_label("Desk.Owner");
        assert_eq!(
            service.reserved_session_labels(),
            vec!["desk.owner".to_string()]
        );
        let own = service
            .create(with_target(
                "another-label",
                session_created_from(|spec| {
                    spec.labels.insert("team".into(), "reports".into());
                }),
            ))
            .await
            .expect("another label is taken");

        for (key, write) in specs {
            let refused = service
                .create(with_target("kept-label", session_created_from(write)))
                .await;
            assert!(
                matches!(
                    &refused,
                    Err(ScheduleDomainError::InvalidSchedule(text)) if text.contains(key)
                ),
                "a create that carries {key} is refused naming it: {refused:?}"
            );
            let refused = service
                .update(
                    &own.schedule_id,
                    UpdateScheduleRequest {
                        target: Some(session_created_from(write)),
                        ..UpdateScheduleRequest::default()
                    },
                )
                .await;
            assert!(
                matches!(
                    &refused,
                    Err(ScheduleDomainError::InvalidSchedule(text)) if text.contains(key)
                ),
                "an update that carries {key} is refused naming it: {refused:?}"
            );
        }
        assert_eq!(
            service.list().await.expect("list"),
            vec![own],
            "nothing is stored and nothing is changed"
        );

        let keeps_none = ScheduleService::new(Arc::new(MemoryScheduleStore::new()));
        for (index, (key, write)) in specs.into_iter().enumerate() {
            let taken = keeps_none
                .create(with_target(
                    &format!("kept-by-no-host-{index}"),
                    session_created_from(write),
                ))
                .await;
            assert!(
                taken.is_ok(),
                "a host that kept no label takes {key}: {taken:?}"
            );
        }
    }

    /// A REALM IN A CREATE SPEC IS THE SCHEDULE'S OWN OR NONE, AT THE WRITE.
    /// A service takes no create and no update whose create spec names a
    /// realm that is not the realm the service stands in: the write is
    /// refused as an invalid schedule that names the member, and nothing is
    /// stored or changed, so no schedule is stored whose fire could never
    /// build its session. A spec that names that realm, and one that names
    /// none, are taken. Where the service states no realm, a spec that names
    /// none is taken and one that names any realm is refused.
    #[tokio::test]
    async fn a_service_takes_no_create_spec_that_names_a_realm_other_than_its_own() {
        let realm = |slug: &str| meerkat_core::RealmId::parse(slug).expect("realm id");
        let request = |name: &str, named: Option<&str>| {
            let mut request = interval_request(name, Utc::now(), 3600, 1);
            request.target = session_created_from(|spec| {
                spec.realm_id = named.map(str::to_string);
            });
            request
        };
        let names_the_member = |answer: &Result<Schedule, ScheduleDomainError>| {
            matches!(
                answer,
                Err(ScheduleDomainError::InvalidSchedule(text)) if text.contains("realm_id")
            )
        };
        for (case, stated, named, taken) in [
            ("none named, a realm stated", Some("home"), None, true),
            (
                "the service's own realm named",
                Some("home"),
                Some("home"),
                true,
            ),
            ("another realm named", Some("home"), Some("another"), false),
            ("none named, none stated", None, None, true),
            ("a realm named, none stated", None, Some("home"), false),
        ] {
            let service = ScheduleService::new(Arc::new(MemoryScheduleStore::new()));
            service.stand_in_realm(stated.map(realm));
            let own = service
                .create(request("names-no-realm", None))
                .await
                .expect("a spec that names no realm is taken");

            let created = service.create(request("names-a-realm", named)).await;
            let updated = service
                .update(
                    &own.schedule_id,
                    UpdateScheduleRequest {
                        target: Some(request("names-a-realm", named).target),
                        ..UpdateScheduleRequest::default()
                    },
                )
                .await;
            if taken {
                assert!(created.is_ok(), "{case}: a create is taken: {created:?}");
                assert!(updated.is_ok(), "{case}: an update is taken: {updated:?}");
            } else {
                assert!(
                    names_the_member(&created),
                    "{case}: a create is refused naming the member: {created:?}"
                );
                assert!(
                    names_the_member(&updated),
                    "{case}: an update is refused naming the member: {updated:?}"
                );
                assert_eq!(
                    service.list().await.expect("list"),
                    vec![own],
                    "{case}: nothing is stored and nothing is changed"
                );
            }
        }
    }

    /// THE THIRD WRITE DOOR. An update that also resumes the schedule
    /// ([`ScheduleService::update_and_resume`]) is held to the rule a create
    /// and an update are held to: a target whose create spec names a realm
    /// that is not the realm the service stands in is refused as an invalid
    /// schedule that names the member, and the paused schedule is left as
    /// it was, still paused. A target that names that realm, or none, is
    /// taken, and the schedule runs again.
    #[tokio::test]
    async fn an_update_and_resume_takes_no_create_spec_that_names_a_realm_other_than_its_own() {
        let naming = |named: Option<&str>| UpdateScheduleRequest {
            target: Some(session_created_from(|spec| {
                spec.realm_id = named.map(str::to_string);
            })),
            ..UpdateScheduleRequest::default()
        };
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::new()));
        service.stand_in_realm(Some(
            meerkat_core::RealmId::parse("home").expect("realm id"),
        ));
        let mut request = interval_request("paused", Utc::now(), 3600, 1);
        request.target = session_created_from(|_| {});
        let created = service.create(request).await.expect("create");
        let paused = service.pause(&created.schedule_id).await.expect("pause");

        let refused = service
            .update_and_resume(&created.schedule_id, naming(Some("another")))
            .await;
        assert!(
            matches!(
                &refused,
                Err(ScheduleDomainError::InvalidSchedule(text)) if text.contains("realm_id")
            ),
            "another realm named: refused naming the member: {refused:?}"
        );
        assert_eq!(
            service.get(&created.schedule_id).await.expect("get"),
            paused,
            "the schedule is left as it was, still paused"
        );

        for named in [Some("home"), None] {
            let resumed = service
                .update_and_resume(&created.schedule_id, naming(named))
                .await;
            assert!(
                matches!(&resumed, Ok(schedule) if schedule.phase == SchedulePhase::Active),
                "{named:?} named: taken, and the schedule runs again: {resumed:?}"
            );
            service.pause(&created.schedule_id).await.expect("pause");
        }
    }

    /// A SCHEDULE STORED BEFORE THE RULE STAYS ITS OWNER'S TO READ, REPAIR
    /// AND DELETE. A schedule whose create spec names a realm that is not
    /// the realm the service stands in was taken by an earlier release
    /// (here it is written through a service over the same store that stood
    /// in that realm). The rule at the write changes nothing of it: the
    /// service reads it and lists it with its spec as stored, lists its
    /// occurrences, pauses and resumes it, takes an update that writes no
    /// target, and deletes it. Only a write that would store such a spec
    /// again is refused, and the update that repairs the schedule, its
    /// target again naming no realm, is taken.
    #[tokio::test]
    async fn a_schedule_stored_with_another_realm_is_still_read_repaired_and_deleted() {
        let realm = |slug: &str| meerkat_core::RealmId::parse(slug).expect("realm id");
        let naming = |named: Option<&str>| {
            session_created_from(|spec| {
                spec.realm_id = named.map(str::to_string);
            })
        };
        let stored_naming_another = |name: &str| {
            let mut request = interval_request(name, Utc::now(), 3600, 1);
            request.target = naming(Some("another"));
            request
        };
        let store: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::new());
        let earlier = ScheduleService::new(Arc::clone(&store));
        earlier.stand_in_realm(Some(realm("another")));
        let kept = earlier
            .create(stored_naming_another("kept"))
            .await
            .expect("stored through the earlier service");
        let dropped = earlier
            .create(stored_naming_another("dropped"))
            .await
            .expect("stored through the earlier service");

        let service = ScheduleService::new(store);
        service.stand_in_realm(Some(realm("home")));
        assert_eq!(
            service.get(&kept.schedule_id).await.expect("get"),
            kept,
            "the schedule reads with its spec as stored"
        );
        let listed = service.list().await.expect("list");
        assert!(
            listed.len() == 2 && listed.contains(&kept) && listed.contains(&dropped),
            "both are listed as stored: {listed:?}"
        );
        assert!(
            !service
                .list_occurrences(&kept.schedule_id)
                .await
                .expect("occurrences")
                .is_empty(),
            "its occurrences are read"
        );
        service.pause(&kept.schedule_id).await.expect("pause");
        service.resume(&kept.schedule_id).await.expect("resume");
        let renamed = service
            .update(
                &kept.schedule_id,
                UpdateScheduleRequest {
                    name: Some("renamed".into()),
                    ..UpdateScheduleRequest::default()
                },
            )
            .await
            .expect("an update that writes no target is taken");
        assert_eq!(
            renamed.target, kept.target,
            "and leaves the stored spec as it was"
        );

        let again = service
            .update(
                &kept.schedule_id,
                UpdateScheduleRequest {
                    target: Some(naming(Some("another"))),
                    ..UpdateScheduleRequest::default()
                },
            )
            .await;
        assert!(
            matches!(
                &again,
                Err(ScheduleDomainError::InvalidSchedule(text)) if text.contains("realm_id")
            ),
            "writing the same spec again is refused: {again:?}"
        );
        let repaired = service
            .update(
                &kept.schedule_id,
                UpdateScheduleRequest {
                    target: Some(naming(None)),
                    ..UpdateScheduleRequest::default()
                },
            )
            .await
            .expect("the target written again, naming no realm, is taken");
        assert_eq!(
            repaired
                .target
                .session_creation_spec()
                .and_then(|create| create.realm_id.clone()),
            None,
            "the repaired schedule names no realm"
        );

        service
            .delete(&dropped.schedule_id)
            .await
            .expect("the schedule is deleted");
    }

    /// A create-time identity judgement a test fixes.
    struct FixedIdentityProbe(IdentityTargetDeliverability);

    #[async_trait::async_trait]
    impl ScheduleIdentityTargetProbe for FixedIdentityProbe {
        async fn probe_identity_target(
            &self,
            _binding: &crate::IdentityTargetBinding,
        ) -> Result<IdentityTargetDeliverability, ScheduleDomainError> {
            Ok(self.0.clone())
        }
    }

    /// The service holds attached probes weakly: the earliest live one
    /// judges, the next one judges once the first owner drops its probe, and
    /// with every probe gone identity targets are refused as `DriverStopped`
    /// while other targets are still never judged.
    #[tokio::test]
    async fn identity_targets_are_judged_by_the_earliest_live_attached_probe() {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::new()));
        service
            .create(identity_create_request("domain:ops", plain_prompt_action()))
            .await
            .expect("without an attached probe identity targets are not judged");

        let refusing: Arc<dyn ScheduleIdentityTargetProbe> = Arc::new(FixedIdentityProbe(
            IdentityTargetDeliverability::NeverDeliverable {
                detail: Some("refused by the first probe".into()),
            },
        ));
        let vouching: Arc<dyn ScheduleIdentityTargetProbe> = Arc::new(FixedIdentityProbe(
            IdentityTargetDeliverability::Deliverable,
        ));
        service.attach_identity_target_probe(&refusing);
        // Clones share the attached probes.
        service.clone().attach_identity_target_probe(&vouching);
        let refused = service
            .create(identity_create_request("domain:ops", plain_prompt_action()))
            .await
            .expect_err("the earliest live probe judges");
        assert!(
            matches!(
                &refused,
                ScheduleDomainError::InvalidSchedule(reason)
                    if reason.contains("refused by the first probe")
            ),
            "expected the first probe's refusal, found {refused:?}"
        );

        drop(refusing);
        service
            .create(identity_create_request("domain:ops", plain_prompt_action()))
            .await
            .expect("the next live probe judges once the first is gone");

        drop(vouching);
        let stopped = service
            .create(identity_create_request("domain:ops", plain_prompt_action()))
            .await
            .expect_err("no live probe is left to judge identity targets");
        assert!(
            matches!(stopped, ScheduleDomainError::DriverStopped),
            "expected DriverStopped, found {stopped:?}"
        );
        service
            .create(CreateScheduleRequest {
                target: materialize_on_demand_target("still stored"),
                ..identity_create_request("domain:ops", plain_prompt_action())
            })
            .await
            .expect("session targets are never judged");
    }

    fn agent(name: &str) -> meerkat_core::PrincipalRef {
        meerkat_core::PrincipalRef::new(meerkat_core::PrincipalKind::PersonalAgent, name)
            .expect("agent principal")
    }

    /// A commissioned service records its agent on every create and
    /// redefinition, never a request value, and an uncommissioned one records
    /// none. The record survives the store's JSON, and a row written before
    /// the field existed reads as uncommissioned.
    #[tokio::test]
    async fn creates_and_updates_record_the_commissioning_agent() {
        let store: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::new());
        let agent_a = ScheduleService::new_commissioned(Arc::clone(&store), agent("agent-a"));
        assert_eq!(agent_a.commissioning_agent(), Some(&agent("agent-a")));
        let created = agent_a
            .create(identity_create_request("domain:ops", plain_prompt_action()))
            .await
            .expect("create");
        assert_eq!(created.config.commissioning_agent, Some(agent("agent-a")));

        // Another agent's redefinition is commissioned by that agent.
        let agent_b = ScheduleService::new_commissioned(Arc::clone(&store), agent("agent-b"));
        let updated = agent_b
            .update(
                &created.schedule_id,
                UpdateScheduleRequest {
                    name: Some("redefined".into()),
                    ..UpdateScheduleRequest::default()
                },
            )
            .await
            .expect("update");
        assert_eq!(updated.config.commissioning_agent, Some(agent("agent-b")));
        let stored = agent_a.get(&created.schedule_id).await.expect("get");
        assert_eq!(stored.config.commissioning_agent, Some(agent("agent-b")));
        let round_trip: Schedule =
            serde_json::from_value(serde_json::to_value(&stored).expect("encode schedule"))
                .expect("decode schedule");
        assert_eq!(
            round_trip.config.commissioning_agent,
            Some(agent("agent-b"))
        );

        // A writer that commissions no agent records none on its
        // redefinition: the schedule's agent is cleared, not kept.
        let cleared = ScheduleService::new(Arc::clone(&store))
            .update(
                &created.schedule_id,
                UpdateScheduleRequest {
                    name: Some("rewritten".into()),
                    ..UpdateScheduleRequest::default()
                },
            )
            .await
            .expect("update");
        assert_eq!(cleared.config.commissioning_agent, None);
        let stored = agent_a.get(&created.schedule_id).await.expect("get");
        assert_eq!(stored.config.commissioning_agent, None);

        let ungoverned = ScheduleService::new(store)
            .create(identity_create_request("domain:ops", plain_prompt_action()))
            .await
            .expect("create");
        assert_eq!(ungoverned.config.commissioning_agent, None);
        let encoded = serde_json::to_value(&ungoverned).expect("encode schedule");
        assert!(
            encoded.get("commissioning_agent").is_none(),
            "an uncommissioned schedule writes no agent, as rows did before the field"
        );
        let decoded: Schedule = serde_json::from_value(encoded).expect("decode schedule");
        assert_eq!(decoded.config.commissioning_agent, None);
    }
}
