//! Waits on a work item.
//!
//! A wait records that somebody wants to be told when an item reaches a
//! condition, and until when they are willing to wait. WorkGraph owns the
//! wait and decides how it ends; it owns no timer and delivers nothing. A
//! trusted host reports the passing of the deadline at an observation time it
//! supplies (as it does for a claim lease and for readiness), WorkGraph
//! records the wakes the ending owes in the commit that ends the wait, and
//! the host delivers each owed wake and reports it delivered. A wake whose
//! recipient can never be woken does not stay owed for ever: the host
//! reports it undeliverable, and the wake ends so, once.

use std::fmt;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::WorkGraphError;
pub use crate::machines::work_wait_lifecycle::WorkWaitLifecycleMachineState as WorkWaitMachineState;
use crate::types::{GoalAttentionTarget, WorkItemId, WorkNamespace, WorkOwnerKey};

const WORK_WAIT_ID_MAX_BYTES: usize = 128;

/// Identity of one wait. Stable for the wait's whole life; the host's timer
/// and its wake deliveries name the wait by it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct WorkWaitId(String);

impl WorkWaitId {
    pub fn new(value: impl Into<String>) -> Result<Self, WorkGraphError> {
        let value = value.into();
        if value.is_empty()
            || value.len() > WORK_WAIT_ID_MAX_BYTES
            || value
                .chars()
                .any(|ch| ch.is_control() || ch.is_whitespace())
        {
            return Err(WorkGraphError::InvalidInput(format!(
                "work wait id must be 1 to {WORK_WAIT_ID_MAX_BYTES} bytes without whitespace or control characters"
            )));
        }
        Ok(Self(value))
    }

    pub fn generated() -> Self {
        Self(format!("wait_{}", Uuid::now_v7()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for WorkWaitId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// What a wait is waiting for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkWaitCondition {
    /// The item reaches a terminal status.
    Closed,
    /// An evidence record is appended after the commit that recorded the
    /// wait. The close of the item ends such a wait too, as
    /// [`WorkWaitStatus::ItemClosed`], with a wake that says the item closed
    /// first.
    Evidence,
}

/// What a wait's condition is judged over.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkWaitOn {
    /// The item itself.
    #[default]
    Item,
    /// The item's direct entries: the items with a `parent` edge to it.
    Checklist,
}

impl WorkWaitOn {
    /// Whether the condition is judged over the item itself. A wait on the
    /// item does not write the member, so it keeps the form it had before
    /// a wait could be on a checklist.
    #[must_use]
    pub fn is_item(&self) -> bool {
        matches!(self, Self::Item)
    }
}

/// How a wait stands. `Waiting` is the only state a wait leaves, and it
/// leaves it once. `Satisfied` says the wait's condition was met, with one
/// exception: a wait for a close on a checklist that the close of the item
/// itself ended is satisfied too, and its waiter's wake says which
/// ([`WorkWaitWakeReason::ItemClosedFirst`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "state", rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkWaitStatus {
    Waiting,
    /// The condition came before the deadline.
    Satisfied {
        at: DateTime<Utc>,
    },
    /// The deadline passed with the condition still open. `owner` is the
    /// owner who held the item then; `null` says that nobody held it, so
    /// there was no owner to wake.
    TimedOut {
        at: DateTime<Utc>,
        owner: Option<WorkOwnerKey>,
    },
    /// The item of a wait for evidence closed first, with the wait's
    /// condition not met: the wait ended, not by its deadline and not
    /// satisfied.
    ItemClosed {
        at: DateTime<Utc>,
    },
}

/// One wait, as WorkGraph holds it.
///
/// `machine_state` is the wait's lifecycle authority; `status` is its
/// projection for readers and never moves on its own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkWait {
    pub wait_id: WorkWaitId,
    pub realm_id: String,
    pub namespace: WorkNamespace,
    pub item_id: WorkItemId,
    pub waiter: GoalAttentionTarget,
    pub until: WorkWaitCondition,
    pub deadline_at: DateTime<Utc>,
    pub status: WorkWaitStatus,
    pub created_at: DateTime<Utc>,
    #[cfg_attr(feature = "schema", schemars(with = "WorkWaitMachineStateSchema"))]
    pub machine_state: WorkWaitMachineState,
    /// The id of the schedule a host armed to carry this wait's wakes, while
    /// it holds one. It is the address of an object the host owns, not a
    /// fact of the wait's lifecycle: the host records it when it arms the
    /// carrier and removes it when it deleted the carrier, and nothing the
    /// wait does depends on it. Absent in a wait no carrier was armed for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wake_carrier_schedule_id: Option<String>,
    /// What `until` is judged over. Absent in a wait on the item itself.
    #[serde(default, skip_serializing_if = "WorkWaitOn::is_item")]
    pub on: WorkWaitOn,
    /// The evidence count the commit that recorded a wait for evidence
    /// read: of the item, or, for a wait on a checklist, of its direct
    /// entries together. The wait is met by the first count above it.
    /// Absent in a wait for a close.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence_count_at_open: Option<u64>,
}

