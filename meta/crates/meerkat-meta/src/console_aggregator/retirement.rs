//! The live retirement shared by the Console's single- and multi-runtime routes.

use meerkat_mob::{
    Generation, MobError, MobHandle, MobMemberStatus, RetirementSettlement,
    runtime::MobMemberListEntry,
};

#[cfg(test)]
tokio::task_local! {
    /// Supply a deterministic Core answer while testing the actual RPC routes.
    pub(crate) static RETIRE_ERROR: fn() -> MobError;
}

pub(crate) async fn retire_live_member(
    handle: &MobHandle,
    member: &meerkat_mob::AgentIdentity,
) -> Result<(), MobError> {
    #[cfg(test)]
    if let Ok(error) = RETIRE_ERROR.try_with(|answer| answer()) {
        return Err(error);
    }
    handle.retire(member.clone()).await
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum RetireOutcome {
    Unknown,
    Retired,
    RetiredWithCleanupWarning,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ActiveRetirement {
    InProgress,
    Stuck,
}

/// Only a watch for the incarnation just inspected can describe this row.
/// Core keeps a terminal watch until the next attempt. A prior NotStarted
/// can therefore outlive a new request awaiting admission, and a Retired
/// tombstone can outlive the member. Neither settles that request.
pub(crate) fn active_retirement(
    handle: &MobHandle,
    member: &MobMemberListEntry,
) -> Option<ActiveRetirement> {
    let watch = handle.retirement_settlement(&member.agent_identity)?;
    let (runtime, _) = member.binding_atoms()?;
    observed_retirement(
        member.status,
        runtime.generation,
        watch.generation(),
        &watch.current(),
    )
}

pub(crate) fn observed_retirement(
    status: MobMemberStatus,
    generation: Generation,
    watched_generation: Generation,
    settlement: &RetirementSettlement,
) -> Option<ActiveRetirement> {
    if generation != watched_generation {
        return None;
    }
    match settlement {
        // Core can publish progress on a pre-admission stage. Require the
        // machine's mark too before reporting teardown in progress.
        RetirementSettlement::InProgress { .. } if status == MobMemberStatus::Retiring => {
            Some(ActiveRetirement::InProgress)
        }
        RetirementSettlement::Stuck { .. } => Some(ActiveRetirement::Stuck),
        _ => None,
    }
}
