//! A read of waits: how each wait stands and how each of its wakes stands.
//!
//! A wait that ended owes its waiter (and, on a timeout, the item's owner) a
//! wake, and a host delivers it. Until this read, whether a wake was still
//! owed was known only to the host that delivers it. The read shows, per
//! wait, facts the wait already holds and nothing else: no text of the
//! item, no identity of an owner or of a waiter.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::types::{GoalAttentionTarget, WorkItemId, WorkNamespace};
use crate::wait::{
    WorkWait, WorkWaitCondition, WorkWaitId, WorkWaitOn, WorkWaitStatus, WorkWaitWakeRecipientKind,
    WorkWaitWakeState,
};

/// How many waits a status read answers when its request names no limit.
pub const WORK_WAIT_STATUS_DEFAULT_LIMIT: usize = 50;
/// The most waits one status read answers.
pub const WORK_WAIT_STATUS_MAX_LIMIT: usize = 200;
/// The most waits of a scope one status read looks at in each of the two
/// lists it reads (the waiting waits, and the waits that owe a wake). A
/// scope that holds more is answered with [`WorkWaitStatusPage::truncated`].
pub(crate) const WORK_WAIT_STATUS_SCAN_LIMIT: usize = 2000;

/// How a wait stands, as one word.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkWaitState {
    /// The wait goes on.
    Waiting,
    /// The wait's condition was met. (A wait for a close on a checklist
    /// that the close of the item itself ended reads so too; its
    /// `ended_by` says which.)
    Satisfied,
    /// The deadline passed with the condition still open.
    TimedOut,
    /// Ended, the item closed first: the item of a wait for evidence closed
    /// with the wait's condition not met.
    ItemClosed,
}

/// What ended a wait, as the status read says it: the cause of the wake the
/// ending owes the waiter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkWaitEndedBy {
    /// The condition the wait waited for was met.
    ConditionMet,
    /// The waited item itself closed before the wait's condition was met.
    ItemClosedFirst,
    /// The deadline passed before the condition was met.
    DeadlinePassed,
}

// From the machine's cause, not from a wake's reason: a wake's reason can
// also be the one a host's read gives a recipient that is not given the
// item, which is no way a wait ends.
impl From<crate::machines::work_wait_lifecycle::WorkWaitWakeCause> for WorkWaitEndedBy {
    fn from(cause: crate::machines::work_wait_lifecycle::WorkWaitWakeCause) -> Self {
        use crate::machines::work_wait_lifecycle::WorkWaitWakeCause;
        match cause {
            WorkWaitWakeCause::ConditionMet => Self::ConditionMet,
            WorkWaitWakeCause::ItemClosedFirst => Self::ItemClosedFirst,
            WorkWaitWakeCause::DeadlinePassed => Self::DeadlinePassed,
        }
    }
}

/// One wait as the status read shows it: what it waits for and until when,
/// how it stands, and how each of its two possible wakes stands
/// ([`WorkWaitWakeState`]: `not_owed`, `owed`, `delivered`, `undeliverable`,
/// `owner_not_found`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkWaitStatusRow {
    pub wait_id: WorkWaitId,
    pub item_id: WorkItemId,
    pub until: WorkWaitCondition,
    pub deadline_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
    pub state: WorkWaitState,
    /// When the wait ended; absent while it is waiting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<DateTime<Utc>>,
    /// The wake of whoever asked to wait.
    pub waiter_wake: WorkWaitWakeState,
    /// The wake of the owner the item had when the wait timed out.
    pub owner_wake: WorkWaitWakeState,
    /// What `until` is judged over. Absent for a wait on the item itself.
    #[serde(default, skip_serializing_if = "WorkWaitOn::is_item")]
    pub on: WorkWaitOn,
    /// The evidence count a wait for evidence was opened at: the wait is
    /// met by the first count above it. Absent for a wait for a close.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence_count_at_open: Option<u64>,
    /// What ended the wait, on a wait for evidence and on a wait on a
    /// checklist that has ended: the cause of the wake its ending owes the
    /// waiter, the same fact the wake's reason carries. Absent while the
    /// wait is waiting, and absent on a wait for the close of the item
    /// itself, whose `state` says it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_by: Option<WorkWaitEndedBy>,
}