#[cfg(feature = "schema")]
#[derive(schemars::JsonSchema)]
#[allow(dead_code)]
struct WorkWaitMachineStateSchema {
    lifecycle_phase: String,
    revision: u64,
    deadline_utc_ms: Option<u64>,
    ended_at_utc_ms: Option<u64>,
    waiter_wake: Option<String>,
    waiter_wake_delivered: bool,
    owner_wake: Option<String>,
    owner_wake_delivered: bool,
    // Absent in a record written before a wake could end as undeliverable.
    #[schemars(default)]
    waiter_wake_undeliverable: bool,
    #[schemars(default)]
    owner_wake_undeliverable: bool,
    // Absent in a record written before a wake could end because its owner
    // was never found.
    #[schemars(default)]
    waiter_wake_owner_not_found: bool,
    #[schemars(default)]
    owner_wake_owner_not_found: bool,
    // Held only by a wait for evidence: the evidence count the commit that
    // opened the wait read. Absent in the record of a wait for a close.
    #[schemars(default)]
    evidence_baseline: Option<u64>,
    // Held only by a wait judged over its item's direct entries. Absent in
    // the record of a wait on the item itself.
    #[schemars(default)]
    judged_over_entries: bool,
}

impl WorkWait {
    /// The revision a commit of this wait is checked against.
    #[must_use]
    pub fn revision(&self) -> u64 {
        self.machine_state.revision
    }

    /// When the wait ended; `None` while it is waiting.
    #[must_use]
    pub fn ended_at(&self) -> Option<DateTime<Utc>> {
        match &self.status {
            WorkWaitStatus::Waiting => None,
            WorkWaitStatus::Satisfied { at }
            | WorkWaitStatus::TimedOut { at, .. }
            | WorkWaitStatus::ItemClosed { at } => Some(*at),
        }
    }

    /// The first instant at which an observation counts this wait's
    /// deadline as passed: the deadline in whole milliseconds, rounded up.
    /// An observation counts in whole milliseconds, rounded down, so one
    /// before this instant never times the wait out and one at or after it
    /// does. A deadline at a whole millisecond is this instant itself. A
    /// host arms the wait's timer for this instant
    /// ([`crate::WorkWaitTimerRequest::due_at`]).
    #[must_use]
    pub fn due_at(&self) -> DateTime<Utc> {
        crate::wait_machine::deadline_due_at(self.deadline_at).unwrap_or(self.deadline_at)
    }

