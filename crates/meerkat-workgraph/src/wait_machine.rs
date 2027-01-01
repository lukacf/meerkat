//! Domain-facing seam over `WorkWaitLifecycleMachine`.
//!
//! Every change of a wait goes through the generated machine here: `Open`,
//! `ObserveDeadline`, `ObserveConditionMet`, `ObserveEvidenceCount`,
//! `ObserveItemClosed`, `RecordWakeDelivered`,
//! `RecordWakeUndeliverable` and `RecordWakeOwnerNotFound`. This module
//! reads the machine's typed verdict and the wakes it says are owed
//! (`WaiterWakeOwed`, `OwnerWakeOwed`) and mirrors them; it decides nothing
//! about how a wait or a wake ends, the age after which a wake whose owner
//! is never found ends and the comparison of an evidence count with a wait's
//! baseline included.

use chrono::{DateTime, Utc};

use crate::WorkGraphError;
use crate::machines::work_wait_lifecycle as wait_dsl;
use crate::types::{GoalAttentionTarget, WorkItemId, WorkNamespace, WorkOwnerKey};
use crate::wait::{
    WorkWait, WorkWaitCondition, WorkWaitDeadlineOutcome, WorkWaitId, WorkWaitMachineState,
    WorkWaitOn, WorkWaitStatus, WorkWaitWake, WorkWaitWakeDeliveryOutcome,
    WorkWaitWakeRecipientKind,
};

#[derive(Debug, Default, Clone, Copy)]
pub struct WorkWaitMachine;

pub use wait_dsl::{
    WorkWaitWakeAction, WorkWaitWakeEvidence, WorkWaitWakeReport, WorkWaitWakeStanding,
};

/// The host's next actions for a wake still owed. An age carrier asks
/// again at the cutoff. It never reports the cached answer as fresh.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkWaitWakePlan {
    pub report: WorkWaitWakeReport,
    pub retry: bool,
    pub carrier_at_age: bool,
}

/// What a report that the condition is met found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkWaitConditionOutcome {
    /// The wait was waiting and is satisfied now.
    Satisfied,
    /// The wait had already ended.
    AlreadyEnded,
}

/// What an observation of a wait for evidence found: an observed evidence
/// count, or the close of the wait's item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkWaitEvidenceOutcome {
    /// The observed count is not above the count the wait was opened at:
    /// the wait goes on.
    NoNewEvidence,
    /// The observed count is above the count the wait was opened at: the
    /// wait is satisfied now.
    Satisfied,
    /// The item closed while the wait went on and its condition was not
    /// met: the wait ended now, and its waiter's wake says that the item
    /// closed first.
    ItemClosedFirst,
    /// The wait had already ended.
    AlreadyEnded,
}

/// The immutable descriptor a wait is opened with.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct WorkWaitDescriptor {
    pub wait_id: WorkWaitId,
    pub realm_id: String,
    pub namespace: WorkNamespace,
    pub item_id: WorkItemId,
    pub waiter: GoalAttentionTarget,
    pub until: WorkWaitCondition,
    pub deadline_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
    /// What `until` is judged over.
    pub on: WorkWaitOn,
    /// The evidence count a wait for evidence is opened at: the wait is
    /// satisfied by the first count above it. A wait for evidence names
    /// one, and a wait for a close names none.
    pub evidence_count_at_open: Option<u64>,
}

impl WorkWaitMachine {
    /// Open a wait with its fixed deadline and, for a wait for evidence, the
    /// evidence count it is opened at.
    pub fn open(descriptor: WorkWaitDescriptor) -> Result<WorkWait, WorkGraphError> {
        let deadline_utc_ms = deadline_to_millis(descriptor.deadline_at).ok_or_else(|| {
            WorkGraphError::InvalidInput(
                "a wait's deadline must be a time after the Unix epoch".to_string(),
            )
        })?;
        let evidence_baseline = descriptor.evidence_count_at_open;
        let over_entries = judged_over_entries(descriptor.on);
        if waits_for_evidence(descriptor.until) != evidence_baseline.is_some() {
            return Err(WorkGraphError::InvalidInput(
                "a wait for evidence is opened at an evidence count, and no other wait is"
                    .to_string(),
            ));
        }
        let mut wait = WorkWait {
            wait_id: descriptor.wait_id,
            realm_id: descriptor.realm_id,
            namespace: descriptor.namespace,
            item_id: descriptor.item_id,
            waiter: descriptor.waiter,
            until: descriptor.until,
            deadline_at: descriptor.deadline_at,
            status: WorkWaitStatus::Waiting,
            created_at: descriptor.created_at,
            machine_state: WorkWaitMachineState::default(),
            wake_carrier_schedule_id: None,
            on: descriptor.on,
            evidence_count_at_open: evidence_baseline,
        };
        let effects = apply(
            &mut wait,
            wait_dsl::WorkWaitLifecycleInput::Open {
                deadline_utc_ms,
                evidence_baseline,
                over_entries,
            },
        )?;
        if !effects
            .iter()
            .any(|effect| matches!(effect, wait_dsl::WorkWaitLifecycleEffect::WaitOpened { .. }))
        {
            return Err(missing_verdict(&wait, "open"));
        }
        sync_status(&mut wait, None)?;
        Ok(wait)
    }

