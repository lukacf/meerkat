use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};

#[cfg(feature = "schema")]
use schemars::JsonSchema;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
pub struct ListSchedulesParams {
    pub labels: Option<BTreeMap<String, String>>,
    pub limit: Option<usize>,
    pub offset: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
pub struct ScheduleIdParams {
    pub schedule_id: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
pub struct ScheduleOccurrencesParams {
    pub schedule_id: String,
    pub include_terminal: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
pub struct UpdateScheduleParams {
    pub schedule_id: String,
    #[serde(flatten)]
    pub update: meerkat_schedule::UpdateScheduleRequest,
}

/// Whether a member was given at all: `None` when it was left out, the
/// inner value (`null` included) when it was given.
#[allow(
    clippy::option_option,
    reason = "serde distinguishes a member left out from an explicit null"
)]
fn given<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

/// The params of `schedule/create`: the released create request and, beside
/// it, the members of a schedule's definition that request does not hold.
/// A caller that sends the released request alone sends these params.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[non_exhaustive]
// Its schema is published under the released contract name, with a
// description written for a reader of that name: the schema and the
// generated SDK types of that name gain the new optional members, and no
// contract name changes.
#[cfg_attr(
    feature = "schema",
    schemars(
        rename = "CreateScheduleRequest",
        description = "Request payload for schedule/create: a schedule's definition."
    )
)]
pub struct ScheduleCreateParams {
    #[serde(flatten)]
    #[cfg_attr(feature = "schema", schemars(flatten))]
    pub request: meerkat_schedule::CreateScheduleRequest,
    /// The schedule's expiry: no due time after it fires, and once it has
    /// passed the schedule reads ended as expired.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_utc: Option<DateTime<Utc>>,
    /// Which overdue occurrences fire when several are due at once, beside
    /// a `catch_up_within` misfire policy: each (the default) or the newest
    /// only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overdue: Option<meerkat_schedule::OverdueCatchUp>,
    /// What each wake of the schedule reads for the turn it wakes: work
    /// items, read when the wake is delivered as the woken target would
    /// read them, and files, named and not carried. The prompt is not
    /// changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_at_wake: Option<Vec<meerkat_schedule::ScheduleWakeReference>>,
    /// The name of a condition the host registered: the host checks it
    /// before each occurrence fires, and an occurrence whose condition is
    /// not met ends skipped and never fires.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<meerkat_schedule::ScheduleConditionName>,
    /// The schedule that takes this one's place once it has expired; the
    /// expired schedule's `ended` then names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub successor: Option<meerkat_schedule::ScheduleId>,
}

impl ScheduleCreateParams {
    /// The members beside the request, as the schedule service takes them.
    #[must_use]
    pub fn definition_options(&self) -> meerkat_schedule::ScheduleDefinitionOptions {
        let mut options = meerkat_schedule::ScheduleDefinitionOptions::default();
        if let Some(expires_at_utc) = self.expires_at_utc {
            options =
                options.with_expiry(meerkat_schedule::ScheduleExpiryChange::Set(expires_at_utc));
        }
        if let Some(overdue) = self.overdue {
            options = options.with_overdue(overdue);
        }
        if let Some(read_at_wake) = &self.read_at_wake {
            options = options.with_read_at_wake(read_at_wake.clone());
        }
        if let Some(condition) = &self.condition {
            options = options.with_condition(meerkat_schedule::ScheduleConditionChange::Set(
                condition.clone(),
            ));
        }
        if let Some(successor) = &self.successor {
            options = options.with_successor(meerkat_schedule::ScheduleSuccessorChange::Set(
                successor.clone(),
            ));
        }
        options
    }
}

/// What an update of a schedule states: the released update request and,
/// beside it, the members of a schedule's definition that request does not
/// hold. It is the body of the REST update and, with the schedule's id, the
/// params of `schedule/update` ([`ScheduleUpdateParams`]). A caller that
/// sends the released request alone sends this, and every member it leaves
/// out keeps what the schedule has.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[non_exhaustive]
// Its schema is published under the released contract name, with a
// description written for a reader of that name: the schema and the
// generated SDK types of that name gain the new optional members, and no
// contract name changes.
#[cfg_attr(
    feature = "schema",
    schemars(
        rename = "UpdateScheduleRequest",
        description = "What an update of a schedule states. A member left out keeps what the schedule has."
    )
)]
pub struct ScheduleUpdateBody {
    #[serde(flatten)]
    #[cfg_attr(feature = "schema", schemars(flatten))]
    pub request: meerkat_schedule::UpdateScheduleRequest,
    /// The schedule's expiry: a time sets or moves it, `null` removes it,
    /// and leaving the member out keeps it.
    #[serde(
        default,
        deserialize_with = "given",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(feature = "schema", schemars(with = "Option<DateTime<Utc>>"))]
    #[allow(
        clippy::option_option,
        reason = "serde distinguishes a member left out from an explicit null"
    )]
    pub expires_at_utc: Option<Option<DateTime<Utc>>>,
    /// Which overdue occurrences fire; leaving the member out keeps the
    /// choice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overdue: Option<meerkat_schedule::OverdueCatchUp>,
    /// What each wake of the schedule reads: a list replaces what the
    /// schedule holds, `null` or an empty list removes it, and leaving the
    /// member out keeps it. Changing it is no new revision.
    #[serde(
        default,
        deserialize_with = "given",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(
        feature = "schema",
        schemars(with = "Option<Vec<meerkat_schedule::ScheduleWakeReference>>")
    )]
    #[allow(
        clippy::option_option,
        reason = "serde distinguishes a member left out from an explicit null"
    )]
    pub read_at_wake: Option<Option<Vec<meerkat_schedule::ScheduleWakeReference>>>,
    /// The schedule's condition: a name sets it, `null` removes it, and
    /// leaving the member out keeps it. Changing it is no new revision.
    #[serde(
        default,
        deserialize_with = "given",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(
        feature = "schema",
        schemars(with = "Option<meerkat_schedule::ScheduleConditionName>")
    )]
    #[allow(
        clippy::option_option,
        reason = "serde distinguishes a member left out from an explicit null"
    )]
    pub condition: Option<Option<meerkat_schedule::ScheduleConditionName>>,
    /// The schedule's successor: a schedule id sets it, `null` removes it,
    /// and leaving the member out keeps it. Changing it is no new revision.
    #[serde(
        default,
        deserialize_with = "given",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(
        feature = "schema",
        schemars(with = "Option<meerkat_schedule::ScheduleId>")
    )]
    #[allow(
        clippy::option_option,
        reason = "serde distinguishes a member left out from an explicit null"
    )]
    pub successor: Option<Option<meerkat_schedule::ScheduleId>>,
}