    /// The wakes this wait owes and a host has yet to deliver, the waiter's
    /// first. A wake recorded as delivered is not listed, and neither is one
    /// that ended without a delivery: as undeliverable, or because its owner
    /// was never found.
    #[must_use]
    pub fn undelivered_wakes(&self) -> Vec<WorkWaitWake> {
        let mut wakes = Vec::new();
        if let Some(cause) = self.machine_state.waiter_wake
            && self.wake_state(WorkWaitWakeRecipientKind::Waiter) == WorkWaitWakeState::Owed
        {
            wakes.push(self.waiter_wake(cause.into()));
        }
        if let Some(cause) = self.machine_state.owner_wake
            && self.wake_state(WorkWaitWakeRecipientKind::Owner) == WorkWaitWakeState::Owed
            && let WorkWaitStatus::TimedOut {
                owner: Some(owner), ..
            } = &self.status
        {
            wakes.push(self.owner_wake(owner.clone(), cause.into()));
        }
        wakes
    }

    /// How the wake this wait may owe `recipient` stands.
    #[must_use]
    pub fn wake_state(&self, recipient: WorkWaitWakeRecipientKind) -> WorkWaitWakeState {
        let state = &self.machine_state;
        let (owed, delivered, undeliverable, owner_not_found) = match recipient {
            WorkWaitWakeRecipientKind::Waiter => (
                state.waiter_wake.is_some(),
                state.waiter_wake_delivered,
                state.waiter_wake_undeliverable,
                state.waiter_wake_owner_not_found,
            ),
            WorkWaitWakeRecipientKind::Owner => (
                state.owner_wake.is_some(),
                state.owner_wake_delivered,
                state.owner_wake_undeliverable,
                state.owner_wake_owner_not_found,
            ),
        };
        if !owed {
            WorkWaitWakeState::NotOwed
        } else if delivered {
            WorkWaitWakeState::Delivered
        } else if undeliverable {
            WorkWaitWakeState::Undeliverable
        } else if owner_not_found {
            WorkWaitWakeState::OwnerNotFound
        } else {
            WorkWaitWakeState::Owed
        }
    }

    pub(crate) fn waiter_wake(&self, reason: WorkWaitWakeReason) -> WorkWaitWake {
        WorkWaitWake {
            wake_key: wake_key(&self.wait_id, WAITER_WAKE_KEY_SUFFIX),
            wait_id: self.wait_id.clone(),
            item_id: self.item_id.clone(),
            recipient: WorkWaitWakeRecipient::Waiter {
                target: self.waiter.clone(),
            },
            reason,
        }
    }

    pub(crate) fn owner_wake(
        &self,
        owner_key: WorkOwnerKey,
        reason: WorkWaitWakeReason,
    ) -> WorkWaitWake {
        WorkWaitWake {
            wake_key: wake_key(&self.wait_id, OWNER_WAKE_KEY_SUFFIX),
            wait_id: self.wait_id.clone(),
            item_id: self.item_id.clone(),
            recipient: WorkWaitWakeRecipient::Owner { owner_key },
            reason,
        }
    }
}

const WAITER_WAKE_KEY_SUFFIX: &str = "waiter";
const OWNER_WAKE_KEY_SUFFIX: &str = "owner";

fn wake_key(wait_id: &WorkWaitId, recipient: &str) -> String {
    format!("workgraph-wait:{wait_id}:{recipient}")
}

/// Who a wake is for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkWaitWakeRecipient {
    /// Whoever asked to wait.
    Waiter { target: GoalAttentionTarget },
    /// The owner the item had when the wait ended.
    Owner { owner_key: WorkOwnerKey },
}

/// Which of a wait's two possible wakes a delivery report names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkWaitWakeRecipientKind {
    Waiter,
    Owner,
}

impl WorkWaitWakeRecipient {
    #[must_use]
    pub fn kind(&self) -> WorkWaitWakeRecipientKind {
        match self {
            Self::Waiter { .. } => WorkWaitWakeRecipientKind::Waiter,
            Self::Owner { .. } => WorkWaitWakeRecipientKind::Owner,
        }
    }
}