    /// The wait as the commit that records it holds it.
    ///
    /// A wait for evidence is met by the first evidence count above the
    /// count the commit that recorded it read. The wait a service opened
    /// carries the count that service read before the commit, so the commit
    /// opens the wait again, at `evidence_count`, the count it read itself:
    /// evidence written between the two reads is in the baseline and does
    /// not meet the wait. A wait for a close is recorded as it was opened.
    ///
    /// Opening again replaces the wait's lifecycle state, so it is done only
    /// to a wait that holds nothing but what `Open` set. The wait is
    /// compared with one opened from its own descriptor at the count it was
    /// first opened with, and refused when it differs from that in anything:
    /// a wait that is not waiting, that holds a carrier's schedule id, whose
    /// state holds anything of an ending or of a wake, or whose revision
    /// moved. The comparison names no member of the state, so it covers a
    /// member added to it later.
    pub fn opened_in_recording_commit(
        wait: WorkWait,
        evidence_count: Option<u64>,
    ) -> Result<WorkWait, WorkGraphError> {
        Self::validate_projection(&wait)?;
        if !waits_for_evidence(wait.until) {
            return Ok(wait);
        }
        let as_first_opened = Self::open(descriptor_of(&wait, wait.evidence_count_at_open))?;
        let opened_and_nothing_else =
            wait.revision() == as_first_opened.revision() && wait == as_first_opened;
        if !opened_and_nothing_else {
            return Err(WorkGraphError::InvalidInput(format!(
                "work wait {} is recorded as it was opened, before anything else happened to it",
                wait.wait_id
            )));
        }
        let evidence_count = evidence_count.ok_or_else(|| {
            WorkGraphError::Store(format!(
                "work wait {} waits for evidence and its recording commit read no evidence count",
                wait.wait_id
            ))
        })?;
        Self::open(descriptor_of(&wait, Some(evidence_count)))
    }

    /// Apply a trusted host's clock observation. `owner` is the owner who
    /// holds the item in the commit that applies this observation, if any.
    pub fn observe_deadline(
        mut wait: WorkWait,
        observed_at: DateTime<Utc>,
        owner: Option<WorkOwnerKey>,
    ) -> Result<(WorkWait, WorkWaitDeadlineOutcome, Vec<WorkWaitWake>), WorkGraphError> {
        Self::validate_projection(&wait)?;
        let observed_at_utc_ms = datetime_to_millis(observed_at).ok_or_else(|| {
            WorkGraphError::InvalidInput(
                "a wait's observation time must be a time after the Unix epoch".to_string(),
            )
        })?;
        let effects = apply(
            &mut wait,
            wait_dsl::WorkWaitLifecycleInput::ObserveDeadline {
                observed_at_utc_ms,
                owner_holds_item: owner.is_some(),
            },
        )?;
        let mut verdict = None;
        for effect in &effects {
            if let wait_dsl::WorkWaitLifecycleEffect::WaitDeadlineObserved { verdict: found } =
                effect
                && verdict.replace(*found).is_some()
            {
                return Err(WorkGraphError::Store(format!(
                    "work wait {} emitted multiple deadline verdicts",
                    wait.wait_id
                )));
            }
        }
        let outcome = match verdict.ok_or_else(|| missing_verdict(&wait, "deadline"))? {
            wait_dsl::WorkWaitDeadlineVerdict::NotDue => WorkWaitDeadlineOutcome::NotDue,
            wait_dsl::WorkWaitDeadlineVerdict::TimedOut => WorkWaitDeadlineOutcome::TimedOut,
            wait_dsl::WorkWaitDeadlineVerdict::TimedOutNoOwner => {
                WorkWaitDeadlineOutcome::TimedOutNoOwner
            }
            wait_dsl::WorkWaitDeadlineVerdict::AlreadySatisfied
            | wait_dsl::WorkWaitDeadlineVerdict::AlreadyTimedOut
            | wait_dsl::WorkWaitDeadlineVerdict::AlreadyItemClosed => {
                WorkWaitDeadlineOutcome::AlreadyEnded
            }
        };
        sync_status(&mut wait, owner.as_ref())?;
        let wakes = owed_wakes(&wait, &effects, owner)?;
        Ok((wait, outcome, wakes))
    }

    /// Report that the condition the wait waits for is met.
    pub fn observe_condition_met(
        mut wait: WorkWait,
        at: DateTime<Utc>,
    ) -> Result<(WorkWait, WorkWaitConditionOutcome, Vec<WorkWaitWake>), WorkGraphError> {
        Self::validate_projection(&wait)?;
        let at_utc_ms = datetime_to_millis(at).ok_or_else(|| {
            WorkGraphError::InvalidInput(
                "a wait's condition time must be a time after the Unix epoch".to_string(),
            )
        })?;
        let effects = apply(
            &mut wait,
            wait_dsl::WorkWaitLifecycleInput::ObserveConditionMet { at_utc_ms },
        )?;
        let mut verdict = None;
        for effect in &effects {
            if let wait_dsl::WorkWaitLifecycleEffect::WaitConditionObserved { verdict: found } =
                effect
                && verdict.replace(*found).is_some()
            {
                return Err(WorkGraphError::Store(format!(
                    "work wait {} emitted multiple condition verdicts",
                    wait.wait_id
                )));
            }
        }
        let outcome = match verdict.ok_or_else(|| missing_verdict(&wait, "condition"))? {
            wait_dsl::WorkWaitConditionVerdict::Satisfied => WorkWaitConditionOutcome::Satisfied,
            wait_dsl::WorkWaitConditionVerdict::AlreadySatisfied
            | wait_dsl::WorkWaitConditionVerdict::AlreadyTimedOut => {
                WorkWaitConditionOutcome::AlreadyEnded
            }
        };
        sync_status(&mut wait, None)?;
        let wakes = owed_wakes(&wait, &effects, None)?;
        Ok((wait, outcome, wakes))
    }