impl ScheduleUpdateBody {
    /// The members beside the update, as the schedule service takes them.
    #[must_use]
    pub fn definition_options(&self) -> meerkat_schedule::ScheduleDefinitionOptions {
        let mut options = meerkat_schedule::ScheduleDefinitionOptions::default();
        match self.expires_at_utc {
            None => {}
            Some(None) => {
                options = options.with_expiry(meerkat_schedule::ScheduleExpiryChange::Clear);
            }
            Some(Some(expires_at_utc)) => {
                options = options
                    .with_expiry(meerkat_schedule::ScheduleExpiryChange::Set(expires_at_utc));
            }
        }
        if let Some(overdue) = self.overdue {
            options = options.with_overdue(overdue);
        }
        if let Some(read_at_wake) = &self.read_at_wake {
            options = options.with_read_at_wake(read_at_wake.clone().unwrap_or_default());
        }
        match &self.condition {
            None => {}
            Some(None) => {
                options = options.with_condition(meerkat_schedule::ScheduleConditionChange::Clear);
            }
            Some(Some(condition)) => {
                options = options.with_condition(meerkat_schedule::ScheduleConditionChange::Set(
                    condition.clone(),
                ));
            }
        }
        match &self.successor {
            None => {}
            Some(None) => {
                options = options.with_successor(meerkat_schedule::ScheduleSuccessorChange::Clear);
            }
            Some(Some(successor)) => {
                options = options.with_successor(meerkat_schedule::ScheduleSuccessorChange::Set(
                    successor.clone(),
                ));
            }
        }
        options
    }
}

/// The params of `schedule/update`: the schedule's id and what the update
/// states ([`ScheduleUpdateBody`]). A caller that sends the released params
/// ([`UpdateScheduleParams`]) sends these.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[non_exhaustive]
// Its schema is published under the released contract name, with a
// description written for a reader of that name: the schema and the
// generated SDK types of that name gain the new optional members, and no
// contract name changes.
#[cfg_attr(
    feature = "schema",
    schemars(
        rename = "UpdateScheduleParams",
        description = "Request payload for schedule/update."
    )
)]
pub struct ScheduleUpdateParams {
    pub schedule_id: String,
    #[serde(flatten)]
    #[cfg_attr(feature = "schema", schemars(flatten))]
    pub update: ScheduleUpdateBody,
}

/// Canonical public projection returned by every `schedule/*` RPC method.
///
/// The durable schedule domain object has a custom persistence serializer
/// which includes generated machine authority state. That persistence shape
/// must not double as the public contract. This projection deliberately keeps
/// the existing flattened schedule configuration while excluding the private
/// machine state, and it is the single source for both production responses
/// and generated SDK schemas.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
pub struct Schedule {
    pub schedule_id: meerkat_schedule::ScheduleId,
    pub phase: meerkat_schedule::SchedulePhase,
    pub revision: meerkat_schedule::ScheduleRevision,
    pub trigger: meerkat_schedule::TriggerSpec,
    pub target: meerkat_schedule::TargetBinding,
    pub misfire_policy: meerkat_schedule::MisfirePolicy,
    pub overlap_policy: meerkat_schedule::OverlapPolicy,
    pub missing_target_policy: meerkat_schedule::MissingTargetPolicy,
    pub next_occurrence_ordinal: meerkat_schedule::OccurrenceOrdinal,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub planning_cursor_utc: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub superseded_ack_ids: BTreeSet<meerkat_schedule::OccurrenceId>,
    #[serde(flatten)]
    #[cfg_attr(feature = "schema", schemars(flatten))]
    pub config: meerkat_schedule::ScheduleConfig,
}

impl From<&meerkat_schedule::Schedule> for Schedule {
    fn from(schedule: &meerkat_schedule::Schedule) -> Self {
        Self {
            schedule_id: schedule.schedule_id.clone(),
            phase: schedule.phase,
            revision: schedule.revision,
            trigger: schedule.trigger.clone(),
            target: schedule.target.clone(),
            misfire_policy: schedule.misfire_policy.clone(),
            overlap_policy: schedule.overlap_policy.clone(),
            missing_target_policy: schedule.missing_target_policy.clone(),
            next_occurrence_ordinal: schedule.next_occurrence_ordinal,
            planning_cursor_utc: schedule.planning_cursor_utc,
            superseded_ack_ids: schedule.superseded_ack_ids.clone(),
            config: schedule.config.clone(),
        }
    }
}

impl From<meerkat_schedule::Schedule> for Schedule {
    fn from(schedule: meerkat_schedule::Schedule) -> Self {
        Self::from(&schedule)
    }
}

/// Which overdue occurrences fire, as an answer tells it: a choice this
/// release knows, or the value a later release wrote, kept as it came. A
/// reader of an answer never fails on a choice it does not know; only a
/// write refuses one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[serde(untagged)]
#[non_exhaustive]
pub enum OverdueAnswer {
    Known(meerkat_schedule::OverdueCatchUp),
    Other(String),
}

/// Why a schedule has ended, as an answer tells it: a reason this release
/// knows, or the value a later release wrote, kept as it came. Open on a
/// read, as [`OverdueAnswer`] is: a reason a reader does not know never
/// fails the decode of the schedule that carries it. An answer this
/// release writes names a known reason only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[serde(untagged)]
#[non_exhaustive]
pub enum ScheduleEndReasonAnswer {
    Known(meerkat_schedule::ScheduleEndReason),
    Other(String),
}

/// The end of a schedule as an answer tells it: why it ended and when that
/// was recorded. A schedule ends without leaving its phase, so an ended
/// schedule is still `active` or `paused`; this is the fact beside the
/// phase that nothing more is coming under the definition it has. The
/// members are those of [`meerkat_schedule::ScheduleEnded`], with the
/// reason open on a read ([`ScheduleEndReasonAnswer`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[non_exhaustive]
// Published under the name the end's schema had: the reason of that name
// is the one member whose schema widens.
#[cfg_attr(feature = "schema", schemars(rename = "ScheduleEnded"))]
pub struct ScheduleEndedAnswer {
    pub reason: ScheduleEndReasonAnswer,
    pub at_utc: DateTime<Utc>,
    /// The schedule that takes this one's place, where the ended
    /// schedule's definition names one. Absent when it names none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub successor: Option<meerkat_schedule::ScheduleId>,
}