impl WorkWaitStatusRow {
    /// The row of `wait`.
    #[must_use]
    pub fn of(wait: &WorkWait) -> Self {
        Self {
            wait_id: wait.wait_id.clone(),
            item_id: wait.item_id.clone(),
            until: wait.until,
            deadline_at: wait.deadline_at,
            created_at: wait.created_at,
            state: match &wait.status {
                WorkWaitStatus::Waiting => WorkWaitState::Waiting,
                WorkWaitStatus::Satisfied { .. } => WorkWaitState::Satisfied,
                WorkWaitStatus::TimedOut { .. } => WorkWaitState::TimedOut,
                WorkWaitStatus::ItemClosed { .. } => WorkWaitState::ItemClosed,
            },
            ended_at: wait.ended_at(),
            waiter_wake: wait.wake_state(WorkWaitWakeRecipientKind::Waiter),
            owner_wake: wait.wake_state(WorkWaitWakeRecipientKind::Owner),
            on: wait.on,
            // The count is the wait row's own member, stored beside the
            // lifecycle state in the form `deadline_at` has: a row whose
            // member and state differ does not read
            // (`WorkWaitMachine::validate_projection`), and this row copies
            // the member.
            evidence_count_at_open: wait.evidence_count_at_open,
            ended_by: match (wait.until, wait.on) {
                (WorkWaitCondition::Closed, WorkWaitOn::Item) => None,
                (WorkWaitCondition::Evidence, _)
                | (WorkWaitCondition::Closed, WorkWaitOn::Checklist) => {
                    wait.machine_state.waiter_wake.map(WorkWaitEndedBy::from)
                }
            },
        }
    }

    /// Whether a wake of this wait is owed and not yet delivered.
    #[must_use]
    pub fn owes_a_wake(&self) -> bool {
        self.waiter_wake == WorkWaitWakeState::Owed || self.owner_wake == WorkWaitWakeState::Owed
    }
}

/// Which waits a status read answers.
///
/// `waiter` names whose waits are read. A host that serves the read to an
/// agent binds it to the calling session (or the calling member's owner
/// key) and never takes it from the agent; a host or an operator reading a
/// whole scope leaves it out.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkWaitStatusRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realm_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<WorkNamespace>,
    /// Only the waits of this waiter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiter: Option<GoalAttentionTarget>,
    /// Only this wait. A wait of another waiter is answered exactly as a
    /// wait that does not exist.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_id: Option<WorkWaitId>,
    /// Only the waits on this item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_id: Option<WorkItemId>,
    /// Only the waits that owe a wake.
    #[serde(default)]
    pub owed_only: bool,
    /// At most this many waits ([`WORK_WAIT_STATUS_DEFAULT_LIMIT`] when
    /// absent, never more than [`WORK_WAIT_STATUS_MAX_LIMIT`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

impl WorkWaitStatusRequest {
    /// A read of the waits of one waiter.
    #[must_use]
    pub fn of_waiter(waiter: GoalAttentionTarget) -> Self {
        Self {
            waiter: Some(waiter),
            ..Self::default()
        }
    }

    /// Whether `wait` is one this request asks for, its `wait_id` aside.
    pub(crate) fn asks_for(&self, wait: &WorkWait) -> bool {
        self.waiter
            .as_ref()
            .is_none_or(|waiter| &wait.waiter == waiter)
            && self
                .item_id
                .as_ref()
                .is_none_or(|item_id| &wait.item_id == item_id)
            && (!self.owed_only || !wait.undelivered_wakes().is_empty())
    }

    /// The number of waits this request is answered at most.
    pub(crate) fn effective_limit(&self) -> usize {
        self.limit
            .unwrap_or(WORK_WAIT_STATUS_DEFAULT_LIMIT)
            .clamp(1, WORK_WAIT_STATUS_MAX_LIMIT)
    }
}

/// The answer of a status read: the waits, newest first.
///
/// Without a `wait_id` the read lists the waits that are still waiting and
/// the waits that owe a wake. A wait that ended and owes nothing (its wakes
/// were delivered or ended) is not in that list; it is read by its id.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkWaitStatusPage {
    pub waits: Vec<WorkWaitStatusRow>,
    /// There are more waits than this answer holds: more asked-for waits
    /// than the limit, or more waits in the scope than one read looks at.
    #[serde(default)]
    pub truncated: bool,
}