    /// Report the evidence count a wait for evidence is judged by, as the
    /// commit that applies this report counted it. The machine compares it
    /// with the count the wait was opened at: above it the wait is
    /// satisfied and owes its waiter a wake, not above it the wait goes on.
    /// A wait for a close holds no such count and refuses the report.
    pub fn observe_evidence_count(
        wait: WorkWait,
        evidence_count: u64,
        at: DateTime<Utc>,
    ) -> Result<(WorkWait, WorkWaitEvidenceOutcome, Vec<WorkWaitWake>), WorkGraphError> {
        let at_utc_ms = evidence_observation_millis(at)?;
        observe_evidence(
            wait,
            wait_dsl::WorkWaitLifecycleInput::ObserveEvidenceCount {
                evidence_count,
                at_utc_ms,
            },
        )
    }

    /// Report that the item of a wait closed, for a wait for evidence and
    /// for a wait judged over its item's entries. A wait that goes on ends,
    /// and owes its waiter a wake that says the close came first. A wait
    /// for the close of the item itself refuses the report: the close of
    /// its item is its condition ([`Self::observe_condition_met`]).
    pub fn observe_item_closed(
        wait: WorkWait,
        at: DateTime<Utc>,
    ) -> Result<(WorkWait, WorkWaitEvidenceOutcome, Vec<WorkWaitWake>), WorkGraphError> {
        let at_utc_ms = evidence_observation_millis(at)?;
        observe_evidence(
            wait,
            wait_dsl::WorkWaitLifecycleInput::ObserveItemClosed { at_utc_ms },
        )
    }

    /// Report that a host delivered the wake owed to `recipient`.
    pub fn record_wake_delivered(
        wait: WorkWait,
        recipient: WorkWaitWakeRecipientKind,
    ) -> Result<(WorkWait, WorkWaitWakeDeliveryOutcome), WorkGraphError> {
        report_wake(
            wait,
            wait_dsl::WorkWaitLifecycleInput::RecordWakeDelivered {
                recipient: machine_recipient(recipient),
            },
        )
    }

    /// Report that the wake owed to `recipient` can never be delivered: its
    /// recipient can never be woken. An owed wake ends as undeliverable,
    /// once; a wake that was delivered stays delivered.
    pub fn record_wake_undeliverable(
        wait: WorkWait,
        recipient: WorkWaitWakeRecipientKind,
    ) -> Result<(WorkWait, WorkWaitWakeDeliveryOutcome), WorkGraphError> {
        report_wake(
            wait,
            wait_dsl::WorkWaitLifecycleInput::RecordWakeUndeliverable {
                recipient: machine_recipient(recipient),
            },
        )
    }

    /// Report, at `observed_at`, that no host can find the owner of the wake
    /// owed to `recipient`. Nothing says that owner ended, so the wake is
    /// not undeliverable: it ends, with a reason of its own, only when the
    /// machine finds `observed_at` at or after the wait's deadline plus
    /// [`crate::WORK_WAIT_OWNER_NOT_FOUND_AGE`]. An earlier report changes
    /// nothing, and a wake that was delivered or ended as undeliverable is
    /// never relabelled.
    pub fn record_wake_owner_not_found(
        wait: WorkWait,
        recipient: WorkWaitWakeRecipientKind,
        observed_at: DateTime<Utc>,
    ) -> Result<(WorkWait, WorkWaitWakeDeliveryOutcome), WorkGraphError> {
        let observed_at_utc_ms = observation_millis(observed_at)?;
        report_wake(
            wait,
            wait_dsl::WorkWaitLifecycleInput::RecordWakeOwnerNotFound {
                recipient: machine_recipient(recipient),
                observed_at_utc_ms,
            },
        )
    }

    /// Report, at `observed_at`, that a host will never deliver the wake
    /// owed to `recipient`: it holds the recipient and states so by a typed
    /// fact about its own record, or the recipient is named as a mob member
    /// and the host wakes no member for it. It says nothing of another
    /// host, so the wake ages as one whose owner no host finds does: it ends
    /// only when the machine finds `observed_at` at or after the wait's
    /// deadline plus [`crate::WORK_WAIT_OWNER_NOT_FOUND_AGE`], and it ends
    /// as undeliverable, which is its cause. An earlier report changes
    /// nothing, and a wake that already ended is never relabelled.
    pub fn record_wake_never_delivered_here(
        wait: WorkWait,
        recipient: WorkWaitWakeRecipientKind,
        observed_at: DateTime<Utc>,
    ) -> Result<(WorkWait, WorkWaitWakeDeliveryOutcome), WorkGraphError> {
        let observed_at_utc_ms = observation_millis(observed_at)?;
        report_wake(
            wait,
            wait_dsl::WorkWaitLifecycleInput::RecordWakeNeverDeliveredHere {
                recipient: machine_recipient(recipient),
                observed_at_utc_ms,
            },
        )
    }

    /// Check the recovered record itself, including both recipients.
    pub fn permits_timer_retirement(wait: &WorkWait) -> bool {
        if Self::validate_projection(wait).is_err() {
            return false;
        }
        let Ok(mut authority) = wait_dsl::WorkWaitLifecycleMachineAuthority::recover_from_state(
            wait.machine_state.clone(),
        ) else {
            return false;
        };
        wait_dsl::WorkWaitLifecycleMachineMutator::apply(
            &mut authority,
            wait_dsl::WorkWaitLifecycleInput::PermitWaitTimerRetirement,
        )
        .is_ok()
    }

    // The three host projections are read-only. No synthetic wait is
    // opened and no observation can settle a durable row through them.
    fn classify(
        input: wait_dsl::WorkWaitLifecycleInput,
    ) -> Option<wait_dsl::WorkWaitLifecycleEffect> {
        let mut authority = wait_dsl::WorkWaitLifecycleMachineAuthority::new();
        let result =
            wait_dsl::WorkWaitLifecycleMachineMutator::apply(&mut authority, input).ok()?;
        match result.effects() {
            [effect] => Some(effect.clone()),
            _ => None,
        }
    }