/// Why a wake is owed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkWaitWakeReason {
    /// The deadline passed before the condition was met.
    DeadlinePassed,
    /// The condition the wait waited for was met.
    ConditionMet,
    /// The waited item itself closed before the wait's condition was met:
    /// a wait for evidence, or a wait on a checklist for either condition.
    ItemClosedFirst,
    /// The wait ended, and its recipient is not given the item as the item
    /// stands: the wake says that the wait ended and nothing of the item.
    /// No wait's machine holds this reason. A host's read of the wakes a
    /// store owes ([`crate::WorkWaitHost::owed_wakes`]) puts it in the
    /// place of the machine's cause for such a recipient.
    ItemNotReadable,
    /// The recipient is not given the wait's full details, or the host could
    /// not decide if it may give them. This does not imply the parent item
    /// is unreadable. Like `ItemNotReadable`, this is not a stored cause.
    DetailsNotReadable,
}

impl WorkWaitWakeReason {
    /// Whether this reason replaces the stored cause for this recipient.
    pub fn withholds_cause(self) -> bool {
        matches!(self, Self::ItemNotReadable | Self::DetailsNotReadable)
    }
}

impl From<crate::machines::work_wait_lifecycle::WorkWaitWakeCause> for WorkWaitWakeReason {
    fn from(cause: crate::machines::work_wait_lifecycle::WorkWaitWakeCause) -> Self {
        match cause {
            crate::machines::work_wait_lifecycle::WorkWaitWakeCause::DeadlinePassed => {
                Self::DeadlinePassed
            }
            crate::machines::work_wait_lifecycle::WorkWaitWakeCause::ConditionMet => {
                Self::ConditionMet
            }
            crate::machines::work_wait_lifecycle::WorkWaitWakeCause::ItemClosedFirst => {
                Self::ItemClosedFirst
            }
        }
    }
}

/// One wake the host must deliver. `wake_key` is stable for this wait and
/// recipient, so a host that delivers under it delivers at most once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkWaitWake {
    pub wake_key: String,
    pub wait_id: WorkWaitId,
    pub item_id: WorkItemId,
    pub recipient: WorkWaitWakeRecipient,
    pub reason: WorkWaitWakeReason,
}

/// Open a wait on one item. `waiter` is who is told when the wait ends; a
/// host that serves this to an agent binds it to the calling session and
/// never takes it from the agent.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct OpenWorkWaitRequest {
    pub id: WorkItemId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realm_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<WorkNamespace>,
    pub until: WorkWaitCondition,
    pub deadline_at: DateTime<Utc>,
    pub waiter: GoalAttentionTarget,
    /// What `until` is judged over: the item (the default) or its
    /// checklist, the item's direct entries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<WorkWaitOn>,
}

/// Trusted host observation of a wait at a supplied time. WorkGraph judges
/// the deadline from its own durable wait; the host supplies only the time.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ObserveWaitDeadlineRequest {
    pub wait_id: WorkWaitId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realm_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<WorkNamespace>,
    pub observed_at: DateTime<Utc>,
}

/// What a deadline observation found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkWaitDeadlineOutcome {
    /// The observation is before the deadline; the wait goes on.
    NotDue,
    /// The deadline passed while an owner held the item.
    TimedOut,
    /// The deadline passed while no owner held the item: the waiter is owed
    /// a wake and nobody else is.
    TimedOutNoOwner,
    /// The wait was found satisfied at this observation: its condition was
    /// met, or, for a wait for a close on a checklist, the item itself was
    /// found closed with the checklist not complete.
    Satisfied,
    /// An earlier observation or the item's close already ended the wait.
    AlreadyEnded,
    /// The item of a wait for evidence was found closed at this observation
    /// with the wait's condition not met: the wait ended because its item
    /// closed first.
    ItemClosed,
}

impl WorkWaitDeadlineOutcome {
    /// Whether this observation is the one that ended the wait: it timed
    /// the wait out, found its condition met, or found its item closed
    /// first. An observation before the deadline, and one of a wait that
    /// had already ended, ended nothing.
    pub fn ended_the_wait(self) -> bool {
        match self {
            Self::TimedOut | Self::TimedOutNoOwner | Self::Satisfied | Self::ItemClosed => true,
            Self::NotDue | Self::AlreadyEnded => false,
        }
    }
}

