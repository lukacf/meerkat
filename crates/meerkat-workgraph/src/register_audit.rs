//! Participant-facing audit feed. The raw store sequence is deliberately
//! absent; a gap there can be a write in an unrelated, private graph.
use super::WorkRegisterService;
use crate::{
    WorkActorRecord, WorkGraphError, WorkProposalId, WorkRegisterError, WorkRegisterStep,
    WorkResponsibilityId, WorkRuling,
};
use chrono::{DateTime, Utc};
use serde::Serialize;

/// A committed action, plus the decision as it stands at the time of
/// export. The recorded grant identifies the issuer and the terms. A
/// proposal, answer or interpretation is not an attestation of its speaker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct WorkRegisterAuditEntry {
    /// Version immediately after this action.
    pub version: u64,
    /// Action taken at this version.
    pub step: WorkRegisterStep,
    /// Bound actor who took the action.
    pub actor: WorkActorRecord,
    /// Time the action was recorded.
    pub at: DateTime<Utc>,
    /// Linked proposal, if any. Original message retrieval is separate.
    pub proposal_id: Option<WorkProposalId>,
    /// Current local record for an action on a ruling, including reason,
    /// exceptions, supersession and any withdrawal, spend or deletion.
    pub ruling: Option<WorkRuling>,
    /// Whether that ruling has lapsed, independent of its stored state.
    pub lapsed: bool,
}

/// One responsibility's ordered, permission-checked history. This is an
/// audit export, never a grant or an instruction to execute a decision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct WorkRegisterAuditPage {
    /// Responsibility selected by the caller.
    pub responsibility: WorkResponsibilityId,
    /// Current version at readback. Read a fresh export if it changes
    /// between pages and a consistent view of current state is needed.
    pub current_version: u64,
    /// Actions committed directly on this responsibility.
    pub events: Vec<WorkRegisterAuditEntry>,
    /// Pass this cursor as after_version for the next page, if any.
    pub next_after_version: Option<u64>,
}

fn inconsistent() -> WorkGraphError {
    WorkGraphError::Conflict("the decision history is incomplete or changed during export".into())
}

impl WorkRegisterService {
    /// Read up to 256 committed events for one accessible responsibility.
    /// Start at zero. A child starts at version one through delegation on
    /// its parent. Its own feed begins with its first *local* change, so
    /// parent events are never disclosed. Poll from current_version at EOF.
    pub async fn audit_page(
        &self,
        id: &WorkResponsibilityId,
        after_version: u64,
        limit: usize,
    ) -> Result<WorkRegisterAuditPage, WorkRegisterError> {
        if !(1..=256).contains(&limit) {
            return Err(WorkGraphError::InvalidInput("audit limit must be 1 to 256".into()).into());
        }
        self.bound_seat_stands().await?;
        let (owner, role) = self.load(id).await?;
        let initial = u64::from(owner.parent.is_some());
        let start = after_version.max(initial);
        if start > owner.version {
            return Err(WorkGraphError::InvalidInput(
                "audit cursor exceeds current version".into(),
            )
            .into());
        }
        let rows = self
            .store
            .responsibility_events(
                &owner.realm_id,
                &owner.namespace,
                id,
                start - initial,
                limit,
            )
            .await?;
        // Recheck seat, role, work audiences and version after assembling
        // the events. No raw event can authorize its own disclosure.
        let snapshot = self.read(owner, role).await?;
        let current_version = snapshot.responsibility.version;
        let mut version = start;
        let mut events = Vec::with_capacity(rows.len());
        for event in rows {
            version = version.checked_add(1).ok_or_else(inconsistent)?;
            if event.responsibility_id != *id
                || event.realm_id != snapshot.responsibility.realm_id
                || event.namespace != snapshot.responsibility.namespace
                || event.responsibility_version != version
                || version > current_version
                || events.len() >= limit
            {
                return Err(inconsistent().into());
            }
            let (ruling, lapsed) = if let Some(ruling) = event.ruling_id {
                let trace = snapshot
                    .decision_trace_by_id(&ruling)
                    .ok_or_else(inconsistent)?;
                let proposal = trace.proposal.ok_or_else(inconsistent)?;
                if Some(&proposal.id) != event.proposal_id.as_ref() {
                    return Err(inconsistent().into());
                }
                (Some(trace.decision.ruling.clone()), trace.lapsed)
            } else {
                (None, false)
            };
            events.push(WorkRegisterAuditEntry {
                version,
                step: event.step,
                actor: event.actor,
                at: event.at,
                proposal_id: event.proposal_id,
                ruling,
                lapsed,
            });
        }
        if version < current_version && events.len() < limit {
            return Err(inconsistent().into());
        }
        Ok(WorkRegisterAuditPage {
            responsibility: id.clone(),
            current_version,
            events,
            next_after_version: (version < current_version).then_some(version),
        })
    }
}