    pub fn wake_plan(evidence: WorkWaitWakeEvidence, fresh: bool) -> WorkWaitWakePlan {
        match Self::classify(wait_dsl::WorkWaitLifecycleInput::ClassifyWakeObservation {
            evidence,
            fresh,
        }) {
            Some(wait_dsl::WorkWaitLifecycleEffect::WakeObservationClassified {
                report,
                retry,
                carrier_at_age,
            }) => WorkWaitWakePlan {
                report,
                retry,
                carrier_at_age,
            },
            _ => WorkWaitWakePlan {
                report: WorkWaitWakeReport::Leave,
                retry: true,
                carrier_at_age: false,
            },
        }
    }

    /// Use the same rounded deadline and observation as the durable
    /// report. An invalid time is no authority to look up a name or age it.
    pub fn wake_age_reached(deadline: DateTime<Utc>, observed_at: DateTime<Utc>) -> Option<bool> {
        match Self::classify(wait_dsl::WorkWaitLifecycleInput::ClassifyWakeAge {
            deadline_ms: deadline_to_millis(deadline)?,
            observed_at_utc_ms: datetime_to_millis(observed_at)?,
        }) {
            Some(wait_dsl::WorkWaitLifecycleEffect::WakeAgeClassified { reached }) => Some(reached),
            _ => None,
        }
    }

    /// Project the reader, recipient and current host observations into
    /// one decision. A reduced waiter wake can still be admitted. Only a
    /// current observation may report an owner's absence or refusal.
    pub fn decide_wake(
        owed: &crate::WorkWaitOwedWake,
        standing: WorkWaitWakeStanding,
        fresh: bool,
        mandate: bool,
        observed_at: DateTime<Utc>,
    ) -> WorkWaitWakeAction {
        use crate::{WorkOwnerKind, WorkWaitItemAccess, WorkWaitWakeRecipient};
        use wait_dsl::{WorkWaitWakeAccess as Access, WorkWaitWakeForm as Form};
        let form = match &owed.wake.recipient {
            WorkWaitWakeRecipient::Waiter {
                target: GoalAttentionTarget::Session { .. },
            } => Form::Session,
            WorkWaitWakeRecipient::Waiter {
                target: GoalAttentionTarget::Owner { owner_key },
            }
            | WorkWaitWakeRecipient::Owner { owner_key } => match owner_key.kind {
                WorkOwnerKind::Session => Form::Session,
                WorkOwnerKind::Agent if owner_key.as_mob_agent().is_some() => Form::Member,
                WorkOwnerKind::Agent => Form::Name,
                WorkOwnerKind::Principal | WorkOwnerKind::Label | WorkOwnerKind::Mob => Form::Other,
            },
        };
        let access = match owed.item_access {
            WorkWaitItemAccess::Given => Access::Given,
            WorkWaitItemAccess::Withheld => Access::Withheld,
            WorkWaitItemAccess::Unavailable => Access::Unavailable,
        };
        let Some(aged) = Self::wake_age_reached(owed.deadline_at, observed_at) else {
            return WorkWaitWakeAction::Retry;
        };
        match Self::classify(wait_dsl::WorkWaitLifecycleInput::DecideWake {
            recipient: machine_recipient(owed.wake.recipient.kind()),
            form,
            standing,
            access,
            fresh,
            mandate,
            aged,
        }) {
            Some(wait_dsl::WorkWaitLifecycleEffect::WakeDecided { action }) => action,
            _ => WorkWaitWakeAction::Retry,
        }
    }

    /// A stored wait's `status` and `deadline_at` must be the projection of
    /// its machine state: a row whose projection moved on its own is refused.
    pub fn validate_projection(wait: &WorkWait) -> Result<(), WorkGraphError> {
        wait_dsl::WorkWaitLifecycleMachineAuthority::recover_from_state(wait.machine_state.clone())
            .map_err(|error| {
                WorkGraphError::InvalidTransition(format!(
                    "work wait {} refused recovery: {error:?}",
                    wait.wait_id
                ))
            })?;
        let owner = match &wait.status {
            WorkWaitStatus::TimedOut { owner, .. } => owner.as_ref(),
            _ => None,
        };
        let expected = projected_status(wait, owner)?;
        if wait.status != expected
            || wait.machine_state.deadline_utc_ms != deadline_to_millis(wait.deadline_at)
            || wait.evidence_count_at_open != wait.machine_state.evidence_baseline
            || waits_for_evidence(wait.until) != wait.machine_state.evidence_baseline.is_some()
            || judged_over_entries(wait.on) != wait.machine_state.judged_over_entries
        {
            return Err(WorkGraphError::InvalidInput(format!(
                "work wait {} does not match its lifecycle state",
                wait.wait_id
            )));
        }
        Ok(())
    }
}

/// The descriptor `wait` was opened with, at `evidence_count_at_open`.
fn descriptor_of(wait: &WorkWait, evidence_count_at_open: Option<u64>) -> WorkWaitDescriptor {
    WorkWaitDescriptor {
        wait_id: wait.wait_id.clone(),
        realm_id: wait.realm_id.clone(),
        namespace: wait.namespace.clone(),
        item_id: wait.item_id.clone(),
        waiter: wait.waiter.clone(),
        until: wait.until,
        deadline_at: wait.deadline_at,
        created_at: wait.created_at,
        on: wait.on,
        evidence_count_at_open,
    }
}

/// Whether a wait on `on` is judged over the direct entries of its item.
/// Such a wait says so in its machine state, and no other wait does.
fn judged_over_entries(on: WorkWaitOn) -> bool {
    match on {
        WorkWaitOn::Item => false,
        WorkWaitOn::Checklist => true,
    }
}