/// The answer to a deadline observation: the wait as it now stands, what the
/// observation found, and the wakes this observation made due. An
/// observation that changes nothing lists no wake.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkWaitDeadlineObservation {
    pub wait: WorkWait,
    pub outcome: WorkWaitDeadlineOutcome,
    pub wakes: Vec<WorkWaitWake>,
}

/// A host's report that it delivered one owed wake.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct RecordWaitWakeDeliveredRequest {
    pub wait_id: WorkWaitId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realm_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<WorkNamespace>,
    pub recipient: WorkWaitWakeRecipientKind,
}

/// What a delivery report found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkWaitWakeDeliveryOutcome {
    /// The wake was owed and is now recorded as delivered.
    Recorded,
    /// An earlier report already recorded it.
    AlreadyDelivered,
    /// The wait owes this recipient no wake.
    NotOwed,
    /// The wake was owed and not delivered, and its recipient can never be
    /// woken: this report ended it as undeliverable.
    EndedUndeliverable,
    /// An earlier report already ended this wake as undeliverable.
    AlreadyUndeliverable,
    /// The wake was owed, no host could find its owner, and the wait's
    /// deadline plus [`WORK_WAIT_OWNER_NOT_FOUND_AGE`] had passed: this
    /// report ended it.
    EndedOwnerNotFound,
    /// An earlier report already ended this wake because its owner was
    /// never found.
    AlreadyOwnerNotFound,
    /// The wake is owed and its owner cannot be found, and the wait's
    /// deadline plus [`WORK_WAIT_OWNER_NOT_FOUND_AGE`] has not passed: the
    /// wake stays owed.
    OwnerNotFoundTooEarly,
    /// The wake is owed, a host that holds its recipient will never deliver
    /// it, and the wait's deadline plus [`WORK_WAIT_OWNER_NOT_FOUND_AGE`]
    /// has not passed: the wake stays owed. At or after that time such a
    /// report ends the wake as undeliverable
    /// ([`Self::EndedUndeliverable`]).
    NeverDeliveredHereTooEarly,
}

/// How long after its wait's deadline an owed wake whose owner no host can
/// find stays owed: seven days. Past it, a host's report that the owner is
/// still not found ends the wake ([`WorkWaitWakeState::OwnerNotFound`]). The
/// wait machine holds the bound and compares the time itself; this is the
/// same value as a duration.
pub const WORK_WAIT_OWNER_NOT_FOUND_AGE: std::time::Duration = std::time::Duration::from_millis(
    crate::machines::work_wait_lifecycle::WORK_WAIT_OWNER_NOT_FOUND_AGE_MS,
);

/// How one of a wait's two possible wakes stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkWaitWakeState {
    /// The wait owes this recipient no wake.
    NotOwed,
    /// The wake is owed and a host has yet to deliver it.
    Owed,
    /// A host delivered the wake.
    Delivered,
    /// The wake ended without a delivery: its recipient can never be woken.
    Undeliverable,
    /// The wake ended without a delivery: no host could find its owner
    /// until the wait's deadline plus [`WORK_WAIT_OWNER_NOT_FOUND_AGE`] had
    /// passed. Nothing says the owner ended.
    OwnerNotFound,
}

/// Which store-wide list of waits a cursor belongs to, with the part of the
/// list's order that is not the wait's own key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WorkWaitPageList {
    /// Waiting waits whose deadline has passed, by deadline, wait id, realm
    /// and namespace.
    Due { deadline_utc_ms: u64 },
    /// Waits that owe a wake, by realm, namespace and wait id.
    OwedWakes,
}

/// A position in one of a store's store-wide lists of waits.
///
/// Opaque: a store makes one from the last row of a page it answered, and
/// the same list of the same store takes it back to continue after that row.
/// It has no text form and no public constructor, so it is never a value a
/// caller of a tool could supply; the store-wide lists are host seams.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkWaitPageCursor {
    pub(crate) list: WorkWaitPageList,
    pub(crate) realm_id: String,
    pub(crate) namespace: String,
    pub(crate) wait_id: String,
}

