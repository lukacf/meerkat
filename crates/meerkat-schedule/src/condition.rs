//! A schedule's condition: a name its host registered, checked by the host
//! when an occurrence of the schedule is delivered.

use std::fmt;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::types::Occurrence;

/// The most bytes of a condition's name.
pub const SCHEDULE_CONDITION_NAME_MAX_BYTES: usize = 128;

/// The name of a condition a schedule's host registered
/// ([`ScheduleConditionHost`]).
///
/// A schedule holds at most one, with its definition
/// ([`crate::Schedule::condition`]). The name selects among the conditions
/// the host itself registered; it carries no condition text, nothing of it
/// is evaluated, and it grants nothing: a name the host did not register is
/// refused when the schedule is written.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct ScheduleConditionName(String);

impl ScheduleConditionName {
    /// The condition named `name`.
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self(name.into())
    }

    /// The name as it was given.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Why a write cannot name this condition, or `None` when the name is
    /// well formed: it is not empty, holds no control character and is
    /// within [`SCHEDULE_CONDITION_NAME_MAX_BYTES`].
    pub(crate) fn refused_on_a_write(&self) -> Option<String> {
        if self.0.is_empty() {
            return Some("condition is an empty name".to_string());
        }
        if self.0.len() > SCHEDULE_CONDITION_NAME_MAX_BYTES {
            return Some(format!(
                "condition is a name of {} bytes; the bound is \
                 {SCHEDULE_CONDITION_NAME_MAX_BYTES}",
                self.0.len()
            ));
        }
        self.0
            .chars()
            .any(char::is_control)
            .then(|| "condition is a name with a control character".to_string())
    }
}

impl fmt::Display for ScheduleConditionName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// What a write does to a schedule's condition
/// ([`crate::ScheduleDefinitionOptions`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum ScheduleConditionChange {
    /// The schedule keeps the condition it has, or none.
    #[default]
    Keep,
    /// The schedule's occurrences fire only while this condition is met.
    Set(ScheduleConditionName),
    /// The schedule no longer has a condition.
    Clear,
}

/// What a host answers when it checks a schedule's condition for one
/// delivery ([`ScheduleConditionHost::check`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ScheduleConditionVerdict {
    /// The condition is met: the occurrence fires.
    Met,
    /// The condition is not met: the occurrence ends skipped and never
    /// fires.
    NotMet,
    /// Whether the condition is met cannot be told now. Never read as
    /// "it is met": the occurrence is not fired and its claim is given
    /// back, so a later tick asks again inside the occurrence's window.
    Unavailable,
}

/// A host's conditions for its schedules.
///
/// A host that delivers schedule wakes registers the conditions it can
/// check and attaches them to the schedule service it writes and delivers
/// through ([`crate::ScheduleService::attach_condition_host`]). A create or
/// an update that names a condition asks whether the host registered the
/// name and is refused when it did not. When an occurrence of a schedule
/// that names a condition is claimed, the driver asks the host before the
/// dispatch starts and hands the verdict to the occurrence authority, which
/// decides: the host only reports met or not met.
///
/// The service holds the host weakly, so an implementation is kept by the
/// host that attached it.
#[async_trait]
pub trait ScheduleConditionHost: Send + Sync {
    /// Whether this host registered a condition under `name`.
    fn is_registered(&self, name: &ScheduleConditionName) -> bool;

    /// Whether the condition `name` is met now, for the delivery of
    /// `occurrence`.
    async fn check(
        &self,
        name: &ScheduleConditionName,
        occurrence: &Occurrence,
    ) -> ScheduleConditionVerdict;
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    /// A name is stored as the plain string and reads back as itself; a
    /// well-formed name is taken and an empty one, one over the bound and
    /// one with a control character are refused on a write.
    #[test]
    fn a_condition_name_is_a_plain_string_with_a_bound() {
        let name = ScheduleConditionName::new("business-hours");
        assert_eq!(
            serde_json::to_value(&name).expect("the name serializes"),
            serde_json::json!("business-hours")
        );
        assert_eq!(
            serde_json::from_value::<ScheduleConditionName>(serde_json::json!("business-hours"))
                .expect("the stored name reads"),
            name
        );
        assert_eq!(name.refused_on_a_write(), None);
        assert_eq!(
            ScheduleConditionName::new("n".repeat(SCHEDULE_CONDITION_NAME_MAX_BYTES))
                .refused_on_a_write(),
            None
        );
        for refused in [
            String::new(),
            "n".repeat(SCHEDULE_CONDITION_NAME_MAX_BYTES + 1),
            "two\nlines".to_string(),
        ] {
            assert!(
                ScheduleConditionName::new(refused.clone())
                    .refused_on_a_write()
                    .is_some(),
                "{refused:?} is refused"
            );
        }
    }
}