/// Whether `until` is judged by an evidence count. A wait for evidence
/// holds the machine's evidence baseline, and no other wait does.
fn waits_for_evidence(until: WorkWaitCondition) -> bool {
    match until {
        WorkWaitCondition::Closed => false,
        WorkWaitCondition::Evidence => true,
    }
}

fn apply(
    wait: &mut WorkWait,
    input: wait_dsl::WorkWaitLifecycleInput,
) -> Result<Vec<wait_dsl::WorkWaitLifecycleEffect>, WorkGraphError> {
    let mut authority =
        wait_dsl::WorkWaitLifecycleMachineAuthority::recover_from_state(wait.machine_state.clone())
            .map_err(|error| {
                WorkGraphError::InvalidTransition(format!(
                    "work wait {} refused recovery: {error:?}",
                    wait.wait_id
                ))
            })?;
    let transition = wait_dsl::WorkWaitLifecycleMachineMutator::apply(&mut authority, input)
        .map_err(|error| {
            WorkGraphError::InvalidTransition(format!(
                "work wait {} refused transition: {error:?}",
                wait.wait_id
            ))
        })?;
    let effects = transition.effects().to_vec();
    wait.machine_state = authority.state().clone();
    Ok(effects)
}

/// The wakes one transition says are owed, the waiter's first.
fn owed_wakes(
    wait: &WorkWait,
    effects: &[wait_dsl::WorkWaitLifecycleEffect],
    owner: Option<WorkOwnerKey>,
) -> Result<Vec<WorkWaitWake>, WorkGraphError> {
    let mut wakes = Vec::new();
    for effect in effects {
        if let wait_dsl::WorkWaitLifecycleEffect::WaiterWakeOwed { reason } = effect {
            wakes.push(wait.waiter_wake((*reason).into()));
        }
    }
    for effect in effects {
        if let wait_dsl::WorkWaitLifecycleEffect::OwnerWakeOwed { reason } = effect {
            let owner_key = owner.clone().ok_or_else(|| {
                WorkGraphError::Store(format!(
                    "work wait {} owes an owner wake without an owner",
                    wait.wait_id
                ))
            })?;
            wakes.push(wait.owner_wake(owner_key, (*reason).into()));
        }
    }
    Ok(wakes)
}

fn sync_status(
    wait: &mut WorkWait,
    owner_at_timeout: Option<&WorkOwnerKey>,
) -> Result<(), WorkGraphError> {
    let owner = match &wait.status {
        // A timeout's owner is recorded once, by the transition that timed
        // the wait out; later inputs keep it.
        WorkWaitStatus::TimedOut { owner, .. } => owner.clone(),
        _ => owner_at_timeout.cloned(),
    };
    wait.status = projected_status(wait, owner.as_ref())?;
    Ok(())
}

fn projected_status(
    wait: &WorkWait,
    owner_at_timeout: Option<&WorkOwnerKey>,
) -> Result<WorkWaitStatus, WorkGraphError> {
    let ended_at = || {
        wait.machine_state
            .ended_at_utc_ms
            .and_then(millis_to_datetime)
            .ok_or_else(|| {
                WorkGraphError::Store(format!(
                    "work wait {} ended without a recorded time",
                    wait.wait_id
                ))
            })
    };
    Ok(match wait.machine_state.lifecycle_phase {
        wait_dsl::WorkWaitLifecycleState::Waiting => WorkWaitStatus::Waiting,
        wait_dsl::WorkWaitLifecycleState::Satisfied => {
            WorkWaitStatus::Satisfied { at: ended_at()? }
        }
        wait_dsl::WorkWaitLifecycleState::ItemClosed => {
            WorkWaitStatus::ItemClosed { at: ended_at()? }
        }
        wait_dsl::WorkWaitLifecycleState::TimedOut => {
            let owner = match (wait.machine_state.owner_wake, owner_at_timeout) {
                (Some(_), Some(owner)) => Some(owner.clone()),
                (None, _) => None,
                (Some(_), None) => {
                    return Err(WorkGraphError::Store(format!(
                        "work wait {} owes an owner wake without an owner",
                        wait.wait_id
                    )));
                }
            };
            WorkWaitStatus::TimedOut {
                at: ended_at()?,
                owner,
            }
        }
    })
}

fn machine_recipient(recipient: WorkWaitWakeRecipientKind) -> wait_dsl::WorkWaitWakeRecipient {
    match recipient {
        WorkWaitWakeRecipientKind::Waiter => wait_dsl::WorkWaitWakeRecipient::Waiter,
        WorkWaitWakeRecipientKind::Owner => wait_dsl::WorkWaitWakeRecipient::Owner,
    }
}

/// Apply one report about a wake (`RecordWakeDelivered` or
/// `RecordWakeUndeliverable`) and mirror the machine's one verdict.
fn report_wake(
    mut wait: WorkWait,
    input: wait_dsl::WorkWaitLifecycleInput,
) -> Result<(WorkWait, WorkWaitWakeDeliveryOutcome), WorkGraphError> {
    WorkWaitMachine::validate_projection(&wait)?;
    let effects = apply(&mut wait, input)?;
    let mut verdict = None;
    for effect in &effects {
        if let wait_dsl::WorkWaitLifecycleEffect::WakeDeliveryObserved { verdict: found } = effect
            && verdict.replace(*found).is_some()
        {
            return Err(WorkGraphError::Store(format!(
                "work wait {} emitted multiple delivery verdicts",
                wait.wait_id
            )));
        }
    }
    let outcome = delivery_outcome(verdict.ok_or_else(|| missing_verdict(&wait, "delivery"))?);
    Ok((wait, outcome))
}

