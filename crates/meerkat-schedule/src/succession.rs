//! What follows a schedule's expiry: the successor its definition names,
//! and the telling its host is owed when it names none.

use std::fmt;

use async_trait::async_trait;

use crate::types::{Schedule, ScheduleId};

/// What a write does to the successor a schedule names
/// ([`crate::ScheduleDefinitionOptions`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum ScheduleSuccessorChange {
    /// The schedule keeps the successor it names, or none.
    #[default]
    Keep,
    /// The schedule names this schedule as its successor. It must be a
    /// schedule the same store holds, and not the schedule itself.
    Set(ScheduleId),
    /// The schedule no longer names a successor.
    Clear,
}

/// Why a host did not take the telling of an expiry
/// ([`ScheduleExpiryHost::schedule_expired`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduleExpiryNotTold {
    detail: String,
}

impl ScheduleExpiryNotTold {
    /// The telling was not taken, for the reason in `detail`.
    #[must_use]
    pub fn new(detail: impl Into<String>) -> Self {
        Self {
            detail: detail.into(),
        }
    }
}

impl fmt::Display for ScheduleExpiryNotTold {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.detail)
    }
}

impl std::error::Error for ScheduleExpiryNotTold {}

/// A host that is told when one of its schedules expires naming no
/// successor.
///
/// A schedule with an expiry is a watch: when it expires, nothing more
/// comes of it. Where its definition names a successor
/// ([`Schedule::successor`]), a reader of the ended schedule finds what
/// took its place and nobody is told. Where it names none, the schedule
/// owes its host one telling, and the host wakes the target of its own
/// configuration: no schedule, tool argument or agent names that target.
///
/// The schedule service asks the attached host
/// ([`crate::ScheduleService::attach_expiry_host`]) at the refill visit
/// after the expiry was recorded, and records the telling with the
/// schedule authority once the host took it
/// ([`Schedule::expiry_told`]). Until then every later visit asks again,
/// also after a restart, so an implementation takes a repeated telling of
/// the same schedule and revision as one.
#[async_trait]
pub trait ScheduleExpiryHost: Send + Sync {
    /// Take the telling that `schedule` expired naming no successor. `Ok`
    /// once the host took it; an error leaves the telling owed.
    async fn schedule_expired(&self, schedule: &Schedule) -> Result<(), ScheduleExpiryNotTold>;
}