impl WorkWaitPageCursor {
    /// The position after `wait` in the list of due waits; `None` for a wait
    /// that carries no deadline in its lifecycle state.
    pub(crate) fn after_due(wait: &WorkWait) -> Option<Self> {
        Some(Self {
            list: WorkWaitPageList::Due {
                deadline_utc_ms: wait.machine_state.deadline_utc_ms?,
            },
            realm_id: wait.realm_id.clone(),
            namespace: wait.namespace.as_str().to_string(),
            wait_id: wait.wait_id.as_str().to_string(),
        })
    }

    /// The position after `wait` in the list of waits that owe a wake.
    pub(crate) fn after_owed(wait: &WorkWait) -> Self {
        Self {
            list: WorkWaitPageList::OwedWakes,
            realm_id: wait.realm_id.clone(),
            namespace: wait.namespace.as_str().to_string(),
            wait_id: wait.wait_id.as_str().to_string(),
        }
    }

    /// This cursor as a position in the list of due waits: deadline, wait
    /// id, realm, namespace. A cursor of the other list is refused.
    pub(crate) fn due_position(&self) -> Result<(u64, &str, &str, &str), WorkGraphError> {
        match self.list {
            WorkWaitPageList::Due { deadline_utc_ms } => Ok((
                deadline_utc_ms,
                self.wait_id.as_str(),
                self.realm_id.as_str(),
                self.namespace.as_str(),
            )),
            WorkWaitPageList::OwedWakes => Err(WorkGraphError::InvalidInput(
                "this wait page cursor belongs to the list of owed wakes, not to the list of due waits"
                    .to_string(),
            )),
        }
    }

    /// This cursor as a position in the list of waits that owe a wake:
    /// realm, namespace, wait id. A cursor of the other list is refused.
    pub(crate) fn owed_position(&self) -> Result<(&str, &str, &str), WorkGraphError> {
        match self.list {
            WorkWaitPageList::OwedWakes => Ok((
                self.realm_id.as_str(),
                self.namespace.as_str(),
                self.wait_id.as_str(),
            )),
            WorkWaitPageList::Due { .. } => Err(WorkGraphError::InvalidInput(
                "this wait page cursor belongs to the list of due waits, not to the list of owed wakes"
                    .to_string(),
            )),
        }
    }
}

/// A wait row a store-wide list found and could not read. The row's key is
/// given as the store holds it; nothing else of the row is trusted. The row
/// is counted in its page, so the page's cursor moves past it and the waits
/// after it are still listed.
#[derive(Debug)]
#[non_exhaustive]
pub struct WorkWaitUnreadable {
    pub realm_id: String,
    pub namespace: String,
    pub wait_id: String,
    pub error: WorkGraphError,
}

/// One page of a store-wide list of waits. `next` is the cursor to continue
/// with when the list held more rows than this page; `None` says the list
/// ended here.
#[derive(Debug, Default)]
#[non_exhaustive]
pub struct WorkWaitPage {
    pub waits: Vec<WorkWait>,
    pub unreadable: Vec<WorkWaitUnreadable>,
    pub next: Option<WorkWaitPageCursor>,
}

impl WorkWaitPage {
    /// The page of `waits`, which are in list order and hold one row more
    /// than `limit` when the list goes on. A `limit` of zero reads nothing
    /// and answers no cursor.
    pub(crate) fn of_listed(
        mut waits: Vec<WorkWait>,
        limit: usize,
        cursor_after: impl Fn(&WorkWait) -> Option<WorkWaitPageCursor>,
    ) -> Self {
        let more = waits.len() > limit;
        waits.truncate(limit);
        let next = if more {
            waits.last().and_then(cursor_after)
        } else {
            None
        };
        Self {
            waits,
            unreadable: Vec::new(),
            next,
        }
    }
}