/// Apply one observation of a wait for evidence (`ObserveEvidenceCount` or
/// `ObserveItemClosed`) and mirror the machine's one verdict and the wake
/// it says is owed.
fn observe_evidence(
    mut wait: WorkWait,
    input: wait_dsl::WorkWaitLifecycleInput,
) -> Result<(WorkWait, WorkWaitEvidenceOutcome, Vec<WorkWaitWake>), WorkGraphError> {
    WorkWaitMachine::validate_projection(&wait)?;
    let effects = apply(&mut wait, input)?;
    let mut verdict = None;
    for effect in &effects {
        if let wait_dsl::WorkWaitLifecycleEffect::WaitEvidenceObserved { verdict: found } = effect
            && verdict.replace(*found).is_some()
        {
            return Err(WorkGraphError::Store(format!(
                "work wait {} emitted multiple evidence verdicts",
                wait.wait_id
            )));
        }
    }
    let outcome = match verdict.ok_or_else(|| missing_verdict(&wait, "evidence"))? {
        wait_dsl::WorkWaitEvidenceVerdict::NoNewEvidence => WorkWaitEvidenceOutcome::NoNewEvidence,
        wait_dsl::WorkWaitEvidenceVerdict::Satisfied => WorkWaitEvidenceOutcome::Satisfied,
        wait_dsl::WorkWaitEvidenceVerdict::ItemClosedFirst => {
            WorkWaitEvidenceOutcome::ItemClosedFirst
        }
        wait_dsl::WorkWaitEvidenceVerdict::AlreadySatisfied
        | wait_dsl::WorkWaitEvidenceVerdict::AlreadyTimedOut
        | wait_dsl::WorkWaitEvidenceVerdict::AlreadyItemClosed => {
            WorkWaitEvidenceOutcome::AlreadyEnded
        }
    };
    sync_status(&mut wait, None)?;
    let wakes = owed_wakes(&wait, &effects, None)?;
    Ok((wait, outcome, wakes))
}

fn evidence_observation_millis(at: DateTime<Utc>) -> Result<u64, WorkGraphError> {
    datetime_to_millis(at).ok_or_else(|| {
        WorkGraphError::InvalidInput(
            "the time a wait's evidence is observed at must be a time after the Unix epoch"
                .to_string(),
        )
    })
}

fn delivery_outcome(verdict: wait_dsl::WorkWaitWakeDeliveryVerdict) -> WorkWaitWakeDeliveryOutcome {
    match verdict {
        wait_dsl::WorkWaitWakeDeliveryVerdict::Recorded => WorkWaitWakeDeliveryOutcome::Recorded,
        wait_dsl::WorkWaitWakeDeliveryVerdict::AlreadyDelivered => {
            WorkWaitWakeDeliveryOutcome::AlreadyDelivered
        }
        wait_dsl::WorkWaitWakeDeliveryVerdict::NotOwed => WorkWaitWakeDeliveryOutcome::NotOwed,
        wait_dsl::WorkWaitWakeDeliveryVerdict::EndedUndeliverable => {
            WorkWaitWakeDeliveryOutcome::EndedUndeliverable
        }
        wait_dsl::WorkWaitWakeDeliveryVerdict::AlreadyUndeliverable => {
            WorkWaitWakeDeliveryOutcome::AlreadyUndeliverable
        }
        wait_dsl::WorkWaitWakeDeliveryVerdict::EndedOwnerNotFound => {
            WorkWaitWakeDeliveryOutcome::EndedOwnerNotFound
        }
        wait_dsl::WorkWaitWakeDeliveryVerdict::AlreadyOwnerNotFound => {
            WorkWaitWakeDeliveryOutcome::AlreadyOwnerNotFound
        }
        wait_dsl::WorkWaitWakeDeliveryVerdict::OwnerNotFoundTooEarly => {
            WorkWaitWakeDeliveryOutcome::OwnerNotFoundTooEarly
        }
        wait_dsl::WorkWaitWakeDeliveryVerdict::NeverDeliveredHereTooEarly => {
            WorkWaitWakeDeliveryOutcome::NeverDeliveredHereTooEarly
        }
    }
}

fn missing_verdict(wait: &WorkWait, what: &str) -> WorkGraphError {
    WorkGraphError::Store(format!(
        "work wait {} emitted no {what} verdict",
        wait.wait_id
    ))
}

fn datetime_to_millis(at: DateTime<Utc>) -> Option<u64> {
    u64::try_from(at.timestamp_millis()).ok()
}

/// An observation time in the machine's milliseconds, as
/// [`WorkWaitMachine::observe_deadline`] reads it. A store uses it to name
/// the waits an observation at that time could end; the machine still judges
/// each of them.
pub(crate) fn observation_millis(observed_at: DateTime<Utc>) -> Result<u64, WorkGraphError> {
    datetime_to_millis(observed_at).ok_or_else(|| {
        WorkGraphError::InvalidInput(
            "a wait's observation time must be a time after the Unix epoch".to_string(),
        )
    })
}

/// A deadline in the machine's milliseconds, rounded up: an observation
/// inside the deadline's own millisecond but before it never reads as due.
fn deadline_to_millis(deadline_at: DateTime<Utc>) -> Option<u64> {
    let millis = datetime_to_millis(deadline_at)?;
    if deadline_at
        .timestamp_subsec_nanos()
        .is_multiple_of(1_000_000)
    {
        Some(millis)
    } else {
        millis.checked_add(1)
    }
}

fn millis_to_datetime(ms: u64) -> Option<DateTime<Utc>> {
    DateTime::from_timestamp_millis(i64::try_from(ms).ok()?)
}

