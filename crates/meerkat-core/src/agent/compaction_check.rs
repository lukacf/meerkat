//! The single-use handoff between TurnCheckCompaction and request composition.
//!
//! The turn machine alone chooses the boundary. The request builder can supply
//! measurements for that grant or abandon it, but cannot create another one.
//! One run can have at most one waiting grant. A newer boundary supersedes an
//! unmeasured one, including when a future was dropped before preflight.
//! Continued or nested runs move the handoff as a unit.

use super::compact::{ComposedBoundaryMeasures, persist_compaction_cadence};
use crate::compact::SessionCompactionCadence;
use crate::error::AgentError;
use crate::event::AgentEvent;
use crate::lifecycle::RunId;
#[cfg(target_arch = "wasm32")]
use crate::tokio;
use crate::turn_execution_authority::TurnExecutionEffect;
use tokio::sync::mpsc;

/// The only mutable storage for an outstanding check.
#[derive(Default)]
pub(super) struct Handoff(Option<Grant>);

/// No clone, public constructor, or path back from an index to a grant.
#[must_use]
pub(super) struct Grant {
    run_id: RunId,
    boundary: u64,
}

impl Grant {
    pub(super) fn boundary(&self) -> u64 {
        self.boundary
    }

    pub(super) fn run_id(&self) -> &RunId {
        &self.run_id
    }
}

/// Both limits refer to the same lowered request. The optional measures are
/// local to its composition and are validated again at the point of use.
pub(super) struct MeasuredCheck<'a> {
    // The effect that authorizes a request can run before the loop moves
    // to the next round. Both the position and the stream belong to the
    // composition consuming the grant. A parked grant holds neither.
    pub(super) turn_count: u32,
    pub(super) event_tx: &'a Option<mpsc::Sender<AgentEvent>>,
    pub(super) grant: Grant,
    pub(super) pressure: Option<crate::ProviderRequestPressure>,
    pub(super) budget: Option<crate::ContextBudgetFact>,
    pub(super) composed: Option<Box<ComposedBoundaryMeasures>>,
}

#[must_use]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Resolution {
    Unchanged,
    Recompose,
}

impl Handoff {
    pub(super) fn issued(
        &mut self,
        effect: &TurnExecutionEffect,
        active: Option<&RunId>,
        session: &mut crate::Session,
        cadence: &mut SessionCompactionCadence,
    ) -> Result<(), AgentError> {
        let TurnExecutionEffect::CheckCompaction { run_id } = effect else {
            return Ok(());
        };
        if active != Some(run_id) {
            return Err(AgentError::InternalError(
                "compaction grant does not belong to the running turn".into(),
            ));
        }
        let boundary = cadence.session_boundary_index;
        let mut next = cadence.clone();
        next.session_boundary_index = boundary.checked_add(1).ok_or_else(|| {
            AgentError::InternalError("session compaction boundary counter exhausted".into())
        })?;
        persist_compaction_cadence(session, &next).map_err(|error| {
            AgentError::InternalError(format!(
                "failed to persist session compaction cadence metadata: {error}"
            ))
        })?;
        *cadence = next;
        self.0 = Some(Grant {
            run_id: run_id.clone(),
            boundary,
        });
        Ok(())
    }

    /// The composer may skip measuring the history when no one will read it.
    pub(super) fn pending(&self) -> bool {
        self.0.is_some()
    }

    pub(super) fn take_for(&mut self, run_id: &RunId) -> Result<Option<Grant>, AgentError> {
        if self.0.as_ref().is_some_and(|grant| &grant.run_id != run_id) {
            return Err(AgentError::InternalError(
                "compaction request and turn boundary belong to different runs".into(),
            ));
        }
        Ok(self.0.take())
    }

    pub(super) fn withdraw(&mut self, run_id: &RunId) {
        if self.0.as_ref().is_some_and(|grant| &grant.run_id == run_id) {
            self.0 = None;
        }
    }

    pub(super) fn clear(&mut self) {
        self.0 = None;
    }
}