impl From<meerkat_schedule::ScheduleEnded> for ScheduleEndedAnswer {
    /// The end a schedule holds, as an answer of this release tells it:
    /// its reason is a known one.
    fn from(ended: meerkat_schedule::ScheduleEnded) -> Self {
        Self {
            reason: ScheduleEndReasonAnswer::Known(ended.reason),
            at_utc: ended.at_utc,
            successor: ended.successor,
        }
    }
}

/// One schedule as the `schedule/*` methods answer it: the released
/// projection ([`Schedule`], unchanged) and, beside its keys, the facts
/// that projection does not hold. Each is left out when it does not apply,
/// so the answer for a schedule that uses none of them is the released
/// answer byte for byte, and a reader of the released projection reads
/// this answer and passes the keys it does not know.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[non_exhaustive]
// Its schema is published under the released contract name, with a
// description written for a reader of that name: the schema and the
// generated SDK types of that name gain the new optional members, and no
// contract name changes.
#[cfg_attr(
    feature = "schema",
    schemars(
        rename = "Schedule",
        description = "Canonical public projection returned by every `schedule/*` RPC method. `ended`, `expires_at_utc`, `overdue`, `read_at_wake`, `condition` and `successor` are left out when they do not apply."
    )
)]
pub struct ScheduleAnswer {
    #[serde(flatten)]
    #[cfg_attr(feature = "schema", schemars(flatten))]
    pub schedule: Schedule,
    /// Why the schedule has ended and when, for an ended schedule. A read
    /// answers it (`schedule/get`, `schedule/list`); the answer of a write
    /// does not. It is a member of its own: an ended schedule keeps its
    /// phase, and an end never becomes a `phase` value. Its reason is open
    /// on a read: one a later release wrote is kept as it came.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<ScheduleEndedAnswer>,
    /// The expiry the schedule carries, for a schedule that has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_utc: Option<DateTime<Utc>>,
    /// Which overdue occurrences fire, for a schedule that does not fire
    /// each; left out for one that fires each. Open on a read: a value a
    /// later release wrote is kept as it came.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overdue: Option<OverdueAnswer>,
    /// What each wake of the schedule reads for the turn it wakes, for a
    /// schedule that holds references. Open on a read: a reference of a
    /// kind a later release wrote is kept as it came.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub read_at_wake: Vec<meerkat_schedule::ScheduleWakeReference>,
    /// The condition the host checks before each occurrence fires, for a
    /// schedule that names one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<meerkat_schedule::ScheduleConditionName>,
    /// The schedule that takes this one's place once it has expired, for a
    /// schedule that names one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub successor: Option<meerkat_schedule::ScheduleId>,
}

impl ScheduleAnswer {
    /// The schedule as a read answers it: [`Self::written`] and, for an
    /// ended schedule, its end.
    #[must_use]
    pub fn read(schedule: &meerkat_schedule::Schedule) -> Self {
        Self {
            ended: schedule.ended().map(ScheduleEndedAnswer::from),
            ..Self::written(schedule)
        }
    }

    /// The schedule as the answer of a write shows it.
    #[must_use]
    pub fn written(schedule: &meerkat_schedule::Schedule) -> Self {
        Self {
            schedule: Schedule::from(schedule),
            ended: None,
            expires_at_utc: schedule.expires_at_utc(),
            overdue: Some(schedule.overdue())
                .filter(|overdue| overdue.is_latest_only())
                .map(OverdueAnswer::Known),
            read_at_wake: schedule.read_at_wake().to_vec(),
            condition: schedule.condition().cloned(),
            successor: schedule.successor().cloned(),
        }
    }
}

/// The answer of `schedule/list`: [`ScheduleListResult`] with each schedule
/// as a read answers it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[non_exhaustive]
// Its schema is published under the released contract name, with a
// description written for a reader of that name: the schema and the
// generated SDK types of that name gain the new optional members, and no
// contract name changes.
#[cfg_attr(
    feature = "schema",
    schemars(
        rename = "ScheduleListResult",
        description = "Response payload for schedule/list."
    )
)]
pub struct ScheduleListAnswer {
    pub schedules: Vec<ScheduleAnswer>,
}