/// The first instant at which an observation counts `deadline_at` as
/// passed: the deadline in the machine's milliseconds, rounded up
/// ([`deadline_to_millis`]). An observation counts in whole milliseconds,
/// rounded down, so one before this instant never reads the wait as due and
/// one at or after it always does. `None` for a time no wait holds as its
/// deadline (one before the Unix epoch).
pub(crate) fn deadline_due_at(deadline_at: DateTime<Utc>) -> Option<DateTime<Utc>> {
    deadline_to_millis(deadline_at).and_then(millis_to_datetime)
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod tests {
    use chrono::Duration;
    use serde_json::json;

    use super::*;
    use crate::wait::WorkWaitWakeReason;

    fn at(seconds: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_800_000_000 + seconds, 0).expect("a time")
    }

    fn opened(
        until: WorkWaitCondition,
        on: WorkWaitOn,
        evidence_count_at_open: Option<u64>,
    ) -> WorkWait {
        WorkWaitMachine::open(WorkWaitDescriptor {
            wait_id: WorkWaitId::new("wait_mirror").expect("wait id"),
            realm_id: "realm".to_string(),
            namespace: WorkNamespace::default(),
            item_id: serde_json::from_value(json!("work_mirror")).expect("item id"),
            waiter: serde_json::from_value(json!({
                "kind": "owner",
                "owner_key": { "kind": "label", "id": "waiting-worker" },
            }))
            .expect("waiter"),
            until,
            deadline_at: at(3_600),
            created_at: at(0),
            on,
            evidence_count_at_open,
        })
        .expect("open the wait")
    }

    #[test]
    fn timer_retirement_requires_both_recipient_outcomes_after_restore() {
        let wait = opened(WorkWaitCondition::Closed, WorkWaitOn::Item, None);
        assert!(!WorkWaitMachine::permits_timer_retirement(&wait));
        let (wait, _, wakes) = WorkWaitMachine::observe_deadline(
            wait,
            at(3_600),
            Some(WorkOwnerKey::agent("owner").expect("owner")),
        )
        .expect("timeout");
        assert_eq!(wakes.len(), 2);
        for (first, second) in [
            (
                WorkWaitWakeRecipientKind::Owner,
                WorkWaitWakeRecipientKind::Waiter,
            ),
            (
                WorkWaitWakeRecipientKind::Waiter,
                WorkWaitWakeRecipientKind::Owner,
            ),
        ] {
            let (partial, _) =
                WorkWaitMachine::record_wake_delivered(wait.clone(), first).expect("first");
            let restored: WorkWait =
                serde_json::from_value(serde_json::to_value(partial).expect("write"))
                    .expect("read");
            assert!(!WorkWaitMachine::permits_timer_retirement(&restored));
            let boundary = restored.deadline_at + Duration::days(7);
            let before = boundary - Duration::milliseconds(1);
            assert_eq!(
                WorkWaitMachine::wake_age_reached(restored.deadline_at, before),
                Some(false)
            );
            assert_eq!(
                WorkWaitMachine::wake_age_reached(restored.deadline_at, boundary),
                Some(true)
            );
            let (early, _) = WorkWaitMachine::record_wake_owner_not_found(restored, second, before)
                .expect("early");
            assert!(!WorkWaitMachine::permits_timer_retirement(&early));
            let (settled, _) =
                WorkWaitMachine::record_wake_owner_not_found(early, second, boundary)
                    .expect("aged");
            assert!(WorkWaitMachine::permits_timer_retirement(&settled));
        }
    }

    /// The commit that records a wait for evidence opens it again at the
    /// evidence count that commit read: the recorded wait is the opened one
    /// with that count as its baseline, on the wait and in its lifecycle
    /// state. A wait for a close is recorded as it was opened.
    #[test]
    fn the_recording_commit_opens_a_wait_for_evidence_again_at_its_own_count() {
        for on in [WorkWaitOn::Item, WorkWaitOn::Checklist] {
            let opener = opened(WorkWaitCondition::Evidence, on, Some(1));
            let recorded = WorkWaitMachine::opened_in_recording_commit(opener.clone(), Some(4))
                .expect("the recording commit's open");
            assert_eq!(recorded.evidence_count_at_open, Some(4));
            assert_eq!(recorded.machine_state.evidence_baseline, Some(4));
            assert_eq!(
                recorded.machine_state.judged_over_entries,
                on == WorkWaitOn::Checklist
            );
            assert_eq!(recorded.status, WorkWaitStatus::Waiting);
            assert_eq!(
                (
                    &recorded.wait_id,
                    &recorded.item_id,
                    &recorded.waiter,
                    recorded.until,
                    recorded.on,
                    recorded.deadline_at,
                    recorded.created_at,
                ),
                (
                    &opener.wait_id,
                    &opener.item_id,
                    &opener.waiter,
                    opener.until,
                    opener.on,
                    opener.deadline_at,
                    opener.created_at,
                ),
                "nothing but the count differs"
            );
            WorkWaitMachine::validate_projection(&recorded).expect("the recorded wait is valid");

            let for_a_close = opened(WorkWaitCondition::Closed, on, None);
            assert_eq!(
                WorkWaitMachine::opened_in_recording_commit(for_a_close.clone(), None)
                    .expect("a wait for a close is recorded as it was opened"),
                for_a_close
            );
        }
    }

    /// Opening again replaces the wait's lifecycle state, so the recording
    /// commit refuses a wait for evidence that holds more than its opening:
    /// one that has ended (met, closed first, timed out), one whose wake was
    /// reported, one that holds a carrier's schedule id, one whose state's
    /// revision moved. It also refuses a commit that read no count.
    #[test]
    fn the_recording_commit_refuses_a_wait_that_holds_more_than_its_opening() {
        let fresh = || opened(WorkWaitCondition::Evidence, WorkWaitOn::Item, Some(1));
        let refused = |wait: WorkWait, what: &str| {
            let error = WorkWaitMachine::opened_in_recording_commit(wait, Some(4))
                .expect_err("a wait that holds more than its opening");
            assert!(
                matches!(error, WorkGraphError::InvalidInput(_)),
                "{what}: {error:?}"
            );
        };

        let (met, _, _) =
            WorkWaitMachine::observe_evidence_count(fresh(), 2, at(10)).expect("evidence");
        refused(met, "a wait that evidence met");

        let (closed, _, _) = WorkWaitMachine::observe_item_closed(fresh(), at(10)).expect("close");
        refused(closed.clone(), "a wait its item's close ended");

        let (delivered, _) =
            WorkWaitMachine::record_wake_delivered(closed, WorkWaitWakeRecipientKind::Waiter)
                .expect("delivery");
        refused(delivered, "a wait whose wake was delivered");

        let (timed_out, _, _) =
            WorkWaitMachine::observe_deadline(fresh(), at(3_600), None).expect("deadline");
        refused(timed_out, "a wait that timed out");

        let mut carried = fresh();
        carried.wake_carrier_schedule_id = Some("schedule-1".to_string());
        refused(carried, "a wait that holds a carrier's schedule id");

        let mut moved = fresh();
        moved.machine_state.revision += 1;
        refused(moved, "a wait whose state's revision moved");

        let no_count = WorkWaitMachine::opened_in_recording_commit(fresh(), None)
            .expect_err("a recording commit that read no count");
        assert!(matches!(no_count, WorkGraphError::Store(_)), "{no_count:?}");
    }

    /// The close of its item ends a wait for evidence in a state of its own,
    /// `ItemClosed`, on the item and on a checklist: not satisfied. It owes
    /// its waiter one wake that says the item closed first, a later
    /// observation finds it ended, and its wake is delivered once.
    #[test]
    fn the_close_of_its_item_ends_a_wait_for_evidence_as_item_closed() {
        for on in [WorkWaitOn::Item, WorkWaitOn::Checklist] {
            let wait = opened(WorkWaitCondition::Evidence, on, Some(0));
            let (ended, outcome, wakes) =
                WorkWaitMachine::observe_item_closed(wait, at(10)).expect("the item's close");
            assert_eq!(outcome, WorkWaitEvidenceOutcome::ItemClosedFirst);
            assert_eq!(ended.status, WorkWaitStatus::ItemClosed { at: at(10) });
            assert_eq!(ended.ended_at(), Some(at(10)));
            assert_eq!(wakes.len(), 1);
            assert_eq!(wakes[0].reason, WorkWaitWakeReason::ItemClosedFirst);
            assert_eq!(wakes[0].recipient.kind(), WorkWaitWakeRecipientKind::Waiter);
            assert_eq!(ended.undelivered_wakes(), wakes);
            WorkWaitMachine::validate_projection(&ended).expect("the ended wait is valid");

            // More evidence and the deadline find the wait ended.
            let (ended, outcome, wakes) =
                WorkWaitMachine::observe_evidence_count(ended, 5, at(20)).expect("evidence");
            assert_eq!(outcome, WorkWaitEvidenceOutcome::AlreadyEnded);
            assert!(wakes.is_empty());
            let (ended, outcome, wakes) =
                WorkWaitMachine::observe_deadline(ended, at(3_600) + Duration::seconds(1), None)
                    .expect("deadline");
            assert_eq!(outcome, WorkWaitDeadlineOutcome::AlreadyEnded);
            assert!(wakes.is_empty());
            assert_eq!(ended.status, WorkWaitStatus::ItemClosed { at: at(10) });

            let (ended, outcome) =
                WorkWaitMachine::record_wake_delivered(ended, WorkWaitWakeRecipientKind::Waiter)
                    .expect("delivery");
            assert_eq!(outcome, WorkWaitWakeDeliveryOutcome::Recorded);
            assert!(ended.undelivered_wakes().is_empty());
        }
    }

    /// The close of the item itself ends a wait for a close on its checklist
    /// as satisfied, with a wake that says the item closed first; the
    /// entries meeting the condition ends it as satisfied with
    /// `condition_met`. A wait for the close of the item itself takes no
    /// report that its item closed first.
    #[test]
    fn the_close_of_its_item_ends_a_checklist_wait_for_a_close_as_satisfied_closed_first() {
        let over_entries = || opened(WorkWaitCondition::Closed, WorkWaitOn::Checklist, None);
        let (closed, outcome, wakes) =
            WorkWaitMachine::observe_item_closed(over_entries(), at(10)).expect("the item's close");
        assert_eq!(outcome, WorkWaitEvidenceOutcome::ItemClosedFirst);
        assert_eq!(closed.status, WorkWaitStatus::Satisfied { at: at(10) });
        assert_eq!(wakes.len(), 1);
        assert_eq!(wakes[0].reason, WorkWaitWakeReason::ItemClosedFirst);

        let (met, outcome, wakes) =
            WorkWaitMachine::observe_condition_met(over_entries(), at(10)).expect("the entries");
        assert_eq!(outcome, WorkWaitConditionOutcome::Satisfied);
        assert_eq!(met.status, WorkWaitStatus::Satisfied { at: at(10) });
        assert_eq!(wakes[0].reason, WorkWaitWakeReason::ConditionMet);

        let on_the_item = opened(WorkWaitCondition::Closed, WorkWaitOn::Item, None);
        assert!(
            WorkWaitMachine::observe_item_closed(on_the_item, at(10)).is_err(),
            "the close of its item is the condition of a wait for a close on the item"
        );
    }
}
