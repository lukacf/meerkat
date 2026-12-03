//! The typed facts of one fired occurrence, as a wake tells them to a turn.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::types::{Occurrence, OccurrenceId, OccurrenceOrdinal, ScheduleId, ScheduleRevision};

/// The label that opens a wake's line in a turn's request context.
const TURN_CONTEXT_LABEL: &str = "Scheduled wake: ";

/// Which trigger woke a turn: the schedule, the revision the occurrence was
/// planned under, the occurrence, its ordinal and its due time.
///
/// Built only from the occurrence that fired, so every member is the
/// occurrence's own typed fact and none is read back from authored text. A
/// redelivery of the same occurrence builds the same value.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ScheduleWake {
    pub schedule_id: ScheduleId,
    pub schedule_revision: ScheduleRevision,
    pub occurrence_id: OccurrenceId,
    pub occurrence_ordinal: OccurrenceOrdinal,
    pub due_at_utc: DateTime<Utc>,
    /// How many due times of the schedule this wake replaces: under latest
    /// only one wake follows an outage, for the newest due time that has
    /// passed, and this is the number of due times before it that were never
    /// planned plus the occurrences that ended for it and what each of those
    /// stood for. The occurrence authority admits it with the occurrence's
    /// first claim, so a redelivery tells the same number. Absent when the
    /// wake replaces none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missed_due_times: Option<u64>,
}

impl ScheduleWake {
    /// The wake facts of `occurrence`.
    #[must_use]
    pub fn for_occurrence(occurrence: &Occurrence) -> Self {
        Self {
            schedule_id: occurrence.schedule_id.clone(),
            schedule_revision: occurrence.schedule_revision,
            occurrence_id: occurrence.occurrence_id.clone(),
            occurrence_ordinal: occurrence.occurrence_ordinal,
            due_at_utc: occurrence.due_at_utc,
            missed_due_times: occurrence.missed_due_times(),
        }
    }

    /// The one line a host puts first in the woken turn's request context: a
    /// short label and these facts as one JSON object, each member in the
    /// form the schedule tools print it, so an agent can match a wake against
    /// what it reads there. The line holds no line break.
    pub fn turn_context_line(&self) -> Result<String, serde_json::Error> {
        let facts = serde_json::to_string(self)?;
        Ok(format!("{TURN_CONTEXT_LABEL}{facts}"))
    }
}
