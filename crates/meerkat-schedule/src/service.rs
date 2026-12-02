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
/// [`ScheduleService`] reserves it from its construction
/// ([`ScheduleService::reserve_host_runnable`]): a caller's door refuses a
/// schedule on it over every service of every process that opens the store,
/// whether or not that process serves waits. A wait's timer on it stays a
/// schedule a caller lists, reads, pauses and deletes.
pub const WORKGRAPH_WAIT_RUNNABLE: &str = "meerkat.workgraph.wait.v1";

/// The host runnable the carrier of a WorkGraph wait is armed on. Every
/// [`ScheduleService`] keeps it as the host's own from its construction
/// ([`ScheduleService::reserve_host_owned_runnable`]): a carrier is not a
/// caller's to list, read or write at the door of any service over the
/// store.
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

/// The revision a schedule is created with: the schedule lifecycle
/// machine's initial revision, which a create leaves as it is and every
/// revise raises by one. A schedule above it has earlier revisions, whose
/// occurrences may have fired.
const FIRST_SCHEDULE_REVISION: ScheduleRevision = ScheduleRevision(1);

/// What an attempt of [`ScheduleService::act_on_the_schedule_as_it_is`]
/// reads from the store before it applies its operation.
#[derive(Clone, Copy)]
enum AttemptReads {
    /// The schedule: a pause, a delete, a pause for the target. They plan
    /// nothing.
    TheSchedule,
    /// The schedule and its pending occurrences: a resume, a resume for the
    /// target, an update. They plan from both.
    TheScheduleAndItsPendingOccurrences,
}

/// What one attempt read, and what is read again after a refused commit to
/// tell whether another writer changed any of it.
#[derive(Clone, PartialEq)]
struct ReadForAnAttempt {
    schedule: Schedule,
    /// The schedule's pending occurrences, in the store's order, for an
    /// attempt that plans; empty, and not read, for one that does not.
    pending: Vec<Occurrence>,
}

