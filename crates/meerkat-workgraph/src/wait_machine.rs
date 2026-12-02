//! Domain-facing seam over `WorkWaitLifecycleMachine`.
//!
//! Every change of a wait goes through the generated machine here: `Open`,
//! `ObserveDeadline`, `ObserveConditionMet`, `RecordWakeDelivered`,
//! `RecordWakeUndeliverable` and `RecordWakeOwnerNotFound`. This module
//! reads the machine's typed verdict and the wakes it says are owed
//! (`WaiterWakeOwed`, `OwnerWakeOwed`) and mirrors them; it decides nothing
//! about how a wait or a wake ends, the age after which a wake whose owner
//! is never found ends included.

use chrono::{DateTime, Utc};

use crate::WorkGraphError;
use crate::machines::work_wait_lifecycle as wait_dsl;
use crate::types::{GoalAttentionTarget, WorkItemId, WorkNamespace, WorkOwnerKey};
use crate::wait::{
    WorkWait, WorkWaitCondition, WorkWaitDeadlineOutcome, WorkWaitId, WorkWaitMachineState,
    WorkWaitStatus, WorkWaitWake, WorkWaitWakeDeliveryOutcome, WorkWaitWakeRecipientKind,
};

#[derive(Debug, Default, Clone, Copy)]
pub struct WorkWaitMachine;

/// What a report that the condition is met found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkWaitConditionOutcome {
    /// The wait was waiting and is satisfied now.
    Satisfied,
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
}

impl WorkWaitMachine {
    /// Open a wait with its fixed deadline.
    pub fn open(descriptor: WorkWaitDescriptor) -> Result<WorkWait, WorkGraphError> {
        let deadline_utc_ms = deadline_to_millis(descriptor.deadline_at).ok_or_else(|| {
            WorkGraphError::InvalidInput(
                "a wait's deadline must be a time after the Unix epoch".to_string(),
            )
        })?;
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
        };
        let effects = apply(
            &mut wait,
            wait_dsl::WorkWaitLifecycleInput::Open { deadline_utc_ms },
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
            | wait_dsl::WorkWaitDeadlineVerdict::AlreadyTimedOut => {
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

    /// Report, at `observed_at`, that a host holds the recipient of the wake
    /// owed to `recipient` and will never deliver the wake to it: a typed
    /// fact of that host about its own record. It says nothing of another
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
        {
            return Err(WorkGraphError::InvalidInput(format!(
                "work wait {} does not match its lifecycle state",
                wait.wait_id
            )));
        }
        Ok(())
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