impl ScheduleListAnswer {
    #[must_use]
    pub fn from_domain(schedules: &[meerkat_schedule::Schedule]) -> Self {
        Self {
            schedules: schedules.iter().map(ScheduleAnswer::read).collect(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
pub struct ScheduleListResult {
    pub schedules: Vec<Schedule>,
}

impl ScheduleListResult {
    pub fn from_domain(schedules: Vec<meerkat_schedule::Schedule>) -> Self {
        Self {
            schedules: schedules.into_iter().map(Schedule::from).collect(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
pub struct Occurrence {
    pub occurrence_id: meerkat_schedule::OccurrenceId,
    pub schedule_id: meerkat_schedule::ScheduleId,
    pub schedule_revision: meerkat_schedule::ScheduleRevision,
    pub occurrence_ordinal: meerkat_schedule::OccurrenceOrdinal,
    pub phase: meerkat_schedule::OccurrencePhase,
    pub due_at_utc: DateTime<Utc>,
    pub trigger_snapshot: meerkat_schedule::TriggerSpec,
    pub target_snapshot: meerkat_schedule::TargetBinding,
    pub misfire_policy: meerkat_schedule::MisfirePolicy,
    pub overlap_policy: meerkat_schedule::OverlapPolicy,
    pub missing_target_policy: meerkat_schedule::MissingTargetPolicy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claimed_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lease_expires_at_utc: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_correlation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_receipt: Option<meerkat_schedule::DeliveryReceipt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_class: Option<meerkat_schedule::OccurrenceFailureClass>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_outcome: Option<meerkat_schedule::RuntimeDeliveryOutcome>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_detail: Option<String>,
    pub attempt_count: u32,
    pub created_at_utc: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claimed_at_utc: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dispatched_at_utc: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at_utc: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub superseded_by_revision: Option<meerkat_schedule::ScheduleRevision>,
}

impl From<&meerkat_schedule::Occurrence> for Occurrence {
    fn from(occurrence: &meerkat_schedule::Occurrence) -> Self {
        Self {
            occurrence_id: occurrence.occurrence_id.clone(),
            schedule_id: occurrence.schedule_id.clone(),
            schedule_revision: occurrence.schedule_revision,
            occurrence_ordinal: occurrence.occurrence_ordinal,
            phase: occurrence.phase,
            due_at_utc: occurrence.due_at_utc,
            trigger_snapshot: occurrence.trigger_snapshot.clone(),
            target_snapshot: occurrence.target_snapshot.clone(),
            misfire_policy: occurrence.misfire_policy.clone(),
            overlap_policy: occurrence.overlap_policy.clone(),
            missing_target_policy: occurrence.missing_target_policy.clone(),
            claimed_by: occurrence.claimed_by.clone(),
            lease_expires_at_utc: occurrence.lease_expires_at_utc,
            delivery_correlation_id: occurrence.delivery_correlation_id.clone(),
            last_receipt: occurrence.last_receipt.clone(),
            failure_class: occurrence.failure_class,
            runtime_outcome: occurrence.runtime_outcome.clone(),
            failure_detail: occurrence.failure_detail.clone(),
            attempt_count: occurrence.attempt_count,
            created_at_utc: occurrence.created_at_utc,
            claimed_at_utc: occurrence.claimed_at_utc,
            dispatched_at_utc: occurrence.dispatched_at_utc,
            completed_at_utc: occurrence.completed_at_utc,
            superseded_by_revision: occurrence.superseded_by_revision,
        }
    }
}

impl From<meerkat_schedule::Occurrence> for Occurrence {
    fn from(occurrence: meerkat_schedule::Occurrence) -> Self {
        Self::from(&occurrence)
    }
}

/// One occurrence as `schedule/occurrences` answers it: the released
/// projection ([`Occurrence`], unchanged) and, beside its keys, the facts
/// that projection does not hold, each left out when it does not apply.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[non_exhaustive]
// Its schema is published under the released contract name, with a
// description written for a reader of that name: the schema and the
// generated SDK types of that name gain the new optional members, and no
// contract name changes.
#[cfg_attr(
    feature = "schema",
    schemars(
        rename = "Occurrence",
        description = "One occurrence of a schedule as `schedule/occurrences` answers it. `superseded_by_occurrence`, `missed_due_times` and `condition_not_met` are left out when they do not apply."
    )
)]
pub struct OccurrenceAnswer {
    #[serde(flatten)]
    #[cfg_attr(feature = "schema", schemars(flatten))]
    pub occurrence: Occurrence,
    /// The later due occurrence that replaced this one, where its schedule
    /// fires the newest only of several overdue occurrences.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub superseded_by_occurrence: Option<meerkat_schedule::OccurrenceId>,
    /// How many due times of the schedule this occurrence stands for: once
    /// it has fired, every due time its wake replaces.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missed_due_times: Option<u64>,
    /// Present, and true, for an occurrence that ended skipped because its
    /// schedule's condition was not met when it was due to fire.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub condition_not_met: bool,
}

impl From<&meerkat_schedule::Occurrence> for OccurrenceAnswer {
    fn from(occurrence: &meerkat_schedule::Occurrence) -> Self {
        Self {
            occurrence: Occurrence::from(occurrence),
            superseded_by_occurrence: occurrence.superseded_by_occurrence(),
            missed_due_times: occurrence.missed_due_times(),
            condition_not_met: occurrence.condition_not_met(),
        }
    }
}

/// The answer of `schedule/occurrences`: [`ScheduleOccurrencesResult`] with
/// each occurrence as [`OccurrenceAnswer`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[non_exhaustive]
// Its schema is published under the released contract name, with a
// description written for a reader of that name: the schema and the
// generated SDK types of that name gain the new optional members, and no
// contract name changes.
#[cfg_attr(
    feature = "schema",
    schemars(
        rename = "ScheduleOccurrencesResult",
        description = "Response payload for schedule/occurrences."
    )
)]
pub struct ScheduleOccurrencesAnswer {
    pub occurrences: Vec<OccurrenceAnswer>,
}

impl ScheduleOccurrencesAnswer {
    #[must_use]
    pub fn from_domain(occurrences: &[meerkat_schedule::Occurrence]) -> Self {
        Self {
            occurrences: occurrences.iter().map(OccurrenceAnswer::from).collect(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
pub struct ScheduleOccurrencesResult {
    pub occurrences: Vec<Occurrence>,
}

impl ScheduleOccurrencesResult {
    pub fn from_domain(occurrences: Vec<meerkat_schedule::Occurrence>) -> Self {
        Self {
            occurrences: occurrences.into_iter().map(Occurrence::from).collect(),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn domain_schedule_projects_to_flat_public_wire_without_machine_state() {
        let domain = meerkat_schedule::Schedule::new(meerkat_schedule::CreateScheduleRequest {
            name: Some("nightly report".to_string()),
            description: None,
            trigger: meerkat_schedule::TriggerSpec::Once {
                due_at_utc: Utc::now(),
            },
            target: meerkat_schedule::TargetBinding::host_runnable(
                meerkat_schedule::HostRunnableTargetBinding {
                    runnable: meerkat_schedule::HostRunnableName::parse("nightly-report").unwrap(),
                    params: None,
                },
            ),
            misfire_policy: meerkat_schedule::MisfirePolicy::default(),
            overlap_policy: meerkat_schedule::OverlapPolicy::default(),
            missing_target_policy: meerkat_schedule::MissingTargetPolicy::default(),
            labels: BTreeMap::from([("team".to_string(), "platform".to_string())]),
            planning_horizon_days: Some(7),
            planning_horizon_occurrences: Some(12),
        })
        .unwrap();

        let public = serde_json::to_value(Schedule::from(domain)).unwrap();
        assert_eq!(public["name"], "nightly report");
        assert_eq!(public["planning_horizon_days"], 7);
        assert_eq!(public["planning_horizon_occurrences"], 12);
        assert_eq!(public["labels"]["team"], "platform");
        assert!(public.get("config").is_none());
        assert!(public.get("machine_state").is_none());
    }

    /// The schedule tools (`meerkat_schedule_get`, the reply of every tool
    /// that returns one schedule, and `schedule/call`) answer with exactly
    /// this public projection, so the model and every host surface see one
    /// shape of a schedule (a tool that writes a schedule answers a short
    /// receipt in its place when the call asks `answer: "receipt"`, and to
    /// an agent's own call unless that asks `answer: "full"`). The tools
    /// live below this crate and cannot
    /// convert into it; this row keeps the two in step, over a revised
    /// schedule whose superseded acks and planning state are populated.
    #[tokio::test]
    async fn schedule_tool_get_reply_is_the_public_wire_schedule() {
        let service = meerkat_schedule::ScheduleService::new(std::sync::Arc::new(
            meerkat_schedule::MemoryScheduleStore::default(),
        ));
        let prompt_target = |prompt: &str| {
            meerkat_schedule::TargetBinding::session(
                meerkat_schedule::SessionTargetBinding::ExactSession {
                    session_id: meerkat_core::SessionId::new(),
                    action: meerkat_schedule::ScheduledSessionAction::Prompt {
                        prompt: meerkat_core::ContentInput::from(prompt),
                        system_prompt: None,
                        render_metadata: None,
                        skill_refs: Vec::new(),
                        additional_instructions: Vec::new(),
                    },
                },
            )
        };
        let created = service
            .create(meerkat_schedule::CreateScheduleRequest {
                name: Some("parity".to_string()),
                description: Some("tool and wire parity".to_string()),
                trigger: meerkat_schedule::TriggerSpec::Interval(
                    meerkat_schedule::IntervalTriggerSpec {
                        start_at_utc: Utc::now() + chrono::Duration::minutes(1),
                        every_seconds: 60,
                        end_at_utc: None,
                    },
                ),
                target: prompt_target("first parity prompt"),
                misfire_policy: meerkat_schedule::MisfirePolicy::default(),
                overlap_policy: meerkat_schedule::OverlapPolicy::default(),
                missing_target_policy: meerkat_schedule::MissingTargetPolicy::default(),
                labels: BTreeMap::from([("team".to_string(), "platform".to_string())]),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(3),
            })
            .await
            .unwrap();
        service
            .update(
                &created.schedule_id,
                meerkat_schedule::UpdateScheduleRequest {
                    target: Some(prompt_target("second parity prompt")),
                    ..meerkat_schedule::UpdateScheduleRequest::default()
                },
            )
            .await
            .unwrap();
        let stored = service.get(&created.schedule_id).await.unwrap();
        assert!(!stored.superseded_ack_ids.is_empty());

        let tool = meerkat_schedule::handle_schedule_tools_call(
            &service,
            "meerkat_schedule_get",
            &serde_json::json!({ "schedule_id": created.schedule_id.to_string() }),
        )
        .await
        .unwrap();
        assert_eq!(tool, serde_json::to_value(Schedule::from(&stored)).unwrap());
    }

    fn catch_up_request(name: &str) -> meerkat_schedule::CreateScheduleRequest {
        meerkat_schedule::CreateScheduleRequest {
            name: Some(name.to_string()),
            description: None,
            trigger: meerkat_schedule::TriggerSpec::Interval(
                meerkat_schedule::IntervalTriggerSpec {
                    start_at_utc: Utc::now() + chrono::Duration::minutes(1),
                    every_seconds: 60,
                    end_at_utc: None,
                },
            ),
            target: meerkat_schedule::TargetBinding::host_runnable(
                meerkat_schedule::HostRunnableTargetBinding {
                    runnable: meerkat_schedule::HostRunnableName::parse("nightly-report").unwrap(),
                    params: None,
                },
            ),
            misfire_policy: meerkat_schedule::MisfirePolicy::CatchUpWithin {
                window_seconds: 600,
            },
            overlap_policy: meerkat_schedule::OverlapPolicy::default(),
            missing_target_policy: meerkat_schedule::MissingTargetPolicy::default(),
            labels: BTreeMap::new(),
            planning_horizon_days: Some(1),
            planning_horizon_occurrences: Some(2),
        }
    }

    /// The answers carry the new facts as keys beside the released
    /// projection. For a schedule that uses none of them the answer is the
    /// released projection byte for byte; for one that does, a reader of the
    /// released projection (what a client of the last release holds) reads
    /// the answer whole and passes the keys it does not know. The schedule
    /// tool's read answers exactly this.
    #[tokio::test]
    async fn schedule_answers_put_the_new_facts_beside_the_released_projection() {
        let service = meerkat_schedule::ScheduleService::new(std::sync::Arc::new(
            meerkat_schedule::MemoryScheduleStore::default(),
        ));
        let plain = service.create(catch_up_request("plain")).await.unwrap();
        assert_eq!(
            serde_json::to_string(&ScheduleAnswer::read(&plain)).unwrap(),
            serde_json::to_string(&Schedule::from(&plain)).unwrap(),
            "a schedule without the new facts is answered as the released projection"
        );

        let expires_at_utc = Utc::now() + chrono::Duration::hours(1);
        let create: ScheduleCreateParams = serde_json::from_value({
            let mut params = serde_json::to_value(catch_up_request("with facts")).unwrap();
            params["expires_at_utc"] = serde_json::json!(expires_at_utc);
            params["overdue"] = serde_json::json!("latest_only");
            params
        })
        .unwrap();
        let stored = service
            .create_with_options(create.request.clone(), &create.definition_options())
            .await
            .unwrap();
        let answer = serde_json::to_value(ScheduleAnswer::read(&stored)).unwrap();
        assert_eq!(answer["overdue"], "latest_only");
        assert_eq!(
            answer["expires_at_utc"],
            serde_json::json!(stored.expires_at_utc())
        );
        assert_eq!(
            answer["misfire_policy"],
            serde_json::json!({ "type": "catch_up_within", "window_seconds": 600 }),
            "the policy is the released object: the choice is beside it"
        );
        let released_reader: Schedule = serde_json::from_value(answer.clone()).unwrap();
        assert_eq!(released_reader, Schedule::from(&stored));
        // An answer is open on a read: a choice a later release wrote is
        // kept as it came and the rest of the schedule reads whole.
        let mut from_later = answer.clone();
        from_later["overdue"] = serde_json::json!("newest_two");
        let read: ScheduleAnswer = serde_json::from_value(from_later).unwrap();
        assert_eq!(
            read.overdue,
            Some(OverdueAnswer::Other("newest_two".to_string()))
        );
        assert_eq!(read.schedule, Schedule::from(&stored));
        assert_eq!(read.expires_at_utc, stored.expires_at_utc());
        let known: ScheduleAnswer = serde_json::from_value(answer.clone()).unwrap();
        assert_eq!(
            known.overdue,
            Some(OverdueAnswer::Known(
                meerkat_schedule::OverdueCatchUp::LatestOnly
            ))
        );
        let tool = meerkat_schedule::handle_schedule_tools_call(
            &service,
            "meerkat_schedule_get",
            &serde_json::json!({ "schedule_id": stored.schedule_id.to_string() }),
        )
        .await
        .unwrap();
        assert_eq!(tool, answer);

        // A list answers each schedule as a read does, and the released
        // list result reads it.
        let listed = serde_json::to_value(ScheduleListAnswer::from_domain(&[
            plain.clone(),
            stored.clone(),
        ]))
        .unwrap();
        assert_eq!(listed["schedules"][1], answer);
        let released_list: ScheduleListResult = serde_json::from_value(listed).unwrap();
        assert_eq!(released_list.schedules[1], Schedule::from(&stored));

        // An occurrence: the facts beside the released projection, left out
        // where they do not apply.
        let ordinary = meerkat_schedule::Occurrence::planned_from_schedule(
            &plain,
            meerkat_schedule::OccurrenceOrdinal(7),
            Utc::now(),
        )
        .unwrap();
        assert_eq!(
            serde_json::to_string(&OccurrenceAnswer::from(&ordinary)).unwrap(),
            serde_json::to_string(&Occurrence::from(&ordinary)).unwrap()
        );
        let standing = meerkat_schedule::Occurrence::planned_standing_for(
            &stored,
            meerkat_schedule::OccurrenceOrdinal(7),
            Utc::now(),
            Some(3),
        )
        .unwrap();
        let occurrence = serde_json::to_value(OccurrenceAnswer::from(&standing)).unwrap();
        assert_eq!(occurrence["missed_due_times"], 3);
        let released_occurrence: Occurrence = serde_json::from_value(occurrence).unwrap();
        assert_eq!(released_occurrence.occurrence_id, standing.occurrence_id);
    }

    /// The end of a schedule on the wire, as a reader of the last release
    /// meets it. A read of an ended schedule answers one optional member,
    /// `ended`, beside the released projection, and its `phase` is the
    /// phase the schedule has: an end is never a phase value. A reader that
    /// holds the released projection (the schedule and the list result of
    /// the released names) reads that answer whole and passes the member it
    /// does not know. The answer of a write leaves the member out, and a
    /// reader of this release reads an answer written before the member as
    /// a schedule that has not ended.
    #[tokio::test]
    async fn a_reader_of_the_released_projection_reads_past_a_schedules_end() {
        let service = meerkat_schedule::ScheduleService::new(std::sync::Arc::new(
            meerkat_schedule::MemoryScheduleStore::default(),
        ));
        let created = service.create(catch_up_request("ended")).await.unwrap();
        let at_utc = Utc::now();
        let spent = meerkat_schedule::Schedule::record_spent(created.clone(), at_utc)
            .unwrap()
            .schedule()
            .clone();

        let answer = serde_json::to_value(ScheduleAnswer::read(&spent)).unwrap();
        assert_eq!(answer["ended"]["reason"], "spent");
        assert_eq!(
            answer["ended"]["at_utc"],
            serde_json::json!(spent.ended().unwrap().at_utc)
        );
        assert_eq!(
            answer["phase"], "active",
            "the end is a member of its own beside the phase"
        );

        // The released projection reads the answer whole. What it holds is
        // the answer without the one member it does not know.
        let released: Schedule = serde_json::from_value(answer.clone()).unwrap();
        assert_eq!(released, Schedule::from(&spent));
        let mut without_the_end = answer.clone();
        // The read answered the end: the member is there to take out.
        without_the_end
            .as_object_mut()
            .unwrap()
            .remove("ended")
            .unwrap();
        assert_eq!(serde_json::to_value(&released).unwrap(), without_the_end);

        // A list answers the end on each ended row, and the released list
        // result reads it.
        let listed =
            serde_json::to_value(ScheduleListAnswer::from_domain(&[created, spent.clone()]))
                .unwrap();
        assert!(listed["schedules"][0].get("ended").is_none());
        assert_eq!(listed["schedules"][1], answer);
        let released_list: ScheduleListResult = serde_json::from_value(listed).unwrap();
        assert_eq!(released_list.schedules[1], Schedule::from(&spent));

        // The answer of a write shows no end, and is the released
        // projection byte for byte.
        assert_eq!(
            serde_json::to_string(&ScheduleAnswer::written(&spent)).unwrap(),
            serde_json::to_string(&Schedule::from(&spent)).unwrap()
        );

        // A reader of this release reads an answer written before the
        // member, and an answer that carries it.
        let before: ScheduleAnswer = serde_json::from_value(without_the_end).unwrap();
        assert_eq!(before.ended, None);
        assert_eq!(before.schedule, Schedule::from(&spent));
        let with: ScheduleAnswer = serde_json::from_value(answer).unwrap();
        assert_eq!(with.ended, spent.ended().map(ScheduleEndedAnswer::from));
    }

    /// The reason of a schedule's end is open on a read, as `overdue` is: an
    /// answer whose end names a reason a later release added decodes whole,
    /// alone and as a row of a list, the reason is kept as it came (read
    /// and written back unchanged), and the rest of the schedule reads as
    /// it is. A reason this release knows reads as that reason. What this
    /// release answers names a known reason only: the end it builds from a
    /// schedule's own end is known for each reason a schedule records, and
    /// the answer of a write carries no end at all.
    #[tokio::test]
    async fn an_end_reason_a_later_release_added_does_not_fail_the_schedule_answer() {
        let service = meerkat_schedule::ScheduleService::new(std::sync::Arc::new(
            meerkat_schedule::MemoryScheduleStore::default(),
        ));
        let created = service.create(catch_up_request("ended")).await.unwrap();
        let spent = meerkat_schedule::Schedule::record_spent(created, Utc::now())
            .unwrap()
            .schedule()
            .clone();
        let answered = serde_json::to_value(ScheduleAnswer::read(&spent)).unwrap();
        let mut from_later = answered.clone();
        from_later["ended"]["reason"] = serde_json::json!("retired");

        // An end with a reason this release does not know decodes.
        let read: ScheduleAnswer = serde_json::from_value(from_later.clone()).unwrap();
        assert_eq!(read.schedule, Schedule::from(&spent));
        let ended = read.ended.clone().unwrap();
        assert_eq!(
            ended.reason,
            ScheduleEndReasonAnswer::Other("retired".to_string())
        );
        assert_eq!(ended.at_utc, spent.ended().unwrap().at_utc);
        assert_eq!(
            serde_json::to_value(&read).unwrap(),
            from_later,
            "the reason is kept as it came"
        );

        // A list with such a row decodes.
        let listed: ScheduleListAnswer =
            serde_json::from_value(serde_json::json!({ "schedules": [from_later] })).unwrap();
        assert_eq!(listed.schedules.len(), 1);
        assert_eq!(listed.schedules[0], read);

        // A reason this release knows reads as that reason.
        let known: ScheduleAnswer = serde_json::from_value(answered).unwrap();
        assert_eq!(
            known.ended.map(|ended| ended.reason),
            Some(ScheduleEndReasonAnswer::Known(
                meerkat_schedule::ScheduleEndReason::Spent
            ))
        );

        // What this release answers: a known reason for each end a schedule
        // records, and no end in the answer of a write.
        for (word, reason) in [
            ("spent", meerkat_schedule::ScheduleEndReason::Spent),
            ("expired", meerkat_schedule::ScheduleEndReason::Expired),
        ] {
            let recorded: meerkat_schedule::ScheduleEnded =
                serde_json::from_value(serde_json::json!({ "reason": word, "at_utc": Utc::now() }))
                    .unwrap();
            let answer = ScheduleEndedAnswer::from(recorded);
            assert_eq!(answer.reason, ScheduleEndReasonAnswer::Known(reason));
            assert_eq!(serde_json::to_value(&answer).unwrap()["reason"], word);
        }
        assert_eq!(ScheduleAnswer::written(&spent).ended, None);
    }

    /// A condition host for the wire row: it registered one name and answers
    /// that the condition is not met.
    struct NeverMet;

    #[async_trait::async_trait]
    impl meerkat_schedule::ScheduleConditionHost for NeverMet {
        fn is_registered(&self, name: &meerkat_schedule::ScheduleConditionName) -> bool {
            name.as_str() == "business-hours"
        }

        async fn check(
            &self,
            _name: &meerkat_schedule::ScheduleConditionName,
            _occurrence: &meerkat_schedule::Occurrence,
        ) -> meerkat_schedule::ScheduleConditionVerdict {
            meerkat_schedule::ScheduleConditionVerdict::NotMet
        }
    }

    /// The target of the wire row's driver: ready, and never delivered to.
    struct NeverDelivered;

    #[async_trait::async_trait]
    impl meerkat_schedule::ScheduleTargetProbe for NeverDelivered {
        async fn probe_target(
            &self,
            _occurrence: &meerkat_schedule::Occurrence,
        ) -> Result<meerkat_schedule::TargetProbeOutcome, meerkat_schedule::ScheduleDomainError>
        {
            Ok(meerkat_schedule::TargetProbeOutcome::Ready)
        }
    }

    #[async_trait::async_trait]
    impl meerkat_schedule::ScheduleTargetDelivery for NeverDelivered {
        async fn deliver_occurrence(
            &self,
            _occurrence: &meerkat_schedule::Occurrence,
            _identity: &meerkat_schedule::ScheduleDeliveryIdentity,
        ) -> Result<meerkat_schedule::DeliveryDispatch, meerkat_schedule::ScheduleDomainError>
        {
            Err(meerkat_schedule::ScheduleDomainError::Internal(
                "the wire row delivers nothing".to_string(),
            ))
        }
    }

    /// What a schedule's wakes read, its condition and its successor travel
    /// as the definition's other members do: the create params carry them,
    /// the answers put them beside the released projection (left out for a
    /// schedule that has none, so a reader of the released projection reads
    /// the answer whole), the schedule tool's read answers exactly the wire
    /// answer, a reference of a kind a later release wrote is kept as it
    /// came on a read, and on an update a member left out keeps, `null`
    /// removes and a value sets. An occurrence its condition skipped says
    /// so beside the released occurrence.
    #[tokio::test]
    async fn schedule_params_and_answers_carry_the_wake_reads_the_condition_and_the_successor() {
        let store: std::sync::Arc<dyn meerkat_schedule::ScheduleStore> =
            std::sync::Arc::new(meerkat_schedule::MemoryScheduleStore::default());
        let service = meerkat_schedule::ScheduleService::new(std::sync::Arc::clone(&store));
        let host: std::sync::Arc<dyn meerkat_schedule::ScheduleConditionHost> =
            std::sync::Arc::new(NeverMet);
        service.attach_condition_host(&host);
        let successor = service.create(catch_up_request("successor")).await.unwrap();

        let references = serde_json::json!([
            { "kind": "work_item", "id": "item-1" },
            { "kind": "file", "path": "notes/plan.md" }
        ]);
        let create: ScheduleCreateParams = serde_json::from_value({
            let mut request = catch_up_request("with wake facts");
            // Due now, so the row's driver claims its first occurrence.
            request.trigger =
                meerkat_schedule::TriggerSpec::Interval(meerkat_schedule::IntervalTriggerSpec {
                    start_at_utc: Utc::now() - chrono::Duration::seconds(1),
                    every_seconds: 3600,
                    end_at_utc: None,
                });
            let mut params = serde_json::to_value(request).unwrap();
            params["read_at_wake"] = references.clone();
            params["condition"] = serde_json::json!("business-hours");
            params["successor"] = serde_json::json!(successor.schedule_id);
            params
        })
        .unwrap();
        let stored = service
            .create_with_options(create.request.clone(), &create.definition_options())
            .await
            .unwrap();
        let answer = serde_json::to_value(ScheduleAnswer::read(&stored)).unwrap();
        assert_eq!(answer["read_at_wake"], references);
        assert_eq!(answer["condition"], "business-hours");
        assert_eq!(
            answer["successor"],
            serde_json::json!(successor.schedule_id)
        );
        let released_reader: Schedule = serde_json::from_value(answer.clone()).unwrap();
        assert_eq!(released_reader, Schedule::from(&stored));
        let tool = meerkat_schedule::handle_schedule_tools_call(
            &service,
            "meerkat_schedule_get",
            &serde_json::json!({ "schedule_id": stored.schedule_id.to_string() }),
        )
        .await
        .unwrap();
        assert_eq!(tool, answer, "the tool's read is the wire answer");

        // Open on a read: a reference of a kind a later release wrote is
        // kept as it came.
        let mut from_later = answer.clone();
        from_later["read_at_wake"] = serde_json::json!([{ "kind": "memory", "key": "notes" }]);
        let read: ScheduleAnswer = serde_json::from_value(from_later.clone()).unwrap();
        assert_eq!(
            serde_json::to_value(&read).unwrap()["read_at_wake"],
            from_later["read_at_wake"]
        );

        // An update: left out keeps, null removes, a value sets.
        let options = |body: serde_json::Value| {
            serde_json::from_value::<ScheduleUpdateBody>(body)
                .unwrap()
                .definition_options()
        };
        assert_eq!(
            options(serde_json::json!({})),
            meerkat_schedule::ScheduleDefinitionOptions::default()
        );
        assert_eq!(
            options(serde_json::json!({
                "read_at_wake": null,
                "condition": null,
                "successor": null
            })),
            meerkat_schedule::ScheduleDefinitionOptions::default()
                .with_read_at_wake(Vec::new())
                .with_condition(meerkat_schedule::ScheduleConditionChange::Clear)
                .with_successor(meerkat_schedule::ScheduleSuccessorChange::Clear)
        );
        assert_eq!(
            options(serde_json::json!({
                "read_at_wake": references,
                "condition": "business-hours",
                "successor": successor.schedule_id
            })),
            meerkat_schedule::ScheduleDefinitionOptions::default()
                .with_read_at_wake(vec![
                    meerkat_schedule::ScheduleWakeReference::work_item("item-1"),
                    meerkat_schedule::ScheduleWakeReference::file("notes/plan.md"),
                ])
                .with_condition(meerkat_schedule::ScheduleConditionChange::Set(
                    meerkat_schedule::ScheduleConditionName::new("business-hours")
                ))
                .with_successor(meerkat_schedule::ScheduleSuccessorChange::Set(
                    successor.schedule_id.clone()
                ))
        );

        // The schedule's first occurrence is due and its condition is not
        // met: it ends skipped and says why beside the released keys.
        let target = std::sync::Arc::new(NeverDelivered);
        let driver = meerkat_schedule::ScheduleDriver::new(
            service.clone(),
            store,
            target.clone(),
            target,
            "wire-row",
            meerkat_schedule::ScheduleDriverConfig {
                claim_limit: 8,
                lease_duration: chrono::Duration::seconds(30),
            },
        );
        driver.tick_once().await.unwrap();
        let mut occurrences = service.list_occurrences(&stored.schedule_id).await.unwrap();
        occurrences.sort_by_key(|occurrence| occurrence.due_at_utc);
        let skipped = &occurrences[0];
        assert_eq!(skipped.phase, meerkat_schedule::OccurrencePhase::Skipped);
        let occurrence = serde_json::to_value(OccurrenceAnswer::from(skipped)).unwrap();
        assert_eq!(occurrence["condition_not_met"], true);
        let released_occurrence: Occurrence = serde_json::from_value(occurrence).unwrap();
        assert_eq!(released_occurrence.occurrence_id, skipped.occurrence_id);
    }

    /// The params read what a caller of the last release sends, and the
    /// members beside the released request. On an update, a member left out
    /// keeps what the schedule has, `null` removes the expiry and a time
    /// sets it.
    #[test]
    fn schedule_params_read_the_released_requests_and_the_members_beside_them() {
        let released_create = serde_json::to_value(catch_up_request("released")).unwrap();
        let create: ScheduleCreateParams = serde_json::from_value(released_create).unwrap();
        assert_eq!(
            create.definition_options(),
            meerkat_schedule::ScheduleDefinitionOptions::default()
        );

        let released_update = serde_json::to_value(UpdateScheduleParams {
            schedule_id: "sch".to_string(),
            update: meerkat_schedule::UpdateScheduleRequest {
                name: Some("renamed".to_string()),
                ..meerkat_schedule::UpdateScheduleRequest::default()
            },
        })
        .unwrap();
        let update: ScheduleUpdateParams = serde_json::from_value(released_update).unwrap();
        assert_eq!(update.schedule_id, "sch");
        assert_eq!(update.update.request.name.as_deref(), Some("renamed"));
        assert_eq!(
            update.update.definition_options(),
            meerkat_schedule::ScheduleDefinitionOptions::default()
        );

        let at_utc = Utc::now();
        let options = |body: serde_json::Value| {
            serde_json::from_value::<ScheduleUpdateBody>(body)
                .unwrap()
                .definition_options()
        };
        assert_eq!(
            options(serde_json::json!({ "expires_at_utc": null })),
            meerkat_schedule::ScheduleDefinitionOptions::default()
                .with_expiry(meerkat_schedule::ScheduleExpiryChange::Clear)
        );
        assert_eq!(
            options(serde_json::json!({ "expires_at_utc": at_utc, "overdue": "each" })),
            meerkat_schedule::ScheduleDefinitionOptions::default()
                .with_expiry(meerkat_schedule::ScheduleExpiryChange::Set(at_utc))
                .with_overdue(meerkat_schedule::OverdueCatchUp::Each)
        );
        assert!(
            serde_json::from_value::<ScheduleUpdateBody>(
                serde_json::json!({ "overdue": "newest" })
            )
            .is_err(),
            "a value that names no choice is refused"
        );
    }

    #[test]
    fn domain_occurrence_projects_exact_public_keys_without_lease_authority() {
        let schedule = meerkat_schedule::Schedule::new(meerkat_schedule::CreateScheduleRequest {
            name: Some("one shot".to_string()),
            description: None,
            trigger: meerkat_schedule::TriggerSpec::Once {
                due_at_utc: Utc::now(),
            },
            target: meerkat_schedule::TargetBinding::host_runnable(
                meerkat_schedule::HostRunnableTargetBinding {
                    runnable: meerkat_schedule::HostRunnableName::parse("one-shot").unwrap(),
                    params: None,
                },
            ),
            misfire_policy: meerkat_schedule::MisfirePolicy::default(),
            overlap_policy: meerkat_schedule::OverlapPolicy::default(),
            missing_target_policy: meerkat_schedule::MissingTargetPolicy::default(),
            labels: BTreeMap::new(),
            planning_horizon_days: Some(1),
            planning_horizon_occurrences: Some(1),
        })
        .unwrap();
        let domain = meerkat_schedule::Occurrence::planned_from_schedule(
            &schedule,
            meerkat_schedule::OccurrenceOrdinal(0),
            Utc::now(),
        )
        .unwrap();
        let value = serde_json::to_value(Occurrence::from(domain)).unwrap();
        let keys = value
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect::<BTreeSet<_>>();
        assert_eq!(
            keys,
            BTreeSet::from([
                "attempt_count",
                "created_at_utc",
                "due_at_utc",
                "misfire_policy",
                "missing_target_policy",
                "occurrence_id",
                "occurrence_ordinal",
                "overlap_policy",
                "phase",
                "schedule_id",
                "schedule_revision",
                "target_snapshot",
                "trigger_snapshot",
            ])
        );
        assert!(value.get("machine_state").is_none());
        assert!(value.get("claim_token").is_none());
    }
}