/// How many more times an operation that acts on the schedule as it is (a
/// pause, a resume or a delete), or an update, is applied after the store
/// refused its commit as overtaken by another writer. Each further time
/// needs another writer's commit between this operation's read and its
/// commit, and the service's own operations wait for one another, so a few
/// cover the writers of another process; a refusal of the last one is the
/// answer.
const AS_IT_IS_FURTHER_ATTEMPTS: usize = 3;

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
            agent_session_creation: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            reserved_host_runnables: Arc::new(std::sync::Mutex::new(kept(WORKGRAPH_WAIT_RUNNABLE))),
            host_owned_runnables: Arc::new(std::sync::Mutex::new(kept(
                WORKGRAPH_WAIT_CARRIER_RUNNABLE,
            ))),
        }
    }

    /// Keep the host runnable `runnable` for the host: from now on a
    /// caller's door (the schedule tools, a surface's typed create and
    /// update) refuses a schedule on it and an update that retargets one to
    /// it ([`Self::refuse_reserved_host_runnable`]). Every clone of this
    /// service shares the list. It holds [`WORKGRAPH_WAIT_RUNNABLE`] from the
    /// service's construction and, beyond that, exactly the names handed
    /// in: no other name is reserved by its spelling. The service's own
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
    /// [`WORKGRAPH_WAIT_CARRIER_RUNNABLE`] from the service's construction
    /// and, beyond that, exactly the names handed in. The service's own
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
    /// the WorkGraph wait host's carrier from its construction
    /// ([`Self::new`]) and no kept name is ever given up, so this answers
    /// `true` on every service: a door that hides the host's schedules
    /// always has one name to look for.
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
        request
            .validate_public_api()
            .map_err(ScheduleDomainError::InvalidSchedule)?;
        self.refuse_undeliverable_identity_target(&request.target)
            .await?;
        let _planning_guard = self.planning_lock.lock().await;
        let mut mutator = Schedule::apply(None, ScheduleLifecycleInput::Create(request))
            .map_err(|error| ScheduleDomainError::InvalidSchedule(error.to_string()))?;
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
        self.store
            .get_schedule(schedule_id)
            .await?
            .ok_or_else(|| ScheduleStoreError::ScheduleNotFound {
                schedule_id: schedule_id.clone(),
            })
            .map_err(Into::into)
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
        self.update_through(schedule_id, request, false).await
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
        self.update_through(schedule_id, request, true).await
    }

    async fn update_through(
        &self,
        schedule_id: &ScheduleId,
        request: UpdateScheduleRequest,
        callers_door: bool,
    ) -> Result<Schedule, ScheduleDomainError> {
        request
            .validate_public_api()
            .map_err(ScheduleDomainError::InvalidSchedule)?;
        if let Some(target) = &request.target {
            self.refuse_undeliverable_identity_target(target).await?;
        }
        let _planning_guard = self.planning_lock.lock().await;
        self.act_on_the_schedule_as_it_is(
            schedule_id,
            "update",
            AttemptReads::TheScheduleAndItsPendingOccurrences,
            |read| {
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
                    self.update_once(read.schedule, read.pending, request).await
                }
            },
        )
        .await
    }

    async fn update_once(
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
        request
            .validate_public_api()
            .map_err(ScheduleDomainError::InvalidSchedule)?;
        if let Some(target) = &request.target {
            self.refuse_undeliverable_identity_target(target).await?;
        }
        let _planning_guard = self.planning_lock.lock().await;
        self.act_on_the_schedule_as_it_is(
            schedule_id,
            "update and resume",
            AttemptReads::TheScheduleAndItsPendingOccurrences,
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
    /// operation names no revision, so it has no state of the schedule to
    /// lose. Its commit carries the state the schedule had when the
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
    /// planner plans from. Where either differs, another writer changed it,
    /// and the operation is applied again to what that writer left. Where
    /// both are as the attempt read them, nobody overtook it: the store
    /// refused the write for a reason of its own (its rule of one
    /// occurrence for one due time is one: a revision that already holds an
    /// occurrence, no longer pending, for a due time the planner plans),
    /// the same attempt would be refused again, and repeating the call
    /// cannot help either. That refusal is answered at once as this
    /// service's internal error, with the store's reason, and not as the
    /// store's concurrency class, which tells a caller that another writer
    /// was faster and that the call can be made again.
    ///
    /// Why those two reads are enough (read from the three commits these
    /// operations make and from every writer of the store in this
    /// repository). `commit_schedule_write` (a pause) and
    /// `commit_schedule_mutation` (a delete) refuse only on the schedule's
    /// own stored record. `commit_schedule_refill` (a resume, an update)
    /// refuses on that record and on the occurrences it is to write new: an
    /// occurrence id that is held, or a due time the revision holds. An
    /// occurrence that is new to a revision is written only by a planner,
    /// in one commit with the planning cursor on the schedule, so a planner
    /// that takes the due time first changes the schedule. The driver and a
    /// delivery change occurrences that exist (a claim, a dispatch, a
    /// completion) and write no new one: a pending occurrence the driver
    /// claims between the read and the commit was read as pending, so its
    /// due time was not planned, and the commit is not refused for it. A
    /// writer outside this repository that writes a pending occurrence
    /// straight through the store, without the schedule, is seen in the
    /// pending occurrences. What is left unseen is an occurrence written
    /// and taken out of pending between the read and the commit with the
    /// schedule untouched: the planner cannot see that one on a repeat
    /// either, so the internal error is the true answer for it too. One
    /// case is answered wrongly and accepted: when other writers change the
    /// schedule and change it back so that it reads equal in every field,
    /// its update time included (a pause and a resume inside one
    /// millisecond of the store's clock, or a store clock that steps
    /// back), the caller reads the internal error for a refusal that a
    /// repeat of the call would cure.
    async fn act_on_the_schedule_as_it_is<T, Attempt, Running>(
        &self,
        schedule_id: &ScheduleId,
        operation: &'static str,
        reads: AttemptReads,
        mut attempt: Attempt,
    ) -> Result<T, ScheduleDomainError>
    where
        Attempt: FnMut(ReadForAnAttempt) -> Running,
        Running: std::future::Future<Output = Result<T, ScheduleDomainError>>,
    {
        let mut read = self.read_for_an_attempt(schedule_id, reads).await?;
        let mut overtaken = 0usize;
        loop {
            let refusal = match attempt(read.clone()).await {
                Err(ScheduleDomainError::Store(refusal @ ScheduleStoreError::Concurrency(_))) => {
                    refusal
                }
                answer => return answer,
            };
            let left_by_others = self.read_for_an_attempt(schedule_id, reads).await?;
            if left_by_others == read {
                return Err(ScheduleDomainError::Internal(format!(
                    "the schedule store refused the write of this {operation} although no other writer changed the schedule or its pending occurrences after they were read, so applying it again cannot succeed: {refusal}"
                )));
            }
            if overtaken == AS_IT_IS_FURTHER_ATTEMPTS {
                return Err(ScheduleDomainError::Store(refusal));
            }
            overtaken += 1;
            tracing::debug!(
                schedule_id = %schedule_id,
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
        schedule_id: &ScheduleId,
        reads: AttemptReads,
    ) -> Result<ReadForAnAttempt, ScheduleDomainError> {
        let schedule = self.get(schedule_id).await?;
        let pending = match reads {
            AttemptReads::TheSchedule => Vec::new(),
            AttemptReads::TheScheduleAndItsPendingOccurrences => {
                self.pending_occurrences(schedule_id).await?
            }
        };
        Ok(ReadForAnAttempt { schedule, pending })
    }

    /// Pause the schedule as it is. A pause whose commit another writer
    /// overtook (the store refuses it as a concurrent write) is applied
    /// again, a small bounded number of times, to the schedule that writer
    /// left; a schedule that writer paused answers as a pause of a paused
    /// schedule does. Only a refusal of the last time is the answer.
    pub async fn pause(&self, schedule_id: &ScheduleId) -> Result<Schedule, ScheduleDomainError> {
        let _planning_guard = self.planning_lock.lock().await;
        self.act_on_the_schedule_as_it_is(schedule_id, "pause", AttemptReads::TheSchedule, |read| {
            self.pause_once(read.schedule)
        })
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
        let _planning_guard = self.planning_lock.lock().await;
        self.act_on_the_schedule_as_it_is(
            schedule_id,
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
        let _planning_guard = self.planning_lock.lock().await;
        self.act_on_the_schedule_as_it_is(
            schedule_id,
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
        let _planning_guard = self.planning_lock.lock().await;
        self.act_on_the_schedule_as_it_is(
            schedule_id,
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
        let _planning_guard = self.planning_lock.lock().await;
        self.act_on_the_schedule_as_it_is(
            schedule_id,
            "delete",
            AttemptReads::TheSchedule,
            |read| self.delete_once(read.schedule),
        )
        .await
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
        self.store
            .list_occurrences(OccurrenceFilter {
                schedule_id: Some(schedule_id.clone()),
                include_terminal,
                ..OccurrenceFilter::default()
            })
            .await
            .map_err(Into::into)
    }

    /// List one schedule's occurrences under an explicit store filter (phase,
    /// inclusive due bounds, limit). The filter's `schedule_id` is always
    /// replaced by `schedule_id`, so a caller cannot widen the read to other
    /// schedules.
    pub async fn list_occurrences_matching(
        &self,
        schedule_id: &ScheduleId,
        filter: OccurrenceFilter,
    ) -> Result<Vec<Occurrence>, ScheduleDomainError> {
        self.store
            .list_occurrences(OccurrenceFilter {
                schedule_id: Some(schedule_id.clone()),
                ..filter
            })
            .await
            .map_err(Into::into)
    }

    /// Read one occurrence of `schedule_id`. An occurrence that belongs to a
    /// different schedule reads as absent, exactly like an unknown id.
    pub async fn get_schedule_occurrence(
        &self,
        schedule_id: &ScheduleId,
        occurrence_id: &OccurrenceId,
    ) -> Result<Option<Occurrence>, ScheduleDomainError> {
        let occurrence = self.store.get_occurrence(occurrence_id).await?;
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
    pub async fn refill_horizon(
        &self,
        schedule_id: &ScheduleId,
    ) -> Result<Vec<Occurrence>, ScheduleDomainError> {
        let _planning_guard = self.planning_lock.lock().await;
        let schedule = self.get(schedule_id).await?;
        let store_now = self.store.get_store_time_utc().await?;
        let planned = self.plan_schedule_occurrences(&schedule, store_now).await?;
        let mut writes = planned.schedule_mutator.is_some();
        let mut refill = self.commit_planned_refill(planned).await;
        if Self::refused_by_the_store(&refill) {
            let (_schedule, planned) = self.plan_refill_from_store(schedule_id).await?;
            writes = planned.schedule_mutator.is_some();
            refill = self.commit_planned_refill(planned).await;
        }
        let occurrences = refill?;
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
        let (schedule, planned) = self
            .plan_refill_from_store(&candidate.schedule.schedule_id)
            .await?;
        if planned.schedule_mutator.is_none() {
            // The candidate's deadline is the schedule's only where nobody
            // wrote the schedule since the candidate was read. Where
            // another writer did, a deadline that writer's commit set
            // stands, and if it set none the candidate's due deadline
            // stands: the next tick offers the schedule again and records
            // it then, one tick later.
            let offered_deadline_utc =
                (schedule == candidate.schedule).then_some(candidate.refill_at_utc);
            self.settle_refill_with_nothing_planned(&schedule, offered_deadline_utc, &planned)
                .await?;
        }
        self.commit_planned_refill(planned).await
    }

    /// What a refill does for a schedule when its plan holds no planning
    /// window, so no occurrence: it records the plan's next refill time
    /// against `offered_deadline_utc`, the refill deadline the schedule was
    /// offered under, where the caller has one that is still the
    /// schedule's. Both passes of a candidate's refill end here when they
    /// plan nothing; a refusal of the record (the deadline is no longer
    /// current) is the refill's error. `refill_horizon` is offered under no
    /// deadline and records none, so it has nothing to do here.
    async fn settle_refill_with_nothing_planned(
        &self,
        schedule: &Schedule,
        offered_deadline_utc: Option<chrono::DateTime<Utc>>,
        planned: &PlannedScheduleOccurrences,
    ) -> Result<(), ScheduleDomainError> {
        if let Some(offered_deadline_utc) = offered_deadline_utc {
            self.store
                .record_refill_deadline_if_current(
                    &schedule.schedule_id,
                    schedule.revision,
                    offered_deadline_utc,
                    planned.next_refill_at_utc,
                )
                .await?;
        }
        Ok(())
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
    /// before the walk's start is not read.
    async fn plan_refill_from_store(
        &self,
        schedule_id: &ScheduleId,
    ) -> Result<(Schedule, PlannedScheduleOccurrences), ScheduleDomainError> {
        let schedule = self.get(schedule_id).await?;
        let store_now_utc = self.store.get_store_time_utc().await?;
        let mut held = self
            .store
            .list_occurrences(OccurrenceFilter {
                schedule_id: Some(schedule.schedule_id.clone()),
                include_terminal: false,
                phase: Some(OccurrencePhase::Pending),
                ..OccurrenceFilter::default()
            })
            .await?;
        let walk_start_utc = newest_planned_due_utc(&schedule, &held)
            .unwrap_or_else(|| store_now_utc - Duration::minutes(1));
        let from_the_walk_start = self
            .store
            .list_occurrences(OccurrenceFilter {
                schedule_id: Some(schedule.schedule_id.clone()),
                include_terminal: true,
                due_after_utc: Some(walk_start_utc),
                ..OccurrenceFilter::default()
            })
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
        Ok((schedule, planned))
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
        if occurrence.target_snapshot == current.target {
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

    pub async fn bind_materialized_session_for_occurrence(
        &self,
        occurrence: &Occurrence,
        session_id: &SessionId,
    ) -> Result<(), ScheduleDomainError> {
        let Some(schedule) = self.store.get_schedule(&occurrence.schedule_id).await? else {
            return Ok(());
        };
        if schedule.revision != occurrence.schedule_revision {
            return Ok(());
        }

        let mut updated_schedule_target = schedule.target.clone();
        let schedule_changed = updated_schedule_target.bind_materialized_session(session_id);
        if schedule_changed {
            let mutator = Schedule::apply(
                Some(schedule),
                ScheduleLifecycleInput::SyncTargetSnapshot {
                    target: updated_schedule_target,
                },
            )
            .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?;
            let expected = ExpectedScheduleTransition::from_mutator(&mutator);
            let committed = self
                .store
                .commit_schedule_write(mutator.into_authorized_write())
                .await?;
            Self::observe_schedule_transition(committed, expected)?;
            self.notify_mutation();
        }

        let pending = self
            .store
            .list_occurrences(OccurrenceFilter {
                schedule_id: Some(occurrence.schedule_id.clone()),
                include_terminal: false,
                phase: Some(OccurrencePhase::Pending),
                ..OccurrenceFilter::default()
            })
            .await?;

        let mut updated_pending = Vec::new();
        for pending_occurrence in pending {
            if pending_occurrence.schedule_revision != occurrence.schedule_revision {
                continue;
            }
            let mut updated_target = pending_occurrence.target_snapshot.clone();
            if updated_target.bind_materialized_session(session_id) {
                let mutator = pending_occurrence
                    .apply(crate::OccurrenceLifecycleInput::SyncTargetSnapshot {
                        target_snapshot: updated_target,
                    })
                    .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?;
                updated_pending.push(mutator.into_authorized_write());
            }
        }

        let pending_changed = !updated_pending.is_empty();
        if pending_changed {
            let commits = self.store.commit_occurrence_writes(updated_pending).await?;
            for commit in commits {
                Self::observe_effectless_occurrence_commit(commit)?;
            }
            self.notify_mutation();
        }

        Ok(())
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
        Ok(self
            .store
            .list_occurrences(OccurrenceFilter {
                schedule_id: Some(schedule_id.clone()),
                include_terminal: false,
                phase: Some(OccurrencePhase::Pending),
                ..OccurrenceFilter::default()
            })
            .await?)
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
    /// schedule had a delivery started (`dispatched_at_utc` is set).
    ///
    /// A revise clears the planning cursor, so the new revision's walks start
    /// behind due times the old revision held. One the old revision already
    /// delivered is not planned again; one whose old occurrence was never
    /// delivered (pending at the revise, or claimed with no dispatch started)
    /// is not in this set, and the new revision plans it.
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
            .store
            .list_occurrences(OccurrenceFilter {
                schedule_id: Some(schedule.schedule_id.clone()),
                include_terminal: true,
                due_after_utc: Some(read_from_utc),
                ..OccurrenceFilter::default()
            })
            .await?;
        Ok(from_the_walk_start
            .into_iter()
            .filter(|occurrence| {
                occurrence.schedule_revision < schedule.revision
                    && occurrence.dispatched_at_utc.is_some()
            })
            .map(|occurrence| occurrence.due_at_utc)
            .collect())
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
        if schedule.phase != SchedulePhase::Active {
            return Ok(PlannedScheduleOccurrences::default());
        }

        let horizon_duration = Duration::days(i64::from(schedule.config.planning_horizon_days));
        let horizon_end_utc = store_now_utc + horizon_duration;
        let existing_due: BTreeSet<_> = existing
            .iter()
            .filter(|occurrence| occurrence.schedule_revision == schedule.revision)
            .map(|occurrence| occurrence.due_at_utc)
            .collect();

        let future_pending_count = existing
            .iter()
            .filter(|occurrence| {
                occurrence.schedule_revision == schedule.revision
                    && occurrence.due_at_utc <= horizon_end_utc
                    && occurrence.phase == OccurrencePhase::Pending
            })
            .count();

        let desired_count =
            usize::try_from(schedule.config.planning_horizon_occurrences).unwrap_or(usize::MAX);
        if desired_count == 0 || future_pending_count >= desired_count {
            return Ok(PlannedScheduleOccurrences::default());
        }

        let remaining = desired_count.saturating_sub(future_pending_count);
        // The walk starts after the newest due time that was planned
        // (`newest_planned_due_utc`): a walk from an older pending
        // occurrence would plan due times that already have an occurrence.
        let cursor = newest_planned_due_utc(schedule, existing)
            .unwrap_or_else(|| store_now_utc - Duration::minutes(1));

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
            let occurrence = Occurrence::planned_write_from_schedule(
                schedule,
                next_occurrence_ordinal,
                due_at_utc,
            )
            .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?;
            next_occurrence_ordinal = next_occurrence_ordinal.next();
            planned.push(occurrence);
            if planned.len() >= remaining {
                break;
            }
        }

        let pending_after_plan = future_pending_count.saturating_add(planned.len());
        let next_refill_at_utc = if pending_after_plan >= desired_count {
            None
        } else {
            let next_cursor = planned
                .last()
                .map(|write| write.occurrence().due_at_utc)
                .unwrap_or(cursor);
            next_due_after(&schedule.trigger, Some(next_cursor))?
                .map(|next_due| (next_due - horizon_duration).max(store_now_utc))
        };

        if !planned.is_empty() {
            let Some(planning_cursor_utc) =
                planned.last().map(|write| write.occurrence().due_at_utc)
            else {
                return Ok(PlannedScheduleOccurrences {
                    occurrences: planned,
                    schedule_mutator: None,
                    next_refill_at_utc,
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
            });
        }

        Ok(PlannedScheduleOccurrences {
            occurrences: planned,
            schedule_mutator: None,
            next_refill_at_utc,
        })
    }
}

#[derive(Default)]
struct PlannedScheduleOccurrences {
    occurrences: Vec<AuthorizedOccurrenceWrite>,
    schedule_mutator: Option<ScheduleLifecycleMutator>,
    next_refill_at_utc: Option<chrono::DateTime<Utc>>,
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
        atomic_calls: AtomicUsize,
        standalone_schedule_commits: AtomicUsize,
    }

    impl AtomicMutationProbeStore {
        fn new() -> Self {
            Self {
                inner: Arc::new(MemoryScheduleStore::new()),
                atomic_calls: AtomicUsize::new(0),
                standalone_schedule_commits: AtomicUsize::new(0),
            }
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

    fn planned_due_times(planned: &PlannedScheduleOccurrences) -> Vec<chrono::DateTime<Utc>> {
        planned
            .occurrences
            .iter()
            .map(|write| write.occurrence().due_at_utc)
            .collect()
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
